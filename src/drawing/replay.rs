//! A recording of how the picture was made: after every change the part of
//! the picture that differs is kept, reduced to a small size, so it can be
//! played back step by step. It holds what really happened (undos included),
//! lives in memory only and starts over when the canvas is replaced or
//! resized.

use super::doc::{CompositeOpts, Drawing, IRect};

/// Longest side of a replay picture.
const SIDE: usize = 720;
/// Memory kept for steps; older steps are folded into the first picture.
const MAX_BYTES: usize = 64 * 1024 * 1024;

struct Step {
    x: usize,
    y: usize,
    w: usize,
    h: usize,
    px: Vec<u8>,
}

#[derive(Default)]
pub struct Replay {
    /// (canvas width, canvas height, document epoch) being recorded.
    key: (usize, usize, u64),
    factor: usize,
    /// Size of the replay picture.
    pub w: usize,
    pub h: usize,
    first: Vec<u8>,
    last: Vec<u8>,
    steps: std::collections::VecDeque<Step>,
    bytes: usize,
    version: u64,
    /// How many early steps were dropped to save memory.
    pub trimmed: usize,
}

fn paste(out: &mut [u8], width: usize, s: &Step) {
    for row in 0..s.h {
        let o = ((s.y + row) * width + s.x) * 4;
        out[o..o + s.w * 4].copy_from_slice(&s.px[row * s.w * 4..(row + 1) * s.w * 4]);
    }
}

impl Replay {
    pub fn steps(&self) -> usize {
        self.steps.len()
    }

    /// Call before a change: starts a recording for a new canvas, or records
    /// anything that changed since the last call.
    pub fn sync(&mut self, d: &Drawing, epoch: u64) {
        if self.key != (d.w, d.h, epoch) {
            *self = Replay::default();
            self.key = (d.w, d.h, epoch);
            self.factor = d.w.max(d.h).div_ceil(SIDE).max(1);
            self.w = d.w.div_ceil(self.factor);
            self.h = d.h.div_ceil(self.factor);
            let (_, _, px) = self.reduced(d, IRect::new(0, 0, d.w as i32, d.h as i32));
            self.first = px.clone();
            self.last = px;
            self.version = d.version - d.anim.rev;
        } else if self.version != d.version - d.anim.rev {
            self.record(d, IRect::new(0, 0, d.w as i32, d.h as i32));
        }
    }

    /// Records one step for a change inside `rect`.
    pub fn record(&mut self, d: &Drawing, rect: IRect) {
        if (self.key.0, self.key.1) != (d.w, d.h) {
            return;
        }
        self.version = d.version - d.anim.rev;
        let rect = rect.clamp_to(d.w, d.h);
        if rect.is_empty() {
            return;
        }
        let (at, size, px) = self.reduced(d, rect);
        // Keep only the box of pixels that really differ.
        let (mut x0, mut y0, mut x1, mut y1) = (usize::MAX, usize::MAX, 0, 0);
        for y in 0..size.1 {
            for x in 0..size.0 {
                let a = (y * size.0 + x) * 4;
                let b = ((at.1 + y) * self.w + at.0 + x) * 4;
                if px[a..a + 4] != self.last[b..b + 4] {
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1));
                }
            }
        }
        if x0 == usize::MAX {
            return;
        }
        let mut cut = Vec::with_capacity((x1 - x0) * (y1 - y0) * 4);
        for y in y0..y1 {
            cut.extend_from_slice(&px[(y * size.0 + x0) * 4..(y * size.0 + x1) * 4]);
        }
        let step = Step { x: at.0 + x0, y: at.1 + y0, w: x1 - x0, h: y1 - y0, px: cut };
        paste(&mut self.last, self.w, &step);
        self.bytes += step.px.len();
        self.steps.push_back(step);
        while self.bytes > MAX_BYTES {
            let Some(old) = self.steps.pop_front() else { break };
            self.bytes -= old.px.len();
            paste(&mut self.first, self.w, &old);
            self.trimmed += 1;
        }
    }

    /// Turns the picture after `from` steps into the one after `to` steps.
    pub fn advance(&self, out: &mut [u8], from: usize, to: usize) {
        for s in self.steps.iter().take(to).skip(from) {
            paste(out, self.w, s);
        }
    }

    /// Which step each frame of a video shows: at most `max` evenly spread
    /// steps, always starting empty and ending finished.
    pub fn timeline(&self, max: usize) -> Vec<usize> {
        let (total, n) = (self.steps.len(), self.steps.len().min(max.max(1)));
        (0..=n).map(|i| if n == 0 { 0 } else { i * total / n }).collect()
    }

    /// The picture after `n` steps (premultiplied RGBA, `w` by `h`).
    pub fn frame(&self, n: usize) -> Vec<u8> {
        let mut out = self.first.clone();
        for s in self.steps.iter().take(n) {
            paste(&mut out, self.w, s);
        }
        out
    }

    /// `rect` of the canvas composited and averaged down: (position, size, pixels).
    fn reduced(&self, d: &Drawing, rect: IRect) -> ((usize, usize), (usize, usize), Vec<u8>) {
        let f = self.factor;
        let (x0, y0) = (rect.x0 as usize / f, rect.y0 as usize / f);
        let (x1, y1) = ((rect.x1 as usize).div_ceil(f), (rect.y1 as usize).div_ceil(f));
        let full = IRect::new((x0 * f) as i32, (y0 * f) as i32, ((x1 * f).min(d.w)) as i32, ((y1 * f).min(d.h)) as i32);
        let (fw, fh) = (full.width(), full.height());
        let mut px = vec![0u8; fw * fh * 4];
        d.composite_into(full, &mut px, &CompositeOpts { paper: true, only_layer: None });
        let (w, h) = (x1 - x0, y1 - y0);
        if f == 1 {
            return ((x0, y0), (w, h), px);
        }
        let mut out = vec![0u8; w * h * 4];
        for y in 0..h {
            for x in 0..w {
                let mut sum = [0u32; 4];
                let mut n = 0u32;
                for sy in y * f..((y + 1) * f).min(fh) {
                    for sx in x * f..((x + 1) * f).min(fw) {
                        for c in 0..4 {
                            sum[c] += px[(sy * fw + sx) * 4 + c] as u32;
                        }
                        n += 1;
                    }
                }
                for c in 0..4 {
                    out[(y * w + x) * 4 + c] = (sum[c] / n.max(1)) as u8;
                }
            }
        }
        ((x0, y0), (w, h), out)
    }
}

#[cfg(test)]
mod tests {
    use super::super::brush::{self, SPoint};
    use super::super::color::Rgba;
    use super::*;

    fn line(d: &mut Drawing, y: f32) -> IRect {
        let b = brush::find_preset("G-Pen").unwrap();
        brush::render_stroke(d, &b, Rgba::BLACK, &[SPoint::new(4.0, y, 1.0), SPoint::new(900.0, y, 1.0)], true, false).unwrap()
    }

    #[test]
    fn each_stroke_is_one_step_and_the_last_frame_is_the_picture() {
        let mut d = Drawing::new(1000, 600, Some(Rgba::WHITE)).unwrap();
        let mut r = Replay::default();
        r.sync(&d, 0);
        for y in [50.0, 300.0] {
            let rect = line(&mut d, y);
            r.record(&d, rect);
        }
        assert_eq!(r.steps(), 2);
        assert!(r.w <= SIDE && r.h <= SIDE);
        assert!(r.frame(0).iter().all(|v| *v == 255));
        assert_ne!(r.frame(1), r.frame(2));
        let mut walk = r.frame(0);
        r.advance(&mut walk, 0, 1);
        r.advance(&mut walk, 1, 2);
        assert_eq!(walk, r.frame(2));
        assert_eq!(r.timeline(10), vec![0, 1, 2]);
        assert_eq!(r.timeline(1), vec![0, 2]);
        let mut fresh = Replay::default();
        fresh.sync(&d, 0);
        assert_eq!(r.frame(2), fresh.frame(0));
    }

    #[test]
    fn undo_is_recorded_and_a_new_canvas_starts_over() {
        let mut d = Drawing::new(64, 64, Some(Rgba::WHITE)).unwrap();
        let mut r = Replay::default();
        r.sync(&d, 0);
        line(&mut d, 30.0);
        r.sync(&d, 0);
        d.undo();
        r.sync(&d, 0);
        assert_eq!(r.steps(), 2);
        assert_eq!(r.frame(2), r.frame(0));
        r.sync(&d, 1);
        assert_eq!(r.steps(), 0);
    }
}
