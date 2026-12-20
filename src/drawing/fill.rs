//! Fills: paint bucket, gradients, filled shapes, clearing. Every function
//! changes the active layer through `Drawing::edit` (so it respects locks,
//! the selection and alpha lock, and is one undo step).

use super::color::{unpremul, Rgba};
use super::doc::{put_color, Drawing, IRect, Layer, Selection};
use super::raster::polygon_mask;

fn close(a: Rgba, b: Rgba, tol: u8) -> bool {
    if a.a == 0 && b.a == 0 {
        return true;
    }
    let d = |x: u8, y: u8| (x as i32 - y as i32).unsigned_abs() as u8;
    d(a.r, b.r).max(d(a.g, b.g)).max(d(a.b, b.b)).max(d(a.a, b.a)) <= tol
}

/// 0/255 mask of the pixels matching the one at (x, y) in `reference`
/// (premultiplied RGBA8, w x h). `contiguous`: only the connected region.
pub fn flood_mask(reference: &[u8], w: usize, h: usize, x: i32, y: i32, tolerance: u8, contiguous: bool) -> Option<Vec<u8>> {
    if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
        return None;
    }
    let at = |i: usize| unpremul([reference[i * 4], reference[i * 4 + 1], reference[i * 4 + 2], reference[i * 4 + 3]]);
    let target = at(y as usize * w + x as usize);
    let mut mask = vec![0u8; w * h];
    if !contiguous {
        for i in 0..w * h {
            if close(at(i), target, tolerance) {
                mask[i] = 255;
            }
        }
        return Some(mask);
    }
    let mut stack = vec![(x as usize, y as usize)];
    while let Some((sx, sy)) = stack.pop() {
        let row = sy * w;
        if mask[row + sx] != 0 || !close(at(row + sx), target, tolerance) {
            continue;
        }
        let mut l = sx;
        while l > 0 && mask[row + l - 1] == 0 && close(at(row + l - 1), target, tolerance) {
            l -= 1;
        }
        let mut r = sx;
        while r + 1 < w && mask[row + r + 1] == 0 && close(at(row + r + 1), target, tolerance) {
            r += 1;
        }
        for px in l..=r {
            mask[row + px] = 255;
        }
        for ny in [sy.wrapping_sub(1), sy + 1] {
            if ny >= h {
                continue;
            }
            let nrow = ny * w;
            let mut px = l;
            while px <= r {
                if mask[nrow + px] == 0 && close(at(nrow + px), target, tolerance) {
                    stack.push((px, ny));
                    while px <= r && close(at(nrow + px), target, tolerance) {
                        px += 1;
                    }
                } else {
                    px += 1;
                }
            }
        }
    }
    Some(mask)
}

/// Grows a 0/255 mask by `n` pixels (square window).
pub fn dilate(mask: &[u8], w: usize, h: usize, n: usize) -> Vec<u8> {
    if n == 0 {
        return mask.to_vec();
    }
    let mut tmp = vec![0u8; w * h];
    for y in 0..h {
        for x in 0..w {
            let (a, b) = (x.saturating_sub(n), (x + n).min(w - 1));
            tmp[y * w + x] = mask[y * w + a..=y * w + b].iter().copied().max().unwrap_or(0);
        }
    }
    let mut out = vec![0u8; w * h];
    for y in 0..h {
        let (a, b) = (y.saturating_sub(n), (y + n).min(h - 1));
        for x in 0..w {
            let mut m = 0u8;
            for yy in a..=b {
                m = m.max(tmp[yy * w + x]);
            }
            out[y * w + x] = m;
        }
    }
    out
}

/// Shrinks a mask by `n` pixels.
pub fn erode(mask: &[u8], w: usize, h: usize, n: usize) -> Vec<u8> {
    let inv: Vec<u8> = mask.iter().map(|m| 255 - m).collect();
    dilate(&inv, w, h, n).into_iter().map(|m| 255 - m).collect()
}

/// Puts `rgb` UNDER the pixel (the pixel stays on top).
fn put_under(px: &mut [u8], rgb: [u8; 3], a: f32) {
    let k = (1.0 - px[3] as f32 / 255.0) * a.clamp(0.0, 1.0);
    if k <= 0.0 {
        return;
    }
    for c in 0..3 {
        px[c] = (px[c] as f32 + rgb[c] as f32 * k + 0.5).min(255.0) as u8;
    }
    px[3] = (px[3] as f32 + 255.0 * k + 0.5).min(255.0) as u8;
}

/// Mixes `color` into `layer` through `mask` (w x h, canvas-sized).
fn apply_canvas_mask(layer: &mut Layer, w: usize, h: usize, sel: Option<&Selection>, mask: &[u8], color: Rgba, opacity: f32, erase: bool) -> IRect {
    apply_mask_mode(layer, w, h, sel, mask, color, opacity, erase, false)
}

fn apply_mask_mode(layer: &mut Layer, w: usize, h: usize, sel: Option<&Selection>, mask: &[u8], color: Rgba, opacity: f32, erase: bool, under: bool) -> IRect {
    let rgb = [color.r, color.g, color.b];
    let k = opacity.clamp(0.0, 1.0) * if erase { 1.0 } else { color.a as f32 / 255.0 };
    let alpha_lock = layer.alpha_lock;
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            let mut a = mask[i] as f32 / 255.0 * k;
            if let Some(s) = sel {
                a *= s.mask[i] as f32 / 255.0;
            }
            if a <= 0.0 {
                continue;
            }
            let p = i * 4;
            let mut px = [layer.px[p], layer.px[p + 1], layer.px[p + 2], layer.px[p + 3]];
            if under {
                if !alpha_lock {
                    put_under(&mut px, rgb, a);
                }
            } else {
                put_color(&mut px, rgb, a, alpha_lock, erase);
            }
            layer.px[p..p + 4].copy_from_slice(&px);
            x0 = x0.min(x as i32);
            y0 = y0.min(y as i32);
            x1 = x1.max(x as i32 + 1);
            y1 = y1.max(y as i32 + 1);
        }
    }
    if x1 <= x0 {
        IRect::EMPTY
    } else {
        IRect::new(x0, y0, x1, y1)
    }
}

#[derive(Clone, Copy, Debug)]
pub struct BucketOpts {
    pub tolerance: u8,
    pub contiguous: bool,
    /// Look at all visible layers (true) or only the active one.
    pub sample_all: bool,
    /// Grow the filled area by this many pixels (closes the halo next to line art).
    pub expand: usize,
    pub opacity: f32,
}

impl Default for BucketOpts {
    fn default() -> BucketOpts {
        BucketOpts { tolerance: 24, contiguous: true, sample_all: false, expand: 1, opacity: 1.0 }
    }
}

/// The paint bucket.
pub fn bucket(d: &mut Drawing, x: i32, y: i32, color: Rgba, o: &BucketOpts) -> Result<IRect, String> {
    let (w, h) = (d.w, d.h);
    let reference: Vec<u8> = if o.sample_all {
        let mut px = vec![0u8; w * h * 4];
        d.composite_into(IRect::new(0, 0, w as i32, h as i32), &mut px, &super::doc::CompositeOpts { paper: true, only_layer: None });
        px
    } else {
        d.active_layer().px.clone()
    };
    let Some(mask) = flood_mask(&reference, w, h, x, y, o.tolerance, o.contiguous) else {
        return Err(format!("({x}, {y}) is outside the canvas."));
    };
    // The grown ring goes under whatever is already there, so line art stays on top.
    let ring: Vec<u8> = if o.expand > 0 {
        let grown = dilate(&mask, w, h, o.expand.min(32));
        grown.iter().zip(mask.iter()).map(|(g, m)| if *m == 0 { *g } else { 0 }).collect()
    } else {
        Vec::new()
    };
    d.edit(|layer, w, h, sel| {
        let core = apply_mask_mode(layer, w, h, sel, &mask, color, o.opacity, false, false);
        if ring.is_empty() {
            return core;
        }
        core.union(apply_mask_mode(layer, w, h, sel, &ring, color, o.opacity, false, true))
    })
}

/// Fills the whole layer (or the selection).
pub fn fill_all(d: &mut Drawing, color: Rgba, opacity: f32) -> Result<IRect, String> {
    d.edit(|layer, w, h, sel| {
        let mask = vec![255u8; w * h];
        apply_canvas_mask(layer, w, h, sel, &mask, color, opacity, false)
    })
}

/// Erases the whole layer (or the selection).
pub fn clear(d: &mut Drawing) -> Result<IRect, String> {
    d.edit(|layer, w, h, sel| {
        let mask = vec![255u8; w * h];
        apply_canvas_mask(layer, w, h, sel, &mask, Rgba::BLACK, 1.0, true)
    })
}

/// A solid polygon with anti-aliased edges.
pub fn fill_polygon(d: &mut Drawing, pts: &[(f32, f32)], color: Rgba, opacity: f32) -> Result<IRect, String> {
    d.edit(|layer, w, h, sel| {
        let (rect, m) = polygon_mask(pts, IRect::new(0, 0, w as i32, h as i32));
        if rect.is_empty() {
            return IRect::EMPTY;
        }
        let mut full = vec![0u8; w * h];
        let rw = rect.width();
        for (row, y) in (rect.y0..rect.y1).enumerate() {
            let o = y as usize * w + rect.x0 as usize;
            full[o..o + rw].copy_from_slice(&m[row * rw..(row + 1) * rw]);
        }
        apply_canvas_mask(layer, w, h, sel, &full, color, opacity, false)
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    Radial,
}

/// Fills the layer (or the selection) with a gradient from `p0` to `p1`.
/// `stops` are (position 0..1, color); at least two.
pub fn gradient(d: &mut Drawing, kind: GradientKind, p0: (f32, f32), p1: (f32, f32), stops: &[(f32, Rgba)], opacity: f32) -> Result<IRect, String> {
    if stops.len() < 2 {
        return Err("A gradient needs at least two color stops.".into());
    }
    let mut stops = stops.to_vec();
    stops.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    d.edit(|layer, w, h, sel| {
        let (dx, dy) = (p1.0 - p0.0, p1.1 - p0.1);
        let len2 = (dx * dx + dy * dy).max(1e-6);
        let len = len2.sqrt();
        let alpha_lock = layer.alpha_lock;
        for y in 0..h {
            for x in 0..w {
                let i = y * w + x;
                let m = sel.map_or(1.0, |s| s.mask[i] as f32 / 255.0);
                if m <= 0.0 {
                    continue;
                }
                let (fx, fy) = (x as f32 + 0.5 - p0.0, y as f32 + 0.5 - p0.1);
                let t = match kind {
                    GradientKind::Linear => (fx * dx + fy * dy) / len2,
                    GradientKind::Radial => (fx * fx + fy * fy).sqrt() / len,
                }
                .clamp(0.0, 1.0);
                let c = sample_stops(&stops, t);
                let p = i * 4;
                let mut px = [layer.px[p], layer.px[p + 1], layer.px[p + 2], layer.px[p + 3]];
                put_color(&mut px, [c.r, c.g, c.b], m * opacity * c.a as f32 / 255.0, alpha_lock, false);
                layer.px[p..p + 4].copy_from_slice(&px);
            }
        }
        match sel {
            Some(s) => s.bounds(w, h),
            None => IRect::new(0, 0, w as i32, h as i32),
        }
    })
}

fn sample_stops(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    if t <= stops[0].0 {
        return stops[0].1;
    }
    for pair in stops.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if t <= b.0 {
            let k = if b.0 > a.0 { (t - a.0) / (b.0 - a.0) } else { 1.0 };
            let l = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * k + 0.5) as u8;
            return Rgba::new(l(a.1.r, b.1.r), l(a.1.g, b.1.g), l(a.1.b, b.1.b), l(a.1.a, b.1.a));
        }
    }
    stops[stops.len() - 1].1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(w: usize, h: usize) -> Drawing {
        Drawing::new(w, h, None).unwrap()
    }

    /// A black ring (outline square) on transparent.
    fn ring(dr: &mut Drawing) {
        for y in 4..16usize {
            for x in 4..16usize {
                if x == 4 || x == 15 || y == 4 || y == 15 {
                    let p = (y * dr.w + x) * 4;
                    dr.layers[0].px[p..p + 4].copy_from_slice(&[0, 0, 0, 255]);
                }
            }
        }
    }

    fn alpha(dr: &Drawing, x: usize, y: usize) -> u8 {
        dr.layers[0].px[(y * dr.w + x) * 4 + 3]
    }

    #[test]
    fn the_bucket_fills_inside_a_closed_shape_only() {
        let mut dr = d(20, 20);
        ring(&mut dr);
        let o = BucketOpts { expand: 0, ..BucketOpts::default() };
        bucket(&mut dr, 10, 10, Rgba::new(255, 0, 0, 255), &o).unwrap();
        assert_eq!(alpha(&dr, 10, 10), 255);
        assert_eq!(&dr.layers[0].px[(10 * 20 + 10) * 4..(10 * 20 + 10) * 4 + 3], &[255, 0, 0]);
        assert_eq!(alpha(&dr, 1, 1), 0, "outside the ring stays empty");
        assert_eq!(&dr.layers[0].px[(4 * 20 + 8) * 4..(4 * 20 + 8) * 4 + 3], &[0, 0, 0], "the line is untouched");
    }

    #[test]
    fn a_gap_lets_the_fill_leak_and_non_contiguous_fills_everywhere() {
        let mut dr = d(20, 20);
        ring(&mut dr);
        let p = (4 * 20 + 9) * 4;
        dr.layers[0].px[p..p + 4].copy_from_slice(&[0, 0, 0, 0]);
        let o = BucketOpts { expand: 0, ..BucketOpts::default() };
        bucket(&mut dr, 10, 10, Rgba::new(0, 255, 0, 255), &o).unwrap();
        assert_eq!(alpha(&dr, 1, 1), 255, "leaked through the gap");
        let mut dr2 = d(20, 20);
        ring(&mut dr2);
        let o2 = BucketOpts { expand: 0, contiguous: false, ..BucketOpts::default() };
        bucket(&mut dr2, 10, 10, Rgba::new(0, 0, 255, 255), &o2).unwrap();
        assert_eq!(alpha(&dr2, 1, 1), 255);
        assert_eq!(alpha(&dr2, 10, 10), 255);
    }

    #[test]
    fn expand_covers_the_halo_next_to_the_line() {
        let mut dr = d(20, 20);
        ring(&mut dr);
        let o = BucketOpts { expand: 1, ..BucketOpts::default() };
        bucket(&mut dr, 10, 10, Rgba::new(255, 0, 0, 255), &o).unwrap();
        assert_eq!(&dr.layers[0].px[(4 * 20 + 8) * 4..(4 * 20 + 8) * 4 + 4], &[0, 0, 0, 255], "opaque black line is not painted over");
    }

    #[test]
    fn tolerance_decides_what_counts_as_the_same_color() {
        let mut dr = d(8, 1);
        for x in 0..8usize {
            let v = (x * 10) as u8;
            dr.layers[0].px[x * 4..x * 4 + 4].copy_from_slice(&[v, v, v, 255]);
        }
        let o = BucketOpts { tolerance: 15, expand: 0, ..BucketOpts::default() };
        bucket(&mut dr, 0, 0, Rgba::new(255, 0, 0, 255), &o).unwrap();
        assert_eq!(&dr.layers[0].px[0..3], &[255, 0, 0]);
        assert_eq!(&dr.layers[0].px[4..7], &[255, 0, 0]);
        assert_eq!(&dr.layers[0].px[28..31], &[70, 70, 70]);
    }

    #[test]
    fn the_bucket_outside_the_canvas_is_an_error_and_undoes() {
        let mut dr = d(8, 8);
        assert!(bucket(&mut dr, 99, 0, Rgba::BLACK, &BucketOpts::default()).is_err());
        bucket(&mut dr, 2, 2, Rgba::BLACK, &BucketOpts::default()).unwrap();
        assert_eq!(alpha(&dr, 7, 7), 255);
        dr.undo();
        assert_eq!(alpha(&dr, 7, 7), 0);
    }

    #[test]
    fn fill_all_clear_and_selection() {
        let mut dr = d(8, 8);
        let mut sel = Selection::empty(8, 8);
        for y in 0..8 {
            for x in 0..4 {
                sel.mask[y * 8 + x] = 255;
            }
        }
        dr.set_selection(Some(sel));
        fill_all(&mut dr, Rgba::new(0, 0, 255, 255), 1.0).unwrap();
        assert_eq!(alpha(&dr, 1, 1), 255);
        assert_eq!(alpha(&dr, 6, 1), 0);
        clear(&mut dr).unwrap();
        assert_eq!(alpha(&dr, 1, 1), 0);
    }

    #[test]
    fn polygons_and_gradients_fill() {
        let mut dr = d(16, 16);
        fill_polygon(&mut dr, &[(2.0, 2.0), (14.0, 2.0), (14.0, 14.0), (2.0, 14.0)], Rgba::new(255, 0, 0, 255), 1.0).unwrap();
        assert_eq!(alpha(&dr, 8, 8), 255);
        assert_eq!(alpha(&dr, 0, 0), 0);
        let mut g = d(32, 4);
        gradient(&mut g, GradientKind::Linear, (0.0, 0.0), (32.0, 0.0), &[(0.0, Rgba::new(0, 0, 0, 255)), (1.0, Rgba::new(255, 255, 255, 255))], 1.0).unwrap();
        let left = g.layers[0].px[0];
        let right = g.layers[0].px[31 * 4];
        assert!(left < 20 && right > 235, "{left} {right}");
        assert!(gradient(&mut g, GradientKind::Radial, (0.0, 0.0), (1.0, 1.0), &[(0.0, Rgba::BLACK)], 1.0).is_err());
    }

    #[test]
    fn dilate_and_erode_are_inverses_on_a_block() {
        let (w, h) = (9, 9);
        let mut m = vec![0u8; w * h];
        m[4 * w + 4] = 255;
        let grown = dilate(&m, w, h, 2);
        assert_eq!(grown.iter().filter(|v| **v == 255).count(), 25);
        let back = erode(&grown, w, h, 2);
        assert_eq!(back.iter().filter(|v| **v == 255).count(), 1);
    }
}
