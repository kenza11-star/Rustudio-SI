//! Colors for the drawing engine. Layer pixels are premultiplied RGBA8;
//! `Rgba` is the straight-alpha form used for brush colors and the API.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rgba {
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub a: u8,
}

impl Rgba {
    pub const BLACK: Rgba = Rgba { r: 0, g: 0, b: 0, a: 255 };
    pub const WHITE: Rgba = Rgba { r: 255, g: 255, b: 255, a: 255 };
    pub const TRANSPARENT: Rgba = Rgba { r: 0, g: 0, b: 0, a: 0 };

    pub const fn new(r: u8, g: u8, b: u8, a: u8) -> Rgba {
        Rgba { r, g, b, a }
    }

    /// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa` (the `#` is optional).
    pub fn from_hex(s: &str) -> Option<Rgba> {
        let h = s.trim().trim_start_matches('#');
        if !h.is_ascii() {
            return None;
        }
        let nib = |c: u8| (c as char).to_digit(16).map(|v| v as u8);
        let b = h.as_bytes();
        match b.len() {
            3 | 4 => {
                let mut v = [0u8, 0, 0, 15];
                for (i, c) in b.iter().enumerate() {
                    v[i] = nib(*c)?;
                }
                Some(Rgba::new(v[0] * 17, v[1] * 17, v[2] * 17, v[3] * 17))
            }
            6 | 8 => {
                let mut v = [0u8, 0, 0, 255];
                for i in 0..b.len() / 2 {
                    v[i] = nib(b[i * 2])? * 16 + nib(b[i * 2 + 1])?;
                }
                Some(Rgba::new(v[0], v[1], v[2], v[3]))
            }
            _ => None,
        }
    }

    pub fn to_hex(self) -> String {
        if self.a == 255 {
            format!("#{:02x}{:02x}{:02x}", self.r, self.g, self.b)
        } else {
            format!("#{:02x}{:02x}{:02x}{:02x}", self.r, self.g, self.b, self.a)
        }
    }

    pub fn from_hsv(h: f32, s: f32, v: f32, a: u8) -> Rgba {
        let (r, g, b) = hsv_to_rgb(h, s, v);
        Rgba::new(to_u8(r), to_u8(g), to_u8(b), a)
    }

    pub fn to_hsv(self) -> (f32, f32, f32) {
        rgb_to_hsv(self.r as f32 / 255.0, self.g as f32 / 255.0, self.b as f32 / 255.0)
    }

    /// Premultiplied RGBA8 as stored in layers.
    pub fn premul(self) -> [u8; 4] {
        let a = self.a as u32;
        let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        [m(self.r), m(self.g), m(self.b), self.a]
    }
}

pub fn to_u8(v: f32) -> u8 {
    (v * 255.0 + 0.5).clamp(0.0, 255.0) as u8
}

/// Straight RGBA from a premultiplied pixel.
pub fn unpremul(p: [u8; 4]) -> Rgba {
    if p[3] == 0 {
        return Rgba::TRANSPARENT;
    }
    if p[3] == 255 {
        return Rgba::new(p[0], p[1], p[2], 255);
    }
    let a = p[3] as u32;
    let u = |c: u8| (((c as u32) * 255 + a / 2) / a).min(255) as u8;
    Rgba::new(u(p[0]), u(p[1]), u(p[2]), p[3])
}

/// h in degrees 0..360, s and v in 0..1.
pub fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let d = max - min;
    let h = if d <= 1e-6 {
        0.0
    } else if max == r {
        60.0 * (((g - b) / d).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / d + 2.0)
    } else {
        60.0 * ((r - g) / d + 4.0)
    };
    let s = if max <= 1e-6 { 0.0 } else { d / max };
    (h.rem_euclid(360.0), s, max)
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> (f32, f32, f32) {
    let h = h.rem_euclid(360.0);
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0) as u32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (r + m, g + m, b + m)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips_and_accepts_short_forms() {
        assert_eq!(Rgba::from_hex("#ff8000"), Some(Rgba::new(255, 128, 0, 255)));
        assert_eq!(Rgba::from_hex("f80"), Some(Rgba::new(255, 136, 0, 255)));
        assert_eq!(Rgba::from_hex("#11223380"), Some(Rgba::new(0x11, 0x22, 0x33, 0x80)));
        assert_eq!(Rgba::from_hex("#12"), None);
        assert_eq!(Rgba::from_hex("#gg0000"), None);
        assert_eq!(Rgba::new(1, 2, 3, 255).to_hex(), "#010203");
        assert_eq!(Rgba::new(1, 2, 3, 4).to_hex(), "#01020304");
    }

    #[test]
    fn hsv_round_trips() {
        for c in [Rgba::new(255, 0, 0, 255), Rgba::new(10, 200, 90, 255), Rgba::new(128, 128, 128, 255), Rgba::new(0, 0, 0, 255)] {
            let (h, s, v) = c.to_hsv();
            let back = Rgba::from_hsv(h, s, v, 255);
            assert!((back.r as i32 - c.r as i32).abs() <= 1, "{c:?} {back:?}");
            assert!((back.g as i32 - c.g as i32).abs() <= 1, "{c:?} {back:?}");
            assert!((back.b as i32 - c.b as i32).abs() <= 1, "{c:?} {back:?}");
        }
    }

    #[test]
    fn premultiply_and_back() {
        let c = Rgba::new(200, 100, 50, 128);
        let p = c.premul();
        assert_eq!(p[3], 128);
        let u = unpremul(p);
        assert!((u.r as i32 - 200).abs() <= 2);
        assert_eq!(unpremul([0, 0, 0, 0]), Rgba::TRANSPARENT);
        assert_eq!(unpremul([9, 8, 7, 255]), Rgba::new(9, 8, 7, 255));
    }
}
