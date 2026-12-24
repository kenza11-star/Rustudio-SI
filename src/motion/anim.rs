//! Reading animated values back (for the layout view and the editor) and the Motion X
//! animation presets. A preset is nothing but ordinary keyframes written into the
//! scene, so the file stays editable and AbsentMotion shows them as normal keyframes.

use serde_json::{json, Value as J};

use super::scene::{check_easing, f6, parse_floats, Kind, Scene, TRANSFORMS};
use super::xml::Node;

pub const PRESETS: [&str; 14] = ["beat", "slow_zoom", "fade_in", "fade_out", "slide_in", "slide_out", "zoom_in", "zoom_out", "pop", "spin", "pulse", "shake", "float", "blink"];

const EASE_OUT: &str = "cubicBezier 0.22 1 0.36 1";
const EASE_IN: &str = "cubicBezier 0.64 0 0.78 0";
const OVERSHOOT: &str = "cubicBezier 0.34 1.56 0.64 1";

/// Progress `u` (0..1) through an easing string. `cubicBezier` and `step` are evaluated
/// exactly; the other easings are shown as linear in the layout view.
pub fn ease(e: Option<&str>, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    if u == 0.0 || u == 1.0 {
        return u;
    }
    let Some(e) = e else { return u };
    let w: Vec<&str> = e.split_whitespace().filter(|x| !matches!(*x, "reverse" | "local")).collect();
    match w.first().copied() {
        Some("cubicBezier") if w.len() == 5 => {
            let p: Vec<f64> = w[1..].iter().filter_map(|x| x.parse().ok()).collect();
            if p.len() != 4 {
                return u;
            }
            let bez = |a: f64, b: f64, t: f64| 3.0 * a * t * (1.0 - t).powi(2) + 3.0 * b * t * t * (1.0 - t) + t.powi(3);
            let (mut lo, mut hi) = (0.0, 1.0);
            for _ in 0..40 {
                let mid = (lo + hi) / 2.0;
                if bez(p[0], p[2], mid) < u {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            bez(p[1], p[3], (lo + hi) / 2.0)
        }
        Some("step") => {
            if u >= 1.0 {
                1.0
            } else {
                0.0
            }
        }
        _ => u,
    }
}

struct Key {
    t: f64,
    v: Vec<f64>,
    e: Option<String>,
}

fn keys(h: &Node, kind: Kind) -> Vec<Key> {
    let _ = kind;
    h.children
        .iter()
        .filter(|c| c.name == "kf")
        .map(|k| Key { t: k.get("t").and_then(|t| t.parse().ok()).unwrap_or(0.0), v: parse_floats(k.get("v").unwrap_or("")), e: k.get("e").map(String::from) })
        .collect()
}

/// The numeric value of a property holder at `t` seconds from the layer start.
pub fn value_at(h: &Node, kind: Kind, t: f64) -> Option<Vec<f64>> {
    let ks = keys(h, kind);
    if ks.is_empty() {
        return h.get("value").map(parse_floats).filter(|v| !v.is_empty());
    }
    if t <= ks[0].t {
        return Some(ks[0].v.clone());
    }
    for w in ks.windows(2) {
        if t <= w[1].t {
            let span = (w[1].t - w[0].t).max(1e-9);
            let u = ease(w[0].e.as_deref(), (t - w[0].t) / span);
            return Some(w[0].v.iter().zip(&w[1].v).map(|(a, b)| a + (b - a) * u).collect());
        }
    }
    ks.last().map(|k| k.v.clone())
}

pub fn transform_at(layer: &Node, name: &str, t: f64) -> Option<Vec<f64>> {
    let kind = TRANSFORMS.iter().find(|(n, _)| *n == name).map(|(_, k)| *k)?;
    value_at(layer.child("transform")?.child(name)?, kind, t)
}

/// Options for a preset (all optional).
pub struct Opts<'a> {
    pub duration_ms: i64,
    pub delay_ms: i64,
    pub direction: &'a str,
    pub distance: Option<f64>,
    pub amount: Option<f64>,
    pub count: usize,
    pub replace: bool,
    pub bpm: f64,
}

impl<'a> Opts<'a> {
    pub fn from_json(a: &'a J) -> Opts<'a> {
        Opts {
            duration_ms: a.get("duration").and_then(J::as_i64).unwrap_or(500),
            delay_ms: a.get("delay").and_then(J::as_i64).unwrap_or(0),
            direction: a.get("direction").and_then(J::as_str).unwrap_or("left"),
            distance: a.get("distance").and_then(J::as_f64),
            amount: a.get("amount").and_then(J::as_f64),
            count: a.get("count").and_then(J::as_u64).unwrap_or(0) as usize,
            replace: a.get("replace").and_then(J::as_bool).unwrap_or(false),
            bpm: a.get("bpm").and_then(J::as_f64).unwrap_or(120.0),
        }
    }
}

fn base(scene: &Scene, ci: usize, prop: &str, default: Vec<f64>) -> Result<Vec<f64>, String> {
    let v = scene.get_property(ci, prop)?;
    if v["animated"] == true {
        return Err(format!("{prop} already has keyframes. Pass \"replace\": true to overwrite them, or clear them first."));
    }
    Ok(v["value"].as_array().map(|a| a.iter().filter_map(J::as_f64).collect::<Vec<_>>()).filter(|a| !a.is_empty()).unwrap_or(default))
}

fn key(scene: &mut Scene, ci: usize, prop: &str, t: f64, v: &[f64], e: Option<&str>) -> Result<(), String> {
    let value = if v.len() == 1 { json!(v[0]) } else { json!(v) };
    scene.set_property(ci, prop, &value, Some(t.max(0.0)), e)?;
    Ok(())
}

/// Writes a preset's keyframes. Returns a description of what was written.
pub fn apply(scene: &mut Scene, ci: usize, preset: &str, o: &Opts) -> Result<Vec<String>, String> {
    if !PRESETS.contains(&preset) {
        return Err(format!("Unknown preset \"{preset}\". Presets: {}.", PRESETS.join(", ")));
    }
    if o.duration_ms < 50 || o.delay_ms < 0 {
        return Err("duration is at least 50 ms and delay at least 0.".into());
    }
    let (s, e) = scene.layer_span(ci);
    let layer_s = (e - s) as f64 / 1000.0;
    let dur = o.duration_ms as f64 / 1000.0;
    let delay = o.delay_ms as f64 / 1000.0;
    let is_out = matches!(preset, "fade_out" | "slide_out" | "zoom_out");
    let (t0, t1) = if is_out { (layer_s - delay - dur, layer_s - delay) } else { (delay, delay + dur) };
    if t0 < -1e-6 || t1 > layer_s + 1e-6 {
        return Err(format!("The animation ({}..{} s) does not fit the layer (0..{} s). Shorten it or lengthen the layer.", f6(t0), f6(t1), f6(layer_s)));
    }
    if scene.layer(ci).name == "audio" {
        return Err("Audio layers have no transform to animate; use gain keyframes via motion_keys.".into());
    }
    let (w, h) = (scene.width() as f64, scene.height() as f64);
    let prop = match preset {
        "fade_in" | "fade_out" | "blink" => "opacity",
        "slide_in" | "slide_out" | "shake" | "float" => "location",
        "zoom_in" | "zoom_out" | "pop" | "pulse" | "beat" | "slow_zoom" => "scale",
        _ => "rotation",
    };
    if o.replace {
        scene.clear_keyframes(ci, prop, None)?;
    }
    let mut notes = Vec::new();
    match preset {
        "fade_in" | "fade_out" => {
            let b = base(scene, ci, "opacity", vec![1.0])?[0];
            let (a, z) = if preset == "fade_in" { (0.0, b) } else { (b, 0.0) };
            key(scene, ci, "opacity", t0, &[a], Some(if preset == "fade_in" { EASE_OUT } else { EASE_IN }))?;
            key(scene, ci, "opacity", t1, &[z], None)?;
        }
        "slide_in" | "slide_out" => {
            let b = base(scene, ci, "location", vec![w / 2.0, h / 2.0, 0.0])?;
            let (dx, dy) = match o.direction {
                "left" => (-1.0, 0.0),
                "right" => (1.0, 0.0),
                "up" => (0.0, -1.0),
                "down" => (0.0, 1.0),
                d => return Err(format!("direction is left, right, up or down, not \"{d}\".")),
            };
            let dist = o.distance.unwrap_or(if dx != 0.0 { w } else { h });
            let off = vec![b[0] + dx * dist, b[1] + dy * dist, *b.get(2).unwrap_or(&0.0)];
            let (a, z, easing) = if preset == "slide_in" { (off, b, EASE_OUT) } else { (b, off, EASE_IN) };
            key(scene, ci, "location", t0, &a, Some(easing))?;
            key(scene, ci, "location", t1, &z, None)?;
        }
        "zoom_in" | "zoom_out" => {
            let b = base(scene, ci, "scale", vec![1.0, 1.0])?;
            let zero = vec![0.0; b.len()];
            let (a, z, easing) = if preset == "zoom_in" { (zero, b, EASE_OUT) } else { (b, zero, EASE_IN) };
            key(scene, ci, "scale", t0, &a, Some(easing))?;
            key(scene, ci, "scale", t1, &z, None)?;
        }
        "pop" => {
            let b = base(scene, ci, "scale", vec![1.0, 1.0])?;
            let big: Vec<f64> = b.iter().map(|x| x * 1.15).collect();
            key(scene, ci, "scale", t0, &vec![0.0; b.len()], Some(OVERSHOOT))?;
            key(scene, ci, "scale", t0 + dur * 0.7, &big, Some(EASE_OUT))?;
            key(scene, ci, "scale", t1, &b, None)?;
        }
        "spin" => {
            let b = base(scene, ci, "rotation", vec![0.0])?[0];
            let turns = o.amount.unwrap_or(1.0);
            if !turns.is_finite() || turns.abs() > 100.0 {
                return Err("amount (turns) is -100..100.".into());
            }
            key(scene, ci, "rotation", t0, &[b], Some("linear"))?;
            key(scene, ci, "rotation", t1, &[b + 360.0 * turns], None)?;
        }
        "pulse" => {
            let b = base(scene, ci, "scale", vec![1.0, 1.0])?;
            let beats = o.count.max(1).min(200);
            let k = 1.0 + o.amount.unwrap_or(0.1);
            let step = dur / (beats as f64 * 2.0);
            for i in 0..=(beats * 2) {
                let f = if i % 2 == 1 { k } else { 1.0 };
                key(scene, ci, "scale", t0 + step * i as f64, &b.iter().map(|x| x * f).collect::<Vec<_>>(), Some("cubicBezier 0.42 0 0.58 1"))?;
            }
        }
        "shake" => {
            let b = base(scene, ci, "location", vec![w / 2.0, h / 2.0, 0.0])?;
            let amp = o.amount.unwrap_or(12.0);
            let n = ((dur * 16.0).round() as usize).clamp(2, 400);
            for i in 0..=n {
                let u = i as f64 / n as f64;
                let fade = if i == 0 || i == n { 0.0 } else { 1.0 - (2.0 * u - 1.0).abs() * 0.3 };
                let (dx, dy) = ((i as f64 * 2.399).sin() * amp * fade, (i as f64 * 1.713 + 1.0).cos() * amp * fade);
                key(scene, ci, "location", t0 + dur * u, &[b[0] + dx, b[1] + dy, *b.get(2).unwrap_or(&0.0)], Some("linear"))?;
            }
        }
        "float" => {
            let b = base(scene, ci, "location", vec![w / 2.0, h / 2.0, 0.0])?;
            let amp = o.amount.unwrap_or(20.0);
            let cycles = o.count.max(1).min(100);
            let n = cycles * 8;
            for i in 0..=n {
                let u = i as f64 / n as f64;
                let dy = (u * cycles as f64 * std::f64::consts::TAU).sin() * amp;
                key(scene, ci, "location", t0 + dur * u, &[b[0], b[1] + dy, *b.get(2).unwrap_or(&0.0)], Some("linear"))?;
            }
        }
        "blink" => {
            let b = base(scene, ci, "opacity", vec![1.0])?[0];
            let blinks = o.count.max(1).min(200);
            let step = dur / (blinks as f64 * 2.0);
            for i in 0..=(blinks * 2) {
                key(scene, ci, "opacity", t0 + step * i as f64, &[if i % 2 == 1 { 0.0 } else { b }], Some("step 0.25 0"))?;
            }
        }
        "beat" => {
            if !(30.0..=300.0).contains(&o.bpm) {
                return Err("bpm is 30..300.".into());
            }
            let b = base(scene, ci, "scale", vec![1.0, 1.0])?;
            let big: Vec<f64> = b.iter().map(|x| x * (1.0 + o.amount.unwrap_or(0.15))).collect();
            let step = 60.0 / o.bpm;
            let mut t = delay;
            while t + step * 0.6 <= layer_s && t - delay < step * 400.0 {
                key(scene, ci, "scale", t, &big, Some(EASE_OUT))?;
                key(scene, ci, "scale", t + step * 0.6, &b, Some("linear"))?;
                if t + step <= layer_s {
                    key(scene, ci, "scale", t + step - 0.02, &b, Some("linear"))?;
                }
                t += step;
            }
        }
        "slow_zoom" => {
            let b = base(scene, ci, "scale", vec![1.0, 1.0])?;
            let big: Vec<f64> = b.iter().map(|x| x * (1.0 + o.amount.unwrap_or(0.12))).collect();
            key(scene, ci, "scale", delay, &b, Some("linear"))?;
            key(scene, ci, "scale", layer_s, &big, None)?;
        }
        _ => unreachable!(),
    }
    notes.push(format!("{preset} on {prop}: {} s to {} s from the layer start", f6(t0), f6(t1)));
    let _ = check_easing;
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::motion::scene::MediaInfo;

    fn scene_with_layer() -> (Scene, usize) {
        let mut s = Scene::new("t", 1000, 500, 30, 4000, "#000000").unwrap();
        let none = |_: &str| -> Option<MediaInfo> { None };
        let ci = s.add_layer(&json!({"type": "shape", "shape": "Circle", "x": 300, "y": 200, "start": 0, "end": 3000, "fill": "#ff0000"}), &none).unwrap();
        (s, ci)
    }

    fn at(s: &Scene, ci: usize, prop: &str, t: f64) -> Vec<f64> {
        transform_at(s.layer(ci), prop, t).unwrap()
    }

    #[test]
    fn easing_is_exact_for_bezier_and_step_and_linear_otherwise() {
        assert!((ease(None, 0.3) - 0.3).abs() < 1e-9);
        assert!((ease(Some("cubicBezier 0 0 1 1"), 0.3) - 0.3).abs() < 1e-3);
        assert!(ease(Some("cubicBezier 0.22 1 0.36 1"), 0.2) > 0.5, "ease-out is front loaded");
        assert_eq!(ease(Some("step 0.25 0"), 0.99), 0.0);
        assert_eq!(ease(Some("step 0.25 0"), 1.0), 1.0);
        assert_eq!(ease(Some("cubicBezier 0.34 1.56 0.64 1"), 1.0), 1.0);
        assert!((ease(Some("bounce 0.3 0.8"), 0.5) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn fade_in_and_out_hit_their_end_values_at_the_right_times() {
        let (mut s, ci) = scene_with_layer();
        let o = json!({"duration": 500, "delay": 100});
        apply(&mut s, ci, "fade_in", &Opts::from_json(&o)).unwrap();
        assert_eq!(at(&s, ci, "opacity", 0.0), [0.0]);
        assert_eq!(at(&s, ci, "opacity", 0.1), [0.0]);
        assert!((at(&s, ci, "opacity", 0.6)[0] - 1.0).abs() < 1e-9);
        let (mut s2, c2) = scene_with_layer();
        apply(&mut s2, c2, "fade_out", &Opts::from_json(&json!({"duration": 400}))).unwrap();
        assert!((at(&s2, c2, "opacity", 2.6)[0] - 1.0).abs() < 1e-9);
        assert!(at(&s2, c2, "opacity", 3.0)[0].abs() < 1e-9, "the last second of a 3 s layer");
        let e = apply(&mut s2, c2, "fade_out", &Opts::from_json(&json!({"duration": 400}))).unwrap_err();
        assert!(e.contains("already has keyframes"), "{e}");
        assert!(apply(&mut s2, c2, "fade_out", &Opts::from_json(&json!({"duration": 400, "replace": true}))).is_ok());
    }

    #[test]
    fn slides_end_where_the_layer_sits_and_start_off_screen() {
        let (mut s, ci) = scene_with_layer();
        apply(&mut s, ci, "slide_in", &Opts::from_json(&json!({"direction": "left", "duration": 600}))).unwrap();
        assert_eq!(at(&s, ci, "location", 0.0), [300.0 - 1000.0, 200.0, 0.0]);
        assert_eq!(at(&s, ci, "location", 0.6), [300.0, 200.0, 0.0]);
        let (mut s2, c2) = scene_with_layer();
        apply(&mut s2, c2, "slide_out", &Opts::from_json(&json!({"direction": "down", "duration": 500, "distance": 700}))).unwrap();
        assert_eq!(at(&s2, c2, "location", 2.5), [300.0, 200.0, 0.0]);
        assert_eq!(at(&s2, c2, "location", 3.0), [300.0, 900.0, 0.0]);
        assert!(apply(&mut s2, c2, "slide_in", &Opts::from_json(&json!({"direction": "sideways", "replace": true}))).unwrap_err().contains("direction"));
    }

    #[test]
    fn pop_spin_pulse_shake_float_and_blink_write_real_keyframes() {
        for (preset, o, prop, n_min) in [
            ("pop", json!({"duration": 600}), "scale", 3),
            ("spin", json!({"duration": 1000, "amount": 2}), "rotation", 2),
            ("pulse", json!({"duration": 1000, "count": 3}), "scale", 7),
            ("shake", json!({"duration": 500}), "location", 8),
            ("float", json!({"duration": 2000, "count": 2}), "location", 16),
            ("blink", json!({"duration": 800, "count": 2}), "opacity", 5),
            ("zoom_in", json!({}), "scale", 2),
            ("zoom_out", json!({}), "scale", 2),
            ("beat", json!({"bpm": 128}), "scale", 12),
            ("slow_zoom", json!({}), "scale", 2),
        ] {
            let (mut s, ci) = scene_with_layer();
            apply(&mut s, ci, preset, &Opts::from_json(&o)).unwrap_or_else(|e| panic!("{preset}: {e}"));
            let v = s.get_property(ci, prop).unwrap();
            assert_eq!(v["animated"], true, "{preset}");
            assert!(v["keyframes"].as_array().unwrap().len() >= n_min, "{preset}: {v}");
            let xml = s.to_xml();
            assert_eq!(Scene::from_xml(&xml).unwrap().to_xml(), xml, "{preset} survives a save and reload");
        }
        let (mut s, ci) = scene_with_layer();
        apply(&mut s, ci, "spin", &Opts::from_json(&json!({"duration": 1000, "amount": 2}))).unwrap();
        assert_eq!(at(&s, ci, "rotation", 1.0), [720.0]);
        assert!((at(&s, ci, "rotation", 0.5)[0] - 360.0).abs() < 1e-6);
    }

    #[test]
    fn an_animation_that_does_not_fit_the_layer_is_refused() {
        let (mut s, ci) = scene_with_layer();
        let e = apply(&mut s, ci, "fade_in", &Opts::from_json(&json!({"duration": 5000}))).unwrap_err();
        assert!(e.contains("does not fit"), "{e}");
        assert!(apply(&mut s, ci, "wobble", &Opts::from_json(&json!({}))).unwrap_err().contains("Presets:"));
        assert!(apply(&mut s, ci, "fade_in", &Opts::from_json(&json!({"duration": 10}))).unwrap_err().contains("at least 50"));
    }
}
