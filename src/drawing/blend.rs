//! Layer blend modes. `blend_over` composites a premultiplied source pixel
//! onto a premultiplied destination using the W3C compositing formulas.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blend {
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Add,
    Subtract,
    Divide,
    Hue,
    Saturation,
    Color,
    Luminosity,
}

impl Blend {
    pub const ALL: [Blend; 19] = [
        Blend::Normal,
        Blend::Multiply,
        Blend::Screen,
        Blend::Overlay,
        Blend::Darken,
        Blend::Lighten,
        Blend::ColorDodge,
        Blend::ColorBurn,
        Blend::HardLight,
        Blend::SoftLight,
        Blend::Difference,
        Blend::Exclusion,
        Blend::Add,
        Blend::Subtract,
        Blend::Divide,
        Blend::Hue,
        Blend::Saturation,
        Blend::Color,
        Blend::Luminosity,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Blend::Normal => "normal",
            Blend::Multiply => "multiply",
            Blend::Screen => "screen",
            Blend::Overlay => "overlay",
            Blend::Darken => "darken",
            Blend::Lighten => "lighten",
            Blend::ColorDodge => "color_dodge",
            Blend::ColorBurn => "color_burn",
            Blend::HardLight => "hard_light",
            Blend::SoftLight => "soft_light",
            Blend::Difference => "difference",
            Blend::Exclusion => "exclusion",
            Blend::Add => "add",
            Blend::Subtract => "subtract",
            Blend::Divide => "divide",
            Blend::Hue => "hue",
            Blend::Saturation => "saturation",
            Blend::Color => "color",
            Blend::Luminosity => "luminosity",
        }
    }

    pub fn from_name(s: &str) -> Option<Blend> {
        let k = s.trim().to_ascii_lowercase().replace([' ', '-'], "_");
        Blend::ALL.iter().copied().find(|b| b.name() == k)
    }
}

fn sep(mode: Blend, cb: f32, cs: f32) -> f32 {
    match mode {
        Blend::Multiply => cb * cs,
        Blend::Screen => cb + cs - cb * cs,
        Blend::Overlay => sep(Blend::HardLight, cs, cb),
        Blend::Darken => cb.min(cs),
        Blend::Lighten => cb.max(cs),
        Blend::ColorDodge => {
            if cb <= 0.0 {
                0.0
            } else if cs >= 1.0 {
                1.0
            } else {
                (cb / (1.0 - cs)).min(1.0)
            }
        }
        Blend::ColorBurn => {
            if cb >= 1.0 {
                1.0
            } else if cs <= 0.0 {
                0.0
            } else {
                1.0 - ((1.0 - cb) / cs).min(1.0)
            }
        }
        Blend::HardLight => {
            if cs <= 0.5 {
                cb * 2.0 * cs
            } else {
                let s2 = 2.0 * cs - 1.0;
                cb + s2 - cb * s2
            }
        }
        Blend::SoftLight => {
            if cs <= 0.5 {
                cb - (1.0 - 2.0 * cs) * cb * (1.0 - cb)
            } else {
                let d = if cb <= 0.25 { ((16.0 * cb - 12.0) * cb + 4.0) * cb } else { cb.sqrt() };
                cb + (2.0 * cs - 1.0) * (d - cb)
            }
        }
        Blend::Difference => (cb - cs).abs(),
        Blend::Exclusion => cb + cs - 2.0 * cb * cs,
        Blend::Add => (cb + cs).min(1.0),
        Blend::Subtract => (cb - cs).max(0.0),
        Blend::Divide => {
            if cs <= 0.0 {
                1.0
            } else {
                (cb / cs).min(1.0)
            }
        }
        _ => cs,
    }
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn clip_color(c: [f32; 3]) -> [f32; 3] {
    let l = lum(c);
    let n = c[0].min(c[1]).min(c[2]);
    let x = c[0].max(c[1]).max(c[2]);
    let mut o = c;
    if n < 0.0 {
        for v in o.iter_mut() {
            *v = l + (*v - l) * l / (l - n);
        }
    }
    if x > 1.0 {
        for v in o.iter_mut() {
            *v = l + (*v - l) * (1.0 - l) / (x - l);
        }
    }
    o
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    clip_color([c[0] + d, c[1] + d, c[2] + d])
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let mut idx = [0usize, 1, 2];
    idx.sort_by(|a, b| c[*a].partial_cmp(&c[*b]).unwrap_or(std::cmp::Ordering::Equal));
    let (mn, md, mx) = (idx[0], idx[1], idx[2]);
    let mut o = [0.0f32; 3];
    if c[mx] > c[mn] {
        o[md] = (c[md] - c[mn]) * s / (c[mx] - c[mn]);
        o[mx] = s;
    }
    o
}

fn non_sep(mode: Blend, cb: [f32; 3], cs: [f32; 3]) -> [f32; 3] {
    match mode {
        Blend::Hue => set_lum(set_sat(cs, sat(cb)), lum(cb)),
        Blend::Saturation => set_lum(set_sat(cb, sat(cs)), lum(cb)),
        Blend::Color => set_lum(cs, lum(cb)),
        _ => set_lum(cb, lum(cs)),
    }
}

/// `dst` and `src` are premultiplied RGBA in 0..1. `src` is already scaled by
/// the layer opacity (and any clip mask). Returns the premultiplied result.
pub fn blend_over(dst: [f32; 4], src: [f32; 4], mode: Blend) -> [f32; 4] {
    let (ab, a_s) = (dst[3], src[3]);
    if a_s <= 0.0 {
        return dst;
    }
    if mode == Blend::Normal || ab <= 0.0 {
        let k = 1.0 - a_s;
        return [src[0] + dst[0] * k, src[1] + dst[1] * k, src[2] + dst[2] * k, a_s + ab * k];
    }
    let cb = [dst[0] / ab, dst[1] / ab, dst[2] / ab];
    let cs = [src[0] / a_s, src[1] / a_s, src[2] / a_s];
    let b = match mode {
        Blend::Hue | Blend::Saturation | Blend::Color | Blend::Luminosity => non_sep(mode, cb, cs),
        _ => [sep(mode, cb[0], cs[0]), sep(mode, cb[1], cs[1]), sep(mode, cb[2], cs[2])],
    };
    let mut out = [0.0f32; 4];
    for i in 0..3 {
        out[i] = (1.0 - a_s) * dst[i] + (1.0 - ab) * src[i] + ab * a_s * b[i];
    }
    out[3] = a_s + ab - a_s * ab;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_is_source_over() {
        let r = blend_over([0.0, 0.0, 1.0, 1.0], [0.5, 0.0, 0.0, 0.5], Blend::Normal);
        assert!((r[0] - 0.5).abs() < 1e-6 && (r[2] - 0.5).abs() < 1e-6 && (r[3] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn opaque_multiply_and_screen() {
        let m = blend_over([0.5, 0.5, 0.5, 1.0], [0.5, 1.0, 0.0, 1.0], Blend::Multiply);
        assert!((m[0] - 0.25).abs() < 1e-5 && (m[1] - 0.5).abs() < 1e-5 && m[2].abs() < 1e-5);
        let s = blend_over([0.5, 0.5, 0.5, 1.0], [0.5, 0.0, 1.0, 1.0], Blend::Screen);
        assert!((s[0] - 0.75).abs() < 1e-5 && (s[1] - 0.5).abs() < 1e-5 && (s[2] - 1.0).abs() < 1e-5);
    }

    #[test]
    fn an_empty_source_changes_nothing_and_onto_empty_copies() {
        let d = [0.2, 0.3, 0.4, 0.5];
        assert_eq!(blend_over(d, [0.0; 4], Blend::Multiply), d);
        let s = [0.1, 0.2, 0.3, 0.4];
        assert_eq!(blend_over([0.0; 4], s, Blend::Multiply), s);
    }

    #[test]
    fn names_round_trip() {
        for b in Blend::ALL {
            assert_eq!(Blend::from_name(b.name()), Some(b));
        }
        assert_eq!(Blend::from_name("Color Dodge"), Some(Blend::ColorDodge));
        assert_eq!(Blend::from_name("nope"), None);
    }

    #[test]
    fn non_separable_modes_stay_in_range() {
        for m in [Blend::Hue, Blend::Saturation, Blend::Color, Blend::Luminosity] {
            let r = blend_over([0.8, 0.2, 0.1, 1.0], [0.1, 0.9, 0.3, 1.0], m);
            for v in &r[..3] {
                assert!((-1e-4..=1.0001).contains(v), "{m:?} {r:?}");
            }
        }
    }
}
