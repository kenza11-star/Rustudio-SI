//! Filters on the active layer. They respect the selection (outside it the
//! layer is untouched, the selection edge feathers the effect) and are one
//! undo step. Blurs work on premultiplied channels; color adjustments work on
//! straight color.

use super::color::{hsv_to_rgb, rgb_to_hsv};
use super::doc::{premul_to_straight, straight_to_premul, Drawing, IRect};

#[derive(Clone, Debug, PartialEq)]
pub enum Filter {
    GaussianBlur { radius: f32 },
    MotionBlur { angle: f32, distance: f32 },
    Sharpen { amount: f32, radius: f32 },
    /// brightness and contrast in -1..1.
    BrightnessContrast { brightness: f32, contrast: f32 },
    /// hue shift in degrees, saturation and lightness in -1..1.
    HueSaturation { hue: f32, saturation: f32, lightness: f32 },
    Invert,
    Grayscale,
    Posterize { levels: u32 },
    Threshold { level: u8 },
    /// black and white points 0..1, gamma 0.1..5.
    Levels { black: f32, white: f32, gamma: f32 },
    Noise { amount: f32 },
    Pixelate { size: u32 },
}

impl Filter {
    pub fn name(&self) -> &'static str {
        match self {
            Filter::GaussianBlur { .. } => "gaussian_blur",
            Filter::MotionBlur { .. } => "motion_blur",
            Filter::Sharpen { .. } => "sharpen",
            Filter::BrightnessContrast { .. } => "brightness_contrast",
            Filter::HueSaturation { .. } => "hue_saturation",
            Filter::Invert => "invert",
            Filter::Grayscale => "grayscale",
            Filter::Posterize { .. } => "posterize",
            Filter::Threshold { .. } => "threshold",
            Filter::Levels { .. } => "levels",
            Filter::Noise { .. } => "noise",
            Filter::Pixelate { .. } => "pixelate",
        }
    }
}

pub const FILTER_NAMES: [&str; 12] = [
    "gaussian_blur",
    "motion_blur",
    "sharpen",
    "brightness_contrast",
    "hue_saturation",
    "invert",
    "grayscale",
    "posterize",
    "threshold",
    "levels",
    "noise",
    "pixelate",
];

fn box_blur_axis(src: &[f32], dst: &mut [f32], w: usize, h: usize, r: usize, horizontal: bool) {
    let (len, lines) = if horizontal { (w, h) } else { (h, w) };
    let r = r.min(len.saturating_sub(1)).max(0);
    let win = (2 * r + 1) as f32;
    if !horizontal && h > 0 {
        // Same sums as the loop below, walked row by row so memory is read in order.
        let n = w * 4;
        let row = |k: usize| &src[k * n..(k + 1) * n];
        let mut sum: Vec<f32> = row(0).iter().map(|v| v * r as f32).collect();
        for k in 0..=r {
            sum.iter_mut().zip(row(k)).for_each(|(s, v)| *s += v);
        }
        for k in 0..h {
            dst[k * n..(k + 1) * n].iter_mut().zip(&sum).for_each(|(d, s)| *d = s / win);
            let (add, sub) = (row((k + r + 1).min(h - 1)), row(k.saturating_sub(r)));
            sum.iter_mut().zip(add.iter().zip(sub)).for_each(|(s, (a, b))| *s += a - b);
        }
        return;
    }
    let idx = |line: usize, k: usize, c: usize| -> usize {
        if horizontal {
            (line * w + k) * 4 + c
        } else {
            (k * w + line) * 4 + c
        }
    };
    for line in 0..lines {
        for c in 0..4 {
            let mut sum = src[idx(line, 0, c)] * r as f32;
            for k in 0..=r {
                sum += src[idx(line, k, c)];
            }
            for k in 0..len {
                dst[idx(line, k, c)] = sum / win;
                let add = src[idx(line, (k + r + 1).min(len - 1), c)];
                let sub = src[idx(line, k.saturating_sub(r), c)];
                sum += add - sub;
            }
        }
    }
}

/// Approximate gaussian blur: three box passes per axis.
pub fn gaussian_blur_f32(px: &[f32], w: usize, h: usize, radius: f32) -> Vec<f32> {
    let r = (radius.max(0.0)).round() as usize;
    if r == 0 {
        return px.to_vec();
    }
    let mut a = px.to_vec();
    let mut b = vec![0f32; px.len()];
    // Three passes of a box with radius r/1.7 approximate a gaussian of sigma = radius/2.
    let rb = ((r as f32 / 1.7).round() as usize).max(1);
    for _ in 0..3 {
        box_blur_axis(&a, &mut b, w, h, rb, true);
        box_blur_axis(&b, &mut a, w, h, rb, false);
    }
    a
}

fn to_f32(px: &[u8]) -> Vec<f32> {
    px.iter().map(|v| *v as f32).collect()
}

fn from_f32(v: &[f32]) -> Vec<u8> {
    v.iter().map(|x| (x + 0.5).clamp(0.0, 255.0) as u8).collect()
}

fn motion_blur_f32(px: &[f32], w: usize, h: usize, angle: f32, distance: f32) -> Vec<f32> {
    let taps = (distance.abs().ceil() as usize).clamp(1, 64);
    if distance.abs() < 0.5 {
        return px.to_vec();
    }
    let (sn, cs) = angle.to_radians().sin_cos();
    let mut out = vec![0f32; px.len()];
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0f32; 4];
            for t in 0..taps {
                let k = (t as f32 / (taps.max(2) - 1) as f32 - 0.5) * distance;
                let sx = ((x as f32 + cs * k).round() as i32).clamp(0, w as i32 - 1) as usize;
                let sy = ((y as f32 + sn * k).round() as i32).clamp(0, h as i32 - 1) as usize;
                let i = (sy * w + sx) * 4;
                for c in 0..4 {
                    acc[c] += px[i + c];
                }
            }
            let o = (y * w + x) * 4;
            for c in 0..4 {
                out[o + c] = acc[c] / taps as f32;
            }
        }
    }
    out
}

fn pixel_hash(x: usize, y: usize) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h & 0xFFFF) as f32 / 65535.0
}

/// Applies `f` to a whole layer (premultiplied RGBA8) and returns the result.
pub fn run(f: &Filter, px: &[u8], w: usize, h: usize) -> Vec<u8> {
    match f {
        Filter::GaussianBlur { radius } => from_f32(&gaussian_blur_f32(&to_f32(px), w, h, *radius)),
        Filter::MotionBlur { angle, distance } => from_f32(&motion_blur_f32(&to_f32(px), w, h, *angle, *distance)),
        Filter::Sharpen { amount, radius } => {
            let src = to_f32(px);
            let blur = gaussian_blur_f32(&src, w, h, radius.max(1.0));
            let mut out: Vec<f32> = src.iter().zip(blur.iter()).map(|(s, b)| s + (s - b) * amount).collect();
            // Premultiplied rgb must not exceed alpha.
            for p in out.chunks_exact_mut(4) {
                p[3] = p[3].clamp(0.0, 255.0);
                for c in 0..3 {
                    p[c] = p[c].clamp(0.0, p[3]);
                }
            }
            from_f32(&out)
        }
        Filter::Pixelate { size } => {
            let n = (*size as usize).clamp(1, 256);
            let mut out = px.to_vec();
            for by in (0..h).step_by(n) {
                for bx in (0..w).step_by(n) {
                    let (ex, ey) = ((bx + n).min(w), (by + n).min(h));
                    let mut acc = [0u32; 4];
                    for y in by..ey {
                        for x in bx..ex {
                            let i = (y * w + x) * 4;
                            for c in 0..4 {
                                acc[c] += px[i + c] as u32;
                            }
                        }
                    }
                    let cnt = ((ex - bx) * (ey - by)) as u32;
                    for y in by..ey {
                        for x in bx..ex {
                            let i = (y * w + x) * 4;
                            for c in 0..4 {
                                out[i + c] = ((acc[c] + cnt / 2) / cnt) as u8;
                            }
                        }
                    }
                }
            }
            out
        }
        _ => {
            // Straight-color adjustments.
            let mut s = px.to_vec();
            premul_to_straight(&mut s);
            for (i, p) in s.chunks_exact_mut(4).enumerate() {
                if p[3] == 0 {
                    continue;
                }
                let (r, g, b) = (p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0);
                let (nr, ng, nb) = match f {
                    Filter::BrightnessContrast { brightness, contrast } => {
                        let k = (1.0 + contrast.clamp(-1.0, 1.0)).max(0.0);
                        let k = if *contrast >= 0.0 { 1.0 / (1.0 - contrast.clamp(0.0, 0.99)) } else { k };
                        let f = |v: f32| ((v - 0.5) * k + 0.5 + brightness.clamp(-1.0, 1.0)).clamp(0.0, 1.0);
                        (f(r), f(g), f(b))
                    }
                    Filter::HueSaturation { hue, saturation, lightness } => {
                        let (hh, ss, vv) = rgb_to_hsv(r, g, b);
                        let ns = (ss * (1.0 + saturation.clamp(-1.0, 1.0))).clamp(0.0, 1.0);
                        let l = lightness.clamp(-1.0, 1.0);
                        let (mut rr, mut gg, mut bb) = hsv_to_rgb(hh + hue, ns, vv);
                        if l > 0.0 {
                            rr += (1.0 - rr) * l;
                            gg += (1.0 - gg) * l;
                            bb += (1.0 - bb) * l;
                        } else {
                            rr *= 1.0 + l;
                            gg *= 1.0 + l;
                            bb *= 1.0 + l;
                        }
                        (rr, gg, bb)
                    }
                    Filter::Invert => (1.0 - r, 1.0 - g, 1.0 - b),
                    Filter::Grayscale => {
                        let l = 0.299 * r + 0.587 * g + 0.114 * b;
                        (l, l, l)
                    }
                    Filter::Posterize { levels } => {
                        let n = (*levels).clamp(2, 64) as f32 - 1.0;
                        let q = |v: f32| (v * n).round() / n;
                        (q(r), q(g), q(b))
                    }
                    Filter::Threshold { level } => {
                        let l = 0.299 * r + 0.587 * g + 0.114 * b;
                        let v = if l * 255.0 >= *level as f32 { 1.0 } else { 0.0 };
                        (v, v, v)
                    }
                    Filter::Levels { black, white, gamma } => {
                        let (bk, wh) = (black.clamp(0.0, 0.99), white.clamp(0.01, 1.0).max(black + 0.01));
                        let gm = gamma.clamp(0.1, 5.0);
                        let curve = |v: f32| (((v - bk) / (wh - bk)).clamp(0.0, 1.0)).powf(1.0 / gm);
                        (curve(r), curve(g), curve(b))
                    }
                    Filter::Noise { amount } => {
                        let a = amount.clamp(0.0, 1.0);
                        let n = (pixel_hash(i % w.max(1), i / w.max(1)) - 0.5) * a;
                        ((r + n).clamp(0.0, 1.0), (g + n).clamp(0.0, 1.0), (b + n).clamp(0.0, 1.0))
                    }
                    _ => (r, g, b),
                };
                p[0] = (nr.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                p[1] = (ng.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
                p[2] = (nb.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
            }
            straight_to_premul(&mut s);
            s
        }
    }
}

/// Runs a filter on the active layer through the selection.
pub fn apply(d: &mut Drawing, f: &Filter) -> Result<IRect, String> {
    d.edit(|layer, w, h, sel| {
        let filtered = run(f, &layer.px, w, h);
        let alpha_lock = layer.alpha_lock;
        let mut dirty = IRect::EMPTY;
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for i in 0..w * h {
            let m = sel.map_or(1.0, |s| s.mask[i] as f32 / 255.0);
            if m <= 0.0 {
                continue;
            }
            let p = i * 4;
            let mut changed = false;
            let old_a = layer.px[p + 3];
            for c in 0..4 {
                let (o, n) = (layer.px[p + c] as f32, filtered[p + c] as f32);
                let v = (o + (n - o) * m + 0.5).clamp(0.0, 255.0) as u8;
                if v != layer.px[p + c] {
                    changed = true;
                }
                layer.px[p + c] = v;
            }
            if alpha_lock && layer.px[p + 3] != old_a {
                // Keep the old alpha: rescale the premultiplied color to it.
                let na = layer.px[p + 3] as f32;
                let k = if na > 0.0 { old_a as f32 / na } else { 0.0 };
                for c in 0..3 {
                    layer.px[p + c] = (layer.px[p + c] as f32 * k + 0.5).min(old_a as f32) as u8;
                }
                layer.px[p + 3] = old_a;
            }
            if changed {
                let (x, y) = ((i % w) as i32, (i / w) as i32);
                x0 = x0.min(x);
                y0 = y0.min(y);
                x1 = x1.max(x + 1);
                y1 = y1.max(y + 1);
            }
        }
        if x1 > x0 {
            dirty = IRect::new(x0, y0, x1, y1);
        }
        dirty
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::drawing::color::Rgba;

    fn solid(w: usize, h: usize, c: Rgba) -> Vec<u8> {
        let p = c.premul();
        let mut v = vec![0u8; w * h * 4];
        for px in v.chunks_exact_mut(4) {
            px.copy_from_slice(&p);
        }
        v
    }

    #[test]
    fn blur_spreads_a_dot_and_keeps_a_flat_color() {
        let (w, h) = (21, 21);
        let mut px = vec![0u8; w * h * 4];
        let c = (10 * w + 10) * 4;
        px[c..c + 4].copy_from_slice(&[255, 255, 255, 255]);
        let out = run(&Filter::GaussianBlur { radius: 3.0 }, &px, w, h);
        assert!(out[c + 3] < 255 && out[c + 3] > 0);
        assert!(out[(10 * w + 12) * 4 + 3] > 0, "spread to the neighbours");
        let flat = solid(8, 8, Rgba::new(10, 20, 30, 255));
        assert_eq!(run(&Filter::GaussianBlur { radius: 4.0 }, &flat, 8, 8), flat);
    }

    #[test]
    fn invert_grayscale_threshold_and_posterize() {
        let px = solid(2, 2, Rgba::new(200, 100, 50, 255));
        assert_eq!(&run(&Filter::Invert, &px, 2, 2)[0..4], &[55, 155, 205, 255]);
        let g = run(&Filter::Grayscale, &px, 2, 2);
        assert!(g[0] == g[1] && g[1] == g[2]);
        let t = run(&Filter::Threshold { level: 200 }, &px, 2, 2);
        assert_eq!(&t[0..3], &[0, 0, 0]);
        let p = run(&Filter::Posterize { levels: 2 }, &px, 2, 2);
        assert!(p[0] == 0 || p[0] == 255);
    }

    #[test]
    fn transparent_pixels_stay_transparent_under_color_filters() {
        let px = vec![0u8; 16];
        assert_eq!(run(&Filter::Invert, &px, 2, 2), px);
        assert_eq!(run(&Filter::HueSaturation { hue: 90.0, saturation: 0.5, lightness: 0.2 }, &px, 2, 2), px);
    }

    #[test]
    fn brightness_and_lightness_move_in_the_right_direction() {
        let px = solid(1, 1, Rgba::new(100, 100, 100, 255));
        let up = run(&Filter::BrightnessContrast { brightness: 0.2, contrast: 0.0 }, &px, 1, 1);
        let down = run(&Filter::BrightnessContrast { brightness: -0.2, contrast: 0.0 }, &px, 1, 1);
        assert!(up[0] > 100 && down[0] < 100);
        let light = run(&Filter::HueSaturation { hue: 0.0, saturation: 0.0, lightness: 0.5 }, &px, 1, 1);
        assert!(light[0] > 100);
    }

    #[test]
    fn levels_treat_every_channel_alike() {
        let px = solid(1, 1, Rgba::new(50, 100, 200, 255));
        let out = run(&Filter::Levels { black: 0.0, white: 1.0, gamma: 1.0 }, &px, 1, 1);
        assert_eq!(&out[0..4], &[50, 100, 200, 255]);
        let bright = run(&Filter::Levels { black: 0.0, white: 1.0, gamma: 2.0 }, &px, 1, 1);
        assert!(bright[0] > 50 && bright[1] > 100 && bright[2] > 200);
        let squeezed = run(&Filter::Levels { black: 0.5, white: 1.0, gamma: 1.0 }, &px, 1, 1);
        assert_eq!(squeezed[0], 0);
        assert!(squeezed[2] > 0 || squeezed[1] == 0);
    }

    #[test]
    fn pixelate_averages_blocks() {
        let mut px = vec![0u8; 4 * 4 * 4];
        px[0..4].copy_from_slice(&[255, 255, 255, 255]);
        let out = run(&Filter::Pixelate { size: 2 }, &px, 4, 4);
        assert_eq!(&out[0..4], &out[4..8]);
        assert!(out[0] > 0 && out[0] < 255);
        assert_eq!(&out[(2 * 4 + 2) * 4..(2 * 4 + 2) * 4 + 4], &[0, 0, 0, 0]);
    }

    #[test]
    fn sharpen_keeps_premultiplied_pixels_valid() {
        let mut px = vec![0u8; 16 * 16 * 4];
        for y in 0..16usize {
            for x in 0..8usize {
                let i = (y * 16 + x) * 4;
                px[i..i + 4].copy_from_slice(&[200, 100, 50, 255]);
            }
        }
        let out = run(&Filter::Sharpen { amount: 1.5, radius: 2.0 }, &px, 16, 16);
        for p in out.chunks_exact(4) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
        }
    }

    #[test]
    fn apply_respects_the_selection_and_undoes() {
        let mut d = Drawing::new(8, 1, None).unwrap();
        d.layers[0].px = solid(8, 1, Rgba::new(255, 0, 0, 255));
        let mut sel = crate::drawing::doc::Selection::empty(8, 1);
        for x in 0..4 {
            sel.mask[x] = 255;
        }
        d.set_selection(Some(sel));
        apply(&mut d, &Filter::Invert).unwrap();
        assert_eq!(&d.layers[0].px[0..3], &[0, 255, 255]);
        assert_eq!(&d.layers[0].px[7 * 4..7 * 4 + 3], &[255, 0, 0]);
        d.undo();
        assert_eq!(&d.layers[0].px[0..3], &[255, 0, 0]);
    }

    #[test]
    fn motion_blur_smears_along_the_angle() {
        let (w, h) = (21, 5);
        let mut px = vec![0u8; w * h * 4];
        let c = (2 * w + 10) * 4;
        px[c..c + 4].copy_from_slice(&[255, 255, 255, 255]);
        let out = run(&Filter::MotionBlur { angle: 0.0, distance: 8.0 }, &px, w, h);
        assert!(out[(2 * w + 12) * 4 + 3] > 0);
        assert_eq!(out[(0 * w + 12) * 4 + 3], 0, "no smear across the angle");
    }

    #[test]
    fn filter_names_cover_every_variant() {
        assert_eq!(FILTER_NAMES.len(), 12);
        assert_eq!(Filter::Invert.name(), "invert");
        assert_eq!(Filter::Levels { black: 0.0, white: 1.0, gamma: 1.0 }.name(), "levels");
    }
}
