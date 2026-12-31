//! Adobe Photoshop `.psd` files: 8-bit RGB, layers with names, opacity,
//! visibility, blend mode, clipping and transparency lock. Layer pixels are
//! straight-alpha RGBA8 the size of the canvas.
//!
//! Folders are flattened into their layers. Masks, effects, text and
//! adjustment data are not carried over; `Psd::notes` says so. PSB, 16-bit,
//! CMYK and ZIP-compressed files are refused.

const MAX_SIDE: usize = 8192;
const MAX_PIXELS: usize = 16_777_216;
const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

/// (the file's four-byte key, this app's blend mode name)
const BLENDS: [(&[u8; 4], &str); 19] = [
    (b"norm", "normal"), (b"mul ", "multiply"), (b"scrn", "screen"), (b"over", "overlay"),
    (b"dark", "darken"), (b"lite", "lighten"), (b"div ", "color_dodge"), (b"idiv", "color_burn"),
    (b"hLit", "hard_light"), (b"sLit", "soft_light"), (b"diff", "difference"), (b"smud", "exclusion"),
    (b"lddg", "add"), (b"fsub", "subtract"), (b"fdiv", "divide"), (b"hue ", "hue"),
    (b"sat ", "saturation"), (b"colr", "color"), (b"lum ", "luminosity"),
];

#[derive(Clone, Debug)]
pub struct PsdLayer {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: &'static str,
    pub clip: bool,
    pub alpha_lock: bool,
    pub px: Vec<u8>,
}

pub struct Psd {
    pub w: usize,
    pub h: usize,
    /// Bottom to top.
    pub layers: Vec<PsdLayer>,
    pub notes: Vec<String>,
}

pub fn looks_like_psd(b: &[u8]) -> bool {
    b.starts_with(b"8BPS")
}

fn bad() -> String {
    "The .psd file is damaged or cut short.".into()
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let end = self.at.checked_add(n).filter(|&e| e <= self.b.len()).ok_or_else(bad)?;
        let s = &self.b[self.at..end];
        self.at = end;
        Ok(s)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> Result<u16, String> {
        let s = self.take(2)?;
        Ok(u16::from_be_bytes([s[0], s[1]]))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(self.u16()? as i16)
    }
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    /// A block preceded by its 32-bit length.
    fn block(&mut self) -> Result<Reader<'a>, String> {
        let n = self.u32()? as usize;
        Ok(Reader { b: self.take(n)?, at: 0 })
    }
}

// ── PackBits ─────────────────────────────────────────────────────────────────

fn pack(row: &[u8], out: &mut Vec<u8>) {
    let mut i = 0;
    while i < row.len() {
        let mut run = 1;
        while run < 128 && i + run < row.len() && row[i + run] == row[i] {
            run += 1;
        }
        if run >= 3 {
            out.push((257 - run) as u8);
            out.push(row[i]);
            i += run;
            continue;
        }
        let start = i;
        while i < row.len() && i - start < 128 && !(i + 2 < row.len() && row[i] == row[i + 1] && row[i] == row[i + 2]) {
            i += 1;
        }
        out.push((i - start - 1) as u8);
        out.extend_from_slice(&row[start..i]);
    }
}

fn unpack(src: &[u8], out: &mut [u8]) -> Result<(), String> {
    let (mut i, mut o) = (0, 0);
    while o < out.len() {
        let n = *src.get(i).ok_or_else(bad)? as i8;
        i += 1;
        if n >= 0 {
            let len = n as usize + 1;
            out.get_mut(o..o + len).ok_or_else(bad)?.copy_from_slice(src.get(i..i + len).ok_or_else(bad)?);
            i += len;
            o += len;
        } else if n != -128 {
            let len = 1 - n as isize;
            let v = *src.get(i).ok_or_else(bad)?;
            out.get_mut(o..o + len as usize).ok_or_else(bad)?.fill(v);
            i += 1;
            o += len as usize;
        }
    }
    Ok(())
}

/// `planes` channel planes of `w` x `h`, after their compression word.
fn planes(r: &mut Reader, compression: u16, w: usize, h: usize, count: usize) -> Result<Vec<u8>, String> {
    match compression {
        0 => Ok(r.take(w * h * count)?.to_vec()),
        1 => {
            let lens: Vec<usize> = (0..h * count).map(|_| r.u16().map(usize::from)).collect::<Result<_, _>>()?;
            let mut out = vec![0u8; w * h * count];
            if w > 0 {
                for (row, n) in out.chunks_exact_mut(w).zip(lens) {
                    unpack(r.take(n)?, row)?;
                }
            }
            Ok(out)
        }
        _ => Err("ZIP-compressed .psd data is not supported.".into()),
    }
}

// ── Reading ──────────────────────────────────────────────────────────────────

struct Record {
    top: i64,
    left: i64,
    w: usize,
    h: usize,
    channels: Vec<(i16, usize)>,
    layer: PsdLayer,
    /// Folder marker: 1 or 2 opens a folder (top), 3 closes it (bottom).
    section: u32,
}

fn record(r: &mut Reader, notes: &mut Vec<String>) -> Result<Record, String> {
    let (top, left, bottom, right) = (r.i32()? as i64, r.i32()? as i64, r.i32()? as i64, r.i32()? as i64);
    let (w, h) = (right - left, bottom - top);
    if w < 0 || h < 0 || w > 30_000 || h > 30_000 || (w * h) as usize > MAX_PIXELS {
        return Err(bad());
    }
    let n = r.u16()?;
    if n > 56 {
        return Err(bad());
    }
    let channels = (0..n).map(|_| Ok((r.i16()?, r.u32()? as usize))).collect::<Result<Vec<_>, String>>()?;
    if r.take(4)? != b"8BIM" {
        return Err(bad());
    }
    let key = r.take(4)?;
    let opacity = r.u8()? as f32 / 255.0;
    let clip = r.u8()? != 0;
    let flags = r.u8()?;
    r.u8()?;
    let mut extra = r.block()?;
    let mask = extra.block()?;
    extra.block()?;
    let len = extra.u8()? as usize;
    let mut name = String::from_utf8_lossy(extra.take(len)?).into_owned();
    extra.take((4 - (len + 1) % 4) % 4)?;
    let mut section = 0;
    while extra.at + 12 <= extra.b.len() {
        let sig = extra.take(4)?;
        if sig != b"8BIM" && sig != b"8B64" {
            break;
        }
        let tag = extra.take(4)?;
        let mut data = extra.block()?;
        // Blocks are padded to an even length.
        if data.b.len() % 2 == 1 && extra.at < extra.b.len() {
            extra.at += 1;
        }
        if tag == b"luni" {
            let count = data.u32()? as usize;
            let raw = data.take(count.checked_mul(2).ok_or_else(bad)?)?;
            let units: Vec<u16> = raw.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
            name = String::from_utf16_lossy(&units).trim_end_matches('\0').to_string();
        } else if tag == b"lsct" {
            section = data.u32()?;
        }
    }
    let blend = BLENDS.iter().find(|b| b.0 == key).map(|b| b.1);
    if blend.is_none() && key != b"pass" {
        notes.push(format!("\"{name}\": blend mode \"{}\" is not supported; imported as normal.", String::from_utf8_lossy(key)));
    }
    if !mask.b.is_empty() {
        notes.push(format!("\"{name}\": its layer mask was not applied."));
    }
    let layer = PsdLayer { name, visible: flags & 2 == 0, opacity, blend: blend.unwrap_or("normal"), clip, alpha_lock: flags & 1 != 0, px: Vec::new() };
    Ok(Record { top, left, w: w as usize, h: h as usize, channels, layer, section })
}

pub fn parse(bytes: &[u8]) -> Result<Psd, String> {
    let mut r = Reader { b: bytes, at: 0 };
    if r.take(4)? != b"8BPS" {
        return Err("Not a .psd file.".into());
    }
    if r.u16()? != 1 {
        return Err("Large documents (.psb) are not supported.".into());
    }
    r.take(6)?;
    let channels = r.u16()? as usize;
    let (h, w) = (r.u32()? as usize, r.u32()? as usize);
    let (depth, mode) = (r.u16()?, r.u16()?);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
        return Err(format!("The canvas size {w} x {h} is not supported."));
    }
    if depth != 8 || mode != 3 || !(3..=56).contains(&channels) {
        return Err("Only 8-bit RGB .psd files are supported.".into());
    }
    r.block()?;
    r.block()?;
    let mut section = r.block()?;
    let mut out = Psd { w, h, layers: Vec::new(), notes: Vec::new() };
    let mut records = Vec::new();
    if !section.b.is_empty() {
        let mut info = section.block()?;
        if !info.b.is_empty() {
            let count = info.i16()?.unsigned_abs() as usize;
            if count > 1024 {
                return Err("The .psd file has too many layers.".into());
            }
            for _ in 0..count {
                records.push(record(&mut info, &mut out.notes)?);
            }
            let mut total = 0usize;
            for rec in &mut records {
                total += w * h * 4;
                if total > MAX_TOTAL_BYTES {
                    return Err("The .psd file has too many layers to open at this canvas size.".into());
                }
                let mut px = vec![0u8; w * h * 4];
                let mut has_alpha = false;
                let mut colour = Vec::new();
                for &(id, len) in &rec.channels {
                    let mut data = Reader { b: info.take(len)?, at: 0 };
                    if !(-1..=2).contains(&id) || rec.w == 0 || rec.h == 0 {
                        continue;
                    }
                    let compression = data.u16()?;
                    let plane = planes(&mut data, compression, rec.w, rec.h, 1)?;
                    has_alpha |= id == -1;
                    colour.push((if id == -1 { 3 } else { id as usize }, plane));
                }
                for y in 0..rec.h {
                    for x in 0..rec.w {
                        let (cx, cy) = (rec.left + x as i64, rec.top + y as i64);
                        if cx < 0 || cy < 0 || cx >= w as i64 || cy >= h as i64 {
                            continue;
                        }
                        let d = (cy as usize * w + cx as usize) * 4;
                        if !has_alpha {
                            px[d + 3] = 255;
                        }
                        for (c, plane) in &colour {
                            px[d + c] = plane[y * rec.w + x];
                        }
                    }
                }
                rec.layer.px = px;
            }
        }
    }
    if records.is_empty() {
        // A flat file: the merged picture is all there is.
        let compression = r.u16()?;
        let data = planes(&mut r, compression, w, h, channels)?;
        let mut px = vec![255u8; w * h * 4];
        for c in 0..3 {
            for i in 0..w * h {
                px[i * 4 + c] = data[c * w * h + i];
            }
        }
        out.layers.push(PsdLayer { name: "Background".into(), visible: true, opacity: 1.0, blend: "normal", clip: false, alpha_lock: false, px });
        return Ok(out);
    }
    // Top to bottom, so a folder is seen before the layers inside it.
    let mut folders: Vec<(bool, f32)> = Vec::new();
    for rec in records.into_iter().rev() {
        match rec.section {
            1 | 2 => {
                let (v, o) = folders.last().copied().unwrap_or((true, 1.0));
                out.notes.push(format!("Folder \"{}\" was flattened into its layers.", rec.layer.name));
                folders.push((v && rec.layer.visible, o * rec.layer.opacity));
            }
            3 => {
                folders.pop();
            }
            _ => {
                let mut l = rec.layer;
                if let Some(&(v, o)) = folders.last() {
                    l.visible &= v;
                    l.opacity *= o;
                }
                out.layers.push(l);
            }
        }
    }
    out.layers.reverse();
    if out.layers.is_empty() {
        return Err("The .psd file has no picture layers.".into());
    }
    Ok(out)
}

// ── Writing ──────────────────────────────────────────────────────────────────

fn put16(v: &mut Vec<u8>, n: u16) {
    v.extend(n.to_be_bytes());
}

fn put32(v: &mut Vec<u8>, n: u32) {
    v.extend(n.to_be_bytes());
}

/// RLE planes of the chosen channels of a box in an RGBA picture:
/// (row lengths, packed rows).
fn rle(px: &[u8], stride: usize, x0: usize, y0: usize, w: usize, h: usize, channel: usize) -> (Vec<u8>, Vec<u8>) {
    let (mut lens, mut data) = (Vec::new(), Vec::new());
    let mut row = vec![0u8; w];
    for y in y0..y0 + h {
        for (i, b) in row.iter_mut().enumerate() {
            *b = px[(y * stride + x0 + i) * 4 + channel];
        }
        let before = data.len();
        pack(&row, &mut data);
        put16(&mut lens, (data.len() - before) as u16);
    }
    (lens, data)
}

/// The box holding every pixel that is not fully transparent.
fn bounds(px: &[u8], w: usize) -> (usize, usize, usize, usize) {
    let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
    for (i, p) in px.chunks_exact(4).enumerate() {
        if p[3] != 0 {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x0 == usize::MAX {
        (0, 0, 0, 0)
    } else {
        (x0, y0, x1 - x0, y1 - y0)
    }
}

/// `merged` is the flattened, opaque picture other programs show as a preview.
pub fn write(w: usize, h: usize, layers: &[PsdLayer], merged: &[u8]) -> Result<Vec<u8>, String> {
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || layers.is_empty() || layers.len() > 1024 {
        return Err("This drawing cannot be written as .psd.".into());
    }
    if merged.len() != w * h * 4 || layers.iter().any(|l| l.px.len() != w * h * 4) {
        return Err("The pixel buffer does not match the size.".into());
    }
    let (mut records, mut pixels) = (Vec::new(), Vec::new());
    for l in layers {
        let (x0, y0, bw, bh) = bounds(&l.px, w);
        for v in [y0, x0, y0 + bh, x0 + bw] {
            put32(&mut records, v as u32);
        }
        put16(&mut records, 4);
        for (id, channel) in [(-1i16, 3usize), (0, 0), (1, 1), (2, 2)] {
            let (lens, data) = rle(&l.px, w, x0, y0, bw, bh, channel);
            records.extend(id.to_be_bytes());
            put32(&mut records, (2 + lens.len() + data.len()) as u32);
            put16(&mut pixels, 1);
            pixels.extend(lens);
            pixels.extend(data);
        }
        records.extend_from_slice(b"8BIM");
        records.extend_from_slice(BLENDS.iter().find(|b| b.1 == l.blend).map_or(b"norm", |b| b.0));
        records.push((l.opacity.clamp(0.0, 1.0) * 255.0 + 0.5) as u8);
        records.push(l.clip as u8);
        records.push(u8::from(l.alpha_lock) | if l.visible { 0 } else { 2 });
        records.push(0);
        let mut extra = vec![0u8; 8];
        // The old-style name is ASCII; the real one follows as UTF-16.
        let short: Vec<u8> = l.name.chars().take(31).map(|c| if c.is_ascii() { c as u8 } else { b'?' }).collect();
        extra.push(short.len() as u8);
        extra.extend(&short);
        extra.resize(8 + (short.len() + 1).div_ceil(4) * 4, 0);
        let mut units: Vec<u16> = l.name.encode_utf16().take(255).collect();
        let count = units.len();
        if count % 2 == 1 {
            units.push(0);
        }
        extra.extend_from_slice(b"8BIMluni");
        put32(&mut extra, 4 + units.len() as u32 * 2);
        put32(&mut extra, count as u32);
        for u in units {
            put16(&mut extra, u);
        }
        put32(&mut records, extra.len() as u32);
        records.extend(extra);
    }
    let mut info = Vec::new();
    put16(&mut info, layers.len() as u16);
    info.extend(records);
    info.extend(pixels);
    if info.len() % 2 == 1 {
        info.push(0);
    }
    let mut out = b"8BPS".to_vec();
    put16(&mut out, 1);
    out.extend([0u8; 6]);
    put16(&mut out, 3);
    put32(&mut out, h as u32);
    put32(&mut out, w as u32);
    put16(&mut out, 8);
    put16(&mut out, 3);
    put32(&mut out, 0);
    put32(&mut out, 0);
    let section = u32::try_from(info.len() + 8).map_err(|_| "The drawing is too large for .psd.")?;
    put32(&mut out, section);
    put32(&mut out, info.len() as u32);
    out.extend(info);
    put32(&mut out, 0);
    put16(&mut out, 1);
    let (mut lens, mut data) = (Vec::new(), Vec::new());
    for c in 0..3 {
        let (l, d) = rle(merged, w, 0, 0, w, h, c);
        lens.extend(l);
        data.extend(d);
    }
    out.extend(lens);
    out.extend(data);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(name: &str, f: impl Fn(usize) -> [u8; 4]) -> PsdLayer {
        let px = (0..40 * 30).flat_map(f).collect();
        PsdLayer { name: name.into(), visible: true, opacity: 1.0, blend: "normal", clip: false, alpha_lock: false, px }
    }

    fn sample() -> Vec<PsdLayer> {
        let a = layer("Base", |i| if i % 40 < 20 { [(i % 251) as u8, 9, 9, 255] } else { [0; 4] });
        let mut b = layer("Bayangan é", |i| if i / 40 > 10 { [1, 2, 3, 128] } else { [0; 4] });
        (b.visible, b.opacity, b.blend, b.clip, b.alpha_lock) = (false, 0.4, "multiply", true, true);
        let c = layer("Kosong", |_| [0; 4]);
        vec![a, b, c]
    }

    #[test]
    fn layers_and_settings_round_trip() {
        let layers = sample();
        let bytes = write(40, 30, &layers, &vec![255; 40 * 30 * 4]).unwrap();
        let back = parse(&bytes).unwrap();
        assert_eq!((back.w, back.h, back.layers.len()), (40, 30, 3));
        assert!(back.notes.is_empty(), "{:?}", back.notes);
        for (a, b) in layers.iter().zip(&back.layers) {
            assert_eq!((&a.name, a.visible, a.blend, a.clip, a.alpha_lock), (&b.name, b.visible, b.blend, b.clip, b.alpha_lock));
            assert!((a.opacity - b.opacity).abs() < 0.003);
            assert!(a.px == b.px, "pixels of {}", a.name);
        }
    }

    #[test]
    fn packbits_round_trips_runs_and_noise() {
        for row in [vec![], vec![7; 1000], (0..1000).map(|i| (i * 31 % 256) as u8).collect(), vec![1, 1, 2, 2, 3, 3, 3, 3]] {
            let mut packed = Vec::new();
            pack(&row, &mut packed);
            let mut back = vec![0; row.len()];
            unpack(&packed, &mut back).unwrap();
            assert_eq!(back, row);
        }
    }

    #[test]
    fn damaged_files_are_refused_without_panicking() {
        let good = write(40, 30, &sample(), &vec![255; 40 * 30 * 4]).unwrap();
        assert!(parse(b"8BPSnope").is_err());
        for cut in 0..good.len().min(600) {
            assert!(parse(&good[..cut]).is_err(), "cut at {cut}");
        }
        for i in 0..good.len().min(600) {
            for flip in [0x01, 0x80, 0xFF] {
                let mut b = good.clone();
                b[i] ^= flip;
                let _ = parse(&b);
            }
        }
    }
}
