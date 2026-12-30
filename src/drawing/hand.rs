//! "Hand" variation for agent strokes: a path given as a few exact points
//! gets a slow sideways wander, uneven pressure and optional repeated passes,
//! the way a person's sketch lines do. The result is still painted as raster
//! dabs by the brush engine. Seeded, so the same call draws the same picture.

use super::brush::SPoint;

#[derive(Clone, Copy, Debug)]
pub struct Hand {
    /// Largest sideways wander in canvas pixels.
    pub wobble: f32,
    /// How unevenly the pen is pressed, 0..1.
    pub pressure: f32,
    /// How many times the line is drawn over.
    pub passes: u32,
    pub seed: u32,
}

impl Hand {
    pub const MAX_PASSES: u32 = 5;

    pub fn clamped(mut self) -> Hand {
        let fin = |v: f32| if v.is_finite() { v } else { 0.0 };
        self.wobble = fin(self.wobble).clamp(0.0, 40.0);
        self.pressure = fin(self.pressure).clamp(0.0, 1.0);
        self.passes = self.passes.clamp(1, Self::MAX_PASSES);
        self
    }
}

const STEP: f32 = 6.0;
const MAX_SAMPLES: usize = 2000;

fn hash(a: u32, b: u32) -> f32 {
    let mut h = a.wrapping_mul(0x9E37_79B1) ^ b.wrapping_mul(0x85EB_CA77);
    h ^= h >> 15;
    h = h.wrapping_mul(0xC2B2_AE3D);
    h ^= h >> 13;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

/// Smooth noise in -1..1 along a line.
fn noise(seed: u32, t: f32) -> f32 {
    let i = t.floor();
    let f = t - i;
    let s = f * f * (3.0 - 2.0 * f);
    let (a, b) = (hash(seed, i as u32), hash(seed, i as u32 + 1));
    (a + (b - a) * s) * 2.0 - 1.0
}

/// The same midpoint curve the brush engine draws through exact points, so
/// resampling afterwards does not turn a curve into corners.
fn curved(pts: &[SPoint]) -> Vec<SPoint> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let mid = |a: SPoint, b: SPoint| SPoint::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0, (a.p + b.p) / 2.0);
    let mut out = vec![pts[0]];
    let mut from = mid(pts[0], pts[1]);
    out.push(from);
    for i in 1..pts.len() - 1 {
        let (c, e) = (pts[i], mid(pts[i], pts[i + 1]));
        for k in 1..=8 {
            let t = k as f32 / 8.0;
            let u = 1.0 - t;
            let q = |a: f32, b: f32, d: f32| u * u * a + 2.0 * u * t * b + t * t * d;
            out.push(SPoint::new(q(from.x, c.x, e.x), q(from.y, c.y, e.y), q(from.p, c.p, e.p)));
        }
        from = e;
    }
    out.push(pts[pts.len() - 1]);
    out
}

/// Points evenly spaced along the polyline, with each one's distance from the start.
fn resample(pts: &[SPoint]) -> Vec<(SPoint, f32)> {
    let len = |a: SPoint, b: SPoint| ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt();
    let total: f32 = pts.windows(2).map(|w| len(w[0], w[1])).sum();
    let step = STEP.max(total / MAX_SAMPLES as f32);
    let mut out = vec![(pts[0], 0.0)];
    let mut done = 0.0;
    for w in pts.windows(2) {
        let seg = len(w[0], w[1]);
        let n = (seg / step).ceil().max(1.0) as usize;
        for i in 1..=n {
            let k = i as f32 / n as f32;
            let mix = |a: f32, b: f32| a + (b - a) * k;
            out.push((SPoint::new(mix(w[0].x, w[1].x), mix(w[0].y, w[1].y), mix(w[0].p, w[1].p)), done + seg * k));
        }
        done += seg;
    }
    out
}

/// One pass of the line. A single point (a dot) is left alone. `smooth`:
/// curve through the points; false keeps the segments straight.
pub fn pass(pts: &[SPoint], hand: &Hand, stroke: u32, pass: u32, smooth: bool) -> Vec<SPoint> {
    let hand = hand.clamped();
    if pts.len() < 2 {
        return pts.to_vec();
    }
    let path = resample(&if smooth { curved(pts) } else { pts.to_vec() });
    let total = path.last().map_or(0.0, |p| p.1);
    let seed = hand.seed.wrapping_add(stroke.wrapping_mul(7919)).wrapping_add(pass.wrapping_mul(104_729));
    // Short marks wander less than long sweeps.
    let amp = hand.wobble.min(total * 0.08);
    (0..path.len())
        .map(|i| {
            let (p, s) = path[i];
            let a = path[i.saturating_sub(1)].0;
            let b = path[(i + 1).min(path.len() - 1)].0;
            let (dx, dy) = (b.x - a.x, b.y - a.y);
            let l = (dx * dx + dy * dy).sqrt().max(1e-3);
            let off = amp * (0.75 * noise(seed, s / 70.0) + 0.25 * noise(seed ^ 0x5A5A, s / 17.0));
            let t = if total > 0.0 { s / total } else { 0.0 };
            // Light touch-down and lift-off, uneven pressure between.
            let edge = (t.min(1.0 - t) / 0.12).clamp(0.0, 1.0);
            let env = 1.0 - hand.pressure * 0.6 * (1.0 - edge);
            let jitter = 1.0 + hand.pressure * 0.35 * noise(seed ^ 0xC3C3, s / 40.0);
            SPoint::new(p.x - dy / l * off, p.y + dx / l * off, p.p * env * jitter)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line() -> Vec<SPoint> {
        vec![SPoint::new(10.0, 50.0, 1.0), SPoint::new(210.0, 50.0, 1.0)]
    }

    #[test]
    fn a_hand_line_wanders_within_bounds_and_repeats_exactly() {
        let h = Hand { wobble: 3.0, pressure: 0.5, passes: 2, seed: 4 };
        let a = pass(&line(), &h, 0, 0, true);
        assert!(a.len() > 20);
        assert!(a.iter().all(|p| (p.y - 50.0).abs() <= 3.001 && p.p > 0.0 && p.p <= 1.0));
        assert!(a.iter().any(|p| (p.y - 50.0).abs() > 0.3));
        let ys = |v: &[SPoint]| v.iter().map(|p| p.y).collect::<Vec<_>>();
        assert_eq!(ys(&a), ys(&pass(&line(), &h, 0, 0, true)));
        assert_ne!(ys(&a), ys(&pass(&line(), &h, 0, 1, true)), "a second pass is its own line");
    }

    #[test]
    fn a_smooth_line_keeps_its_curve() {
        let h = Hand { wobble: 0.0, pressure: 0.0, passes: 1, seed: 1 };
        let corner = vec![SPoint::new(0.0, 0.0, 1.0), SPoint::new(100.0, 0.0, 1.0), SPoint::new(100.0, 100.0, 1.0)];
        let nearest = |v: &[SPoint]| v.iter().map(|p| ((p.x - 100.0).powi(2) + p.y.powi(2)).sqrt()).fold(f32::MAX, f32::min);
        assert!(nearest(&pass(&corner, &h, 0, 0, true)) > 10.0);
        assert!(nearest(&pass(&corner, &h, 0, 0, false)) < 0.1);
    }

    #[test]
    fn dots_and_wild_values_are_safe() {
        let h = Hand { wobble: f32::NAN, pressure: 9.0, passes: 99, seed: 0 };
        assert_eq!(h.clamped().passes, Hand::MAX_PASSES);
        assert_eq!(pass(&line()[..1], &h, 0, 0, true).len(), 1);
        let long = vec![SPoint::new(0.0, 0.0, 1.0), SPoint::new(1.0e6, 0.0, 1.0)];
        assert!(pass(&long, &h, 0, 0, true).len() <= MAX_SAMPLES + 2);
    }
}
