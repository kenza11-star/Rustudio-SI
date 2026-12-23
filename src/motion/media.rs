//! Looking inside media files without a decoder: image sizes (png/jpeg), the length and
//! frame size of mp4/m4a/mov (read from the `moov` box), and the length of a wav file.
//! mp3 and other formats cannot be measured here, so their length must be given.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

pub const EXTENSIONS: [&str; 8] = ["png", "jpg", "jpeg", "mp4", "m4a", "mov", "wav", "mp3"];
pub const MAX_MEDIA_BYTES: u64 = 1024 * 1024 * 1024;
const MAX_MOOV: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct Probe {
    /// image, video or audio
    pub kind: &'static str,
    pub mime: &'static str,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
}

pub fn ext_of(name: &str) -> String {
    Path::new(name).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default()
}

fn be32(b: &[u8]) -> u64 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as u64
}
fn be64(b: &[u8]) -> u64 {
    u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
}

/// Boxes inside `data` as (type, payload).
fn boxes(data: &[u8]) -> Vec<([u8; 4], &[u8])> {
    let mut out = Vec::new();
    let mut i = 0usize;
    while i + 8 <= data.len() {
        let mut size = be32(&data[i..]) as usize;
        let ty = [data[i + 4], data[i + 5], data[i + 6], data[i + 7]];
        let mut head = 8;
        if size == 1 && i + 16 <= data.len() {
            size = be64(&data[i + 8..]) as usize;
            head = 16;
        } else if size == 0 {
            size = data.len() - i;
        }
        if size < head || i + size > data.len() {
            break;
        }
        out.push((ty, &data[i + head..i + size]));
        i += size;
    }
    out
}

fn find<'a>(list: &'a [([u8; 4], &'a [u8])], ty: &[u8; 4]) -> Option<&'a [u8]> {
    list.iter().find(|(t, _)| t == ty).map(|(_, p)| *p)
}

fn moov_probe(moov: &[u8]) -> Result<Probe, String> {
    let top = boxes(moov);
    let mvhd = find(&top, b"mvhd").ok_or("The file has no movie header (mvhd).")?;
    let (timescale, duration) = match mvhd.first() {
        Some(1) if mvhd.len() >= 32 => (be32(&mvhd[20..]), be64(&mvhd[24..])),
        Some(0) if mvhd.len() >= 20 => (be32(&mvhd[12..]), be32(&mvhd[16..])),
        _ => return Err("The movie header is damaged.".into()),
    };
    if timescale == 0 {
        return Err("The movie header has no time scale.".into());
    }
    let duration_ms = (duration as f64 * 1000.0 / timescale as f64).round() as i64;
    let (mut video, mut audio, mut w, mut h) = (false, false, None, None);
    for (ty, trak) in &top {
        if ty != b"trak" {
            continue;
        }
        let t = boxes(trak);
        let handler = find(&t, b"mdia").and_then(|m| find(&boxes(m), b"hdlr").map(|h| h.to_vec()));
        match handler.as_deref().and_then(|h| h.get(8..12)) {
            Some(b"vide") => {
                video = true;
                if let Some(tkhd) = find(&t, b"tkhd") {
                    let off = if tkhd.first() == Some(&1) { 88 } else { 76 };
                    if tkhd.len() >= off + 8 {
                        w = Some((be32(&tkhd[off..]) >> 16) as i64);
                        h = Some((be32(&tkhd[off + 4..]) >> 16) as i64);
                    }
                }
            }
            Some(b"soun") => audio = true,
            _ => {}
        }
    }
    if video {
        Ok(Probe { kind: "video", mime: "video/mp4", width: w.filter(|x| *x > 0), height: h.filter(|x| *x > 0), duration_ms: Some(duration_ms) })
    } else if audio {
        Ok(Probe { kind: "audio", mime: "audio/mp4", width: None, height: None, duration_ms: Some(duration_ms) })
    } else {
        Err("The file has no video or audio track.".into())
    }
}

fn probe_mp4(f: &mut std::fs::File, len: u64) -> Result<Probe, String> {
    let mut pos = 0u64;
    while pos + 8 <= len {
        f.seek(SeekFrom::Start(pos)).map_err(|e| e.to_string())?;
        let mut head = [0u8; 16];
        let got = f.read(&mut head).map_err(|e| e.to_string())?;
        if got < 8 {
            break;
        }
        let mut size = be32(&head) ;
        let mut hdr = 8u64;
        if size == 1 && got >= 16 {
            size = be64(&head[8..]);
            hdr = 16;
        } else if size == 0 {
            size = len - pos;
        }
        if size < hdr {
            break;
        }
        if &head[4..8] == b"moov" {
            let n = size - hdr;
            if n > MAX_MOOV {
                return Err("The movie header is too large.".into());
            }
            f.seek(SeekFrom::Start(pos + hdr)).map_err(|e| e.to_string())?;
            let mut buf = vec![0u8; n as usize];
            f.read_exact(&mut buf).map_err(|e| e.to_string())?;
            return moov_probe(&buf);
        }
        pos += size;
    }
    Err("This does not look like an mp4/m4a/mov file (no moov box).".into())
}

fn probe_wav(f: &mut std::fs::File) -> Result<Probe, String> {
    let mut head = vec![0u8; 12];
    f.read_exact(&mut head).map_err(|e| e.to_string())?;
    if &head[0..4] != b"RIFF" || &head[8..12] != b"WAVE" {
        return Err("This is not a wav file.".into());
    }
    let (mut byte_rate, mut data_len) = (0u64, None);
    for _ in 0..64 {
        let mut ch = [0u8; 8];
        if f.read_exact(&mut ch).is_err() {
            break;
        }
        let size = u32::from_le_bytes([ch[4], ch[5], ch[6], ch[7]]) as u64;
        if &ch[0..4] == b"fmt " && size >= 16 {
            let mut fmt = vec![0u8; size as usize];
            f.read_exact(&mut fmt).map_err(|e| e.to_string())?;
            byte_rate = u32::from_le_bytes([fmt[8], fmt[9], fmt[10], fmt[11]]) as u64;
        } else if &ch[0..4] == b"data" {
            data_len = Some(size);
            break;
        } else {
            f.seek(SeekFrom::Current(size as i64 + (size & 1) as i64)).map_err(|e| e.to_string())?;
        }
    }
    match (byte_rate, data_len) {
        (r, Some(d)) if r > 0 => Ok(Probe { kind: "audio", mime: "audio/wav", width: None, height: None, duration_ms: Some((d * 1000 / r) as i64) }),
        _ => Err("The wav header is incomplete.".into()),
    }
}

/// Measures a file. `name` decides the format (by extension).
pub fn probe(path: &Path, name: &str) -> Result<Probe, String> {
    let ext = ext_of(name);
    let len = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if len > MAX_MEDIA_BYTES {
        return Err(format!("The file is larger than {} MB.", MAX_MEDIA_BYTES / (1024 * 1024)));
    }
    match ext.as_str() {
        "png" | "jpg" | "jpeg" => {
            let (w, h) = image::ImageReader::open(path).map_err(|e| e.to_string())?.with_guessed_format().map_err(|e| e.to_string())?.into_dimensions().map_err(|e| format!("This is not a readable image: {e}"))?;
            if (w as u64) * (h as u64) > 100_000_000 {
                return Err("The image is larger than 100 megapixels.".into());
            }
            Ok(Probe { kind: "image", mime: if ext == "png" { "image/png" } else { "image/jpeg" }, width: Some(w as i64), height: Some(h as i64), duration_ms: None })
        }
        "mp4" | "m4a" | "mov" => {
            let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
            let mut p = probe_mp4(&mut f, len)?;
            if ext == "mov" {
                p.mime = if p.kind == "video" { "video/quicktime" } else { "audio/mp4" };
            }
            Ok(p)
        }
        "wav" => probe_wav(&mut std::fs::File::open(path).map_err(|e| e.to_string())?),
        "mp3" => Ok(Probe { kind: "audio", mime: "audio/mpeg", width: None, height: None, duration_ms: None }),
        _ => Err(format!("Unsupported media type .{ext}. Use {}.", EXTENSIONS.join(", "))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn tmp(name: &str, bytes: &[u8]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("motion-media-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::File::create(&p).unwrap().write_all(bytes).unwrap();
        p
    }

    fn bx(ty: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(ty);
        v.extend_from_slice(payload);
        v
    }

    fn mp4(timescale: u32, duration: u32, video: Option<(u32, u32)>) -> Vec<u8> {
        let mut mvhd = vec![0u8; 100];
        mvhd[12..16].copy_from_slice(&timescale.to_be_bytes());
        mvhd[16..20].copy_from_slice(&duration.to_be_bytes());
        let mut trak = Vec::new();
        let mut hdlr = vec![0u8; 24];
        hdlr[8..12].copy_from_slice(if video.is_some() { b"vide" } else { b"soun" });
        let mut tkhd = vec![0u8; 84];
        if let Some((w, h)) = video {
            tkhd[76..80].copy_from_slice(&(w << 16).to_be_bytes());
            tkhd[80..84].copy_from_slice(&(h << 16).to_be_bytes());
        }
        trak.extend(bx(b"tkhd", &tkhd));
        trak.extend(bx(b"mdia", &bx(b"hdlr", &hdlr)));
        let mut moov = bx(b"mvhd", &mvhd);
        moov.extend(bx(b"trak", &trak));
        let mut file = bx(b"ftyp", b"isom\0\0\0\0isom");
        file.extend(bx(b"mdat", &[0u8; 64]));
        file.extend(bx(b"moov", &moov));
        file
    }

    #[test]
    fn an_mp4_with_the_moov_box_at_the_end_is_measured() {
        let p = tmp("clip.mp4", &mp4(1000, 4500, Some((1280, 720))));
        assert_eq!(probe(&p, "clip.mp4").unwrap(), Probe { kind: "video", mime: "video/mp4", width: Some(1280), height: Some(720), duration_ms: Some(4500) });
        let a = tmp("tone.m4a", &mp4(44100, 44100 * 3, None));
        let pa = probe(&a, "tone.m4a").unwrap();
        assert_eq!((pa.kind, pa.duration_ms, pa.width), ("audio", Some(3000), None));
        assert!(probe(&tmp("bad.mp4", b"not a movie at all"), "bad.mp4").unwrap_err().contains("moov"));
    }

    #[test]
    fn wav_png_and_mp3_are_handled() {
        let mut wav = b"RIFF\0\0\0\0WAVEfmt ".to_vec();
        wav.extend(16u32.to_le_bytes());
        wav.extend([1, 0, 1, 0]);
        wav.extend(8000u32.to_le_bytes());
        wav.extend(16000u32.to_le_bytes());
        wav.extend([2, 0, 16, 0]);
        wav.extend(b"data");
        wav.extend(32000u32.to_le_bytes());
        let p = tmp("s.wav", &wav);
        assert_eq!(probe(&p, "s.wav").unwrap().duration_ms, Some(2000));
        let png = crate::drawing::io::encode_png(&[0u8; 4 * 6], 3, 2).unwrap();
        let p = tmp("i.png", &png);
        let i = probe(&p, "i.png").unwrap();
        assert_eq!((i.kind, i.width, i.height, i.duration_ms), ("image", Some(3), Some(2), None));
        assert!(probe(&tmp("fake.png", b"nope"), "fake.png").is_err());
        let m = probe(&tmp("a.mp3", b"ID3"), "a.mp3").unwrap();
        assert_eq!((m.kind, m.duration_ms), ("audio", None));
        assert!(probe(&p, "x.gif").unwrap_err().contains("Unsupported"));
    }
}
