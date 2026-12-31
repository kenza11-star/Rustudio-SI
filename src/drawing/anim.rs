//! Timeline and tweening for cut-out animation: each layer can have keys
//! (move, rotate, scale, opacity) and a parent layer it follows. Frames in
//! between are interpolated, and the layer's own pixels are resampled.

use std::collections::BTreeMap;

use super::doc::{CompositeOpts, Drawing, IRect, Layer};
use super::transform::{resample, Affine};

pub const MAX_FRAMES: u32 = 600;
/// The track that moves the whole picture (layer ids start at 1).
pub const CAMERA: u32 = 0;
/// Warp control points per side, spread over the layer's painted box.
pub const GRID: usize = 4;
/// How far each control point is moved, row by row, in canvas pixels.
pub type Warp = [(f32, f32); GRID * GRID];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum FxKind {
    /// Red and blue pulled apart, with torn rows.
    Glitch,
    Blur,
    Shake,
    /// Toward white, strongest on the first frame.
    Flash,
    /// Toward black, strongest on the last frame.
    Fade,
}

impl FxKind {
    pub const ALL: [FxKind; 5] = [FxKind::Glitch, FxKind::Blur, FxKind::Shake, FxKind::Flash, FxKind::Fade];

    pub fn name(self) -> &'static str {
        match self {
            FxKind::Glitch => "glitch",
            FxKind::Blur => "blur",
            FxKind::Shake => "shake",
            FxKind::Flash => "flash",
            FxKind::Fade => "fade",
        }
    }

    pub fn from_name(s: &str) -> Option<FxKind> {
        FxKind::ALL.into_iter().find(|k| k.name() == s)
    }
}

/// An effect over the finished frame from `start` to `end`, both included.
/// `strength` is in canvas pixels for glitch, blur and shake, 0-1 otherwise.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fx {
    pub kind: FxKind,
    pub start: u32,
    pub end: u32,
    pub strength: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Ease {
    Linear,
    In,
    Out,
    InOut,
    /// No tween: the key's pose stays until the next key (blinks, swaps).
    Hold,
}

impl Ease {
    pub const ALL: [Ease; 5] = [Ease::Linear, Ease::In, Ease::Out, Ease::InOut, Ease::Hold];

    pub fn name(self) -> &'static str {
        match self {
            Ease::Linear => "linear",
            Ease::In => "ease_in",
            Ease::Out => "ease_out",
            Ease::InOut => "ease_in_out",
            Ease::Hold => "hold",
        }
    }

    pub fn from_name(s: &str) -> Option<Ease> {
        Ease::ALL.into_iter().find(|e| e.name() == s)
    }

    pub fn apply(self, t: f32) -> f32 {
        match self {
            Ease::Linear => t,
            Ease::In => t * t,
            Ease::Out => t * (2.0 - t),
            Ease::InOut => t * t * (3.0 - 2.0 * t),
            Ease::Hold => 0.0,
        }
    }
}

/// A layer's pose on one frame. `ease` shapes the way to the next key.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    pub x: f32,
    pub y: f32,
    pub rotate: f32,
    pub scale_x: f32,
    pub scale_y: f32,
    pub opacity: f32,
    /// Sway in pixels: grows with the distance from the pivot (hair, cloth).
    pub bend: f32,
    pub ease: Ease,
}

impl Default for Pose {
    fn default() -> Pose {
        Pose { x: 0.0, y: 0.0, rotate: 0.0, scale_x: 1.0, scale_y: 1.0, opacity: 1.0, bend: 0.0, ease: Ease::InOut }
    }
}

impl Pose {
    pub fn clamped(mut self) -> Pose {
        let f = |v: f32, lo: f32, hi: f32, d: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        self.x = f(self.x, -16384.0, 16384.0, 0.0);
        self.y = f(self.y, -16384.0, 16384.0, 0.0);
        self.rotate = f(self.rotate, -3600.0, 3600.0, 0.0);
        self.scale_x = f(self.scale_x, 0.01, 20.0, 1.0);
        self.scale_y = f(self.scale_y, 0.01, 20.0, 1.0);
        self.opacity = f(self.opacity, 0.0, 1.0, 1.0);
        self.bend = f(self.bend, -4096.0, 4096.0, 0.0);
        self
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// Center of rotation and scale; None is the middle of the layer's paint.
    pub pivot: Option<(f32, f32)>,
    /// Layer id this one moves with.
    pub parent: Option<u32>,
    pub keys: BTreeMap<u32, Pose>,
    /// Mesh warp keys, tweened like the poses.
    pub warps: BTreeMap<u32, Warp>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Anim {
    pub frames: u32,
    pub fps: u32,
    /// By layer id.
    pub tracks: BTreeMap<u32, Track>,
    pub effects: Vec<Fx>,
    /// Counts timeline edits, so `version - rev` changes only with the pixels.
    pub rev: u64,
}

impl Default for Anim {
    fn default() -> Anim {
        Anim { frames: 24, fps: 12, tracks: BTreeMap::new(), effects: Vec::new(), rev: 0 }
    }
}

impl Anim {
    pub fn pose(&self, layer: u32, frame: u32) -> Pose {
        let Some(t) = self.tracks.get(&layer) else { return Pose::default() };
        let before = t.keys.range(..=frame).next_back();
        let after = t.keys.range(frame + 1..).next();
        match (before, after) {
            (None, None) => Pose::default(),
            (Some((_, p)), None) => *p,
            (None, Some((_, p))) => *p,
            (Some((&a, p)), Some((&b, q))) => {
                let k = p.ease.apply((frame - a) as f32 / (b - a) as f32);
                let mix = |u: f32, v: f32| u + (v - u) * k;
                Pose {
                    x: mix(p.x, q.x),
                    y: mix(p.y, q.y),
                    rotate: mix(p.rotate, q.rotate),
                    scale_x: mix(p.scale_x, q.scale_x),
                    scale_y: mix(p.scale_y, q.scale_y),
                    opacity: mix(p.opacity, q.opacity),
                    bend: mix(p.bend, q.bend),
                    ease: p.ease,
                }
            }
        }
    }

    pub fn warp(&self, layer: u32, frame: u32) -> Warp {
        let flat = [(0.0, 0.0); GRID * GRID];
        let Some(t) = self.tracks.get(&layer) else { return flat };
        match (t.warps.range(..=frame).next_back(), t.warps.range(frame + 1..).next()) {
            (None, None) => flat,
            (Some((_, w)), None) | (None, Some((_, w))) => *w,
            (Some((&a, p)), Some((&b, q))) => {
                let k = Ease::InOut.apply((frame - a) as f32 / (b - a) as f32);
                std::array::from_fn(|i| (p[i].0 + (q[i].0 - p[i].0) * k, p[i].1 + (q[i].1 - p[i].1) * k))
            }
        }
    }

    /// True if `child` following `parent` would make a loop.
    pub fn would_loop(&self, child: u32, parent: u32) -> bool {
        let mut at = Some(parent);
        for _ in 0..self.tracks.len() + 2 {
            match at {
                Some(id) if id == child => return true,
                Some(id) => at = self.tracks.get(&id).and_then(|t| t.parent),
                None => return false,
            }
        }
        true
    }
}

/// Middle of the painted pixels, or of the canvas for an empty layer.
fn painted_box(l: &Layer, w: usize, h: usize) -> [f32; 4] {
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (i, p) in l.px.chunks_exact(4).enumerate() {
        if p[3] != 0 {
            let (x, y) = (i % w, i / w);
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
        }
    }
    if x1 == 0 {
        [0.0, 0.0, w as f32, h as f32]
    } else {
        [x0 as f32, y0 as f32, (x1 - x0) as f32, (y1 - y0) as f32]
    }
}

/// The warp offset at a point, blended between the four nearest controls.
fn offset(warp: &Warp, b: [f32; 4], x: f32, y: f32) -> (f32, f32) {
    let last = (GRID - 1) as f32;
    let u = ((x - b[0]) / b[2].max(1.0) * last).clamp(0.0, last);
    let v = ((y - b[1]) / b[3].max(1.0) * last).clamp(0.0, last);
    let (i, j) = ((u as usize).min(GRID - 2), (v as usize).min(GRID - 2));
    let (s, t) = (u - i as f32, v - j as f32);
    let at = |i: usize, j: usize| warp[j * GRID + i];
    let mix = |p: (f32, f32), q: (f32, f32), k: f32| (p.0 + (q.0 - p.0) * k, p.1 + (q.1 - p.1) * k);
    mix(mix(at(i, j), at(i + 1, j), s), mix(at(i, j + 1), at(i + 1, j + 1), s), t)
}

/// Draws the layer through the bent mesh: the box is cut into small triangles,
/// each moved by the warp, and every pixel inside one samples where it came from.
fn warped(src: &[u8], w: usize, h: usize, warp: &Warp, b: [f32; 4]) -> Vec<u8> {
    const N: usize = (GRID - 1) * 4;
    let mut out = vec![0u8; src.len()];
    let get = |x: i64, y: i64, c: usize| if x < 0 || y < 0 || x >= w as i64 || y >= h as i64 { 0.0 } else { src[(y as usize * w + x as usize) * 4 + c] as f32 };
    // (where it is in the layer, where it goes); one extra pixel keeps soft edges.
    let vertex = |i: usize, j: usize| {
        let s = (b[0] - 1.0 + (b[2] + 2.0) * i as f32 / N as f32, b[1] - 1.0 + (b[3] + 2.0) * j as f32 / N as f32);
        let d = offset(warp, b, s.0, s.1);
        (s, (s.0 + d.0, s.1 + d.1))
    };
    for j in 0..N {
        for i in 0..N {
            let (p, q, r, t) = (vertex(i, j), vertex(i + 1, j), vertex(i + 1, j + 1), vertex(i, j + 1));
            for tri in [[p, q, r], [p, r, t]] {
                let [(s0, d0), (s1, d1), (s2, d2)] = tri;
                let area = (d1.0 - d0.0) * (d2.1 - d0.1) - (d2.0 - d0.0) * (d1.1 - d0.1);
                if area.abs() < 1e-6 {
                    continue;
                }
                let lo = (d0.0.min(d1.0).min(d2.0).floor().max(0.0) as usize, d0.1.min(d1.1).min(d2.1).floor().max(0.0) as usize);
                let hi = ((d0.0.max(d1.0).max(d2.0).ceil().max(0.0) as usize).min(w), (d0.1.max(d1.1).max(d2.1).ceil().max(0.0) as usize).min(h));
                for y in lo.1..hi.1 {
                    for x in lo.0..hi.0 {
                        let (cx, cy) = (x as f32 + 0.5, y as f32 + 0.5);
                        let u = ((cx - d0.0) * (d2.1 - d0.1) - (d2.0 - d0.0) * (cy - d0.1)) / area;
                        let v = ((d1.0 - d0.0) * (cy - d0.1) - (cx - d0.0) * (d1.1 - d0.1)) / area;
                        if u < -1e-4 || v < -1e-4 || u + v > 1.0001 {
                            continue;
                        }
                        let fx = s0.0 + (s1.0 - s0.0) * u + (s2.0 - s0.0) * v - 0.5;
                        let fy = s0.1 + (s1.1 - s0.1) * u + (s2.1 - s0.1) * v - 0.5;
                        let (x0, y0) = (fx.floor() as i64, fy.floor() as i64);
                        let (kx, ky) = (fx - x0 as f32, fy - y0 as f32);
                        for c in 0..4 {
                            let top = get(x0, y0, c) * (1.0 - kx) + get(x0 + 1, y0, c) * kx;
                            let low = get(x0, y0 + 1, c) * (1.0 - kx) + get(x0 + 1, y0 + 1, c) * kx;
                            out[(y * w + x) * 4 + c] = (top * (1.0 - ky) + low * ky + 0.5) as u8;
                        }
                    }
                }
            }
        }
    }
    out
}

/// Repeatable noise in -1..1.
fn noise(n: u32, k: u32) -> f32 {
    let mut s = n.wrapping_mul(0x9E37_79B9) ^ k.wrapping_mul(0x85EB_CA6B) ^ 0x5bd1_e995;
    s ^= s >> 15;
    s = s.wrapping_mul(0x2c1b_3c6d);
    s ^= s >> 13;
    (s % 2001) as f32 / 1000.0 - 1.0
}

/// Shifts each row sideways, more the farther it is from the pivot row.
fn sway(src: &[u8], w: usize, h: usize, pivot: f32, height: f32, bend: f32) -> Vec<u8> {
    let mut out = vec![0u8; src.len()];
    for y in 0..h {
        let t = ((y as f32 + 0.5 - pivot).abs() / height).min(1.0);
        let shift = bend * t * t;
        for x in 0..w {
            let at = x as f32 - shift;
            let (x0, k) = (at.floor(), at - at.floor());
            let get = |x: f32, c: usize| if x < 0.0 || x >= w as f32 { 0.0 } else { src[(y * w + x as usize) * 4 + c] as f32 };
            for c in 0..4 {
                out[(y * w + x) * 4 + c] = (get(x0, c) * (1.0 - k) + get(x0 + 1.0, c) * k + 0.5) as u8;
            }
        }
    }
    out
}

fn glitch(src: &[u8], w: usize, h: usize, size: f32, n: u32) -> Vec<u8> {
    let mut out = src.to_vec();
    let band = (h / 24).max(1);
    for y in 0..h {
        let torn = noise(n, 10 + (y / band) as u32);
        let extra = if torn.abs() > 0.7 { torn * size * 2.0 } else { 0.0 };
        for x in 0..w {
            for (c, side) in [(0, 1.0f32), (1, 0.0), (2, -1.0)] {
                let from = (x as f32 + side * size + extra).round().clamp(0.0, w as f32 - 1.0) as usize;
                out[(y * w + x) * 4 + c] = src[(y * w + from) * 4 + c];
            }
        }
    }
    out
}

/// A box blur of radius `r`, across then down.
fn blur(src: &[u8], w: usize, h: usize, r: usize) -> Vec<u8> {
    let r = r.min(64);
    if r == 0 {
        return src.to_vec();
    }
    let pass = |src: &[u8], len: usize, lines: usize, step: usize, line: usize| {
        let mut out = src.to_vec();
        for l in 0..lines {
            for c in 0..4 {
                let at = |i: usize| src[(l * line + i.min(len - 1) * step) * 4 + c] as u32;
                let mut sum: u32 = (0..=2 * r).map(|i| at(i.saturating_sub(r))).sum();
                for i in 0..len {
                    out[(l * line + i * step) * 4 + c] = (sum / (2 * r as u32 + 1)) as u8;
                    sum = sum + at(i + r + 1) - at(i.saturating_sub(r));
                }
            }
        }
        out
    };
    let across = pass(src, w, h, 1, w);
    pass(&across, h, w, w, 1)
}

fn tint(px: &mut [u8], to: u8, k: f32) {
    let k = k.clamp(0.0, 1.0);
    for p in px.chunks_exact_mut(4) {
        for c in &mut p[..3] {
            *c = (*c as f32 + (to as f32 - *c as f32) * k + 0.5) as u8;
        }
    }
}

/// Renders frames of one drawing at a reduced size. Build it again after the
/// drawing changes.
pub struct Renderer {
    pub w: usize,
    pub h: usize,
    factor: usize,
    small: Vec<Vec<u8>>,
    pivots: Vec<(f32, f32)>,
    /// Painted box of each layer (x0, y0, width, height), canvas pixels.
    boxes: Vec<[f32; 4]>,
}

impl Renderer {
    pub fn new(d: &Drawing, max_side: usize) -> Renderer {
        let f = d.w.max(d.h).div_ceil(max_side.max(1)).max(1);
        let (w, h) = (d.w.div_ceil(f), d.h.div_ceil(f));
        let small = d
            .layers
            .iter()
            .map(|l| {
                if f == 1 {
                    return l.px.clone();
                }
                let mut out = vec![0u8; w * h * 4];
                for y in 0..h {
                    for x in 0..w {
                        let mut sum = [0u32; 4];
                        for sy in y * f..((y + 1) * f).min(d.h) {
                            for sx in x * f..((x + 1) * f).min(d.w) {
                                for c in 0..4 {
                                    sum[c] += l.px[(sy * d.w + sx) * 4 + c] as u32;
                                }
                            }
                        }
                        for c in 0..4 {
                            out[(y * w + x) * 4 + c] = (sum[c] / (f * f) as u32) as u8;
                        }
                    }
                }
                out
            })
            .collect();
        let boxes: Vec<[f32; 4]> = d.layers.iter().map(|l| painted_box(l, d.w, d.h)).collect();
        let pivots = boxes.iter().map(|b| (b[0] + b[2] / 2.0, b[1] + b[3] / 2.0)).collect();
        Renderer { w, h, factor: f, small, pivots, boxes }
    }

    /// Where the layer's warp controls are on screen for `frame`, in canvas
    /// pixels, and the matrix from layer to canvas.
    pub fn handles(&self, d: &Drawing, index: usize, frame: u32) -> (Vec<(f32, f32)>, Affine) {
        let (Some(b), Some(l)) = (self.boxes.get(index), d.layers.get(index)) else { return (Vec::new(), Affine::IDENTITY) };
        let (m, warp) = (self.matrix(d, index, frame), d.anim.warp(l.id, frame));
        let last = (GRID - 1) as f32;
        let points = (0..GRID * GRID)
            .map(|k| {
                let x = b[0] + b[2] * (k % GRID) as f32 / last + warp[k].0;
                let y = b[1] + b[3] * (k / GRID) as f32 / last + warp[k].1;
                m.apply(x, y)
            })
            .collect();
        (points, m)
    }

    /// The layer's transform on `frame`, its parents included (canvas pixels).
    fn matrix(&self, d: &Drawing, index: usize, frame: u32) -> Affine {
        let mut m = Affine::translate(0.0, 0.0);
        let mut at = Some(index);
        for _ in 0..d.layers.len() {
            let Some(i) = at else { break };
            let id = d.layers[i].id;
            let p = d.anim.pose(id, frame);
            let (px, py) = d.anim.tracks.get(&id).and_then(|t| t.pivot).unwrap_or(self.pivots[i]);
            m = m.then(Affine::about(px, py, p.rotate, p.scale_x, p.scale_y, p.x, p.y));
            at = d.anim.tracks.get(&id).and_then(|t| t.parent).and_then(|id| d.layer_index(id));
        }
        m
    }

    /// Frame `n` over the paper, premultiplied RGBA, `w` by `h`.
    pub fn frame(&self, d: &Drawing, n: u32) -> Vec<u8> {
        let mut stage = match Drawing::new(self.w, self.h, d.paper) {
            Ok(s) => s,
            Err(_) => return Vec::new(),
        };
        stage.layers.clear();
        let fx: Vec<(Fx, f32)> = d.anim.effects.iter().filter(|e| (e.start..=e.end).contains(&n)).map(|e| (*e, (n - e.start) as f32 / (e.end - e.start).max(1) as f32)).collect();
        let mut camera = {
            let p = d.anim.pose(CAMERA, n);
            let (px, py) = (d.w as f32 / 2.0, d.h as f32 / 2.0);
            Affine::about(px, py, p.rotate, p.scale_x, p.scale_y, p.x, p.y)
        };
        for (e, _) in fx.iter().filter(|(e, _)| e.kind == FxKind::Shake) {
            camera = camera.then(Affine::translate(noise(n, 1) * e.strength, noise(n, 2) * e.strength));
        }
        for (i, l) in d.layers.iter().enumerate().take(self.small.len()) {
            let mut m = self.matrix(d, i, n).then(camera);
            m.e /= self.factor as f32;
            m.f /= self.factor as f32;
            let k = self.factor as f32;
            let warp = d.anim.warp(l.id, n).map(|p| (p.0 / k, p.1 / k));
            let pulled = warp.iter().any(|p| *p != (0.0, 0.0)).then(|| warped(&self.small[i], self.w, self.h, &warp, self.boxes[i].map(|v| v / k)));
            let base = pulled.as_deref().unwrap_or(&self.small[i]);
            let bend = d.anim.pose(l.id, n).bend / k;
            let bent = (bend != 0.0).then(|| {
                let pivot = d.anim.tracks.get(&l.id).and_then(|t| t.pivot).unwrap_or(self.pivots[i]).1 / self.factor as f32;
                sway(base, self.w, self.h, pivot, (self.boxes[i][3] / k).max(1.0), bend)
            });
            let src = bent.as_deref().unwrap_or(base);
            let px = match m.inverse() {
                Some(inv) if m != Affine::translate(0.0, 0.0) => resample(src, self.w, self.h, self.w, self.h, &inv, true),
                _ => src.to_vec(),
            };
            let mut out = Layer::new(l.id, "", 0, 0);
            out.px = px;
            out.visible = l.visible;
            out.opacity = l.opacity * d.anim.pose(l.id, n).opacity;
            out.blend = l.blend;
            out.clip = l.clip;
            stage.layers.push(out);
        }
        let mut px = vec![0u8; self.w * self.h * 4];
        stage.composite_into(IRect::new(0, 0, self.w as i32, self.h as i32), &mut px, &CompositeOpts { paper: true, only_layer: None });
        for (e, t) in fx {
            let size = e.strength / self.factor as f32;
            match e.kind {
                FxKind::Glitch => px = glitch(&px, self.w, self.h, size, n),
                FxKind::Blur => px = blur(&px, self.w, self.h, size.round() as usize),
                FxKind::Flash => tint(&mut px, 255, e.strength * (1.0 - t)),
                FxKind::Fade => tint(&mut px, 0, e.strength * t),
                FxKind::Shake => {}
            }
        }
        px
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dot() -> Drawing {
        let mut d = Drawing::new(64, 64, None).unwrap();
        for y in 8..12 {
            for x in 8..12 {
                d.layers[0].px[(y * 64 + x) * 4 + 3] = 255;
            }
        }
        d
    }

    fn at(px: &[u8], x: usize, y: usize) -> u8 {
        px[(y * 64 + x) * 4 + 3]
    }

    #[test]
    fn a_key_pair_tweens_the_layer_between_them() {
        let mut d = dot();
        let id = d.layers[0].id;
        let t = d.anim.tracks.entry(id).or_default();
        t.keys.insert(0, Pose { ease: Ease::Linear, ..Pose::default() });
        t.keys.insert(10, Pose { x: 40.0, ..Pose::default() });
        assert_eq!(d.anim.pose(id, 5).x, 20.0);
        assert_eq!(d.anim.pose(id, 99).x, 40.0);
        let r = Renderer::new(&d, 64);
        assert_eq!(at(&r.frame(&d, 0), 9, 9), 255);
        let mid = r.frame(&d, 5);
        assert_eq!((at(&mid, 9, 9), at(&mid, 29, 9)), (0, 255));
    }

    #[test]
    fn a_child_follows_its_parent_and_loops_are_refused() {
        let mut d = dot();
        d.add_layer(Some("head"), None).unwrap();
        let (child, parent) = (d.layers[0].id, d.layers[1].id);
        d.anim.tracks.entry(parent).or_default().keys.insert(0, Pose { x: 16.0, ..Pose::default() });
        d.anim.tracks.entry(child).or_default().parent = Some(parent);
        let r = Renderer::new(&d, 64);
        assert_eq!(at(&r.frame(&d, 0), 25, 9), 255);
        assert!(d.anim.would_loop(parent, child));
        assert!(d.anim.would_loop(child, child));
        assert!(!d.anim.would_loop(child, parent));
        // The first link of an empty timeline is not a loop.
        assert!(!Anim::default().would_loop(child, parent));
    }

    #[test]
    fn camera_bend_and_effects_change_the_frame() {
        let mut d = dot();
        d.anim.tracks.entry(CAMERA).or_default().keys.insert(0, Pose { x: 16.0, ..Pose::default() });
        assert_eq!(at(&Renderer::new(&d, 64).frame(&d, 0), 25, 9), 255);
        d.anim.tracks.clear();
        let id = d.layers[0].id;
        let t = d.anim.tracks.entry(id).or_default();
        t.pivot = Some((10.0, 0.0));
        t.keys.insert(0, Pose { bend: 20.0, ..Pose::default() });
        let r = Renderer::new(&d, 64);
        assert_eq!(at(&r.frame(&d, 0), 9, 9), 0, "the far end swung away");
        d.anim.tracks.clear();
        d.paper = Some(super::super::color::Rgba::WHITE);
        d.anim.effects = vec![Fx { kind: FxKind::Fade, start: 0, end: 4, strength: 1.0 }];
        assert_eq!(r.frame(&d, 4)[0], 0);
        for kind in FxKind::ALL {
            d.anim.effects = vec![Fx { kind, start: 1, end: 3, strength: 4.0 }];
            assert_eq!(r.frame(&d, 2).len(), 64 * 64 * 4);
        }
    }

    #[test]
    fn a_warp_moves_part_of_a_layer_and_tweens() {
        let mut d = dot();
        let id = d.layers[0].id;
        let t = d.anim.tracks.entry(id).or_default();
        t.warps.insert(0, [(0.0, 0.0); 16]);
        t.warps.insert(10, [(20.0, 0.0); 16]);
        assert_eq!(d.anim.warp(id, 5)[0], (10.0, 0.0));
        let r = Renderer::new(&d, 64);
        assert_eq!(at(&r.frame(&d, 10), 29, 9), 255);
        assert_eq!(at(&r.frame(&d, 10), 9, 9), 0);
        // Moving only the right column stretches the dot without moving its left.
        let mut w = [(0.0, 0.0); 16];
        for row in 0..GRID {
            w[row * GRID + 3] = (6.0, 0.0);
        }
        d.anim.tracks.get_mut(&id).unwrap().warps = [(0, w)].into();
        let px = r.frame(&d, 0);
        assert_eq!((at(&px, 8, 9), at(&px, 13, 9)), (255, 255));
        assert_eq!(at(&Renderer::new(&dot(), 64).frame(&dot(), 0), 13, 9), 0);
        assert_eq!(r.handles(&d, 0, 0).0[3], (18.0, 8.0));
    }

    #[test]
    fn hold_keeps_the_pose_until_the_next_key() {
        let mut a = Anim::default();
        let t = a.tracks.entry(1).or_default();
        t.keys.insert(0, Pose { opacity: 0.0, ease: Ease::Hold, ..Pose::default() });
        t.keys.insert(4, Pose::default());
        assert_eq!(a.pose(1, 3).opacity, 0.0);
        assert_eq!(a.pose(1, 4).opacity, 1.0);
    }
}
