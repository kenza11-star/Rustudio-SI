//! The reference picture: the image an agent is asked to redraw.
//!
//! It is held as opaque RGB (alpha flattened onto white), at most `CAP_SIDE`
//! px on the long side, and is never part of the drawing, its layers or its
//! history. It is placed on the canvas "contain" style (centered, aspect kept),
//! so one canvas coordinate means the same spot in the reference and in the
//! drawing. Everything here is plain Rust with no GUI types.

use super::doc::IRect;

/// Longest side kept in memory. Larger pictures are averaged down on load.
pub const CAP_SIDE: usize = if cfg!(target_os = "android") { 2048 } else { 4096 };
/// Shown where the canvas has no reference under it (the bars around a contained picture).
pub const OUTSIDE: [u8; 3] = [224, 224, 224];

#[derive(Clone)]
pub struct Reference {
    pub name: String,
    pub source: Option<String>,
    pub w: usize,
    pub h: usize,
    /// Size of the picture as given, before it was averaged down to `CAP_SIDE`.
    pub original: (usize, usize),
    rgb: Vec<u8>,
}

fn area_downscale(rgb: &[u8], w: usize, h: usize, nw: usize, nh: usize) -> Vec<u8> {
    let mut out = vec![0u8; nw * nh * 3];
    for y in 0..nh {
        let sy0 = y * h / nh;
        let sy1 = ((y + 1) * h / nh).max(sy0 + 1).min(h);
        for x in 0..nw {
            let sx0 = x * w / nw;
            let sx1 = ((x + 1) * w / nw).max(sx0 + 1).min(w);
            let mut acc = [0u32; 3];
            for yy in sy0..sy1 {
                for xx in sx0..sx1 {
                    let i = (yy * w + xx) * 3;
                    acc[0] += rgb[i] as u32;
                    acc[1] += rgb[i + 1] as u32;
                    acc[2] += rgb[i + 2] as u32;
                }
            }
            let n = ((sy1 - sy0) * (sx1 - sx0)) as u32;
            let o = (y * nw + x) * 3;
            for c in 0..3 {
                out[o + c] = ((acc[c] + n / 2) / n) as u8;
            }
        }
    }
    out
}

impl Reference {
    /// From straight-alpha RGBA8.
    pub fn new(name: &str, source: Option<String>, w: usize, h: usize, straight_rgba: &[u8]) -> Result<Reference, String> {
        if w == 0 || h == 0 || straight_rgba.len() != w * h * 4 {
            return Err("The reference picture is empty or damaged.".into());
        }
        let mut rgb = Vec::with_capacity(w * h * 3);
        for p in straight_rgba.chunks_exact(4) {
            let a = p[3] as u32;
            for c in 0..3 {
                rgb.push(((p[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8);
            }
        }
        let long = w.max(h);
        let (rgb, nw, nh) = if long > CAP_SIDE {
            let s = CAP_SIDE as f32 / long as f32;
            let (nw, nh) = (((w as f32 * s).round() as usize).max(1), ((h as f32 * s).round() as usize).max(1));
            (area_downscale(&rgb, w, h, nw, nh), nw, nh)
        } else {
            (rgb, w, h)
        };
        Ok(Reference { name: name.chars().take(80).collect(), source, w: nw, h: nh, original: (w, h), rgb })
    }

    pub fn memory_bytes(&self) -> usize {
        self.rgb.len()
    }

    /// Straight RGBA8 (opaque) copy, for saving.
    pub fn to_rgba(&self) -> Vec<u8> {
        let mut v = Vec::with_capacity(self.w * self.h * 4);
        for p in self.rgb.chunks_exact(3) {
            v.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        v
    }

    /// Where the picture sits on a `cw` x `ch` canvas: left, top and the scale
    /// (canvas px per reference px), centered and aspect-preserving.
    pub fn fit(&self, cw: usize, ch: usize) -> (f32, f32, f32) {
        let s = (cw as f32 / self.w as f32).min(ch as f32 / self.h as f32);
        ((cw as f32 - self.w as f32 * s) / 2.0, (ch as f32 - self.h as f32 * s) / 2.0, s)
    }

    /// The same, as whole canvas pixels.
    pub fn fit_rect(&self, cw: usize, ch: usize) -> IRect {
        let (x, y, s) = self.fit(cw, ch);
        IRect::new(x.round() as i32, y.round() as i32, (x + self.w as f32 * s).round() as i32, (y + self.h as f32 * s).round() as i32).clamp_to(cw, ch)
    }

    fn texel(&self, x: i32, y: i32) -> [f32; 3] {
        let x = x.clamp(0, self.w as i32 - 1) as usize;
        let y = y.clamp(0, self.h as i32 - 1) as usize;
        let i = (y * self.w + x) * 3;
        [self.rgb[i] as f32, self.rgb[i + 1] as f32, self.rgb[i + 2] as f32]
    }

    fn bilinear(&self, u: f32, v: f32) -> [f32; 3] {
        let (u, v) = (u - 0.5, v - 0.5);
        let (x0, y0) = (u.floor(), v.floor());
        let (fx, fy) = (u - x0, v - y0);
        let (x0, y0) = (x0 as i32, y0 as i32);
        let (a, b, c, d) = (self.texel(x0, y0), self.texel(x0 + 1, y0), self.texel(x0, y0 + 1), self.texel(x0 + 1, y0 + 1));
        let mut o = [0f32; 3];
        for k in 0..3 {
            o[k] = (a[k] * (1.0 - fx) + b[k] * fx) * (1.0 - fy) + (c[k] * (1.0 - fx) + d[k] * fx) * fy;
        }
        o
    }

    /// The color under canvas point (`cx`, `cy`), averaged over a disc-ish window of
    /// `radius` canvas px. None when the point is outside the picture.
    pub fn sample(&self, cw: usize, ch: usize, cx: f32, cy: f32, radius: f32) -> Option<[u8; 3]> {
        let (fx, fy, s) = self.fit(cw, ch);
        let (u, v) = ((cx - fx) / s, (cy - fy) / s);
        if u < 0.0 || v < 0.0 || u >= self.w as f32 || v >= self.h as f32 {
            return None;
        }
        let half = radius.max(0.0) / s;
        if half < 0.5 {
            let c = self.bilinear(u, v);
            return Some([c[0].round() as u8, c[1].round() as u8, c[2].round() as u8]);
        }
        let x0 = ((u - half).floor().max(0.0)) as i32;
        let x1 = ((u + half).ceil().min(self.w as f32 - 1.0)) as i32;
        let y0 = ((v - half).floor().max(0.0)) as i32;
        let y1 = ((v + half).ceil().min(self.h as f32 - 1.0)) as i32;
        let step = (((x1 - x0).max(y1 - y0) / 32) + 1) as usize;
        let (mut acc, mut n) = ([0f32; 3], 0f32);
        let mut y = y0;
        while y <= y1 {
            let mut x = x0;
            while x <= x1 {
                let t = self.texel(x, y);
                for k in 0..3 {
                    acc[k] += t[k];
                }
                n += 1.0;
                x += step as i32;
            }
            y += step as i32;
        }
        Some([(acc[0] / n).round() as u8, (acc[1] / n).round() as u8, (acc[2] / n).round() as u8])
    }

    /// An opaque RGBA8 picture of canvas `region` as the reference sees it, `ow` x `oh`.
    /// Pixels with no reference under them are `OUTSIDE`.
    pub fn render(&self, cw: usize, ch: usize, region: IRect, ow: usize, oh: usize) -> Vec<u8> {
        let (fx, fy, s) = self.fit(cw, ch);
        let (rw, rh) = (region.width() as f32, region.height() as f32);
        let (kx, ky) = (rw / ow as f32, rh / oh as f32);
        let ratio = (kx.max(ky) / s).max(0.0);
        let n = (ratio.ceil() as usize).clamp(1, 4);
        let mut out = vec![255u8; ow * oh * 4];
        for oy in 0..oh {
            for ox in 0..ow {
                let cx = region.x0 as f32 + (ox as f32 + 0.5) * kx;
                let cy = region.y0 as f32 + (oy as f32 + 0.5) * ky;
                let (u, v) = ((cx - fx) / s, (cy - fy) / s);
                let i = (oy * ow + ox) * 4;
                if u < 0.0 || v < 0.0 || u >= self.w as f32 || v >= self.h as f32 {
                    out[i..i + 3].copy_from_slice(&OUTSIDE);
                    continue;
                }
                let c = if n == 1 {
                    self.bilinear(u, v)
                } else {
                    let mut acc = [0f32; 3];
                    for j in 0..n {
                        for k in 0..n {
                            let du = ((k as f32 + 0.5) / n as f32 - 0.5) * (kx / s);
                            let dv = ((j as f32 + 0.5) / n as f32 - 0.5) * (ky / s);
                            let t = self.bilinear((u + du).clamp(0.0, self.w as f32), (v + dv).clamp(0.0, self.h as f32));
                            for q in 0..3 {
                                acc[q] += t[q];
                            }
                        }
                    }
                    let d = (n * n) as f32;
                    [acc[0] / d, acc[1] / d, acc[2] / d]
                };
                out[i] = c[0].round() as u8;
                out[i + 1] = c[1].round() as u8;
                out[i + 2] = c[2].round() as u8;
            }
        }
        out
    }

    /// The `k` dominant colors (median cut on a thumbnail) with the share of the
    /// picture each covers, biggest first.
    pub fn palette(&self, k: usize) -> Vec<([u8; 3], f32)> {
        let k = k.clamp(1, 32);
        let step = (self.w.max(self.h) / 96).max(1);
        let mut px: Vec<[u8; 3]> = Vec::new();
        let mut y = 0;
        while y < self.h {
            let mut x = 0;
            while x < self.w {
                let i = (y * self.w + x) * 3;
                px.push([self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]);
                x += step;
            }
            y += step;
        }
        let total = px.len() as f32;
        let mut boxes: Vec<Vec<[u8; 3]>> = vec![px];
        while boxes.len() < k {
            // Split the box with the widest spread in any channel.
            let mut best: Option<(usize, usize, u8)> = None;
            for (bi, b) in boxes.iter().enumerate() {
                if b.len() < 2 {
                    continue;
                }
                for c in 0..3 {
                    let (lo, hi) = b.iter().fold((255u8, 0u8), |(l, h), p| (l.min(p[c]), h.max(p[c])));
                    let spread = hi - lo;
                    if spread > 0 && best.map_or(true, |(_, _, s)| spread > s) {
                        best = Some((bi, c, spread));
                    }
                }
            }
            let Some((bi, c, _)) = best else { break };
            // Cut at the middle of the color range (not the middle of the pixel count),
            // so a small patch of a distinct color gets its own box.
            let b = boxes.swap_remove(bi);
            let (lo, hi) = b.iter().fold((255u8, 0u8), |(l, h), p| (l.min(p[c]), h.max(p[c])));
            let mid = ((lo as u16 + hi as u16) / 2) as u8;
            let (low, high): (Vec<[u8; 3]>, Vec<[u8; 3]>) = b.into_iter().partition(|p| p[c] <= mid);
            boxes.push(low);
            boxes.push(high);
        }
        let mut out: Vec<([u8; 3], f32)> = boxes
            .iter()
            .filter(|b| !b.is_empty())
            .map(|b| {
                let mut acc = [0u32; 3];
                for p in b {
                    for c in 0..3 {
                        acc[c] += p[c] as u32;
                    }
                }
                let n = b.len() as u32;
                ([((acc[0] + n / 2) / n) as u8, ((acc[1] + n / 2) / n) as u8, ((acc[2] + n / 2) / n) as u8], b.len() as f32 / total)
            })
            .collect();
        out.sort_by(|a, b| b.1.total_cmp(&a.1));
        out
    }
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

// ── Comparison ───────────────────────────────────────────────────────────────

pub struct TileStat {
    /// Canvas pixels.
    pub rect: IRect,
    /// 0 (same) to 1 (nothing alike).
    pub error: f32,
    pub canvas: [u8; 3],
    pub reference: [u8; 3],
}

pub struct Compare {
    /// 0 to 100.
    pub color_similarity: f32,
    pub structure_similarity: f32,
    pub similarity: f32,
    pub cols: usize,
    pub rows: usize,
    pub tiles: Vec<TileStat>,
    pub pixels: usize,
}

fn luma(p: &[u8], i: usize) -> f32 {
    0.299 * p[i] as f32 + 0.587 * p[i + 1] as f32 + 0.114 * p[i + 2] as f32
}

/// Luma of a picture, softened by a 3 x 3 average inside `m`, so an edge that is
/// a pixel off still counts as the same edge.
fn soft_luma(p: &[u8], w: usize, h: usize, m: (usize, usize, usize, usize)) -> Vec<f32> {
    let mut raw = vec![0f32; w * h];
    for y in m.1..m.3 {
        for x in m.0..m.2 {
            raw[y * w + x] = luma(p, (y * w + x) * 4);
        }
    }
    let mut out = vec![0f32; w * h];
    for y in m.1..m.3 {
        for x in m.0..m.2 {
            let (mut acc, mut n) = (0f32, 0f32);
            for yy in y.saturating_sub(1).max(m.1)..=(y + 1).min(m.3 - 1) {
                for xx in x.saturating_sub(1).max(m.0)..=(x + 1).min(m.2 - 1) {
                    acc += raw[yy * w + xx];
                    n += 1.0;
                }
            }
            out[y * w + x] = acc / n;
        }
    }
    out
}

/// Edge strength at (x, y) of a soft luma plane, looking only inside `m` so the bars
/// around a contained reference never count as an edge.
fn gradient(l: &[f32], w: usize, m: (usize, usize, usize, usize), x: usize, y: usize) -> f32 {
    let (xl, xr) = (x.saturating_sub(1).max(m.0), (x + 1).min(m.2 - 1));
    let (yt, yb) = (y.saturating_sub(1).max(m.1), (y + 1).min(m.3 - 1));
    (l[y * w + xr] - l[y * w + xl]).abs() + (l[yb * w + x] - l[yt * w + x]).abs()
}

/// Compares two opaque RGBA8 pictures of the same `w` x `h`, only inside `mask`
/// (x0, y0, x1, y1 in picture pixels: where the reference exists). `region` is the
/// canvas area the pictures show, used to report tiles in canvas pixels.
/// The score is an estimate: half color difference, half edge difference.
pub fn compare(a: &[u8], b: &[u8], w: usize, h: usize, mask: (usize, usize, usize, usize), region: IRect) -> Option<Compare> {
    let (mx0, my0, mx1, my1) = (mask.0.min(w), mask.1.min(h), mask.2.min(w), mask.3.min(h));
    if mx1 <= mx0 || my1 <= my0 || a.len() != w * h * 4 || b.len() != w * h * 4 {
        return None;
    }
    let (mw, mh) = (mx1 - mx0, my1 - my0);
    let (cols, rows) = (8.min(mw), 8.min(mh));
    #[derive(Default, Clone)]
    struct Acc {
        n: f64,
        diff: f64,
        ga: f64,
        gb: f64,
        gd: f64,
        ca: [f64; 3],
        cb: [f64; 3],
    }
    let (la, lb) = (soft_luma(a, w, h, (mx0, my0, mx1, my1)), soft_luma(b, w, h, (mx0, my0, mx1, my1)));
    let mut tiles = vec![Acc::default(); cols * rows];
    let mut all = Acc::default();
    for y in my0..my1 {
        let ty = (y - my0) * rows / mh;
        for x in mx0..mx1 {
            let tx = (x - mx0) * cols / mw;
            let i = (y * w + x) * 4;
            let d = (a[i] as i32 - b[i] as i32).abs() + (a[i + 1] as i32 - b[i + 1] as i32).abs() + (a[i + 2] as i32 - b[i + 2] as i32).abs();
            let (ga, gb) = (gradient(&la, w, (mx0, my0, mx1, my1), x, y) as f64, gradient(&lb, w, (mx0, my0, mx1, my1), x, y) as f64);
            for t in [&mut tiles[ty * cols + tx], &mut all] {
                t.n += 1.0;
                t.diff += d as f64;
                t.ga += ga;
                t.gb += gb;
                t.gd += (ga - gb).abs();
                for c in 0..3 {
                    t.ca[c] += a[i + c] as f64;
                    t.cb[c] += b[i + c] as f64;
                }
            }
        }
    }
    let err = |t: &Acc| -> (f32, f32, f32) {
        if t.n == 0.0 {
            return (0.0, 0.0, 0.0);
        }
        let color = (t.diff / (t.n * 765.0)) as f32;
        let structure = if t.ga + t.gb > 1e-6 { (t.gd / (t.ga + t.gb)) as f32 } else { 0.0 };
        let combined = 0.5 * (2.0 * color).min(1.0) + 0.5 * structure;
        (color, structure, combined)
    };
    let (gc, gs, gk) = err(&all);
    let (rw, rh) = (region.width() as f32, region.height() as f32);
    let to_canvas = |px: usize, total: usize, origin: i32, span: f32| origin + (px as f32 * span / total as f32).round() as i32;
    let avg = |s: &[f64; 3], n: f64| -> [u8; 3] { [(s[0] / n).round() as u8, (s[1] / n).round() as u8, (s[2] / n).round() as u8] };
    let mut out = Vec::with_capacity(cols * rows);
    for ty in 0..rows {
        for tx in 0..cols {
            let t = &tiles[ty * cols + tx];
            let (px0, px1) = (mx0 + tx * mw / cols, mx0 + (tx + 1) * mw / cols);
            let (py0, py1) = (my0 + ty * mh / rows, my0 + (ty + 1) * mh / rows);
            let rect = IRect::new(to_canvas(px0, w, region.x0, rw), to_canvas(py0, h, region.y0, rh), to_canvas(px1, w, region.x0, rw), to_canvas(py1, h, region.y0, rh));
            let n = t.n.max(1.0);
            out.push(TileStat { rect, error: err(t).2, canvas: avg(&t.ca, n), reference: avg(&t.cb, n) });
        }
    }
    Some(Compare {
        color_similarity: 100.0 * (1.0 - gc),
        structure_similarity: 100.0 * (1.0 - gs),
        similarity: 100.0 * (1.0 - gk),
        cols,
        rows,
        tiles: out,
        pixels: mw * mh,
    })
}

/// A short reading of how a tile's canvas color differs from the reference.
pub fn bias(canvas: [u8; 3], reference: [u8; 3]) -> &'static str {
    let d = [canvas[0] as f32 - reference[0] as f32, canvas[1] as f32 - reference[1] as f32, canvas[2] as f32 - reference[2] as f32];
    let dl = 0.299 * d[0] + 0.587 * d[1] + 0.114 * d[2];
    if dl.abs() >= 14.0 {
        return if dl > 0.0 { "canvas too light" } else { "canvas too dark" };
    }
    let (mut ci, mut cv) = (0, 0.0f32);
    for (i, v) in d.iter().enumerate() {
        if v.abs() > cv.abs() {
            ci = i;
            cv = *v;
        }
    }
    if cv.abs() < 14.0 {
        return "same average color; the shape or detail differs";
    }
    match (ci, cv > 0.0) {
        (0, true) => "too much red",
        (0, false) => "too little red",
        (1, true) => "too much green",
        (1, false) => "too little green",
        (2, true) => "too much blue",
        _ => "too little blue",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(w: usize, h: usize, c: [u8; 3]) -> Vec<u8> {
        let mut v = Vec::new();
        for _ in 0..w * h {
            v.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
        v
    }

    fn two_halves(w: usize, h: usize) -> Vec<u8> {
        let mut v = solid(w, h, [255, 0, 0]);
        for y in 0..h {
            for x in w / 2..w {
                let i = (y * w + x) * 4;
                v[i..i + 4].copy_from_slice(&[0, 0, 255, 255]);
            }
        }
        v
    }

    #[test]
    fn a_picture_is_contained_and_centered() {
        let r = Reference::new("wide", None, 200, 100, &solid(200, 100, [10, 20, 30])).unwrap();
        let (x, y, s) = r.fit(100, 100);
        assert_eq!((x, y, s), (0.0, 25.0, 0.5));
        let f = r.fit_rect(100, 100);
        assert_eq!((f.x0, f.y0, f.x1, f.y1), (0, 25, 100, 75));
        assert!(r.sample(100, 100, 50.0, 5.0, 0.0).is_none(), "the bar above the picture has no reference");
        assert_eq!(r.sample(100, 100, 50.0, 50.0, 0.0), Some([10, 20, 30]));
    }

    #[test]
    fn transparency_is_flattened_onto_white_and_big_pictures_shrink() {
        let r = Reference::new("t", None, 2, 1, &[0, 0, 0, 0, 255, 0, 0, 255]).unwrap();
        assert_eq!(r.sample(2, 1, 0.5, 0.5, 0.0), Some([255, 255, 255]));
        let big = Reference::new("big", None, CAP_SIDE * 2, 4, &solid(CAP_SIDE * 2, 4, [1, 2, 3])).unwrap();
        assert_eq!(big.w, CAP_SIDE);
        assert_eq!(big.original, (CAP_SIDE * 2, 4));
        assert!(Reference::new("bad", None, 2, 2, &[0; 4]).is_err());
    }

    #[test]
    fn the_palette_finds_the_dominant_colors() {
        let r = Reference::new("p", None, 40, 10, &two_halves(40, 10)).unwrap();
        let p = r.palette(2);
        assert_eq!(p.len(), 2);
        let colors: Vec<_> = p.iter().map(|(c, _)| *c).collect();
        assert!(colors.contains(&[255, 0, 0]) && colors.contains(&[0, 0, 255]), "{colors:?}");
        assert!((p[0].1 - 0.5).abs() < 0.1);
        assert_eq!(r.palette(1)[0].1, 1.0);
    }

    #[test]
    fn rendering_a_zoomed_region_matches_the_picture() {
        let r = Reference::new("h", None, 40, 40, &two_halves(40, 40)).unwrap();
        let region = IRect::new(0, 0, 10, 10);
        let out = r.render(40, 40, region, 20, 20);
        assert_eq!(&out[0..3], &[255, 0, 0]);
        let right = r.render(40, 40, IRect::new(30, 0, 40, 10), 10, 10);
        assert_eq!(&right[0..3], &[0, 0, 255]);
        let bars = Reference::new("w", None, 40, 20, &solid(40, 20, [9, 9, 9])).unwrap().render(40, 40, IRect::new(0, 0, 40, 40), 8, 8);
        assert_eq!(&bars[0..3], &OUTSIDE);
    }

    #[test]
    fn identical_pictures_score_100_and_different_ones_do_not() {
        let a = two_halves(32, 32);
        let same = compare(&a, &a, 32, 32, (0, 0, 32, 32), IRect::new(0, 0, 32, 32)).unwrap();
        assert!(same.similarity > 99.9 && same.color_similarity > 99.9 && same.structure_similarity > 99.9);
        assert!(same.tiles.iter().all(|t| t.error < 0.001));
        let blank = solid(32, 32, [255, 255, 255]);
        let off = compare(&blank, &a, 32, 32, (0, 0, 32, 32), IRect::new(0, 0, 64, 64)).unwrap();
        assert!(off.similarity < 60.0, "{}", off.similarity);
        assert_eq!((off.cols, off.rows, off.tiles.len()), (8, 8, 64));
        let t = &off.tiles[0];
        assert_eq!((t.rect.x0, t.rect.y0, t.rect.x1, t.rect.y1), (0, 0, 8, 8), "tiles are reported in canvas pixels");
        assert_eq!(bias(t.canvas, t.reference), "canvas too light");
    }

    #[test]
    fn the_mask_keeps_the_bars_out_of_the_score() {
        let a = solid(16, 16, [255, 255, 255]);
        let mut b = solid(16, 16, [255, 255, 255]);
        for y in 0..4 {
            for x in 0..16 {
                let i = (y * 16 + x) * 4;
                b[i..i + 3].copy_from_slice(&OUTSIDE);
            }
        }
        let c = compare(&a, &b, 16, 16, (0, 4, 16, 16), IRect::new(0, 0, 16, 16)).unwrap();
        assert!(c.similarity > 99.9);
        assert!(compare(&a, &b, 16, 16, (5, 5, 5, 9), IRect::new(0, 0, 16, 16)).is_none());
    }

    #[test]
    fn bias_names_the_channel_that_is_off() {
        assert_eq!(bias([200, 100, 100], [100, 100, 100]), "canvas too light");
        assert_eq!(bias([140, 100, 100], [100, 100, 100]), "too much red");
        assert_eq!(bias([100, 100, 100], [100, 100, 100]), "same average color; the shape or detail differs");
    }
}
