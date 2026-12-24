//! Pictures of the project for the agent and the screen: a timeline chart and a layout
//! sketch. Neither is a render of the video: effects, fonts and rotation are not drawn.

use super::anim::{transform_at, value_at};
use super::scene::{parse_floats, Kind, Scene};
use super::xml::Node;
use crate::drawing::doc::IRect;
use crate::drawing::viewfx::draw_text;

pub struct Image {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
}

impl Image {
    fn new(w: usize, h: usize, c: [u8; 3]) -> Image {
        let mut rgba = vec![255u8; w * h * 4];
        for p in rgba.chunks_exact_mut(4) {
            p[..3].copy_from_slice(&c);
        }
        Image { w, h, rgba }
    }

    fn px(&mut self, x: i64, y: i64, c: [u8; 3], a: f64) {
        if x < 0 || y < 0 || x >= self.w as i64 || y >= self.h as i64 || a <= 0.0 {
            return;
        }
        let i = (y as usize * self.w + x as usize) * 4;
        let a = a.min(1.0);
        for k in 0..3 {
            self.rgba[i + k] = (self.rgba[i + k] as f64 * (1.0 - a) + c[k] as f64 * a).round() as u8;
        }
    }

    fn rect(&mut self, r: IRect, c: [u8; 3], a: f64) {
        for y in r.y0.max(0)..r.y1.min(self.h as i32) {
            for x in r.x0.max(0)..r.x1.min(self.w as i32) {
                self.px(x as i64, y as i64, c, a);
            }
        }
    }

    fn outline(&mut self, r: IRect, c: [u8; 3]) {
        for x in r.x0..r.x1 {
            self.px(x as i64, r.y0 as i64, c, 1.0);
            self.px(x as i64, r.y1 as i64 - 1, c, 1.0);
        }
        for y in r.y0..r.y1 {
            self.px(r.x0 as i64, y as i64, c, 1.0);
            self.px(r.x1 as i64 - 1, y as i64, c, 1.0);
        }
    }

    fn ellipse(&mut self, cx: f64, cy: f64, rx: f64, ry: f64, c: [u8; 3], a: f64) {
        if rx <= 0.0 || ry <= 0.0 {
            return;
        }
        let (y0, y1) = (((cy - ry).floor() as i64).max(0), ((cy + ry).ceil() as i64).min(self.h as i64));
        let (x0, x1) = (((cx - rx).floor() as i64).max(0), ((cx + rx).ceil() as i64).min(self.w as i64));
        for y in y0..y1 {
            for x in x0..x1 {
                let dx = (x as f64 + 0.5 - cx) / rx;
                let dy = (y as f64 + 0.5 - cy) / ry;
                if dx * dx + dy * dy <= 1.0 {
                    self.px(x, y, c, a);
                }
            }
        }
    }
}

pub type Picture = std::rc::Rc<(usize, usize, Vec<u8>)>;

/// The decoded picture at `path` (at most 1280 px), kept for the next frames.
pub fn picture(path: &std::path::Path) -> Option<Picture> {
    thread_local!(static CACHE: std::cell::RefCell<Vec<(std::path::PathBuf, Picture)>> = Default::default());
    if let Some(p) = CACHE.with(|c| c.borrow().iter().find(|(k, _)| k == path).map(|(_, p)| p.clone())) {
        return Some(p);
    }
    let bytes = std::fs::read(path).ok()?;
    let (w, h, px) = crate::drawing::io::decode_image(&bytes).ok()?;
    let k = (1280.0 / w.max(h) as f64).min(1.0);
    let (nw, nh) = (((w as f64 * k) as usize).max(1), ((h as f64 * k) as usize).max(1));
    let mut out = Vec::with_capacity(nw * nh * 4);
    for y in 0..nh {
        for x in 0..nw {
            let i = (y * h / nh * w + x * w / nw) * 4;
            out.extend_from_slice(&px[i..i + 4]);
        }
    }
    let p: Picture = std::rc::Rc::new((nw, nh, out));
    CACHE.with(|c| {
        let mut c = c.borrow_mut();
        if c.len() >= 12 {
            c.remove(0);
        }
        c.push((path.to_path_buf(), p.clone()));
    });
    Some(p)
}

impl Image {
    /// Draws `pic` centered at (cx, cy) with half size (hw, hh), turned `degrees`.
    fn picture(&mut self, pic: &Picture, cx: f64, cy: f64, hw: f64, hh: f64, degrees: f64, opacity: f64) {
        if hw <= 0.0 || hh <= 0.0 {
            return;
        }
        let (sin, cos) = degrees.to_radians().sin_cos();
        let r = hw.hypot(hh);
        let (pw, ph, px) = (pic.0, pic.1, &pic.2);
        for y in ((cy - r).floor() as i64).max(0)..((cy + r).ceil() as i64).min(self.h as i64) {
            for x in ((cx - r).floor() as i64).max(0)..((cx + r).ceil() as i64).min(self.w as i64) {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                let u = (dx * cos + dy * sin) / (2.0 * hw) + 0.5;
                let v = (dy * cos - dx * sin) / (2.0 * hh) + 0.5;
                if !(0.0..1.0).contains(&u) || !(0.0..1.0).contains(&v) {
                    continue;
                }
                let i = ((v * ph as f64) as usize * pw + (u * pw as f64) as usize) * 4;
                self.px(x, y, [px[i], px[i + 1], px[i + 2]], opacity * px[i + 3] as f64 / 255.0);
            }
        }
    }
}

pub fn type_color(layer: &Node) -> [u8; 3] {
    match layer.name.as_str() {
        "shape" if layer.get("fillVideo").is_some() => [86, 130, 224],
        "shape" if layer.get("fillImage").is_some() => [78, 170, 150],
        "shape" => [150, 110, 220],
        "text" => [224, 160, 60],
        "audio" => [90, 180, 90],
        "camera" => [200, 90, 90],
        "light" => [210, 200, 90],
        _ => [130, 130, 140],
    }
}

/// Every distinct keyframe time of a layer, in scene milliseconds.
pub fn key_times(scene: &Scene, ci: usize) -> Vec<i64> {
    fn walk(n: &Node, out: &mut Vec<f64>) {
        if n.name == "kf" {
            if let Some(t) = n.get("t").and_then(|t| t.parse::<f64>().ok()) {
                out.push(t);
            }
        }
        for c in &n.children {
            walk(c, out);
        }
    }
    let mut t = Vec::new();
    walk(scene.layer(ci), &mut t);
    let start = scene.layer_span(ci).0;
    let mut v: Vec<i64> = t.into_iter().map(|t| start + (t * 1000.0).round() as i64).collect();
    v.sort_unstable();
    v.dedup();
    v
}

pub const ROW_H: usize = 24;
pub const LEFT: usize = 36;
const MAX_ROWS: usize = 40;

/// Layers as bars (top row = last layer), keyframes as white ticks, the playhead in red.
/// Numbers: layer index on the left, seconds along the top.
pub fn timeline(scene: &Scene, t_ms: i64, width: usize) -> Image {
    let w = width.clamp(320, 1600);
    let layers = scene.layer_indices();
    let rows = layers.len().min(MAX_ROWS);
    let h = 28 + rows.max(1) * ROW_H + 4;
    let mut img = Image::new(w, h, [24, 25, 30]);
    let total = scene.total_ms().max(1);
    let x_of = |ms: i64| LEFT as i64 + (ms.clamp(0, total) as i128 * (w - LEFT - 4) as i128 / total as i128) as i64;
    let step_s = [1i64, 2, 5, 10, 30, 60, 120, 300, 600].into_iter().find(|s| total / (s * 1000) <= 12).unwrap_or(1800);
    let mut s = 0;
    while s * 1000 <= total {
        let x = x_of(s * 1000);
        img.rect(IRect::new(x as i32, 16, x as i32 + 1, h as i32), [58, 60, 70], 1.0);
        draw_text(&mut img.rgba, w, h, x as i32 - 2, 2, &s.to_string(), 2);
        s += step_s;
    }
    // Top row is the layer drawn last (on top).
    for (row, ci) in layers.iter().enumerate().rev().take(MAX_ROWS).enumerate().map(|(r, (i, c))| (r, (i, *c))) {
        let (index, ci) = ci;
        let y = 28 + row * ROW_H;
        draw_text(&mut img.rgba, w, h, 2, y as i32 + 6, &index.to_string(), 2);
        let (a, b) = scene.layer_span(ci);
        let c = type_color(scene.layer(ci));
        let hidden = scene.layer(ci).get("hidden") == Some("true");
        img.rect(IRect::new(x_of(a) as i32, y as i32 + 3, (x_of(b) as i32).max(x_of(a) as i32 + 2), y as i32 + ROW_H as i32 - 3), c, if hidden { 0.35 } else { 0.9 });
        for t in key_times(scene, ci) {
            let x = x_of(t);
            img.rect(IRect::new(x as i32 - 1, y as i32 + 7, x as i32 + 2, y as i32 + 17), [255, 255, 255], 1.0);
        }
    }
    for t in scene.bookmarks() {
        let x = x_of(t) as i32;
        img.rect(IRect::new(x - 2, 16, x + 3, 24), [240, 200, 60], 1.0);
    }
    let x = x_of(t_ms) as i32;
    img.rect(IRect::new(x, 16, x + 2, h as i32), [240, 80, 70], 1.0);
    img
}

fn color_of(layer: &Node, t: f64) -> ([u8; 3], f64) {
    let v = layer.child("fillColor");
    let s = v
        .and_then(|h| h.children.iter().filter(|c| c.name == "kf").take_while(|k| k.get("t").and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) <= t).last().and_then(|k| k.get("v")).or_else(|| h.get("value")).or_else(|| h.children.first().and_then(|k| k.get("v"))))
        .unwrap_or("#ffffffff");
    let hex = s.trim_start_matches('#');
    let byte = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("ff"), 16).unwrap_or(255);
    if hex.len() == 8 {
        ([byte(2), byte(4), byte(6)], byte(0) as f64 / 255.0)
    } else {
        ([byte(0), byte(2), byte(4)], 1.0)
    }
}

/// A sketch of where the layers are at `t_ms`: boxes and ellipses at their positions,
/// scales and opacities. No effects, rotation, fonts or media pixels.
pub fn layout(scene: &Scene, t_ms: i64, max_size: usize, base: &std::path::Path) -> Image {
    let (sw, sh) = (scene.width() as f64, scene.height() as f64);
    let k = (max_size.clamp(64, 1600) as f64 / sw.max(sh)).min(1.0);
    let (w, h) = (((sw * k).round() as usize).max(8), ((sh * k).round() as usize).max(8));
    let bg = scene.root.get("bgcolor").unwrap_or("#ff000000").trim_start_matches('#').to_string();
    let byte = |i: usize| u8::from_str_radix(bg.get(i..i + 2).unwrap_or("00"), 16).unwrap_or(0);
    let mut img = Image::new(w, h, if bg.len() == 8 { [byte(2), byte(4), byte(6)] } else { [0, 0, 0] });
    for (index, ci) in scene.layer_indices().into_iter().enumerate() {
        let layer = scene.layer(ci);
        let (a, b) = scene.layer_span(ci);
        if t_ms < a || t_ms > b || layer.get("hidden") == Some("true") || layer.name == "audio" {
            continue;
        }
        let t = (t_ms - a) as f64 / 1000.0;
        let loc = transform_at(layer, "location", t).unwrap_or_else(|| vec![sw / 2.0, sh / 2.0, 0.0]);
        let scale = transform_at(layer, "scale", t).unwrap_or_else(|| vec![1.0, 1.0]);
        let opacity = transform_at(layer, "opacity", t).map(|v| v[0]).unwrap_or(1.0).clamp(0.0, 1.0);
        let (cx, cy) = (loc.first().copied().unwrap_or(0.0) * k, loc.get(1).copied().unwrap_or(0.0) * k);
        let size = layer
            .children
            .iter()
            .find(|c| c.name == "property" && c.get("name") == Some("size"))
            .and_then(|p| value_at(p, Kind::Vec2, t))
            .unwrap_or_else(|| match layer.name.as_str() {
                "text" => {
                    let font = layer.get("size").map(parse_floats).and_then(|v| v.first().copied()).unwrap_or(30.0);
                    let text = layer.child("content").map(|c| c.text.as_str()).unwrap_or("");
                    let lines = text.lines().count().max(1) as f64;
                    let longest = text.lines().map(|l| l.chars().count()).max().unwrap_or(1) as f64;
                    // Font sizes are in AbsentMotion units; this box is only a rough guide.
                    vec![(longest * font * 1.2).min(sw) / 2.0, lines * font * 1.3]
                }
                _ => vec![60.0, 60.0],
            });
        let (hw, hh) = (size.first().copied().unwrap_or(60.0) * scale.first().copied().unwrap_or(1.0).abs() * k, size.get(1).copied().unwrap_or(60.0) * scale.get(1).copied().unwrap_or(1.0).abs() * k);
        let r = IRect::new((cx - hw).round() as i32, (cy - hh).round() as i32, (cx + hw).round() as i32, (cy + hh).round() as i32);
        if let Some(mut pic) = layer.get("fillImage").and_then(|u| picture(&base.join(u))) {
            pic = super::fx::apply(layer, pic, t);
            let angle = transform_at(layer, "rotation", t).map(|v| v[0]).unwrap_or(0.0);
            img.picture(&pic, cx, cy, hw, hh, angle, opacity);
            continue;
        }
        match layer.name.as_str() {
            "shape" if layer.get("fillType") == Some("media") => {
                img.rect(r, type_color(layer), 0.45 * opacity);
                img.outline(r, type_color(layer));
                for i in 0..200 {
                    let u = i as f64 / 199.0;
                    img.px((r.x0 as f64 + (r.x1 - r.x0) as f64 * u) as i64, (r.y0 as f64 + (r.y1 - r.y0) as f64 * u) as i64, type_color(layer), opacity);
                }
            }
            "shape" => {
                let (c, ca) = color_of(layer, t);
                if matches!(layer.get("s"), Some(".circle") | Some(".pie") | Some(".arc")) {
                    img.ellipse(cx, cy, hw, hh, c, ca * opacity);
                } else {
                    img.rect(r, c, ca * opacity);
                }
            }
            "text" => {
                let (c, ca) = color_of(layer, t);
                img.rect(r, c, 0.35 * ca * opacity);
                img.outline(r, c);
            }
            _ => {
                for d in -6i64..=6 {
                    img.px(cx as i64 + d, cy as i64, type_color(layer), 1.0);
                    img.px(cx as i64, cy as i64 + d, type_color(layer), 1.0);
                }
            }
        }
        draw_text(&mut img.rgba, w, h, r.x0.max(0), r.y0.max(0), &index.to_string(), 2);
    }
    img
}
