//! Realistic color ramps and painting guides for agents: hand-picked steps
//! where shadows turn cooler or redder and lights turn warmer, not just
//! darker and lighter.

use super::color::Rgba;

/// A step of a ramp: what it is for and its color.
pub type Step = (&'static str, &'static str);

pub const RAMPS: &[(&str, &[Step])] = &[
    ("skin_fair", &[("line", "#7a3b36"), ("deep", "#b56a5c"), ("shadow", "#d99482"), ("base", "#f3c6ad"), ("light", "#fbded0"), ("highlight", "#fff3ea"), ("blush", "#ee9a95"), ("bounce", "#e8a88a")]),
    ("skin_light", &[("line", "#6b342a"), ("deep", "#9f5a43"), ("shadow", "#c98265"), ("base", "#e9b18c"), ("light", "#f6cdab"), ("highlight", "#ffe8d2"), ("blush", "#dd7f72"), ("bounce", "#d89470")]),
    ("skin_tan", &[("line", "#4f2618"), ("deep", "#7c422a"), ("shadow", "#a4603c"), ("base", "#c98a5c"), ("light", "#dfa877"), ("highlight", "#f4cfa2"), ("blush", "#b8604a"), ("bounce", "#b56f45")]),
    ("skin_brown", &[("line", "#2f170f"), ("deep", "#4e281b"), ("shadow", "#6f3b26"), ("base", "#965735"), ("light", "#b37349"), ("highlight", "#d6a077"), ("blush", "#8c3f34"), ("bounce", "#85482d")]),
    ("skin_deep", &[("line", "#1c0e0b"), ("deep", "#321a14"), ("shadow", "#47261c"), ("base", "#653726"), ("light", "#834d36"), ("highlight", "#b07c60"), ("blush", "#602a27"), ("bounce", "#5a2f22")]),
    ("lips_natural", &[("line", "#5f2a2c"), ("deep", "#8e3f44"), ("shadow", "#b0585a"), ("base", "#cc7774"), ("light", "#e29a93"), ("highlight", "#fbd3cc")]),
    ("lips_rose", &[("line", "#531a28"), ("deep", "#86283c"), ("shadow", "#ae3a50"), ("base", "#d05a6c"), ("light", "#e8848f"), ("highlight", "#ffcdd2")]),
    ("eye_sclera", &[("line", "#4a3438"), ("deep", "#9c8690"), ("shadow", "#c2b4bc"), ("base", "#e9e2e2"), ("light", "#f6f2f0"), ("highlight", "#ffffff"), ("corner_pink", "#d99a98")]),
    ("eye_brown", &[("line", "#1a0c08"), ("pupil", "#0d0605"), ("deep", "#33180c"), ("base", "#6b3a1c"), ("light", "#a86a2e"), ("glow", "#d99a48"), ("catchlight", "#ffffff")]),
    ("eye_blue", &[("line", "#0b1426"), ("pupil", "#050a14"), ("deep", "#14305c"), ("base", "#2c64a4"), ("light", "#5c9fd6"), ("glow", "#a8dcf0"), ("catchlight", "#ffffff")]),
    ("eye_green", &[("line", "#0d1a10"), ("pupil", "#060d08"), ("deep", "#1c3f24"), ("base", "#3f7a45"), ("light", "#73ac5c"), ("glow", "#c3d878"), ("catchlight", "#ffffff")]),
    ("eye_hazel", &[("line", "#1c1208"), ("pupil", "#0c0804"), ("deep", "#3d2a10"), ("base", "#7a5a24"), ("light", "#8f8a3c"), ("glow", "#d0ac56"), ("catchlight", "#ffffff")]),
    ("teeth", &[("shadow", "#b9a6a0"), ("base", "#e6dbd0"), ("light", "#f7f1e8")]),
    ("mouth_inside", &[("deep", "#2a0a10"), ("shadow", "#54161e"), ("base", "#7e2a32"), ("tongue", "#b45a60"), ("tongue_light", "#d5858a")]),
    ("hair_black", &[("line", "#07060a"), ("deep", "#100e15"), ("shadow", "#1c1a24"), ("base", "#2c2a37"), ("light", "#4a485c"), ("highlight", "#8d90ad")]),
    ("hair_brown", &[("line", "#1d0e08"), ("deep", "#2f180e"), ("shadow", "#482616"), ("base", "#6e3f24"), ("light", "#99603a"), ("highlight", "#d3a06c")]),
    ("hair_blonde", &[("line", "#6a431c"), ("deep", "#8f6128"), ("shadow", "#b9873a"), ("base", "#e0b65c"), ("light", "#f2d587"), ("highlight", "#fff3c4")]),
    ("hair_red", &[("line", "#2e0a08"), ("deep", "#52140e"), ("shadow", "#7e2416"), ("base", "#b23f22"), ("light", "#da6a38"), ("highlight", "#f8ad70")]),
    ("hair_silver", &[("line", "#3a3b52"), ("deep", "#5c5f7c"), ("shadow", "#8489a4"), ("base", "#b9bfd2"), ("light", "#dde1ec"), ("highlight", "#ffffff")]),
];

pub fn names() -> Vec<&'static str> {
    RAMPS.iter().map(|(n, _)| *n).collect()
}

pub fn ramp(name: &str) -> Option<Vec<(&'static str, Rgba)>> {
    let (_, steps) = RAMPS.iter().find(|(n, _)| *n == name)?;
    Some(steps.iter().filter_map(|(role, hex)| Rgba::from_hex(hex).map(|c| (*role, c))).collect())
}

/// Moves a hue towards a target along the shorter way round, in degrees.
fn toward(h: f32, target: f32, by: f32) -> f32 {
    let d = (target - h + 540.0) % 360.0 - 180.0;
    (h + d.clamp(-by, by) + 360.0) % 360.0
}

/// A ramp for any other material (cloth, metal, leaves) from its base color.
pub fn ramp_from(base: Rgba) -> Vec<(&'static str, Rgba)> {
    let (h, s, v) = base.to_hsv();
    // Gray has no hue to shift; leave its saturation low.
    let tint = if s < 0.08 { 0.08 } else { 0.0 };
    let shade = |by: f32, sat: f32, val: f32| Rgba::from_hsv(toward(h, 250.0, by), (s * sat + tint).min(1.0), v * val, base.a);
    let lit = |by: f32, sat: f32, up: f32| Rgba::from_hsv(toward(h, 50.0, by), s * sat, v + (1.0 - v) * up, base.a);
    vec![
        ("line", shade(22.0, 1.25, 0.25)),
        ("deep", shade(16.0, 1.2, 0.45)),
        ("shadow", shade(9.0, 1.12, 0.68)),
        ("base", base),
        ("light", lit(8.0, 0.82, 0.35)),
        ("highlight", lit(14.0, 0.45, 0.75)),
    ]
}

const SKIN: &str = "Realistic skin. Get colors with draw_color {action:\"ramp\", material:\"skin_...\"}.
1. Layer \"Skin\": fill the face and body shape with base.
2. Every layer above is clipped to it (draw_layer set clip:true), so paint never leaves the skin.
3. Layer \"Shadow\" (blend multiply, opacity 0.6-0.8): shadow with G-Pen for hard edges (under chin, under nose, under hair), then soften only the turning forms with Skin Blender.
4. Soft Airbrush, low flow: blush on cheeks, nose tip, ears, knuckles and knees. This is what stops skin looking like plastic.
5. deep in the smallest creases only; bounce along the lower edge of shadows (reflected light).
6. Layer \"Light\": light on forehead, nose bridge, cheekbone, upper lip, chin; highlight as a few small sharp dabs.
Pick one light direction first and keep it. Check with draw_view {values:true}: shadow and light must read in gray.";

const EYES: &str = "Realistic eyes, each eye on its own layers so they can blink and move (material eye_sclera + eye_brown/blue/green/hazel).
1. White: sclera base; shadow under the upper lid; pink at the inner corner. Never pure white.
2. Iris: circle-like shape drawn by hand, partly hidden by the upper lid. base, deep at the top half, light and glow at the bottom.
3. Thin line around the iris, thin spokes from the pupil with Hair Strand in light and deep.
4. Pupil in the middle, then one large catchlight (same side as the light) and one small one opposite.
5. Upper lid: thick line, crease above it; lower lid: thin, broken line with a light rim; lashes in tapered strokes, grouped, not evenly spaced.
6. Brows on their own layer, strokes following hair growth.
Both eyes look at the same point and share the catchlight side.";

const MOUTH: &str = "Realistic mouth (material lips_natural or lips_rose, teeth, mouth_inside), on its own layer for talking.
1. Draw the mouth line first: darkest at the corners, slightly wavy, never one even stroke.
2. Upper lip faces down: shadow. Lower lip faces up: base with light.
3. Soften the outer lip edge into the skin with Skin Blender; keep the middle line crisp.
4. Lower lip: a few vertical creases in shadow and broken highlight dabs. Shadow under the lower lip on the skin.
5. Open mouth: inside with mouth_inside, teeth as one shape with a shadow under the upper lip and no hard line between teeth.
For lip sync make separate layers: closed, half, open, and swap them with hold keys on opacity.";

const NOSE: &str = "Realistic nose (skin ramp). No outline down the bridge.
1. Find three planes: bridge (light), side (shadow), underside (deep).
2. Nostrils in line color, soft on one side. Blush on the tip.
3. One highlight on the tip, a thinner one on the bridge.";

const HAIR: &str = "Realistic hair (material hair_...). Each lock that moves on its own layer.
1. Block the big masses in base, thinking of locks, not strands.
2. Clipped multiply layer: shadow where locks overlap and under the crown, deep in the gaps.
3. A broken highlight band following the curve of the head in light, then highlight dabs inside it.
4. Last, a few single strands with Hair Strand crossing the shape edge. Root thick, tip thin.";

pub const PARTS: &[(&str, &str)] = &[("skin", SKIN), ("eyes", EYES), ("mouth", MOUTH), ("nose", NOSE), ("hair", HAIR)];

pub fn guide(part: &str) -> Option<&'static str> {
    PARTS.iter().find(|(n, _)| *n == part).map(|(_, t)| *t)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_ramp_parses_and_skin_goes_dark_to_light() {
        for (name, steps) in RAMPS {
            assert_eq!(ramp(name).map(|r| r.len()), Some(steps.len()), "{name}");
        }
        let skin = ramp("skin_tan").unwrap();
        let value = |role: &str| skin.iter().find(|(r, _)| *r == role).unwrap().1.to_hsv().2;
        assert!(value("line") < value("deep") && value("deep") < value("shadow"));
        assert!(value("shadow") < value("base") && value("base") < value("highlight"));
    }

    #[test]
    fn a_ramp_from_any_color_shifts_cool_down_and_warm_up() {
        let base = Rgba::from_hex("#c83232").unwrap();
        let r = ramp_from(base);
        let get = |role: &str| r.iter().find(|(n, _)| *n == role).unwrap().1.to_hsv();
        assert!(get("shadow").2 < get("base").2 && get("light").2 > get("base").2);
        // Red cools towards purple in shadow and warms towards orange in light.
        assert!(get("shadow").0 > 300.0, "{:?}", get("shadow"));
        assert!(get("light").0 > 0.0 && get("light").0 < 30.0, "{:?}", get("light"));
        assert!(PARTS.iter().all(|(n, _)| guide(n).is_some()));
    }
}
