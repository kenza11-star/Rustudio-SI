//! The effects the preview really draws, on image layers: brightness/contrast, exposure,
//! hue/saturation (saturation and lightness), invert, gaussian blur, RGB split, vignette.
//! Ids and parameters are the catalog's; the math is Motion X's own approximation.

use super::anim::value_at;
use super::scene::Kind;
use super::view::Picture;
use super::xml::Node;

pub fn apply(layer: &Node, mut pic: Picture, t: f64) -> Picture {
    for e in layer.children.iter().filter(|c| c.name == "effect" && c.get("hidden") != Some("true")) {
        let p = |name: &str, default: f64| {
            e.children.iter().find(|c| c.get("name") == Some(name)).and_then(|c| value_at(c, Kind::Float, t)).and_then(|v| v.first().copied()).unwrap_or(default)
        };
        let (w, h) = (pic.0, pic.1);
        let src = &pic.2;
        let mut out = src.clone();
        let color = |out: &mut Vec<u8>, f: &dyn Fn([f64; 3]) -> [f64; 3]| {
            for q in out.chunks_exact_mut(4) {
                let c = f([q[0] as f64 / 255.0, q[1] as f64 / 255.0, q[2] as f64 / 255.0]);
                for k in 0..3 {
                    q[k] = (c[k].clamp(0.0, 1.0) * 255.0).round() as u8;
                }
            }
        };
        match e.get("id").unwrap_or("") {
            "brightnesscontrast" => {
                let (b, c) = (p("brightness", 0.1), p("contrast", 0.3));
                color(&mut out, &|v| v.map(|x| (x - 0.5) * (1.0 + c) + 0.5 + b));
            }
            "exposure" => {
                let (stops, offset) = (p("stops", 0.7), p("offset", 0.0));
                color(&mut out, &|v| v.map(|x| x * 2f64.powf(stops) + offset));
            }
            "huesaturation" => {
                let (s, l) = (p("saturation", 1.4), p("lightness", 0.0));
                color(&mut out, &|v| {
                    let y = 0.299 * v[0] + 0.587 * v[1] + 0.114 * v[2];
                    v.map(|x| y + (x - y) * s + l)
                });
            }
            "invert" => {
                let a = p("amount", 1.0);
                color(&mut out, &|v| v.map(|x| x + (1.0 - 2.0 * x) * a));
            }
            "vignette" => {
                let (ext, feather, k) = (p("extent", 0.95), p("feather", 0.5).max(0.01), p("strength", 0.8));
                for y in 0..h {
                    for x in 0..w {
                        let d = ((x as f64 / w as f64 - 0.5) * 2.0).hypot((y as f64 / h as f64 - 0.5) * 2.0);
                        let m = 1.0 - k * ((d - ext + feather) / feather).clamp(0.0, 1.0);
                        let i = (y * w + x) * 4;
                        for c in 0..3 {
                            out[i + c] = (out[i + c] as f64 * m.clamp(0.0, 1.0)) as u8;
                        }
                    }
                }
            }
            "rgbsplit" => {
                let angle = p("angle", 0.0).to_radians();
                let d = p("strength", 0.15) * 0.1 * w as f64;
                let (dx, dy) = ((angle.cos() * d) as isize, (angle.sin() * d) as isize);
                for y in 0..h as isize {
                    for x in 0..w as isize {
                        let at = |x: isize, y: isize| (y.clamp(0, h as isize - 1) as usize * w + x.clamp(0, w as isize - 1) as usize) * 4;
                        out[at(x, y)] = src[at(x - dx, y - dy)];
                        out[at(x, y) + 2] = src[at(x + dx, y + dy) + 2];
                    }
                }
            }
            "gaussianblur" => {
                let r = (p("strength", 0.15) * 0.08 * w.max(h) as f64).round().clamp(0.0, 80.0) as usize;
                if r > 0 {
                    for _ in 0..2 {
                        out = box_line(&out, w, h, r, true);
                        out = box_line(&out, w, h, r, false);
                    }
                }
            }
            _ => continue,
        }
        pic = std::rc::Rc::new((w, h, out));
    }
    pic
}

/// One pass of a running-sum box blur along rows or columns.
fn box_line(src: &[u8], w: usize, h: usize, r: usize, rows: bool) -> Vec<u8> {
    let mut out = vec![0u8; src.len()];
    let (lines, len) = if rows { (h, w) } else { (w, h) };
    let idx = |line: usize, i: usize| if rows { (line * w + i) * 4 } else { (i * w + line) * 4 };
    for line in 0..lines {
        let at = |i: isize| idx(line, i.clamp(0, len as isize - 1) as usize);
        let mut sum = [0u32; 4];
        for i in -(r as isize)..=r as isize {
            for c in 0..4 {
                sum[c] += src[at(i) + c] as u32;
            }
        }
        for i in 0..len {
            for c in 0..4 {
                out[idx(line, i) + c] = (sum[c] / (2 * r as u32 + 1)) as u8;
                sum[c] = sum[c] + src[at(i as isize + r as isize + 1) + c] as u32 - src[at(i as isize - r as isize) + c] as u32;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn layer(id: &str, name: &str, value: &str) -> Node {
        let mut e = Node::new("effect").with("id", id);
        e.push(Node::new("property").with("name", name).with("value", value));
        let mut l = Node::new("shape");
        l.push(e);
        l
    }

    #[test]
    fn effects_change_the_pixels_they_should() {
        // A 3 x 1 picture: black, red, black.
        let pic: Picture = std::rc::Rc::new((3, 1, vec![0, 0, 0, 255, 200, 0, 0, 255, 0, 0, 0, 255]));
        let inv = apply(&layer("invert", "amount", "1"), pic.clone(), 0.0);
        assert_eq!(&inv.2[0..3], &[255, 255, 255]);
        let gray = apply(&layer("huesaturation", "saturation", "0"), pic.clone(), 0.0);
        assert_eq!(gray.2[4], gray.2[5]);
        let blur = apply(&layer("gaussianblur", "strength", "5"), pic.clone(), 0.0);
        assert!(blur.2[0] > 0 && blur.2[4] < 200);
        let other = apply(&layer("somethingelse", "x", "1"), pic.clone(), 0.0);
        assert_eq!(other.2, pic.2);
    }
}
