//! Selections: rectangle, ellipse, lasso (polygon), magic wand, and edits to
//! an existing selection (invert, feather, grow, shrink).

use super::doc::{IRect, Selection};
use super::fill::{dilate, erode, flood_mask};
use super::raster::{ellipse_points, polygon_mask, rect_points};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Replace,
    Add,
    Subtract,
    Intersect,
}

impl Mode {
    pub fn from_name(s: &str) -> Option<Mode> {
        match s.trim().to_ascii_lowercase().as_str() {
            "replace" | "new" => Some(Mode::Replace),
            "add" | "union" => Some(Mode::Add),
            "subtract" | "remove" => Some(Mode::Subtract),
            "intersect" => Some(Mode::Intersect),
            _ => None,
        }
    }
}

/// Merges `new` into `base` (canvas-sized masks) by `mode`.
pub fn combine(base: Option<&Selection>, new: Vec<u8>, mode: Mode, w: usize, h: usize) -> Selection {
    let old = match base {
        Some(b) if mode != Mode::Replace => b.mask.clone(),
        _ => vec![0u8; w * h],
    };
    let mask = match mode {
        Mode::Replace => new,
        Mode::Add => old.iter().zip(new.iter()).map(|(a, b)| *a.max(b)).collect(),
        Mode::Subtract => old.iter().zip(new.iter()).map(|(a, b)| ((*a as u32 * (255 - *b as u32) + 127) / 255) as u8).collect(),
        Mode::Intersect => old.iter().zip(new.iter()).map(|(a, b)| ((*a as u32 * *b as u32 + 127) / 255) as u8).collect(),
    };
    Selection { mask }
}

fn full_from(rect: IRect, m: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut full = vec![0u8; w * h];
    if rect.is_empty() {
        return full;
    }
    let rw = rect.width();
    for (row, y) in (rect.y0..rect.y1).enumerate() {
        let o = y as usize * w + rect.x0 as usize;
        full[o..o + rw].copy_from_slice(&m[row * rw..(row + 1) * rw]);
    }
    full
}

pub fn polygon(pts: &[(f32, f32)], w: usize, h: usize) -> Vec<u8> {
    let (r, m) = polygon_mask(pts, IRect::new(0, 0, w as i32, h as i32));
    full_from(r, &m, w, h)
}

pub fn rect(x0: f32, y0: f32, x1: f32, y1: f32, w: usize, h: usize) -> Vec<u8> {
    polygon(&rect_points(x0.min(x1), y0.min(y1), x0.max(x1), y0.max(y1)), w, h)
}

pub fn ellipse(x0: f32, y0: f32, x1: f32, y1: f32, w: usize, h: usize) -> Vec<u8> {
    let (cx, cy) = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    polygon(&ellipse_points(cx, cy, (x1 - x0).abs() / 2.0, (y1 - y0).abs() / 2.0), w, h)
}

/// Magic wand on `reference` (premultiplied RGBA8).
pub fn wand(reference: &[u8], w: usize, h: usize, x: i32, y: i32, tolerance: u8, contiguous: bool) -> Option<Vec<u8>> {
    flood_mask(reference, w, h, x, y, tolerance, contiguous)
}

pub fn invert(sel: &Selection) -> Selection {
    Selection { mask: sel.mask.iter().map(|m| 255 - m).collect() }
}

pub fn grow(sel: &Selection, w: usize, h: usize, n: usize) -> Selection {
    Selection { mask: dilate(&sel.mask, w, h, n.min(64)) }
}

pub fn shrink(sel: &Selection, w: usize, h: usize, n: usize) -> Selection {
    Selection { mask: erode(&sel.mask, w, h, n.min(64)) }
}

/// Softens the selection edge with a box blur of `radius` pixels (three passes).
pub fn feather(sel: &Selection, w: usize, h: usize, radius: usize) -> Selection {
    let r = radius.clamp(1, 64);
    let mut cur: Vec<f32> = sel.mask.iter().map(|m| *m as f32).collect();
    let mut tmp = vec![0f32; w * h];
    for _ in 0..3 {
        for y in 0..h {
            let row = &cur[y * w..(y + 1) * w];
            let mut sum: f32 = 0.0;
            let win = (2 * r + 1) as f32;
            for k in 0..=r.min(w - 1) {
                sum += row[k];
            }
            sum += row[0] * r as f32;
            for x in 0..w {
                tmp[y * w + x] = sum / win;
                let add = row[(x + r + 1).min(w - 1)];
                let sub = row[x.saturating_sub(r)];
                sum += add - sub;
            }
        }
        for x in 0..w {
            let mut sum: f32 = 0.0;
            let win = (2 * r + 1) as f32;
            for k in 0..=r.min(h - 1) {
                sum += tmp[k * w + x];
            }
            sum += tmp[x] * r as f32;
            for y in 0..h {
                cur[y * w + x] = sum / win;
                let add = tmp[(y + r + 1).min(h - 1) * w + x];
                let sub = tmp[y.saturating_sub(r) * w + x];
                sum += add - sub;
            }
        }
    }
    Selection { mask: cur.iter().map(|v| (v + 0.5).clamp(0.0, 255.0) as u8).collect() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_and_ellipse_masks() {
        let r = rect(2.0, 2.0, 6.0, 6.0, 10, 10);
        assert_eq!(r[3 * 10 + 3], 255);
        assert_eq!(r[0], 0);
        assert_eq!(r.iter().filter(|v| **v == 255).count(), 16);
        let e = ellipse(0.0, 0.0, 10.0, 10.0, 10, 10);
        assert_eq!(e[5 * 10 + 5], 255);
        assert!(e[0] < 128);
    }

    #[test]
    fn combine_modes() {
        let (w, h) = (8, 1);
        let a = Selection { mask: vec![255, 255, 255, 255, 0, 0, 0, 0] };
        let b = vec![0, 0, 255, 255, 255, 255, 0, 0];
        assert_eq!(combine(Some(&a), b.clone(), Mode::Replace, w, h).mask, b);
        assert_eq!(combine(Some(&a), b.clone(), Mode::Add, w, h).mask, vec![255, 255, 255, 255, 255, 255, 0, 0]);
        assert_eq!(combine(Some(&a), b.clone(), Mode::Subtract, w, h).mask, vec![255, 255, 0, 0, 0, 0, 0, 0]);
        assert_eq!(combine(Some(&a), b, Mode::Intersect, w, h).mask, vec![0, 0, 255, 255, 0, 0, 0, 0]);
        assert_eq!(combine(None, vec![255; 8], Mode::Add, w, h).mask, vec![255; 8]);
    }

    #[test]
    fn invert_grow_shrink_feather() {
        let (w, h) = (9, 9);
        let mut s = Selection::empty(w, h);
        s.mask[4 * w + 4] = 255;
        assert_eq!(invert(&s).mask.iter().filter(|v| **v == 255).count(), 80);
        assert_eq!(grow(&s, w, h, 1).mask.iter().filter(|v| **v == 255).count(), 9);
        let big = grow(&s, w, h, 2);
        assert_eq!(shrink(&big, w, h, 2).mask.iter().filter(|v| **v == 255).count(), 1);
        let f = feather(&big, w, h, 1);
        let mid = f.mask[4 * w + 4];
        let edge = f.mask[2 * w + 2];
        assert!(mid > edge && edge > 0, "{mid} {edge}");
    }

    #[test]
    fn the_wand_selects_a_connected_color_region() {
        let mut px = vec![0u8; 4 * 4 * 4];
        for i in 0..8 {
            px[i * 4..i * 4 + 4].copy_from_slice(&[255, 0, 0, 255]);
        }
        let m = wand(&px, 4, 4, 1, 0, 10, true).unwrap();
        assert_eq!(m.iter().filter(|v| **v == 255).count(), 8);
        assert!(wand(&px, 4, 4, 9, 9, 10, true).is_none());
    }
}
