//! Read-only import of ibisPaint X `.ipv` artwork.
//!
//! EXPERIMENTAL. The layout follows third-party reverse-engineering notes
//! made from ibisPaint X 13.1.12 files (github.com/GGgoBRO/Ibis-.ipv-editor,
//! IPV_FORMAT.md); this is an independent implementation of those facts. It
//! has not been tried against files from other versions. There is no export.
//!
//! Imported: canvas size, layer order, names, visibility, opacity and pixels.
//! Folders are flattened into their layers. Anything else is reported in
//! `Ipv::notes` rather than guessed.

use std::collections::HashMap;

const MAX_SIDE: usize = 8192;
const MAX_PIXELS: usize = 16_777_216;
/// Cap on the decoded size of all layers together.
const MAX_TOTAL_BYTES: usize = 512 * 1024 * 1024;

/// Straight-alpha RGBA8 decoder for the PNGs inside the file: (width, height, pixels).
pub type PngDecoder<'a> = &'a dyn Fn(&[u8]) -> Result<(usize, usize, Vec<u8>), String>;

pub struct IpvLayer {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    /// Canvas-sized straight-alpha RGBA8.
    pub px: Vec<u8>,
}

pub struct Ipv {
    pub w: usize,
    pub h: usize,
    pub paper_visible: bool,
    /// Bottom to top.
    pub layers: Vec<IpvLayer>,
    /// What could not be carried over.
    pub notes: Vec<String>,
}

/// True when the bytes start like an .ipv file (a canvas-info record).
pub fn looks_like_ipv(b: &[u8]) -> bool {
    b.len() > 12 && b[..4] == [1, 0, 1, 0]
}

fn bad() -> String {
    "The .ipv file is damaged or has a layout this importer does not know.".into()
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn new(b: &'a [u8]) -> Self {
        Reader { b, at: 0 }
    }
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
    fn u32(&mut self) -> Result<u32, String> {
        let s = self.take(4)?;
        Ok(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
    }
    fn i32(&mut self) -> Result<i32, String> {
        Ok(self.u32()? as i32)
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.u32()?))
    }
    fn utf(&mut self) -> Result<String, String> {
        let n = self.u16()? as usize;
        Ok(String::from_utf8_lossy(self.take(n)?).into_owned())
    }
    /// One framed record: (kind, type, payload).
    fn record(&mut self) -> Result<(u8, u8, &'a [u8]), String> {
        let head = self.take(4)?;
        let n = self.u32()? as usize;
        let payload = self.take(n)?;
        let back = self.i32()?;
        if i64::from(back) != -(8 + n as i64) {
            return Err(bad());
        }
        Ok((head[0], head[2], payload))
    }
}

struct Props {
    id: i32,
    flags: u8,
    opacity: f32,
    blend: i32,
    name: String,
    parent: i32,
}

fn props(p: &[u8]) -> Result<Props, String> {
    let mut r = Reader::new(p);
    let id = r.i32()?;
    let flags = r.u8()?;
    let opacity = r.f32()?;
    let blend = r.i32()?;
    r.take(8)?;
    let name = r.utf()?;
    r.take(8)?;
    let parent = r.i32()?;
    Ok(Props { id, flags, opacity, blend, name, parent })
}

/// Unpacks one "RPNG" layer bitmap onto a transparent `w` x `h` canvas.
fn rpng(data: &[u8], w: usize, h: usize, png: PngDecoder) -> Result<Vec<u8>, String> {
    let mut r = Reader::new(data);
    if r.take(4)? != b"RPNG" || r.u32()? != 45 {
        return Err(bad());
    }
    r.u32()?;
    r.u8()?;
    let mut v = [0usize; 11];
    for x in v.iter_mut() {
        *x = r.u32()? as usize;
    }
    let [cw, ch, bw, bh, bx, by_bottom, pw, ph, pad, _z2, index_len] = v;
    let fits = cw == w && ch == h && bw > 0 && bh > 0 && bw <= w && bh <= h && bx <= w - bw && by_bottom <= h - bh;
    if !fits || index_len % 4 != 0 {
        return Err(bad());
    }
    let index = r.take(index_len)?;
    let png_len = r.u32()? as usize;
    let packed = r.take(png_len)?;
    // Check the size the PNG claims before decoding it.
    let dim = |a: usize| packed.get(a..a + 4).map(|s| u32::from_be_bytes([s[0], s[1], s[2], s[3]]) as usize);
    let count = pw.checked_mul(ph).filter(|&c| pw > 0 && c <= w * h + pw.min(MAX_SIDE) && pad <= c).ok_or_else(bad)?;
    if dim(16) != Some(pw) || dim(20) != Some(ph) {
        return Err(bad());
    }
    let (dw, dh, src) = png(packed)?;
    if (dw, dh) != (pw, ph) || src.len() != count * 4 {
        return Err(bad());
    }
    let used = count - pad;
    let box_cells = bw * bh;
    let mut out = vec![0u8; w * h * 4];
    let (mut pos, mut k) = (0usize, 0usize);
    for e in index.chunks_exact(4) {
        pos += u16::from_be_bytes([e[0], e[1]]) as usize;
        let mut run = u16::from_be_bytes([e[2], e[3]]) as usize;
        while run > 0 {
            if pos >= box_cells || k >= used {
                return Err(bad());
            }
            let (row, col) = (pos / bw, pos % bw);
            let (srow, scol) = (ph - 1 - k / pw, k % pw);
            let n = run.min(bw - col).min(pw - scol).min(used - k);
            // Rows count from the bottom of the box, and of the packed PNG.
            let y = h - by_bottom - 1 - row;
            let d = (y * w + bx + col) * 4;
            let s = (srow * pw + scol) * 4;
            out[d..d + n * 4].copy_from_slice(&src[s..s + n * 4]);
            pos += n;
            k += n;
            run -= n;
        }
    }
    if k != used || pos > box_cells {
        return Err(bad());
    }
    Ok(out)
}

pub fn parse(bytes: &[u8], png: PngDecoder) -> Result<Ipv, String> {
    if !looks_like_ipv(bytes) {
        return Err("Not an ibisPaint .ipv file.".into());
    }
    let mut r = Reader::new(bytes);
    let mut footer = None;
    let mut images: HashMap<i32, &[u8]> = HashMap::new();
    while r.at < bytes.len() {
        let (kind, ty, p) = r.record()?;
        if (kind, ty) == (1, 6) {
            footer = Some(p);
        } else if (kind, ty) == (1, 5) {
            let mut i = Reader::new(p);
            i.take(8)?;
            let id = i.i32()?;
            let image_kind = i.i32()?;
            i.u16()?;
            let n = i.u32()? as usize;
            if image_kind == 1 {
                images.insert(id, i.take(n)?);
            }
        }
    }
    let mut f = Reader::new(footer.ok_or("The .ipv file has no footer (it may be cut short).")?);
    f.u32()?;
    f.utf()?;
    f.utf()?;
    f.take(16 + 24 + 8 + 2)?;
    let (w, h) = (f.u32()? as usize, f.u32()? as usize);
    if w == 0 || h == 0 || w > MAX_SIDE || h > MAX_SIDE || w * h > MAX_PIXELS {
        return Err(format!("The canvas size {w} x {h} is not supported."));
    }
    f.utf()?;
    f.take(8 + 2)?;
    let n = f.u32()? as usize;
    if n > 1024 {
        return Err("The .ipv file has too many layers.".into());
    }
    let mut records = Vec::with_capacity(n);
    for _ in 0..n {
        let (kind, ty, p) = f.record()?;
        if (kind, ty) != (3, 4) {
            return Err(bad());
        }
        records.push(props(p)?);
    }
    let folders: HashMap<i32, (bool, f32, i32)> =
        records.iter().filter(|p| p.id != -1 && !images.contains_key(&p.id)).map(|p| (p.id, (p.flags & 1 != 0, p.opacity, p.parent))).collect();
    let mut out = Ipv { w, h, paper_visible: true, layers: Vec::new(), notes: Vec::new() };
    let mut total = 0usize;
    for p in &records {
        if p.id == -1 {
            out.paper_visible = p.flags & 1 != 0;
            continue;
        }
        let Some(data) = images.get(&p.id) else {
            out.notes.push(format!("Folder \"{}\" was flattened into its layers.", p.name));
            continue;
        };
        let name = if p.name.is_empty() { format!("Layer {}", p.id) } else { p.name.clone() };
        let (mut visible, mut opacity, mut parent) = (p.flags & 1 != 0, p.opacity, p.parent);
        // At most one step per folder, so a parent loop cannot hang.
        for _ in 0..folders.len() {
            let Some(&(v, o, up)) = folders.get(&parent) else { break };
            visible &= v;
            opacity *= o;
            parent = up;
        }
        if p.blend != 0 {
            out.notes.push(format!("\"{name}\": blend mode code {} is unknown; imported as normal.", p.blend));
        }
        if p.flags & !1 != 0 {
            out.notes.push(format!("\"{name}\": layer options (flags {:#04x}, such as clipping or lock) were not imported.", p.flags));
        }
        total += w * h * 4;
        if total > MAX_TOTAL_BYTES {
            return Err("The .ipv file has too many layers to open at this canvas size.".into());
        }
        let px = if data.is_empty() { vec![0; w * h * 4] } else { rpng(data, w, h, png)? };
        let opacity = if opacity.is_finite() { opacity.clamp(0.0, 1.0) } else { 1.0 };
        out.layers.push(IpvLayer { name, visible, opacity, px });
    }
    if out.layers.is_empty() {
        return Err("The .ipv file has no layers.".into());
    }
    Ok(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    fn record(kind: u8, ty: u8, p: &[u8]) -> Vec<u8> {
        let mut v = vec![kind, 0, ty, 0];
        v.extend((p.len() as u32).to_be_bytes());
        v.extend_from_slice(p);
        v.extend((-(8 + p.len() as i32)).to_be_bytes());
        v
    }

    /// A stand-in "PNG": only the header fields the importer reads, then raw RGBA.
    fn fake_png(w: usize, h: usize, px: &[u8]) -> Vec<u8> {
        let mut v = vec![0u8; 16];
        v.extend((w as u32).to_be_bytes());
        v.extend((h as u32).to_be_bytes());
        v.extend_from_slice(px);
        v
    }

    fn decode(b: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
        let n = |a: usize| u32::from_be_bytes([b[a], b[a + 1], b[a + 2], b[a + 3]]) as usize;
        Ok((n(16), n(20), b[24..].to_vec()))
    }

    fn layer(id: i32, flags: u8, opacity: f32, blend: i32, name: &str, parent: i32) -> Vec<u8> {
        let mut p = id.to_be_bytes().to_vec();
        p.push(flags);
        p.extend(opacity.to_be_bytes());
        p.extend(blend.to_be_bytes());
        p.extend([0u8; 8]);
        p.extend((name.len() as u16).to_be_bytes());
        p.extend_from_slice(name.as_bytes());
        p.extend([0u8; 8]);
        p.extend(parent.to_be_bytes());
        p.extend([0u8; 12]);
        record(3, 4, &p)
    }

    /// A 4 x 3 canvas with one hidden folder holding one layer of two pixels:
    /// red at the box's bottom left (1, 1), blue at its top right (2, 0).
    pub(crate) fn sample(encode: impl Fn(usize, usize, &[u8]) -> Vec<u8>) -> Vec<u8> {
        let mut rp = b"RPNG".to_vec();
        rp.extend(45u32.to_be_bytes());
        rp.extend(0u32.to_be_bytes());
        rp.push(0);
        // canvas, box 2x2 at x=1, one row above the canvas bottom, packed 8x1.
        for v in [4u32, 3, 2, 2, 1, 1, 8, 1, 6, 0, 8] {
            rp.extend(v.to_be_bytes());
        }
        // Bottom row: one pixel at column 0. Top row: one pixel at column 1.
        for v in [0u16, 1, 2, 1] {
            rp.extend(v.to_be_bytes());
        }
        let mut px = vec![0u8; 32];
        px[..8].copy_from_slice(&[255, 0, 0, 255, 0, 0, 255, 255]);
        let png = encode(8, 1, &px);
        rp.extend((png.len() as u32).to_be_bytes());
        rp.extend(png);

        let mut canvas = vec![0u8; 8];
        canvas.extend(4u32.to_be_bytes());
        canvas.extend(3u32.to_be_bytes());
        let mut image = vec![0u8; 8];
        image.extend(7i32.to_be_bytes());
        image.extend(1i32.to_be_bytes());
        image.extend([4, 0]);
        image.extend((rp.len() as u32).to_be_bytes());
        image.extend(&rp);

        let mut foot = 0x527u32.to_be_bytes().to_vec();
        foot.extend([0u8; 4]); // empty project id and title
        foot.extend([0u8; 16 + 24 + 8 + 2]);
        foot.extend(4u32.to_be_bytes());
        foot.extend(3u32.to_be_bytes());
        foot.extend([0u8; 2 + 8 + 2]);
        foot.extend(3u32.to_be_bytes());
        foot.extend(layer(7, 1, 0.5, 2, "Ink", 9));
        foot.extend(layer(9, 0, 0.5, 0, "Group", -5));
        foot.extend(layer(-1, 1, 0.5, 0, "", -5));

        let mut f = record(1, 1, &canvas);
        f.extend(record(1, 5, &image));
        f.extend(record(1, 6, &foot));
        f
    }

    #[test]
    fn layers_pixels_and_settings_are_read() {
        let f = parse(&sample(fake_png), &decode).unwrap();
        assert_eq!((f.w, f.h, f.layers.len()), (4, 3, 1));
        let l = &f.layers[0];
        assert_eq!(l.name, "Ink");
        assert!(!l.visible, "a hidden folder hides its layers");
        assert!((l.opacity - 0.25).abs() < 1e-6);
        let at = |x: usize, y: usize| l.px[(y * 4 + x) * 4..(y * 4 + x) * 4 + 4].to_vec();
        assert_eq!(at(1, 1), [255, 0, 0, 255]);
        assert_eq!(at(2, 0), [0, 0, 255, 255]);
        assert_eq!(l.px.iter().skip(3).step_by(4).filter(|&&a| a > 0).count(), 2);
        assert!(f.notes.iter().any(|n| n.contains("blend mode code 2")));
        assert!(f.notes.iter().any(|n| n.contains("flattened")));
    }

    #[test]
    fn damaged_files_are_refused_without_panicking() {
        let good = sample(fake_png);
        assert!(parse(b"not an ipv file at all", &decode).is_err());
        for cut in 0..good.len() {
            assert!(parse(&good[..cut], &decode).is_err(), "cut at {cut}");
        }
        // Flipping any byte must give a result or an error, never a panic.
        for i in 0..good.len() {
            for flip in [0x01, 0x80, 0xFF] {
                let mut b = good.clone();
                b[i] ^= flip;
                let _ = parse(&b, &|p: &[u8]| if p.len() >= 24 && p.len() < 4096 { decode(p) } else { Err("bad".into()) });
            }
        }
    }
}
