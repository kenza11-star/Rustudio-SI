//! Small geometry and coverage helpers: anti-aliased polygon masks and
//! curve flattening. Shared by selections, shape fills and the fill tool.

use super::doc::IRect;

const SUB: usize = 8;

/// Anti-aliased coverage (even-odd) of a closed polygon inside `clip`.
/// Returns the covered rectangle and a mask of that size (row-major, 0..255).
pub fn polygon_mask(pts: &[(f32, f32)], clip: IRect) -> (IRect, Vec<u8>) {
    if pts.len() < 3 || clip.is_empty() {
        return (IRect::EMPTY, Vec::new());
    }
    let (mut minx, mut miny, mut maxx, mut maxy) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for &(x, y) in pts {
        if !x.is_finite() || !y.is_finite() {
            return (IRect::EMPTY, Vec::new());
        }
        minx = minx.min(x);
        miny = miny.min(y);
        maxx = maxx.max(x);
        maxy = maxy.max(y);
    }
    let bounds = IRect::new(minx.floor() as i32, miny.floor() as i32, maxx.ceil() as i32 + 1, maxy.ceil() as i32 + 1).intersect(clip);
    if bounds.is_empty() {
        return (IRect::EMPTY, Vec::new());
    }
    let bw = bounds.width();
    let bh = bounds.height();
    let mut mask = vec![0u8; bw * bh];
    let mut acc = vec![0f32; bw];
    let mut xs: Vec<f32> = Vec::new();
    for row in 0..bh {
        for a in acc.iter_mut() {
            *a = 0.0;
        }
        let y0 = (bounds.y0 + row as i32) as f32;
        for k in 0..SUB {
            let ys = y0 + (k as f32 + 0.5) / SUB as f32;
            xs.clear();
            for i in 0..pts.len() {
                let (ax, ay) = pts[i];
                let (bx, by) = pts[(i + 1) % pts.len()];
                if (ay <= ys && by > ys) || (by <= ys && ay > ys) {
                    xs.push(ax + (ys - ay) / (by - ay) * (bx - ax));
                }
            }
            xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            for pair in xs.chunks_exact(2) {
                let (xa, xb) = (pair[0] - bounds.x0 as f32, pair[1] - bounds.x0 as f32);
                if xb <= 0.0 || xa >= bw as f32 {
                    continue;
                }
                let first = xa.max(0.0).floor() as usize;
                let last = (xb.min(bw as f32).ceil() as usize).min(bw);
                for px in first..last {
                    let cover = xb.min(px as f32 + 1.0) - xa.max(px as f32);
                    if cover > 0.0 {
                        acc[px] += cover / SUB as f32;
                    }
                }
            }
        }
        for (px, a) in acc.iter().enumerate() {
            mask[row * bw + px] = (a.min(1.0) * 255.0 + 0.5) as u8;
        }
    }
    (bounds, mask)
}

pub fn rect_points(x0: f32, y0: f32, x1: f32, y1: f32) -> Vec<(f32, f32)> {
    vec![(x0, y0), (x1, y0), (x1, y1), (x0, y1)]
}

pub fn ellipse_points(cx: f32, cy: f32, rx: f32, ry: f32) -> Vec<(f32, f32)> {
    let n = ((rx.max(ry).abs().sqrt() * 8.0) as usize).clamp(24, 400);
    (0..n)
        .map(|i| {
            let a = std::f32::consts::TAU * i as f32 / n as f32;
            (cx + rx * a.cos(), cy + ry * a.sin())
        })
        .collect()
}

pub fn round_rect_points(x0: f32, y0: f32, x1: f32, y1: f32, radius: f32) -> Vec<(f32, f32)> {
    let r = radius.max(0.0).min((x1 - x0).abs() / 2.0).min((y1 - y0).abs() / 2.0);
    if r < 0.5 {
        return rect_points(x0, y0, x1, y1);
    }
    let steps = ((r.sqrt() * 3.0) as usize).clamp(4, 40);
    let mut v = Vec::new();
    let corners = [(x1 - r, y0 + r, -90.0f32), (x1 - r, y1 - r, 0.0), (x0 + r, y1 - r, 90.0), (x0 + r, y0 + r, 180.0)];
    for (cx, cy, start) in corners {
        for i in 0..=steps {
            let a = (start + 90.0 * i as f32 / steps as f32).to_radians();
            v.push((cx + r * a.cos(), cy + r * a.sin()));
        }
    }
    v
}

pub fn quad_point(a: (f32, f32), c: (f32, f32), b: (f32, f32), t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    (u * u * a.0 + 2.0 * u * t * c.0 + t * t * b.0, u * u * a.1 + 2.0 * u * t * c.1 + t * t * b.1)
}

pub fn cubic_point(p: [(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let (b0, b1, b2, b3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
    (
        b0 * p[0].0 + b1 * p[1].0 + b2 * p[2].0 + b3 * p[3].0,
        b0 * p[0].1 + b1 * p[1].1 + b2 * p[2].1 + b3 * p[3].1,
    )
}

/// Points along a cubic Bezier, about one every 2 px.
pub fn flatten_cubic(p: [(f32, f32); 4]) -> Vec<(f32, f32)> {
    let d = |a: (f32, f32), b: (f32, f32)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    let est = d(p[0], p[1]) + d(p[1], p[2]) + d(p[2], p[3]);
    let n = ((est / 2.0).ceil() as usize).clamp(2, 2000);
    (0..=n).map(|i| cubic_point(p, i as f32 / n as f32)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_integer_square_is_fully_covered_and_a_half_pixel_edge_is_half() {
        let (r, m) = polygon_mask(&rect_points(1.0, 1.0, 3.0, 3.0), IRect::new(0, 0, 8, 8));
        assert!(r.x0 <= 1 && r.x1 >= 3);
        let at = |x: i32, y: i32| m[(y - r.y0) as usize * r.width() + (x - r.x0) as usize];
        assert_eq!(at(1, 1), 255);
        assert_eq!(at(2, 2), 255);
        let (r2, m2) = polygon_mask(&rect_points(0.5, 0.0, 2.0, 2.0), IRect::new(0, 0, 8, 8));
        let edge = m2[(0 - r2.y0) as usize * r2.width() + 0];
        assert!((edge as i32 - 128).abs() <= 8, "{edge}");
    }

    #[test]
    fn polygons_are_clipped_and_degenerate_input_is_empty() {
        let (r, _) = polygon_mask(&rect_points(-10.0, -10.0, 100.0, 100.0), IRect::new(0, 0, 4, 4));
        assert_eq!(r, IRect::new(0, 0, 4, 4));
        assert!(polygon_mask(&[(0.0, 0.0), (1.0, 1.0)], IRect::new(0, 0, 4, 4)).0.is_empty());
        assert!(polygon_mask(&rect_points(50.0, 50.0, 60.0, 60.0), IRect::new(0, 0, 4, 4)).0.is_empty());
        assert!(polygon_mask(&[(f32::NAN, 0.0), (1.0, 1.0), (2.0, 0.0)], IRect::new(0, 0, 4, 4)).0.is_empty());
    }

    #[test]
    fn an_ellipse_covers_its_center_not_its_corner() {
        let (r, m) = polygon_mask(&ellipse_points(10.0, 10.0, 8.0, 8.0), IRect::new(0, 0, 20, 20));
        let at = |x: i32, y: i32| m[(y - r.y0) as usize * r.width() + (x - r.x0) as usize];
        assert_eq!(at(10, 10), 255);
        assert_eq!(at(r.x0, r.y0), 0);
    }

    #[test]
    fn bezier_endpoints_are_exact() {
        let pts = flatten_cubic([(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (20.0, 10.0)]);
        assert_eq!(pts[0], (0.0, 0.0));
        let last = pts[pts.len() - 1];
        assert!((last.0 - 20.0).abs() < 1e-4 && (last.1 - 10.0).abs() < 1e-4);
    }

    #[test]
    fn a_rounded_rect_has_more_points_than_a_rect() {
        assert_eq!(round_rect_points(0.0, 0.0, 10.0, 10.0, 0.0).len(), 4);
        assert!(round_rect_points(0.0, 0.0, 40.0, 40.0, 8.0).len() > 16);
    }
}
