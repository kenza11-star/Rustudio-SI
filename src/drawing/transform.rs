//! Moving, flipping, rotating and scaling layer content (or just the
//! selection), and canvas-level operations (resize, crop, flip, rotate).

use super::doc::{CanvasState, Drawing, IRect, Layer, Selection};

/// x' = a*x + c*y + e, y' = b*x + d*y + f.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Affine {
    pub a: f32,
    pub b: f32,
    pub c: f32,
    pub d: f32,
    pub e: f32,
    pub f: f32,
}

impl Affine {
    pub const IDENTITY: Affine = Affine { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub fn translate(tx: f32, ty: f32) -> Affine {
        Affine { e: tx, f: ty, ..Affine::IDENTITY }
    }

    pub fn scale(sx: f32, sy: f32) -> Affine {
        Affine { a: sx, d: sy, ..Affine::IDENTITY }
    }

    pub fn rotate(deg: f32) -> Affine {
        let (s, c) = deg.to_radians().sin_cos();
        Affine { a: c, b: s, c: -s, d: c, e: 0.0, f: 0.0 }
    }

    /// Applies `self` first, then `next`.
    pub fn then(self, next: Affine) -> Affine {
        Affine {
            a: next.a * self.a + next.c * self.b,
            b: next.b * self.a + next.d * self.b,
            c: next.a * self.c + next.c * self.d,
            d: next.b * self.c + next.d * self.d,
            e: next.a * self.e + next.c * self.f + next.e,
            f: next.b * self.e + next.d * self.f + next.f,
        }
    }

    /// Rotate by `deg` and scale by (sx, sy) around (px, py), then translate.
    pub fn about(px: f32, py: f32, deg: f32, sx: f32, sy: f32, tx: f32, ty: f32) -> Affine {
        Affine::translate(-px, -py).then(Affine::scale(sx, sy)).then(Affine::rotate(deg)).then(Affine::translate(px + tx, py + ty))
    }

    pub fn inverse(&self) -> Option<Affine> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-9 || !det.is_finite() {
            return None;
        }
        let (a, b, c, d) = (self.d / det, -self.b / det, -self.c / det, self.a / det);
        Some(Affine { a, b, c, d, e: -(a * self.e + c * self.f), f: -(b * self.e + d * self.f) })
    }

    pub fn apply(&self, x: f32, y: f32) -> (f32, f32) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }
}

/// Samples `src` (sw x sh, premultiplied RGBA8) into a dw x dh image; `inv`
/// maps destination pixel positions back to source positions.
pub fn resample(src: &[u8], sw: usize, sh: usize, dw: usize, dh: usize, inv: &Affine, bilinear: bool) -> Vec<u8> {
    let mut out = vec![0u8; dw * dh * 4];
    let get = |x: i32, y: i32| -> [f32; 4] {
        if x < 0 || y < 0 || x >= sw as i32 || y >= sh as i32 {
            return [0.0; 4];
        }
        let i = (y as usize * sw + x as usize) * 4;
        [src[i] as f32, src[i + 1] as f32, src[i + 2] as f32, src[i + 3] as f32]
    };
    for y in 0..dh {
        for x in 0..dw {
            let (sx, sy) = inv.apply(x as f32 + 0.5, y as f32 + 0.5);
            let o = (y * dw + x) * 4;
            if bilinear {
                let (fx, fy) = (sx - 0.5, sy - 0.5);
                let (x0, y0) = (fx.floor(), fy.floor());
                let (tx, ty) = (fx - x0, fy - y0);
                let (x0, y0) = (x0 as i32, y0 as i32);
                let (p00, p10, p01, p11) = (get(x0, y0), get(x0 + 1, y0), get(x0, y0 + 1), get(x0 + 1, y0 + 1));
                for c in 0..4 {
                    let top = p00[c] + (p10[c] - p00[c]) * tx;
                    let bot = p01[c] + (p11[c] - p01[c]) * tx;
                    out[o + c] = (top + (bot - top) * ty + 0.5).clamp(0.0, 255.0) as u8;
                }
            } else {
                let p = get(sx.floor() as i32, sy.floor() as i32);
                for c in 0..4 {
                    out[o + c] = p[c] as u8;
                }
            }
        }
    }
    out
}

/// Moves/rotates/scales the active layer's content by `m` (positions in
/// canvas pixels). With a selection, only the selected content moves and the
/// selection moves with it.
pub fn transform_layer(d: &mut Drawing, m: &Affine, bilinear: bool) -> Result<IRect, String> {
    let inv = m.inverse().ok_or_else(|| "That transform is not invertible (a scale of 0?).".to_string())?;
    let (w, h) = (d.w, d.h);
    let had_selection = d.selection.clone();
    d.begin_group();
    let r = d.edit(|layer, w, h, sel| {
        match sel {
            None => {
                layer.px = resample(&layer.px, w, h, w, h, &inv, bilinear);
            }
            Some(s) => {
                let mut moved = vec![0u8; w * h * 4];
                for i in 0..w * h {
                    let k = s.mask[i] as u32;
                    if k == 0 {
                        continue;
                    }
                    let p = i * 4;
                    for c in 0..4 {
                        let v = layer.px[p + c] as u32;
                        moved[p + c] = ((v * k + 127) / 255) as u8;
                        layer.px[p + c] = ((v * (255 - k) + 127) / 255) as u8;
                    }
                }
                let t = resample(&moved, w, h, w, h, &inv, bilinear);
                for i in 0..w * h {
                    let p = i * 4;
                    let ta = t[p + 3] as u32;
                    if ta == 0 {
                        continue;
                    }
                    for c in 0..4 {
                        let dv = layer.px[p + c] as u32;
                        layer.px[p + c] = (t[p + c] as u32 + (dv * (255 - ta) + 127) / 255).min(255) as u8;
                    }
                }
            }
        }
        IRect::new(0, 0, w as i32, h as i32)
    });
    let r = match r {
        Ok(r) => r,
        Err(e) => {
            d.end_group();
            return Err(e);
        }
    };
    if let Some(s) = had_selection {
        // The selection travels with its content (its mask is resampled like alpha).
        let mut rgba = vec![0u8; w * h * 4];
        for i in 0..w * h {
            rgba[i * 4 + 3] = s.mask[i];
        }
        let t = resample(&rgba, w, h, w, h, &inv, bilinear);
        let mask: Vec<u8> = (0..w * h).map(|i| t[i * 4 + 3]).collect();
        d.set_selection(Some(Selection { mask }));
    }
    d.end_group();
    Ok(r)
}

/// The point transforms pivot on: the selection's center, else the canvas center.
pub fn pivot(d: &Drawing) -> (f32, f32) {
    if let Some(s) = &d.selection {
        let b = s.bounds(d.w, d.h);
        if !b.is_empty() {
            return ((b.x0 + b.x1) as f32 / 2.0, (b.y0 + b.y1) as f32 / 2.0);
        }
    }
    (d.w as f32 / 2.0, d.h as f32 / 2.0)
}

pub fn flip_layer(d: &mut Drawing, horizontal: bool) -> Result<IRect, String> {
    let (px, py) = pivot(d);
    let m = if horizontal { Affine::about(px, py, 0.0, -1.0, 1.0, 0.0, 0.0) } else { Affine::about(px, py, 0.0, 1.0, -1.0, 0.0, 0.0) };
    transform_layer(d, &m, false)
}

// ── Canvas-level operations ──────────────────────────────────────────────────

fn remap(d: &Drawing, nw: usize, nh: usize, f: impl Fn(&[u8]) -> Vec<u8>) -> CanvasState {
    let layers: Vec<Layer> = d
        .layers
        .iter()
        .map(|l| {
            let mut n = l.clone();
            n.px = f(&l.px);
            n
        })
        .collect();
    CanvasState { w: nw, h: nh, layers, active: d.active, selection: None }
}

/// dst(x, y) = src(x - ox, y - oy); outside is transparent.
fn copy_offset(src: &[u8], w: usize, h: usize, nw: usize, nh: usize, ox: i32, oy: i32) -> Vec<u8> {
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh as i32 {
        let sy = y - oy;
        if sy < 0 || sy >= h as i32 {
            continue;
        }
        let x_lo = ox.max(0);
        let x_hi = (ox + w as i32).min(nw as i32);
        if x_hi <= x_lo {
            continue;
        }
        let n = (x_hi - x_lo) as usize * 4;
        let s = (sy as usize * w + (x_lo - ox) as usize) * 4;
        let o = (y as usize * nw + x_lo as usize) * 4;
        out[o..o + n].copy_from_slice(&src[s..s + n]);
    }
    out
}

/// Resizes the canvas. `anchor` is where the old content sits, (0,0) top-left
/// to (1,1) bottom-right. `scale_content` scales the layers instead.
pub fn resize_canvas(d: &mut Drawing, nw: usize, nh: usize, anchor: (f32, f32), scale_content: bool) -> Result<(), String> {
    super::doc::check_size(nw, nh)?;
    let (w, h) = (d.w, d.h);
    let state = if scale_content {
        let inv = Affine::scale(w as f32 / nw as f32, h as f32 / nh as f32);
        remap(d, nw, nh, |px| resample(px, w, h, nw, nh, &inv, true))
    } else {
        let ox = ((nw as f32 - w as f32) * anchor.0.clamp(0.0, 1.0)).round() as i32;
        let oy = ((nh as f32 - h as f32) * anchor.1.clamp(0.0, 1.0)).round() as i32;
        remap(d, nw, nh, |px| copy_offset(px, w, h, nw, nh, ox, oy))
    };
    d.replace_canvas(state)
}

/// Keeps only `rect` of the canvas.
pub fn crop_canvas(d: &mut Drawing, rect: IRect) -> Result<(), String> {
    let r = rect.clamp_to(d.w, d.h);
    if r.is_empty() {
        return Err("The crop rectangle is outside the canvas.".into());
    }
    let (w, h) = (d.w, d.h);
    let state = remap(d, r.width(), r.height(), |px| copy_offset(px, w, h, r.width(), r.height(), -r.x0, -r.y0));
    d.replace_canvas(state)
}

pub fn flip_canvas(d: &mut Drawing, horizontal: bool) -> Result<(), String> {
    let (w, h) = (d.w, d.h);
    let inv = if horizontal { Affine { a: -1.0, e: w as f32, ..Affine::IDENTITY } } else { Affine { d: -1.0, f: h as f32, ..Affine::IDENTITY } };
    let state = remap(d, w, h, |px| resample(px, w, h, w, h, &inv, false));
    d.replace_canvas(state)
}

/// Rotates the whole picture by 90 degrees (clockwise or counter-clockwise).
pub fn rotate_canvas_90(d: &mut Drawing, clockwise: bool) -> Result<(), String> {
    let (w, h) = (d.w, d.h);
    let state = remap(d, h, w, |px| {
        let mut out = vec![0u8; px.len()];
        for y in 0..h {
            for x in 0..w {
                let (nx, ny) = if clockwise { (h - 1 - y, x) } else { (y, w - 1 - x) };
                let (s, o) = ((y * w + x) * 4, (ny * h + nx) * 4);
                out[o..o + 4].copy_from_slice(&px[s..s + 4]);
            }
        }
        out
    });
    d.replace_canvas(state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::color::Rgba;

    fn dot(w: usize, h: usize, x: usize, y: usize) -> Drawing {
        let mut d = Drawing::new(w, h, None).unwrap();
        let p = (y * w + x) * 4;
        d.layers[0].px[p..p + 4].copy_from_slice(&[255, 0, 0, 255]);
        d
    }

    fn at(d: &Drawing, x: usize, y: usize) -> [u8; 4] {
        let p = (y * d.w + x) * 4;
        [d.layers[0].px[p], d.layers[0].px[p + 1], d.layers[0].px[p + 2], d.layers[0].px[p + 3]]
    }

    #[test]
    fn affine_inverse_round_trips() {
        let m = Affine::about(10.0, 5.0, 33.0, 1.5, 0.8, 4.0, -2.0);
        let inv = m.inverse().unwrap();
        let (x, y) = m.apply(3.0, 7.0);
        let (bx, by) = inv.apply(x, y);
        assert!((bx - 3.0).abs() < 1e-3 && (by - 7.0).abs() < 1e-3);
        assert!(Affine::scale(0.0, 1.0).inverse().is_none());
    }

    #[test]
    fn translate_moves_a_pixel_and_undoes() {
        let mut d = dot(8, 8, 2, 2);
        transform_layer(&mut d, &Affine::translate(3.0, 1.0), false).unwrap();
        assert_eq!(at(&d, 5, 3), [255, 0, 0, 255]);
        assert_eq!(at(&d, 2, 2), [0, 0, 0, 0]);
        d.undo();
        assert_eq!(at(&d, 2, 2), [255, 0, 0, 255]);
    }

    #[test]
    fn flips_mirror_about_the_canvas_center() {
        let mut d = dot(8, 8, 1, 2);
        flip_layer(&mut d, true).unwrap();
        assert_eq!(at(&d, 6, 2), [255, 0, 0, 255]);
        flip_layer(&mut d, false).unwrap();
        assert_eq!(at(&d, 6, 5), [255, 0, 0, 255]);
    }

    #[test]
    fn with_a_selection_only_the_selected_content_moves_and_the_selection_follows() {
        let mut d = Drawing::new(10, 4, None).unwrap();
        for x in [1usize, 8] {
            let p = x * 4;
            d.layers[0].px[p..p + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
        let mut sel = Selection::empty(10, 4);
        for y in 0..4 {
            for x in 0..4 {
                sel.mask[y * 10 + x] = 255;
            }
        }
        d.set_selection(Some(sel));
        transform_layer(&mut d, &Affine::translate(3.0, 0.0), false).unwrap();
        assert_eq!(at(&d, 4, 0), [255, 0, 0, 255], "the selected pixel moved");
        assert_eq!(at(&d, 1, 0), [0, 0, 0, 0]);
        assert_eq!(at(&d, 8, 0), [255, 0, 0, 255], "the unselected pixel stayed");
        let s = d.selection.as_ref().unwrap();
        assert_eq!(s.mask[2], 0);
        assert_eq!(s.mask[3], 255, "columns 0..=3 became 3..=6");
        assert_eq!(s.mask[6], 255);
        assert_eq!(s.mask[7], 0);
    }

    #[test]
    fn rotating_180_about_the_center_maps_corner_to_corner() {
        let mut d = dot(8, 8, 0, 0);
        transform_layer(&mut d, &Affine::about(4.0, 4.0, 180.0, 1.0, 1.0, 0.0, 0.0), false).unwrap();
        assert_eq!(at(&d, 7, 7), [255, 0, 0, 255]);
    }

    #[test]
    fn scaling_up_with_bilinear_keeps_the_color() {
        let mut d = Drawing::new(8, 8, None).unwrap();
        for y in 3..5usize {
            for x in 3..5usize {
                let p = (y * 8 + x) * 4;
                d.layers[0].px[p..p + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        transform_layer(&mut d, &Affine::about(4.0, 4.0, 0.0, 2.0, 2.0, 0.0, 0.0), true).unwrap();
        assert_eq!(at(&d, 4, 4), [255, 0, 0, 255]);
        assert!(at(&d, 2, 4)[3] > 100, "grew past its old 3..5 footprint");
        assert_eq!(at(&d, 0, 4)[3], 0);
    }

    #[test]
    fn resize_anchor_crop_flip_and_rotate_the_canvas() {
        let mut d = dot(4, 2, 0, 0);
        resize_canvas(&mut d, 8, 4, (1.0, 1.0), false).unwrap();
        assert_eq!((d.w, d.h), (8, 4));
        assert_eq!(at(&d, 4, 2), [255, 0, 0, 255]);
        crop_canvas(&mut d, IRect::new(4, 2, 8, 4)).unwrap();
        assert_eq!((d.w, d.h), (4, 2));
        assert_eq!(at(&d, 0, 0), [255, 0, 0, 255]);
        rotate_canvas_90(&mut d, true).unwrap();
        assert_eq!((d.w, d.h), (2, 4));
        assert_eq!(at(&d, 1, 0), [255, 0, 0, 255]);
        flip_canvas(&mut d, true).unwrap();
        assert_eq!(at(&d, 0, 0), [255, 0, 0, 255]);
        d.undo();
        d.undo();
        d.undo();
        assert_eq!((d.w, d.h), (8, 4));
        d.undo();
        assert_eq!((d.w, d.h), (4, 2));
        assert!(crop_canvas(&mut d, IRect::new(50, 50, 60, 60)).is_err());
        let _ = Rgba::BLACK;
    }

    #[test]
    fn scaling_the_canvas_with_its_content() {
        let mut d = Drawing::new(4, 4, None).unwrap();
        d.layers[0].px.iter_mut().for_each(|v| *v = 255);
        resize_canvas(&mut d, 8, 8, (0.0, 0.0), true).unwrap();
        assert_eq!(d.layers[0].px.len(), 8 * 8 * 4);
        assert_eq!(at(&d, 4, 4), [255, 255, 255, 255]);
    }
}
