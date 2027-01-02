//! Pixel helpers behind `draw_view`: numbered coordinate grids, the difference
//! heat map, the reference overlay and the side-by-side sheet. All pictures are
//! opaque RGBA8.

use super::doc::IRect;
use super::reference::OUTSIDE;

/// A 3 x 5 pixel font: digits and the minus sign (rows, 3 bits each, high bit left).
const GLYPHS: [[u8; 5]; 11] = [
    [0b111, 0b101, 0b101, 0b101, 0b111],
    [0b010, 0b110, 0b010, 0b010, 0b111],
    [0b111, 0b001, 0b111, 0b100, 0b111],
    [0b111, 0b001, 0b111, 0b001, 0b111],
    [0b101, 0b101, 0b111, 0b001, 0b001],
    [0b111, 0b100, 0b111, 0b001, 0b111],
    [0b111, 0b100, 0b111, 0b101, 0b111],
    [0b111, 0b001, 0b001, 0b001, 0b001],
    [0b111, 0b101, 0b111, 0b101, 0b111],
    [0b111, 0b101, 0b111, 0b001, 0b111],
    [0b000, 0b000, 0b111, 0b000, 0b000],
];

fn glyph(c: char) -> Option<&'static [u8; 5]> {
    match c {
        '0'..='9' => Some(&GLYPHS[c as usize - '0' as usize]),
        '-' => Some(&GLYPHS[10]),
        _ => None,
    }
}

/// Width and height of `text` at `scale` (with a 1 px margin all around its plate).
fn text_size(text: &str, scale: usize) -> (usize, usize) {
    (text.chars().count() * 4 * scale - scale + 2 * scale, 5 * scale + 2 * scale)
}

/// White digits on a dark plate with its top-left corner at (x, y). Clipped to the picture.
pub fn draw_text(out: &mut [u8], w: usize, h: usize, x: i32, y: i32, text: &str, scale: usize) {
    let (tw, th) = text_size(text, scale);
    for py in 0..th as i32 {
        for px in 0..tw as i32 {
            let (ox, oy) = (x + px, y + py);
            if ox < 0 || oy < 0 || ox >= w as i32 || oy >= h as i32 {
                continue;
            }
            let i = (oy as usize * w + ox as usize) * 4;
            for c in 0..3 {
                out[i + c] = (out[i + c] as u32 * 3 / 10) as u8;
            }
        }
    }
    for (n, ch) in text.chars().enumerate() {
        let Some(g) = glyph(ch) else { continue };
        for (row, bits) in g.iter().enumerate() {
            for col in 0..3 {
                if bits >> (2 - col) & 1 == 0 {
                    continue;
                }
                for dy in 0..scale {
                    for dx in 0..scale {
                        let ox = x + scale as i32 + ((n * 4 + col) * scale + dx) as i32;
                        let oy = y + scale as i32 + (row * scale + dy) as i32;
                        if ox < 0 || oy < 0 || ox >= w as i32 || oy >= h as i32 {
                            continue;
                        }
                        let i = (oy as usize * w + ox as usize) * 4;
                        out[i..i + 3].copy_from_slice(&[255, 255, 255]);
                    }
                }
            }
        }
    }
}

fn darken(out: &mut [u8], i: usize, k: f32) {
    for c in 0..3 {
        out[i + c] = (out[i + c] as f32 * (1.0 - k)) as u8;
    }
}

/// Grid lines every `step` canvas pixels over a picture of `region` (darker every 5th),
/// numbered with the canvas coordinate: x along the top, y down the left side.
pub fn grid(out: &mut [u8], ow: usize, oh: usize, region: IRect, step: i32, labels: bool) {
    let step = step.max(1);
    let (rw, rh) = (region.width() as f32, region.height() as f32);
    let (sx, sy) = (ow as f32 / rw, oh as f32 / rh);
    let mut vlines = Vec::new();
    let mut gx = (region.x0 + step - 1) / step * step;
    while gx < region.x1 {
        let px = (((gx - region.x0) as f32) * sx) as usize;
        if px < ow {
            let k = if (gx / step) % 5 == 0 { 0.5 } else { 0.25 };
            for y in 0..oh {
                darken(out, (y * ow + px) * 4, k);
            }
            vlines.push((gx, px));
        }
        gx += step;
    }
    let mut hlines = Vec::new();
    let mut gy = (region.y0 + step - 1) / step * step;
    while gy < region.y1 {
        let py = (((gy - region.y0) as f32) * sy) as usize;
        if py < oh {
            let k = if (gy / step) % 5 == 0 { 0.5 } else { 0.25 };
            for x in 0..ow {
                darken(out, (py * ow + x) * 4, k);
            }
            hlines.push((gy, py));
        }
        gy += step;
    }
    if !labels || ow < 96 || oh < 96 {
        return;
    }
    let scale = if ow.min(oh) >= 400 { 2 } else { 1 };
    // Label every n-th line so the numbers never touch.
    let every = |lines: &[(i32, usize)], room: usize| -> usize {
        if lines.len() < 2 {
            return 1;
        }
        let pitch = (lines[1].1 as i32 - lines[0].1 as i32).unsigned_abs() as usize;
        let widest = lines.iter().map(|(v, _)| v.to_string().len()).max().unwrap_or(1);
        (room * widest / pitch.max(1)).max(1) + usize::from(room * widest % pitch.max(1) != 0)
    };
    let nx = every(&vlines, 4 * scale);
    for (i, (v, px)) in vlines.iter().enumerate() {
        if i % nx == 0 {
            draw_text(out, ow, oh, *px as i32 + 1, 0, &v.to_string(), scale);
        }
    }
    let (_, th) = text_size("0", scale);
    let ny = (th / (hlines.get(1).map_or(th, |l| (l.1 - hlines[0].1).max(1)))) + 1;
    for (i, (v, py)) in hlines.iter().enumerate() {
        if i % ny == 0 {
            draw_text(out, ow, oh, 0, *py as i32 + 1, &v.to_string(), scale);
        }
    }
}

/// Where the two pictures differ: the canvas in dim gray, with a red-to-yellow glow
/// as the difference grows. Outside `mask` (x0, y0, x1, y1) stays light gray.
pub fn diff(a: &[u8], b: &[u8], w: usize, h: usize, mask: (usize, usize, usize, usize)) -> Vec<u8> {
    let mut out = vec![255u8; w * h * 4];
    for y in 0..h {
        for x in 0..w {
            let i = (y * w + x) * 4;
            if x < mask.0 || x >= mask.2 || y < mask.1 || y >= mask.3 {
                out[i..i + 3].copy_from_slice(&OUTSIDE);
                continue;
            }
            let d = (a[i] as i32 - b[i] as i32).abs() + (a[i + 1] as i32 - b[i + 1] as i32).abs() + (a[i + 2] as i32 - b[i + 2] as i32).abs();
            let t = (d as f32 / 765.0 * 3.0).min(1.0);
            let base = (0.299 * a[i] as f32 + 0.587 * a[i + 1] as f32 + 0.114 * a[i + 2] as f32) * 0.35;
            let heat = [255.0, 255.0 * t * t, 0.0];
            for c in 0..3 {
                out[i + c] = (base * (1.0 - t) + heat[c] * t).round().min(255.0) as u8;
            }
        }
    }
    out
}

/// `a` with `b` laid over it at weight `t` (0 to 1).
pub fn overlay(a: &[u8], b: &[u8], t: f32) -> Vec<u8> {
    let t = t.clamp(0.0, 1.0);
    let mut out = a.to_vec();
    for (o, (p, q)) in out.chunks_exact_mut(4).zip(a.chunks_exact(4).zip(b.chunks_exact(4))) {
        for c in 0..3 {
            o[c] = (p[c] as f32 * (1.0 - t) + q[c] as f32 * t).round() as u8;
        }
        o[3] = 255;
    }
    out
}

/// Two pictures of the same size next to each other with a gap between. Returns the sheet and its width.
/// Mirrors a picture left to right: a fresh eye for lopsided faces and poses.
pub fn flip(img: &mut [u8], w: usize) {
    for row in img.chunks_exact_mut(w * 4) {
        for x in 0..w / 2 {
            for c in 0..4 {
                row.swap(x * 4 + c, (w - 1 - x) * 4 + c);
            }
        }
    }
}

fn luma(p: &[u8]) -> i32 {
    // Transparent counts as white paper.
    let a = p[3] as i32;
    let l = (p[0] as i32 * 30 + p[1] as i32 * 59 + p[2] as i32 * 11) / 100;
    (l * a + 255 * (255 - a)) / 255
}

/// Four flat grays, to judge light and shadow without colour getting in the way.
pub fn values(img: &mut [u8]) {
    for p in img.chunks_exact_mut(4) {
        let v = [32u8, 96, 176, 240][(luma(p) / 64).clamp(0, 3) as usize];
        p.copy_from_slice(&[v, v, v, 255]);
    }
}

/// Paints the edges found in `reference` over `under` in red.
pub fn edge_lines(under: &mut [u8], reference: &[u8], w: usize, h: usize) {
    let at = |x: usize, y: usize| luma(&reference[(y * w + x) * 4..]);
    for y in 1..h.saturating_sub(1) {
        for x in 1..w - 1 {
            let gx = at(x + 1, y - 1) + 2 * at(x + 1, y) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2 * at(x - 1, y) - at(x - 1, y + 1);
            let gy = at(x - 1, y + 1) + 2 * at(x, y + 1) + at(x + 1, y + 1) - at(x - 1, y - 1) - 2 * at(x, y - 1) - at(x + 1, y - 1);
            if gx.abs() + gy.abs() > 160 {
                under[(y * w + x) * 4..][..4].copy_from_slice(&[230, 40, 40, 255]);
            }
        }
    }
}

pub fn side_by_side(a: &[u8], b: &[u8], w: usize, h: usize, gap: usize) -> (Vec<u8>, usize) {
    let sw = w * 2 + gap;
    let mut out = vec![128u8; sw * h * 4];
    for y in 0..h {
        out[y * sw * 4..(y * sw + w) * 4].copy_from_slice(&a[y * w * 4..(y + 1) * w * 4]);
        out[(y * sw + w + gap) * 4..(y * sw + sw) * 4].copy_from_slice(&b[y * w * 4..(y + 1) * w * 4]);
        for x in w..w + gap {
            out[(y * sw + x) * 4 + 3] = 255;
        }
    }
    (out, sw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn white(w: usize, h: usize) -> Vec<u8> {
        vec![255u8; w * h * 4]
    }

    #[test]
    fn labels_are_drawn_on_the_grid_and_numbers_stay_inside_the_picture() {
        let gray = |w: usize, h: usize| vec![100u8; w * h * 4];
        let mut with = gray(200, 200);
        grid(&mut with, 200, 200, IRect::new(100, 100, 300, 300), 50, true);
        let white_px = |img: &[u8], rows: usize| (0..rows * 200).filter(|i| img[i * 4..i * 4 + 3] == [255, 255, 255]).count();
        assert!(white_px(&with, 14) > 10, "digits are drawn along the top");
        let mut without = gray(200, 200);
        grid(&mut without, 200, 200, IRect::new(100, 100, 300, 300), 50, false);
        assert_eq!(white_px(&without, 14), 0, "no labels when not asked");
        assert!(without.chunks_exact(4).any(|p| p[0] < 100), "the lines are drawn");
        let mut tiny = gray(40, 40);
        grid(&mut tiny, 40, 40, IRect::new(0, 0, 40, 40), 10, true);
        draw_text(&mut tiny, 40, 40, 38, 38, "1234", 2);
        draw_text(&mut tiny, 40, 40, -20, -3, "-56", 2);
    }

    #[test]
    fn the_diff_is_dark_where_equal_and_hot_where_different() {
        let a = vec![200u8; 16 * 4];
        let mut b = a.clone();
        b[0..3].copy_from_slice(&[0, 0, 0]);
        let d = diff(&a, &b, 4, 4, (0, 0, 4, 4));
        assert!(d[0] > 200 && d[2] == 0, "{:?}", &d[0..4]);
        assert!(d[4] < 90, "an unchanged pixel is dim gray");
        let masked = diff(&a, &b, 4, 4, (2, 2, 4, 4));
        assert_eq!(&masked[0..3], &OUTSIDE);
    }

    #[test]
    fn overlay_and_side_by_side_combine_two_pictures() {
        let a = vec![0u8, 0, 0, 255];
        let b = vec![200u8, 100, 50, 255];
        assert_eq!(&overlay(&a, &b, 0.5)[0..3], &[100, 50, 25]);
        assert_eq!(&overlay(&a, &b, 0.0)[0..3], &[0, 0, 0]);
        let (s, sw) = side_by_side(&a, &b, 1, 1, 2);
        assert_eq!(sw, 4);
        assert_eq!(&s[0..4], &[0, 0, 0, 255]);
        assert_eq!(&s[12..16], &[200, 100, 50, 255]);
        assert_eq!(s[7], 255, "the gap is opaque");
    }
}
