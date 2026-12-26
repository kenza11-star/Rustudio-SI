//! Motion X pictures drawn by Concat's GPU compositor (AGPL-3.0-or-later,
//! https://github.com/jub0t/Concat). Image layers only; a trial switch on the screen.

use std::sync::Arc;

use concat_core::{Clip, arena::Arena, frame::Frame, timeline::{MediaRef, Transform}};
use concat_render::{Compositor, FramePlan, PlannedLayer, WgpuCompositor};

use super::anim::{transform_at, value_at};
use super::scene::{Kind, Scene};
use super::view;

/// True when something is visible at `t_ms` and all of it is pictures.
pub fn can_draw(scene: &Scene, t_ms: i64) -> bool {
    let mut any = false;
    for ci in scene.layer_indices() {
        let layer = scene.layer(ci);
        let (a, b) = scene.layer_span(ci);
        if t_ms < a || t_ms > b || layer.get("hidden") == Some("true") || layer.name == "audio" {
            continue;
        }
        if layer.get("fillImage").is_none() {
            return false;
        }
        any = true;
    }
    any
}

/// The frame at `t_ms`, `w` x `h`, composited on the GPU. None when a plan cannot be made.
pub fn render(gpu: &mut WgpuCompositor, scene: &Scene, t_ms: i64, w: u32, h: u32, base: &std::path::Path) -> Option<Frame> {
    let k = f64::from(w) / scene.width() as f64;
    // Ids only come from an arena; the compositor just needs one to label the layer.
    let clip = Arena::new().insert(Clip::new(MediaRef::new("motion-x"), concat_core::time::Rational::ZERO, concat_core::time::Rational::ONE));
    let mut layers = Vec::new();
    for ci in scene.layer_indices() {
        let layer = scene.layer(ci);
        let (a, b) = scene.layer_span(ci);
        if t_ms < a || t_ms > b || layer.get("hidden") == Some("true") {
            continue;
        }
        let Some(pic) = layer.get("fillImage").and_then(|u| view::picture(&base.join(u))) else { continue };
        let t = (t_ms - a) as f64 / 1000.0;
        let pic = super::fx::apply(layer, pic, t);
        let at = |n: &str, d: [f64; 2]| transform_at(layer, n, t).map(|v| [v[0], *v.get(1).unwrap_or(&v[0])]).unwrap_or(d);
        let loc = at("location", [scene.width() as f64 / 2.0, scene.height() as f64 / 2.0]);
        let scale = at("scale", [1.0, 1.0]);
        let half = layer.children.iter().find(|c| c.get("name") == Some("size")).and_then(|p| value_at(p, Kind::Vec2, t)).unwrap_or_else(|| vec![pic.0 as f64 / 2.0, pic.1 as f64 / 2.0]);
        let (sw, sh) = (pic.0 as f64, pic.1 as f64);
        let fit = (f64::from(w) / sw).min(f64::from(h) / sh);
        let frame = Frame::from_rgba(pic.0 as u32, pic.1 as u32, pic.2.clone())?;
        let mut planned = PlannedLayer::picture(clip, Arc::new(frame));
        planned.transform = Transform {
            scale: 1.0,
            offset_x: (loc[0] * k - f64::from(w) / 2.0) / f64::from(w),
            offset_y: (loc[1] * k - f64::from(h) / 2.0) / f64::from(h),
            rotation: at("rotation", [0.0, 0.0])[0],
            stretch_x: 2.0 * half[0] * scale[0].abs() * k / (sw * fit),
            stretch_y: 2.0 * half.get(1)? * scale[1].abs() * k / (sh * fit),
        };
        planned.opacity = at("opacity", [1.0, 1.0])[0].clamp(0.0, 1.0) as f32;
        layers.push(planned);
    }
    let plan = FramePlan { time: concat_core::time::Rational::ZERO, width: w, height: h, canvas: [0, 0, 0, 255], layers, treatments: Vec::new(), output: Default::default() };
    Some(gpu.render(&plan))
}
