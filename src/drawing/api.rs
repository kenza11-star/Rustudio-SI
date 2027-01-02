//! The MCP surface of Drawing Studio: tools named `draw_*`.
//!
//! `call` runs one tool against a `Studio` and returns MCP content items
//! (text, and an image for `draw_view`). Every tool that changes the picture
//! is one undo step, however many strokes or shapes it draws. The tool
//! catalog (names, descriptions, schemas) is in src/mcp/tools.rs.

use serde_json::{json, Value as J};

use super::palette;
use super::blend::Blend;
use super::brush::{self, Brush, Kind, SPoint, Tip};
use super::color::Rgba;
use super::doc::{CompositeOpts, Drawing, IRect, Selection, Symmetry};
use super::fill::{self, BucketOpts, GradientKind};
use super::hand::{self, Hand};
use super::filters::{self, Filter, FILTER_NAMES};
use super::io::{self, Fit, Format};
use super::raster;
use super::reference::{self, Reference};
use super::anim::{Ease, Fx, FxKind, Pose, Renderer, CAMERA, GRID, MAX_FRAMES};
use super::cut;
use super::lettering;
use super::gif;
use super::mp4;
use super::select::{self, Mode};
use super::transform::{self, Affine};
use super::{access, b64, viewfx, Clip, Studio};

type R<T> = Result<T, String>;

const MAX_STROKES: usize = 500;
const MAX_POINTS: usize = 100_000;
const MAX_SHAPES: usize = 500;

pub const TOOL_NAMES: [&str; 15] = [
    "draw_anim",
    "draw_info",
    "draw_view",
    "draw_canvas",
    "draw_layer",
    "draw_brush",
    "draw_color",
    "draw_stroke",
    "draw_shape",
    "draw_fill",
    "draw_select",
    "draw_filter",
    "draw_transform",
    "draw_edit",
    "draw_symmetry",
];

pub fn call(st: &mut Studio, tool: &str, a: &J) -> R<Vec<J>> {
    if TOOL_NAMES.contains(&tool) {
        st.ensure_loaded();
    }
    let reads = matches!(tool, "draw_info" | "draw_view");
    if !reads {
        st.replay.sync(&st.doc, st.doc_epoch);
        st.doc.begin_group();
    }
    let r = dispatch(st, tool, a);
    if !reads {
        st.doc.end_group();
        st.replay.sync(&st.doc, st.doc_epoch);
    }
    r
}

fn dispatch(st: &mut Studio, tool: &str, a: &J) -> R<Vec<J>> {
    match tool {
        "draw_info" => info(st, a),
        "draw_anim" => anim_tool(st, a),
        "draw_view" => view(st, a),
        "draw_canvas" => canvas(st, a),
        "draw_layer" => layer(st, a),
        "draw_brush" => brush_tool(st, a),
        "draw_color" => color_tool(st, a),
        "draw_stroke" => stroke(st, a),
        "draw_shape" => shape(st, a),
        "draw_fill" => fill_tool(st, a),
        "draw_select" => select_tool(st, a),
        "draw_filter" => filter_tool(st, a),
        "draw_transform" => transform_tool(st, a),
        "draw_edit" => edit_tool(st, a),
        "draw_symmetry" => symmetry_tool(st, a),
        other => Err(format!("Unknown drawing tool {other}.")),
    }
}

// ── Argument helpers ─────────────────────────────────────────────────────────

fn num(a: &J, k: &str) -> Option<f32> {
    a.get(k).and_then(J::as_f64).map(|v| v as f32)
}

fn int(a: &J, k: &str) -> Option<i64> {
    a.get(k).and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|f| f.round() as i64)))
}

fn string<'a>(a: &'a J, k: &str) -> Option<&'a str> {
    a.get(k).and_then(J::as_str)
}

fn boolean(a: &J, k: &str) -> Option<bool> {
    a.get(k).and_then(J::as_bool)
}

fn need_num(a: &J, k: &str) -> R<f32> {
    num(a, k).ok_or_else(|| format!("\"{k}\" (a number) is required."))
}

fn xy(v: &J) -> R<(f32, f32)> {
    if let Some(arr) = v.as_array() {
        if arr.len() >= 2 {
            if let (Some(x), Some(y)) = (arr[0].as_f64(), arr[1].as_f64()) {
                return Ok((x as f32, y as f32));
            }
        }
    }
    if let (Some(x), Some(y)) = (v.get("x").and_then(J::as_f64), v.get("y").and_then(J::as_f64)) {
        return Ok((x as f32, y as f32));
    }
    Err("A point is [x, y] or {\"x\":..,\"y\":..}.".into())
}

fn spoint(v: &J) -> R<SPoint> {
    let (x, y) = xy(v)?;
    let p = v
        .as_array()
        .and_then(|a| a.get(2))
        .and_then(J::as_f64)
        .or_else(|| v.get("p").and_then(J::as_f64))
        .or_else(|| v.get("pressure").and_then(J::as_f64))
        .unwrap_or(1.0) as f32;
    Ok(SPoint::new(x, y, p))
}

fn points(v: &J) -> R<Vec<(f32, f32)>> {
    v.as_array().ok_or("\"points\" must be an array of [x, y].")?.iter().map(xy).collect()
}

fn spoints(v: &J) -> R<Vec<SPoint>> {
    v.as_array().ok_or("\"points\" must be an array of [x, y] or [x, y, pressure].")?.iter().map(spoint).collect()
}

fn color_from(v: &J) -> R<Rgba> {
    if let Some(s) = v.as_str() {
        let named = match s.trim().to_ascii_lowercase().as_str() {
            "black" => Some("#000000"),
            "white" => Some("#ffffff"),
            "red" => Some("#ff0000"),
            "green" => Some("#00a000"),
            "blue" => Some("#0000ff"),
            "yellow" => Some("#ffff00"),
            "orange" => Some("#ff8000"),
            "purple" => Some("#8000ff"),
            "pink" => Some("#ff80c0"),
            "brown" => Some("#804000"),
            "gray" | "grey" => Some("#808080"),
            "transparent" => Some("#00000000"),
            _ => None,
        };
        return Rgba::from_hex(named.unwrap_or(s)).ok_or_else(|| format!("\"{s}\" is not a color. Use #rrggbb, #rrggbbaa, or a name like red."));
    }
    let chan = |k: &str| v.get(k).and_then(J::as_f64);
    if let (Some(r), Some(g), Some(b)) = (chan("r"), chan("g"), chan("b")) {
        let a = chan("a").unwrap_or(255.0);
        return Ok(Rgba::new(r.clamp(0.0, 255.0) as u8, g.clamp(0.0, 255.0) as u8, b.clamp(0.0, 255.0) as u8, a.clamp(0.0, 255.0) as u8));
    }
    if let (Some(h), Some(s), Some(val)) = (chan("h"), chan("s"), chan("v")) {
        let a = chan("a").unwrap_or(255.0);
        return Ok(Rgba::from_hsv(h as f32, s as f32, val as f32, a.clamp(0.0, 255.0) as u8));
    }
    if let Some(arr) = v.as_array() {
        let n: Vec<f64> = arr.iter().filter_map(J::as_f64).collect();
        if n.len() == 3 || n.len() == 4 {
            let a = n.get(3).copied().unwrap_or(255.0);
            return Ok(Rgba::new(n[0].clamp(0.0, 255.0) as u8, n[1].clamp(0.0, 255.0) as u8, n[2].clamp(0.0, 255.0) as u8, a.clamp(0.0, 255.0) as u8));
        }
    }
    Err("A color is \"#rrggbb\", a name, {\"r\":..,\"g\":..,\"b\":..} (0-255), {\"h\":..,\"s\":..,\"v\":..} (h 0-360, s and v 0-1) or [r,g,b].".into())
}

fn color_arg(a: &J, k: &str) -> R<Option<Rgba>> {
    match a.get(k) {
        None | Some(J::Null) => Ok(None),
        Some(v) => color_from(v).map(Some),
    }
}

fn rect_json(r: IRect) -> J {
    if r.is_empty() {
        J::Null
    } else {
        json!({"x": r.x0, "y": r.y0, "width": r.width(), "height": r.height()})
    }
}

fn text(v: J) -> Vec<J> {
    vec![json!({"type": "text", "text": v.to_string()})]
}

// ── Brush parameters ─────────────────────────────────────────────────────────

const BRUSH_NUM: [&str; 19] = [
    "size",
    "opacity",
    "flow",
    "hardness",
    "spacing",
    "angle",
    "roundness",
    "scatter",
    "size_jitter",
    "opacity_jitter",
    "angle_jitter",
    "pressure_size",
    "pressure_opacity",
    "min_size",
    "stabilization",
    "taper_start",
    "taper_end",
    "grain",
    "mix",
];

fn set_field(b: &mut Brush, k: &str, v: f32) -> bool {
    match k {
        "size" => b.size = v,
        "opacity" => b.opacity = v,
        "flow" => b.flow = v,
        "hardness" => b.hardness = v,
        "spacing" => b.spacing = v,
        "angle" => b.angle = v,
        "roundness" => b.roundness = v,
        "scatter" => b.scatter = v,
        "size_jitter" => b.size_jitter = v,
        "opacity_jitter" => b.opacity_jitter = v,
        "angle_jitter" => b.angle_jitter = v,
        "pressure_size" => b.pressure_size = v,
        "pressure_opacity" => b.pressure_opacity = v,
        "min_size" => b.min_size = v,
        "stabilization" => b.stabilization = v,
        "taper_start" => b.taper_start = v,
        "taper_end" => b.taper_end = v,
        "grain" => b.grain = v,
        "mix" => b.mix = v,
        _ => return false,
    }
    true
}

pub(super) fn apply_brush(b: &mut Brush, a: &J) -> R<()> {
    if let Some(p) = string(a, "preset") {
        *b = brush::find_preset(p).ok_or_else(|| {
            let names: Vec<String> = brush::presets().into_iter().map(|p| p.name).collect();
            format!("No brush preset \"{p}\". Presets: {}.", names.join(", "))
        })?;
    }
    if let Some(k) = string(a, "kind") {
        b.kind = Kind::from_name(k).ok_or("kind is paint, eraser, smudge or blur.")?;
    }
    if boolean(a, "eraser") == Some(true) {
        b.kind = Kind::Eraser;
    }
    if let Some(t) = string(a, "tip") {
        b.tip = Tip::from_name(t).ok_or("tip is round, square or bristle.")?;
    }
    for k in BRUSH_NUM {
        if let Some(v) = num(a, k) {
            set_field(b, k, v);
        }
    }
    if let Some(v) = num(a, "grain_scale") {
        b.grain_scale = v;
    }
    if let Some(v) = int(a, "count") {
        b.count = v.clamp(1, 40) as u32;
    }
    if let Some(v) = boolean(a, "angle_follow") {
        b.angle_follow = v;
    }
    if let Some(n) = string(a, "name") {
        b.name = n.to_string();
    }
    *b = b.clone().clamped();
    Ok(())
}

pub(super) fn brush_json(b: &Brush) -> J {
    json!({
        "name": b.name, "kind": b.kind.name(), "tip": b.tip.name(),
        "size": b.size, "opacity": b.opacity, "flow": b.flow, "hardness": b.hardness, "spacing": b.spacing,
        "angle": b.angle, "angle_follow": b.angle_follow, "roundness": b.roundness,
        "scatter": b.scatter, "count": b.count,
        "size_jitter": b.size_jitter, "opacity_jitter": b.opacity_jitter, "angle_jitter": b.angle_jitter,
        "pressure_size": b.pressure_size, "pressure_opacity": b.pressure_opacity, "min_size": b.min_size,
        "stabilization": b.stabilization, "taper_start": b.taper_start, "taper_end": b.taper_end,
        "grain": b.grain, "grain_scale": b.grain_scale, "mix": b.mix,
    })
}

// ── Layers ───────────────────────────────────────────────────────────────────

fn layer_ref(st: &Studio, a: &J) -> R<Option<usize>> {
    let d = &st.doc;
    match a.get("layer") {
        None | Some(J::Null) => match a.get("layer_id").and_then(J::as_u64) {
            Some(id) => d.layer_index(id as u32).map(Some).ok_or_else(|| format!("No layer with id {id}.")),
            None => Ok(None),
        },
        Some(J::Number(n)) => {
            let i = n.as_u64().ok_or("\"layer\" is a layer index (0 = bottom) or a layer name.")? as usize;
            if i < d.layers.len() {
                Ok(Some(i))
            } else {
                Err(format!("There is no layer {i}; the layers are 0 to {}.", d.layers.len() - 1))
            }
        }
        Some(J::String(name)) => d.layers.iter().position(|l| l.name == *name).map(Some).ok_or_else(|| format!("No layer named \"{name}\".")),
        _ => Err("\"layer\" is a layer index (0 = bottom) or a layer name.".into()),
    }
}

/// Makes the layer named by `layer` / `layer_id` the active one, if given.
fn use_layer(st: &mut Studio, a: &J) -> R<()> {
    if let Some(i) = layer_ref(st, a)? {
        st.doc.active = i;
    }
    Ok(())
}

fn layers_json(st: &Studio) -> J {
    J::Array(
        st.doc
            .layers
            .iter()
            .enumerate()
            .map(|(i, l)| {
                json!({"number": i + 1, "index": i, "id": l.id, "name": l.name, "visible": l.visible, "opacity": l.opacity, "blend": l.blend.name(),
                       "locked": l.locked, "alpha_lock": l.alpha_lock, "clip": l.clip, "active": i == st.doc.active})
            })
            .collect(),
    )
}

fn selection_json(st: &Studio) -> J {
    match &st.doc.selection {
        None => json!({"active": false}),
        Some(s) => json!({"active": true, "bounds": rect_json(s.bounds(st.doc.w, st.doc.h))}),
    }
}

fn done(st: &Studio, dirty: IRect, extra: J) -> R<Vec<J>> {
    let (u, r) = st.doc.history_depth();
    let mut v = json!({"ok": true, "changed": rect_json(dirty), "history": {"undo": u, "redo": r}});
    if let (Some(o), Some(e)) = (v.as_object_mut(), extra.as_object()) {
        for (k, val) in e {
            o.insert(k.clone(), val.clone());
        }
    }
    Ok(text(v))
}

// ── draw_info ────────────────────────────────────────────────────────────────

fn info(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let d = &st.doc;
    let mut v = json!({
        "canvas": {"width": d.w, "height": d.h, "paper": d.paper.map(|p| p.to_hex()), "coordinates": "pixels, origin top-left, x right, y down"},
        "layer_count": d.layers.len(),
        "layers": layers_json(st),
        "active_layer": d.active,
        "replay_steps": st.replay.steps(),
        "selection": selection_json(st),
        "symmetry": d.symmetry.name(),
        "brush": brush_json(&st.brush),
        "color": st.color.to_hex(),
        "secondary_color": st.color2.to_hex(),
        "palette": st.palette.iter().map(|c| c.to_hex()).collect::<Vec<_>>(),
        "history": {"undo": d.history_depth().0, "redo": d.history_depth().1},
        "clipboard": st.clipboard.is_some(),
        "file": st.file,
        "memory_mb": d.memory_bytes() / (1024 * 1024),
    });
    v["reference"] = reference_json(st, int(a, "palette").map(|k| k.clamp(1, 32) as usize));
    v["autosave"] = st.autosave_status();
    if let Some(sm) = a.get("samples") {
        let radius = num(a, "radius").unwrap_or(0.0).clamp(0.0, 32.0);
        let only = layer_ref(st, a)?;
        v["samples"] = samples_json(st, sm, radius, only)?;
    }
    if boolean(a, "presets") == Some(true) {
        v["brush_presets"] = J::Array(brush::presets().iter().map(|b| json!({"name": b.name, "kind": b.kind.name(), "size": b.size})).collect());
        v["blend_modes"] = json!(Blend::ALL.iter().map(|b| b.name()).collect::<Vec<_>>());
        v["filters"] = json!(FILTER_NAMES);
    }
    Ok(text(v))
}

// ── draw_view ────────────────────────────────────────────────────────────────

/// Averages `f` x `f` blocks (f >= 1).
fn box_reduce(px: &[u8], w: usize, h: usize, f: usize) -> (Vec<u8>, usize, usize) {
    if f <= 1 {
        return (px.to_vec(), w, h);
    }
    let (nw, nh) = (w.div_ceil(f), h.div_ceil(f));
    let mut out = vec![0u8; nw * nh * 4];
    for y in 0..nh {
        for x in 0..nw {
            let mut acc = [0u32; 4];
            let mut n = 0u32;
            for yy in y * f..((y + 1) * f).min(h) {
                for xx in x * f..((x + 1) * f).min(w) {
                    let i = (yy * w + xx) * 4;
                    for c in 0..4 {
                        acc[c] += px[i + c] as u32;
                    }
                    n += 1;
                }
            }
            let o = (y * nw + x) * 4;
            for c in 0..4 {
                out[o + c] = ((acc[c] + n / 2) / n.max(1)) as u8;
            }
        }
    }
    (out, nw, nh)
}

const NO_REFERENCE: &str = "No reference picture is set. Use draw_canvas with action reference_set and a \"path\" (a .png or .jpg in the drawings folder) or \"data\" (base64); on screen, the Reference button does the same.";
/// Longest side of the pictures compared for the score; never enlarged.
const METRIC_SIDE: usize = 640;

fn r1(v: f32) -> f64 {
    ((v * 10.0).round() / 10.0) as f64
}

/// The canvas region `region` as an `ow` x `oh` picture (`target` = output px per canvas px).
/// Layers are composited in bands of source rows and shrunk as they go, so a big canvas
/// never needs a full-size scratch copy. `checker` shows transparency on a gray
/// checkerboard; otherwise the picture is flattened onto white. Opaque RGBA8.
fn render_canvas(d: &Drawing, region: IRect, target: f32, ow: usize, oh: usize, only: Option<usize>, checker: bool) -> Vec<u8> {
    let (rw, rh) = (region.width() as usize, region.height() as usize);
    let f = if target < 1.0 { ((1.0 / target).floor() as usize).max(1) } else { 1 };
    let band = (256 / f).max(1) * f;
    let mut buf = vec![0u8; rw * band.min(rh) * 4];
    let mut reduced: Vec<u8> = Vec::new();
    let (mut sw, mut rows) = (0, 0);
    let mut y = region.y0;
    while y < region.y1 {
        let y1 = (y + band as i32).min(region.y1);
        let bh = (y1 - y) as usize;
        let b = &mut buf[..rw * bh * 4];
        b.fill(0);
        d.composite_into(IRect::new(region.x0, y, region.x1, y1), b, &CompositeOpts { paper: true, only_layer: only });
        let (r, w2, h2) = box_reduce(b, rw, bh, f);
        sw = w2;
        rows += h2;
        reduced.extend_from_slice(&r);
        y = y1;
    }
    drop(buf);
    let inv = Affine::scale(sw as f32 / ow as f32, rows as f32 / oh as f32);
    let mut out = transform::resample(&reduced, sw, rows, ow, oh, &inv, true);
    for y in 0..oh {
        for x in 0..ow {
            let bg: u32 = if !checker { 255 } else if (x / 8 + y / 8) % 2 == 0 { 205 } else { 238 };
            let i = (y * ow + x) * 4;
            let k = 255 - out[i + 3] as u32;
            for c in 0..3 {
                out[i + c] = (out[i + c] as u32 + (bg * k + 127) / 255).min(255) as u8;
            }
            out[i + 3] = 255;
        }
    }
    out
}

fn region_arg(d: &Drawing, a: &J) -> R<IRect> {
    let full = IRect::new(0, 0, d.w as i32, d.h as i32);
    let region = match a.get("region") {
        Some(r) if r.is_object() => {
            let (x, y) = (int(r, "x").unwrap_or(0).clamp(-1_000_000, 1_000_000) as i32, int(r, "y").unwrap_or(0).clamp(-1_000_000, 1_000_000) as i32);
            let (w, h) = (int(r, "width").or_else(|| int(r, "w")).unwrap_or(d.w as i64).clamp(0, 1_000_000) as i32, int(r, "height").or_else(|| int(r, "h")).unwrap_or(d.h as i64).clamp(0, 1_000_000) as i32);
            IRect::new(x, y, x.saturating_add(w), y.saturating_add(h)).intersect(full)
        }
        _ => full,
    };
    if region.is_empty() {
        return Err("The region is outside the canvas.".into());
    }
    Ok(region)
}

/// The score of the drawing against the reference over the part of `region` the reference covers.
fn compare_json(st: &Studio, region: IRect, only: Option<usize>, r: &Reference) -> R<J> {
    let (cw, ch) = (st.doc.w, st.doc.h);
    let fit = r.fit_rect(cw, ch);
    let inter = IRect::new(fit.x0.max(region.x0), fit.y0.max(region.y0), fit.x1.min(region.x1), fit.y1.min(region.y1));
    if inter.is_empty() {
        return Err("The region does not touch the reference picture (it sits at \"fit\" in draw_info.reference).".into());
    }
    let (rw, rh) = (inter.width() as usize, inter.height() as usize);
    let target = (METRIC_SIDE as f32 / rw.max(rh) as f32).min(1.0);
    let (ow, oh) = (((rw as f32 * target).round() as usize).max(1), ((rh as f32 * target).round() as usize).max(1));
    let canvas = render_canvas(&st.doc, inter, target, ow, oh, only, false);
    let refp = r.render(cw, ch, inter, ow, oh);
    let c = reference::compare(&canvas, &refp, ow, oh, (0, 0, ow, oh), inter).ok_or("Nothing to compare.")?;
    let mut order: Vec<usize> = (0..c.tiles.len()).collect();
    order.sort_by(|x, y| c.tiles[*y].error.total_cmp(&c.tiles[*x].error));
    let worst: Vec<J> = order
        .iter()
        .take(5)
        .filter(|i| c.tiles[**i].error > 0.03)
        .map(|i| {
            let t = &c.tiles[*i];
            let mut v = rect_json(t.rect);
            v["similarity"] = json!(r1(100.0 * (1.0 - t.error)));
            v["canvas"] = json!(reference::hex(t.canvas));
            v["reference"] = json!(reference::hex(t.reference));
            v["hint"] = json!(reference::bias(t.canvas, t.reference));
            v
        })
        .collect();
    let rows: Vec<J> = (0..c.rows).map(|y| J::Array((0..c.cols).map(|x| json!((100.0 * (1.0 - c.tiles[y * c.cols + x].error)).round() as i64)).collect())).collect();
    Ok(json!({
        "similarity": r1(c.similarity),
        "color_similarity": r1(c.color_similarity),
        "structure_similarity": r1(c.structure_similarity),
        "compared_area": rect_json(inter),
        "tiles": {"cols": c.cols, "rows": c.rows, "similarity_percent": rows, "note": "Rows run top to bottom; 100 = identical. The compared area is cut into these tiles."},
        "worst_areas": worst,
        "note": "similarity is an estimate: half color difference, half edge difference. Use worst_areas as the regions to zoom into and fix next.",
    }))
}

fn view(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let region = region_arg(&st.doc, a)?;
    let source = string(a, "source").unwrap_or("canvas");
    if !matches!(source, "canvas" | "reference" | "overlay" | "diff" | "side_by_side" | "reference_lines") {
        return Err(format!("source is canvas, reference, overlay, diff, side_by_side or reference_lines, not \"{source}\"."));
    }
    let (mirrored, gray) = (boolean(a, "flip") == Some(true), boolean(a, "values") == Some(true));
    if (mirrored || gray) && !matches!(source, "canvas" | "reference") {
        return Err("flip and values work with source canvas or reference.".into());
    }
    // Applied before the grid, so its numbers stay readable.
    let study = |img: &mut Vec<u8>, w: usize| {
        if gray {
            viewfx::values(img);
        }
        if mirrored {
            viewfx::flip(img, w);
        }
    };
    let max_size = int(a, "max_size").unwrap_or(768).clamp(64, 2048) as usize;
    let panel_cap = if source == "side_by_side" { max_size.min(1000) } else { max_size };
    let only = layer_ref(st, a)?;
    let (cw, ch) = (st.doc.w, st.doc.h);
    let (rw, rh) = (region.width() as usize, region.height() as usize);
    let target = (panel_cap as f32 / rw.max(rh) as f32).min(8.0);
    let (ow, oh) = (((rw as f32 * target).round() as usize).max(1), ((rh as f32 * target).round() as usize).max(1));
    let grid = int(a, "grid").unwrap_or(0);
    let labels = boolean(a, "labels") != Some(false) && !mirrored;
    let with_grid = |img: &mut Vec<u8>| {
        if grid >= 4 {
            viewfx::grid(img, ow, oh, region, grid.min(100_000) as i32, labels);
        }
    };
    let r = if source == "canvas" { None } else { Some(st.reference.as_ref().ok_or(NO_REFERENCE)?) };
    let mut metrics = None;
    let (img, iw, ih) = match (source, r) {
        ("reference", Some(r)) => {
            let mut p = r.render(cw, ch, region, ow, oh);
            study(&mut p, ow);
            with_grid(&mut p);
            (p, ow, oh)
        }
        ("reference_lines", Some(r)) => {
            let mut p = render_canvas(&st.doc, region, target, ow, oh, only, false);
            viewfx::edge_lines(&mut p, &r.render(cw, ch, region, ow, oh), ow, oh);
            with_grid(&mut p);
            (p, ow, oh)
        }
        ("overlay" | "diff" | "side_by_side", Some(r)) => {
            let mut canvas = render_canvas(&st.doc, region, target, ow, oh, only, false);
            let mut refp = r.render(cw, ch, region, ow, oh);
            let fit = r.fit_rect(cw, ch);
            let (x0, y0) = ((fit.x0.max(region.x0) - region.x0).max(0) as usize * ow / rw, (fit.y0.max(region.y0) - region.y0).max(0) as usize * oh / rh);
            let (x1, y1) = ((fit.x1.min(region.x1) - region.x0).max(0) as usize * ow / rw, (fit.y1.min(region.y1) - region.y0).max(0) as usize * oh / rh);
            let mask = (x0, y0, x1.max(x0), y1.max(y0));
            metrics = Some(compare_json(st, region, only, r)?);
            match source {
                "overlay" => {
                    let mut o = viewfx::overlay(&canvas, &refp, num(a, "opacity").unwrap_or(0.5));
                    with_grid(&mut o);
                    (o, ow, oh)
                }
                "diff" => {
                    let mut d = viewfx::diff(&canvas, &refp, ow, oh, mask);
                    with_grid(&mut d);
                    (d, ow, oh)
                }
                _ => {
                    with_grid(&mut canvas);
                    with_grid(&mut refp);
                    let (sheet, sw) = viewfx::side_by_side(&canvas, &refp, ow, oh, 6);
                    (sheet, sw, oh)
                }
            }
        }
        _ => {
            let mut p = render_canvas(&st.doc, region, target, ow, oh, only, true);
            study(&mut p, ow);
            with_grid(&mut p);
            (p, ow, oh)
        }
    };
    if metrics.is_none() && boolean(a, "metrics") == Some(true) {
        metrics = Some(compare_json(st, region, only, st.reference.as_ref().ok_or(NO_REFERENCE)?)?);
    }
    let mut note = json!({
        "canvas": {"width": cw, "height": ch},
        "source": source,
        "region": rect_json(region),
        "image": {"width": iw, "height": ih},
        "scale": target,
        "note": "Canvas pixel = region.x + image_x / scale (side_by_side: left panel = canvas, right panel = reference, each panel is ow wide starting at x = 0 and x = panel width + 6). Transparent areas show as a gray checkerboard in the canvas view.",
    });
    if let Some(r) = r {
        note["reference"] = json!({"name": r.name, "fit": rect_json(r.fit_rect(cw, ch)), "gray_bars": "areas outside the reference are light gray"});
    }
    if let Some(m) = metrics {
        note["compare"] = m;
    }
    let mut out = Vec::new();
    if boolean(a, "image") != Some(false) {
        let png = io::encode_png(&img, iw, ih)?;
        out.push(json!({"type": "image", "data": b64::encode(&png), "mimeType": "image/png"}));
    }
    out.push(json!({"type": "text", "text": note.to_string()}));
    Ok(out)
}

// ── reference ────────────────────────────────────────────────────────────────

fn reference_json(st: &Studio, palette: Option<usize>) -> J {
    let Some(r) = st.reference.as_ref() else { return J::Null };
    let (cw, ch) = (st.doc.w, st.doc.h);
    let fit = r.fit_rect(cw, ch);
    let (_, _, s) = r.fit(cw, ch);
    let mut v = json!({
        "name": r.name,
        "source": r.source,
        "width": r.w,
        "height": r.h,
        "original": {"width": r.original.0, "height": r.original.1},
        "fit": rect_json(fit),
        "scale": s,
        "fills_canvas": fit.width() + 1 >= cw && fit.height() + 1 >= ch,
        "memory_mb": r.memory_bytes() / (1024 * 1024),
        "note": "The reference sits centered on the canvas, aspect kept: reference pixel = (canvas - fit.x/y) / scale. It is never part of the drawing.",
    });
    if let Some(k) = palette {
        v["palette"] = J::Array(r.palette(k).iter().map(|(c, f)| json!({"color": reference::hex(*c), "share": r1(f * 100.0)})).collect());
    }
    v
}

fn reference_set(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let (bytes, _, resolved) = bytes_arg(st, a)?.ok_or("Give \"path\" (a .png or .jpg in the drawings folder) or \"data\" (base64) for the reference picture.")?;
    let (iw, ih, px) = io::decode_image(&bytes)?;
    drop(bytes);
    let default_name = resolved.as_deref().and_then(|p| std::path::Path::new(p).file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "reference".into());
    let name = string(a, "name").map(String::from).unwrap_or(default_name);
    let r = Reference::new(&name, resolved, iw, ih, &px)?;
    drop(px);
    let mode = string(a, "canvas").unwrap_or("keep");
    let mut new_canvas = None;
    match mode {
        "keep" => {}
        "match" => {
            let pristine = !st.doc.can_undo() && st.doc.layers.len() == 1 && st.doc.layers[0].px.iter().all(|b| *b == 0);
            if !pristine {
                return Err("canvas \"match\" replaces the canvas, so it only works on an empty one. Call draw_canvas new first (or use canvas \"keep\" and the reference is centered on the current canvas).".into());
            }
            let long = int(a, "size").unwrap_or(1024).clamp(64, super::doc::MAX_DIM as i64) as f32;
            let k = long / r.w.max(r.h) as f32;
            let (mut w, mut h) = (((r.w as f32 * k).round() as usize).max(1), ((r.h as f32 * k).round() as usize).max(1));
            while super::doc::check_size(w, h).is_err() && w > 1 && h > 1 {
                w = (w * 9 / 10).max(1);
                h = (h * 9 / 10).max(1);
            }
            let paper = paper_arg(a)?.unwrap_or(Some(Rgba::WHITE));
            st.replace_doc(Drawing::new(w, h, paper)?);
            st.file = None;
            new_canvas = Some((w, h));
        }
        other => return Err(format!("canvas is keep or match, not \"{other}\".")),
    }
    st.set_reference(Some(r));
    let mut v = json!({"ok": true, "reference": reference_json(st, Some(int(a, "palette").unwrap_or(8).clamp(1, 32) as usize)), "canvas": {"width": st.doc.w, "height": st.doc.h}});
    if let Some((w, h)) = new_canvas {
        v["new_canvas"] = json!({"width": w, "height": h});
    }
    if v["reference"]["fills_canvas"] == false {
        v["warning"] = json!("The canvas and the reference have different shapes, so the reference is centered with bars around it. Draw inside \"reference.fit\"; or use draw_canvas new, then reference_set with canvas \"match\".");
    }
    v["next"] = json!("Look at it with draw_view {\"source\": \"reference\"}, plan the shapes, draw, then draw_view {\"source\": \"side_by_side\"} or \"diff\" to compare.");
    Ok(text(v))
}

/// One canvas pixel (or the average of a window) flattened onto white.
fn canvas_color_at(d: &Drawing, x: i32, y: i32, radius: i32, only: Option<usize>) -> [u8; 3] {
    let rect = IRect::new(x - radius, y - radius, x + radius + 1, y + radius + 1).clamp_to(d.w, d.h);
    let (w, h) = (rect.width() as usize, rect.height() as usize);
    let mut px = vec![0u8; w * h * 4];
    d.composite_into(rect, &mut px, &CompositeOpts { paper: true, only_layer: only });
    let mut acc = [0u64; 3];
    for p in px.chunks_exact(4) {
        for c in 0..3 {
            acc[c] += p[c] as u64 + (255 - p[3] as u64);
        }
    }
    let n = (w * h).max(1) as u64;
    [(acc[0] / n).min(255) as u8, (acc[1] / n).min(255) as u8, (acc[2] / n).min(255) as u8]
}

fn samples_json(st: &Studio, v: &J, radius: f32, only: Option<usize>) -> R<J> {
    let pts = v.as_array().ok_or("\"samples\" is a list of [x, y] points.")?;
    if pts.len() > 64 {
        return Err("At most 64 sample points at a time.".into());
    }
    let (cw, ch) = (st.doc.w, st.doc.h);
    let mut out = Vec::new();
    for p in pts {
        let (x, y) = xy(p)?;
        if x < 0.0 || y < 0.0 || x >= cw as f32 || y >= ch as f32 {
            return Err(format!("({x}, {y}) is outside the canvas."));
        }
        let canvas = canvas_color_at(&st.doc, x as i32, y as i32, radius.round() as i32, only);
        let mut e = json!({"x": x, "y": y, "canvas": reference::hex(canvas)});
        if let Some(r) = st.reference.as_ref() {
            match r.sample(cw, ch, x + 0.5, y + 0.5, radius) {
                Some(c) => {
                    e["reference"] = json!(reference::hex(c));
                    e["hint"] = json!(reference::bias(canvas, c));
                }
                None => e["reference"] = J::Null,
            }
        }
        out.push(e);
    }
    Ok(J::Array(out))
}

fn paper_arg(a: &J) -> R<Option<Option<Rgba>>> {
    match a.get("paper") {
        None => Ok(None),
        Some(J::Null) => Ok(Some(None)),
        Some(J::String(s)) if matches!(s.as_str(), "transparent" | "none") => Ok(Some(None)),
        Some(v) => color_from(v).map(|c| Some(Some(c))),
    }
}

/// Bytes of the picture named by `path` (inside the allowed folders, see access.rs) or
/// given as base64 `data`. Also returns the format hint and the resolved path.
type Loaded = (Vec<u8>, Option<Format>, Option<String>);

fn bytes_arg(st: &Studio, a: &J) -> R<Option<Loaded>> {
    if let Some(p) = string(a, "path") {
        let real = access::resolve_read(p, &Studio::default_dir(), &st.grants)?;
        let b = std::fs::read(&real).map_err(|e| format!("{}: {e}", real.display()))?;
        let name = real.to_string_lossy().into_owned();
        return Ok(Some((b, Format::from_path(&name), Some(name))));
    }
    if let Some(d) = string(a, "data") {
        if d.len() as u64 > access::MAX_READ_BYTES * 4 / 3 + 16 {
            return Err("\"data\" is too large.".into());
        }
        return Ok(Some((b64::decode(d).ok_or("\"data\" is not valid base64.")?, None, None)));
    }
    Ok(None)
}

/// Android: also copies a saved file to Download/rustudio/project, where the gallery and
/// file manager see it (an app may create its own files there without a permission).
fn publish(path: &str) -> Option<String> {
    if !cfg!(target_os = "android") {
        return None;
    }
    let dir = std::path::Path::new("/storage/emulated/0/Download/rustudio/project");
    std::fs::create_dir_all(dir).ok()?;
    let to = dir.join(std::path::Path::new(path).file_name()?);
    std::fs::copy(path, &to).ok()?;
    Some(to.to_string_lossy().into_owned())
}

/// `apply_brush`, where `preset` may also name one of the person's saved brushes.
fn apply_with_saved(b: &mut Brush, saved: &[Brush], a: &J) -> R<()> {
    match string(a, "preset").and_then(|p| saved.iter().find(|c| c.name.eq_ignore_ascii_case(p))) {
        Some(c) => {
            *b = c.clone();
            let mut rest = a.clone();
            rest.as_object_mut().map(|o| o.remove("preset"));
            apply_brush(b, &rest)
        }
        None => apply_brush(b, a),
    }
}

/// `format`, or the path's ending; GIF when neither says.
fn wants_mp4(a: &J) -> R<bool> {
    let format = string(a, "format").map(str::to_ascii_lowercase).unwrap_or_else(|| {
        let mp4 = string(a, "path").is_some_and(|p| p.to_ascii_lowercase().ends_with(".mp4"));
        if mp4 { "mp4" } else { "gif" }.into()
    });
    match format.as_str() {
        "mp4" => Ok(true),
        "gif" => Ok(false),
        _ => Err("format is gif or mp4.".into()),
    }
}

fn anchor_arg(a: &J) -> (f32, f32) {
    match a.get("anchor") {
        Some(J::String(s)) => match s.as_str() {
            "top_left" => (0.0, 0.0),
            "top" => (0.5, 0.0),
            "top_right" => (1.0, 0.0),
            "left" => (0.0, 0.5),
            "right" => (1.0, 0.5),
            "bottom_left" => (0.0, 1.0),
            "bottom" => (0.5, 1.0),
            "bottom_right" => (1.0, 1.0),
            _ => (0.5, 0.5),
        },
        Some(v) => xy(v).unwrap_or((0.5, 0.5)),
        None => (0.5, 0.5),
    }
}

/// Writes a copy of the template .ipv ("template", else the .ipv that was
/// opened) carrying the drawing's layers. The template is never overwritten.
fn save_ipv(st: &mut Studio, a: &J, path: &str) -> R<Vec<J>> {
    let template = string(a, "template")
        .map(String::from)
        .or_else(|| st.file.clone().filter(|p| p.to_ascii_lowercase().ends_with(".ipv")))
        .ok_or("Saving .ipv needs a \"template\": an existing .ipv with the same canvas size and layers (or open one first).")?;
    if a.get("layer").is_some() {
        return Err("An .ipv export always holds every layer.".into());
    }
    let template = access::resolve_read(&template, &Studio::default_dir(), &st.grants)?;
    let target = access::resolve_write(path, &Studio::default_dir(), &st.grants)?;
    if std::fs::canonicalize(&target).is_ok_and(|t| t == template) {
        return Err("Save the .ipv under a new name; the original is not overwritten.".into());
    }
    let old = std::fs::read(&template).map_err(|e| format!("{}: {e}", template.display()))?;
    let bytes = io::export_ipv(&st.doc, &old)?;
    access::write_atomic(&target, &bytes)?;
    let target = target.to_string_lossy().into_owned();
    Ok(text(json!({"ok": true, "path": target, "format": "ipv", "bytes": bytes.len(), "shared_path": publish(&target),
        "note": "Experimental: not yet tried in ibisPaint. Keep the original file."})))
}

fn canvas(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").unwrap_or("info");
    match action {
        "new" => {
            let w = int(a, "width").unwrap_or(super::DEFAULT_CANVAS as i64).max(0) as usize;
            let h = int(a, "height").unwrap_or(super::DEFAULT_CANVAS as i64).max(0) as usize;
            let paper = paper_arg(a)?.unwrap_or(Some(Rgba::WHITE));
            let d = super::doc::Drawing::new(w, h, paper)?;
            st.replace_doc(d);
            st.file = None;
            Ok(text(json!({"ok": true, "canvas": {"width": w, "height": h}, "note": "A new drawing; the previous one and its undo history are gone."})))
        }
        "open" => {
            let (bytes, hint, resolved) = bytes_arg(st, a)?.ok_or("Give \"path\" (a .rsd, .psd, .png, .jpg or .ipv file in the drawings folder) or \"data\" (base64).")?;
            let (d, notes) = io::load_with_notes(&bytes, hint)?;
            drop(bytes);
            let (w, h, n) = (d.w, d.h, d.layers.len());
            st.replace_doc(d);
            st.file = resolved;
            Ok(text(json!({"ok": true, "canvas": {"width": w, "height": h}, "layers": n, "import_notes": notes})))
        }
        "save" => {
            let path = match string(a, "path") {
                Some(p) => p.to_string(),
                None => {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    let ext = string(a, "format").and_then(Format::from_name).unwrap_or(Format::Rsd).extension();
                    Studio::default_dir().join(format!("drawing-{t}.{ext}")).to_string_lossy().into_owned()
                }
            };
            let fmt = string(a, "format").map(|f| Format::from_name(f).ok_or("format is png, jpg, rsd, psd or ipv.")).transpose()?;
            if fmt.or_else(|| Format::from_path(&path)) == Some(Format::Ipv) {
                return save_ipv(st, a, &path);
            }
            let only = layer_ref(st, a)?;
            let target = access::resolve_write(&path, &Studio::default_dir(), &st.grants)?.to_string_lossy().into_owned();
            let (fmt, bytes) = io::save_to_path(&st.doc, &target, fmt, &CompositeOpts { paper: boolean(a, "paper") != Some(false), only_layer: only })?;
            // An opened .ipv stays the template for .ipv export.
            if fmt == Format::Rsd {
                st.file = Some(target.clone());
            }
            Ok(text(json!({"ok": true, "path": target, "format": fmt.extension(), "bytes": bytes, "shared_path": publish(&target)})))
        }
        "resize" => {
            let (w, h) = (int(a, "width").unwrap_or(st.doc.w as i64).max(0) as usize, int(a, "height").unwrap_or(st.doc.h as i64).max(0) as usize);
            transform::resize_canvas(&mut st.doc, w, h, anchor_arg(a), boolean(a, "scale_content") == Some(true))?;
            Ok(text(json!({"ok": true, "canvas": {"width": st.doc.w, "height": st.doc.h}})))
        }
        "crop" => {
            let (x, y) = (int(a, "x").unwrap_or(0) as i32, int(a, "y").unwrap_or(0) as i32);
            let (w, h) = (int(a, "width").unwrap_or(0) as i32, int(a, "height").unwrap_or(0) as i32);
            transform::crop_canvas(&mut st.doc, IRect::new(x, y, x.saturating_add(w), y.saturating_add(h)))?;
            Ok(text(json!({"ok": true, "canvas": {"width": st.doc.w, "height": st.doc.h}})))
        }
        "flip" => {
            let horizontal = match string(a, "direction").unwrap_or("horizontal") {
                "horizontal" => true,
                "vertical" => false,
                _ => return Err("direction is horizontal or vertical.".into()),
            };
            transform::flip_canvas(&mut st.doc, horizontal)?;
            Ok(text(json!({"ok": true})))
        }
        "rotate" => {
            let deg = int(a, "degrees").unwrap_or(90).rem_euclid(360);
            match deg {
                90 => transform::rotate_canvas_90(&mut st.doc, true)?,
                270 => transform::rotate_canvas_90(&mut st.doc, false)?,
                180 => {
                    transform::flip_canvas(&mut st.doc, true)?;
                    transform::flip_canvas(&mut st.doc, false)?;
                }
                0 => {}
                _ => return Err("degrees is 90, 180 or 270 (or -90).".into()),
            }
            Ok(text(json!({"ok": true, "canvas": {"width": st.doc.w, "height": st.doc.h}})))
        }
        "paper" => {
            let p = paper_arg(a)?.ok_or("Give \"paper\": a color, or \"transparent\".")?;
            st.doc.paper = p;
            let full = IRect::new(0, 0, st.doc.w as i32, st.doc.h as i32);
            st.doc.bump(full);
            Ok(text(json!({"ok": true, "paper": p.map(|c| c.to_hex())})))
        }
        "import_image" => {
            let (bytes, _, _) = bytes_arg(st, a)?.ok_or("Give \"path\" or \"data\" (base64) for the image.")?;
            let (iw, ih, px) = io::decode_image(&bytes)?;
            let fit = string(a, "fit").map(|f| Fit::from_name(f).ok_or("fit is contain, cover, stretch or original.")).transpose()?.unwrap_or(Fit::Contain);
            let i = io::place_image(&mut st.doc, iw, ih, px, string(a, "name").unwrap_or("Image"), fit)?;
            Ok(text(json!({"ok": true, "layer": i, "image": {"width": iw, "height": ih}})))
        }
        "reference_set" => reference_set(st, a),
        "reference_clear" => {
            let had = st.reference.is_some();
            st.set_reference(None);
            Ok(text(json!({"ok": true, "had_reference": had})))
        }
        "reference_info" => Ok(text(json!({"reference": reference_json(st, int(a, "palette").map(|k| k.clamp(1, 32) as usize))}))),
        "info" => Ok(text(json!({"canvas": {"width": st.doc.w, "height": st.doc.h}, "actions": ["new", "open", "save", "resize", "crop", "flip", "rotate", "paper", "import_image", "reference_set", "reference_clear", "reference_info"]}))),
        other => Err(format!("Unknown canvas action \"{other}\". Use new, open, save, resize, crop, flip, rotate, paper, import_image, reference_set, reference_clear or reference_info.")),
    }
}

// ── draw_layer ───────────────────────────────────────────────────────────────

fn layer(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").unwrap_or("list");
    let target = layer_ref(st, a)?;
    let t = target.unwrap_or(st.doc.active);
    match action {
        "list" => {}
        "add" => {
            let at = int(a, "position").map(|p| p.max(0) as usize);
            let i = st.doc.add_layer(string(a, "name"), at)?;
            if let Some(c) = color_arg(a, "fill")? {
                fill::fill_all(&mut st.doc, c, 1.0)?;
            }
            apply_layer_props(st, i, a)?;
        }
        "delete" => st.doc.delete_layer(t)?,
        "duplicate" => {
            st.doc.duplicate_layer(t)?;
        }
        "select" => st.doc.active = t,
        "rename" => {
            let n = string(a, "name").ok_or("\"name\" is required.")?.to_string();
            st.doc.set_layer_props(t, |p| p.name = n)?;
        }
        "move" => {
            let to = int(a, "to").ok_or("\"to\" (the new index, 0 = bottom) is required.")?.max(0) as usize;
            st.doc.move_layer(t, to)?;
        }
        "merge_down" => st.doc.merge_down(t)?,
        "flatten" => st.doc.flatten()?,
        "set" => apply_layer_props(st, t, a)?,
        "stages" => add_stages(st, a)?,
        "clear" => {
            st.doc.active = t;
            fill::clear(&mut st.doc)?;
        }
        other => return Err(format!("Unknown layer action \"{other}\". Use list, add, delete, duplicate, select, rename, move, merge_down, flatten, set, clear or stages.")),
    }
    Ok(text(json!({"ok": true, "layers": layers_json(st), "active_layer": st.doc.active})))
}

/// The layers of a painter's workflow, bottom to top:
/// (skip key, layer name, blend, opacity, clipped to the flats).
const STAGES: [(&str, &str, Blend, f32, bool); 7] = [
    ("flats", "Flats", Blend::Normal, 1.0, false),
    ("shadows", "Shadows", Blend::Multiply, 0.8, true),
    ("highlights", "Highlights", Blend::Screen, 0.8, true),
    ("construction", "Construction", Blend::Normal, 0.35, false),
    ("sketch", "Rough sketch", Blend::Normal, 0.6, false),
    ("lineart", "Line art", Blend::Normal, 1.0, false),
    ("details", "Details", Blend::Normal, 1.0, false),
];

/// Adds the workflow layers above what is there, except those named in "skip"
/// and those that already exist. The first sketching layer becomes active.
fn add_stages(st: &mut Studio, a: &J) -> R<()> {
    let skip: Vec<&str> = a.get("skip").and_then(J::as_array).map(|v| v.iter().filter_map(J::as_str).collect()).unwrap_or_default();
    if let Some(bad) = skip.iter().find(|s| !STAGES.iter().any(|t| t.0 == **s)) {
        return Err(format!("Unknown stage \"{bad}\". Stages: {}.", STAGES.iter().map(|t| t.0).collect::<Vec<_>>().join(", ")));
    }
    let wanted: Vec<_> = STAGES.iter().filter(|t| !skip.contains(&t.0) && !st.doc.layers.iter().any(|l| l.name == t.1)).collect();
    let has_flats = !skip.contains(&"flats");
    for &&(_, name, blend, opacity, clip) in &wanted {
        let at = st.doc.layers.len();
        let i = st.doc.add_layer(Some(name), Some(at))?;
        st.doc.set_layer_props(i, |p| {
            p.blend = blend;
            p.opacity = opacity;
            p.clip = clip && has_flats;
        })?;
    }
    let first = ["Construction", "Rough sketch", "Line art"];
    if let Some(i) = first.iter().find_map(|n| st.doc.layers.iter().position(|l| l.name == *n)) {
        st.doc.active = i;
    }
    Ok(())
}

fn apply_layer_props(st: &mut Studio, i: usize, a: &J) -> R<()> {
    let blend = match string(a, "blend") {
        Some(b) => Some(Blend::from_name(b).ok_or_else(|| format!("Unknown blend mode \"{b}\". Modes: {}.", Blend::ALL.iter().map(|m| m.name()).collect::<Vec<_>>().join(", ")))?),
        None => None,
    };
    let (vis, op, lock, alock, clip) = (boolean(a, "visible"), num(a, "opacity"), boolean(a, "locked"), boolean(a, "alpha_lock"), boolean(a, "clip"));
    let name = if matches!(string(a, "action"), Some("add")) || string(a, "action") == Some("set") { string(a, "name").map(String::from) } else { None };
    st.doc.set_layer_props(i, |p| {
        if let Some(v) = vis {
            p.visible = v;
        }
        if let Some(v) = op {
            p.opacity = v;
        }
        if let Some(v) = blend {
            p.blend = v;
        }
        if let Some(v) = lock {
            p.locked = v;
        }
        if let Some(v) = alock {
            p.alpha_lock = v;
        }
        if let Some(v) = clip {
            p.clip = v;
        }
        if let Some(n) = name {
            p.name = n;
        }
    })
}

// ── draw_anim ────────────────────────────────────────────────────────────────

/// The layer named by `v` (index, name or null) as (index, id).
fn anim_layer(st: &Studio, v: &J) -> R<(usize, u32)> {
    let i = layer_ref(st, &json!({"layer": v}))?.unwrap_or(st.doc.active);
    let l = st.doc.layers.get(i).ok_or("No such layer.")?;
    Ok((i, l.id))
}

fn frame_arg(st: &Studio, a: &J) -> R<u32> {
    let f = int(a, "frame").ok_or("\"frame\" is required (0 is the first).")?;
    if f < 0 || f >= st.doc.anim.frames as i64 {
        return Err(format!("frame is 0 to {}; raise \"frames\" with action settings first.", st.doc.anim.frames - 1));
    }
    Ok(f as u32)
}

/// The track an action is about: a layer, or "camera".
fn anim_target(st: &Studio, a: &J) -> R<u32> {
    if a["layer"].as_str() == Some("camera") {
        return Ok(CAMERA);
    }
    Ok(anim_layer(st, &a["layer"])?.1)
}

/// Values that are not given keep what the layer has on that frame now.
fn set_key(st: &mut Studio, a: &J) -> R<()> {
    let id = anim_target(st, a)?;
    let frame = frame_arg(st, a)?;
    let mut p: Pose = st.doc.anim.pose(id, frame);
    p.x = num(a, "x").unwrap_or(p.x);
    p.y = num(a, "y").unwrap_or(p.y);
    p.rotate = num(a, "rotate").unwrap_or(p.rotate);
    p.scale_x = num(a, "scale_x").or_else(|| num(a, "scale")).unwrap_or(p.scale_x);
    p.scale_y = num(a, "scale_y").or_else(|| num(a, "scale")).unwrap_or(p.scale_y);
    p.opacity = num(a, "opacity").unwrap_or(p.opacity);
    p.bend = num(a, "bend").unwrap_or(p.bend);
    if let Some(e) = string(a, "ease") {
        p.ease = Ease::from_name(e).ok_or("ease is linear, ease_in, ease_out, ease_in_out, hold, smooth, strong_in, strong_out, strong_in_out, anticipate, overshoot, elastic or bounce.")?;
    }
    st.doc.anim.tracks.entry(id).or_default().keys.insert(frame, p.clamped());
    Ok(())
}

fn anim_info(st: &Studio) -> J {
    let d = &st.doc;
    let layers: Vec<J> = d
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let t = d.anim.tracks.get(&l.id);
            let keys: Vec<J> = t
                .map(|t| t.keys.iter().map(|(f, p)| json!({"frame": f, "x": r1(p.x), "y": r1(p.y), "rotate": r1(p.rotate), "scale_x": p.scale_x, "scale_y": p.scale_y, "opacity": p.opacity, "bend": r1(p.bend), "ease": p.ease.name()})).collect())
                .unwrap_or_default();
            json!({"index": i, "number": i + 1, "name": l.name, "warp_frames": t.map(|t| t.warps.keys().copied().collect::<Vec<_>>()).unwrap_or_default(), "parent": t.and_then(|t| t.parent).and_then(|id| d.layer_index(id)), "pivot": t.and_then(|t| t.pivot).map(|p| [p.0, p.1]), "keys": keys})
        })
        .collect();
    json!({"ok": true, "frames": d.anim.frames, "fps": d.anim.fps, "seconds": r1(d.anim.frames as f32 / d.anim.fps as f32), "layer_count": d.layers.len(), "layers": layers,
           "camera_keys": d.anim.tracks.get(&CAMERA).map(|t| t.keys.keys().copied().collect::<Vec<_>>()).unwrap_or_default(),
           "effects": d.anim.effects.iter().enumerate().map(|(i, e)| json!({"number": i + 1, "type": e.kind.name(), "start": e.start, "end": e.end, "strength": e.strength})).collect::<Vec<_>>()})
}

/// Frame `n` as opaque RGBA (transparent paper shows white).
fn solid_frame(d: &Drawing, r: &Renderer, n: u32) -> Vec<u8> {
    let mut px = r.frame(d, n);
    for p in px.chunks_exact_mut(4) {
        let white = 255 - p[3];
        for c in &mut p[..3] {
            *c = c.saturating_add(white);
        }
        p[3] = 255;
    }
    px
}

/// Sets warp control points on one frame; points not named keep their place.
fn anim_warp(st: &mut Studio, a: &J) -> R<()> {
    let (_, id) = anim_layer(st, &a["layer"])?;
    let frame = frame_arg(st, a)?;
    let list = a["points"].as_array().filter(|l| !l.is_empty() && l.len() <= GRID * GRID).ok_or("\"points\" is a list of {col, row, dx, dy} with col and row 0 to 3.")?;
    let mut warp = st.doc.anim.warp(id, frame);
    for p in list {
        let cell = |k: &str| int(p, k).filter(|v| (0..GRID as i64).contains(v)).ok_or("col and row are 0 to 3.");
        let k = cell("row")? as usize * GRID + cell("col")? as usize;
        warp[k] = (num(p, "dx").unwrap_or(warp[k].0).clamp(-4096.0, 4096.0), num(p, "dy").unwrap_or(warp[k].1).clamp(-4096.0, 4096.0));
    }
    st.doc.anim.tracks.entry(id).or_default().warps.insert(frame, warp);
    Ok(())
}

/// Paints words as brush strokes on a new layer.
fn anim_text(st: &mut Studio, a: &J) -> R<()> {
    let words: String = string(a, "text").map(str::trim).filter(|t| !t.is_empty()).ok_or("\"text\" is required.")?.chars().take(80).collect();
    let size = num(a, "size").unwrap_or(st.doc.h as f32 / 12.0).clamp(6.0, 2000.0);
    let (x, y) = (num(a, "x").unwrap_or(st.doc.w as f32 * 0.06), num(a, "y").unwrap_or(st.doc.h as f32 * 0.08));
    let color = color_arg(a, "color")?.unwrap_or(st.color);
    let paths = lettering::paths(&words, x, y, size);
    if paths.is_empty() {
        return Err("Only letters A-Z, digits and ! ? . - can be lettered.".into());
    }
    let mut b = brush::find_preset("G-Pen").unwrap_or_default();
    b.size = (size * 0.17).clamp(1.0, 1000.0);
    b.pressure_size = 0.2;
    b.taper_start = 0.0;
    b.taper_end = 0.0;
    let name = string(a, "name").map(String::from).unwrap_or_else(|| format!("Text {words}").chars().take(40).collect());
    st.doc.add_layer(Some(&name), Some(st.doc.layers.len()))?;
    let hand = Hand { wobble: size / 90.0, pressure: 0.2, passes: 1, seed: 7 }.clamped();
    for (n, path) in paths.iter().enumerate() {
        let pts: Vec<SPoint> = path.iter().map(|p| SPoint::new(p.0, p.1, 1.0)).collect();
        let pts = hand::pass(&pts, &hand, n as u32, 0, false);
        let r = brush::render_stroke(&mut st.doc, &b, color, &pts, false, false)?;
        st.replay.record(&st.doc, r);
    }
    Ok(())
}

fn anim_effect(st: &mut Studio, a: &J) -> R<()> {
    let kind = string(a, "type").and_then(FxKind::from_name).ok_or("type is glitch, blur, shake, flash or fade.")?;
    let last = st.doc.anim.frames - 1;
    let start = int(a, "start").unwrap_or(0).clamp(0, last as i64) as u32;
    let end = int(a, "end").unwrap_or(start as i64 + 3).clamp(start as i64, last as i64) as u32;
    let strength = match kind {
        FxKind::Flash | FxKind::Fade => num(a, "strength").unwrap_or(1.0).clamp(0.0, 1.0),
        _ => num(a, "strength").unwrap_or(8.0).clamp(0.0, 256.0),
    };
    if st.doc.anim.effects.len() >= 100 {
        return Err("100 effects is the limit.".into());
    }
    st.doc.anim.effects.push(Fx { kind, start, end, strength });
    Ok(())
}

fn anim_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").unwrap_or("info");
    match action {
        "info" => return Ok(text(anim_info(st))),
        "view" => {
            let r = Renderer::new(&st.doc, int(a, "max_size").unwrap_or(512).clamp(64, 1024) as usize);
            // One frame, or a sheet of evenly spaced frames, left to right.
            let list: Vec<u32> = match int(a, "frame") {
                Some(_) => vec![frame_arg(st, a)?],
                None => {
                    let n = int(a, "count").unwrap_or(4).clamp(2, 8) as u32;
                    (0..n).map(|i| i * (st.doc.anim.frames - 1) / (n - 1)).collect()
                }
            };
            let wide = r.w * list.len();
            let mut sheet = vec![255u8; wide * r.h * 4];
            for (k, f) in list.iter().enumerate() {
                let px = r.frame(&st.doc, *f);
                for y in 0..r.h {
                    for x in 0..r.w {
                        let s = &px[(y * r.w + x) * 4..][..4];
                        let o = (y * wide + k * r.w + x) * 4;
                        for c in 0..3 {
                            sheet[o + c] = s[c].saturating_add(255 - s[3]);
                        }
                    }
                }
            }
            let png = io::encode_png(&sheet, wide, r.h)?;
            let mut out = text(json!({"ok": true, "frames_shown": list, "order": "left to right"}));
            out.push(json!({"type": "image", "data": b64::encode(&png), "mimeType": "image/png"}));
            return Ok(out);
        }
        // Numbered PNG frames, for a video editor that adds the music.
        "export_frames" => {
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let r = Renderer::new(&st.doc, int(a, "max_size").unwrap_or(1080).clamp(64, 2048) as usize);
            let mut folder = String::new();
            for n in 0..st.doc.anim.frames {
                let path = Studio::default_dir().join(format!("frames-{t}")).join(format!("frame-{:04}.png", n + 1));
                let target = access::resolve_write(&path.to_string_lossy(), &Studio::default_dir(), &st.grants)?;
                access::write_atomic(&target, &io::encode_png_fast(&solid_frame(&st.doc, &r, n), r.w, r.h)?)?;
                publish(&target.to_string_lossy());
                folder = target.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
            }
            return Ok(text(json!({"ok": true, "folder": folder, "frames": st.doc.anim.frames, "fps": st.doc.anim.fps, "width": r.w, "height": r.h})));
        }
        // The drawing process as a looping GIF, the finished picture held at the end.
        "export_replay" => {
            st.replay.sync(&st.doc, st.doc_epoch);
            if st.replay.steps() == 0 {
                return Err("Nothing has been drawn since this canvas was opened.".into());
            }
            let mp4 = wants_mp4(a)?;
            let ext = if mp4 { "mp4" } else { "gif" };
            let seconds = num(a, "seconds").unwrap_or(15.0).clamp(2.0, 60.0);
            let mut steps = st.replay.timeline((seconds * 20.0).min(400.0) as usize);
            let fps = ((steps.len() as f32 / seconds).round() as u32).clamp(1, 25);
            steps.extend(std::iter::repeat_n(st.replay.steps(), fps as usize * 2));
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let path = string(a, "path").map(String::from).unwrap_or_else(|| Studio::default_dir().join(format!("replay-{t}.{ext}")).to_string_lossy().into_owned());
            let target = access::resolve_write_ext(&path, &Studio::default_dir(), &st.grants, &[ext])?;
            let replay = &st.replay;
            let (mut buf, mut at) = (replay.frame(0), 0);
            let frame = |i: u32| {
                let to = steps[i as usize];
                if to < at {
                    (buf, at) = (replay.frame(to), to);
                }
                replay.advance(&mut buf, at, to);
                at = to;
                let mut px = buf.clone();
                for p in px.chunks_exact_mut(4) {
                    let white = 255 - p[3];
                    for c in &mut p[..3] {
                        *c = c.saturating_add(white);
                    }
                    p[3] = 255;
                }
                px
            };
            if mp4 {
                mp4::export(&target, replay.w, replay.h, steps.len() as u32, fps, frame)?;
            } else {
                access::write_atomic(&target, &gif::encode(replay.w, replay.h, steps.len() as u32, frame, fps)?)?;
            }
            let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            let target = target.to_string_lossy().into_owned();
            return Ok(text(json!({"ok": true, "path": target, "frames": steps.len(), "fps": fps, "bytes": bytes, "shared_path": publish(&target)})));
        }
        "export" => {
            let mp4 = wants_mp4(a)?;
            let ext = if mp4 { "mp4" } else { "gif" };
            let path = match string(a, "path") {
                Some(p) => p.to_string(),
                None => {
                    let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    Studio::default_dir().join(format!("animation-{t}.{ext}")).to_string_lossy().into_owned()
                }
            };
            let target = access::resolve_write_ext(&path, &Studio::default_dir(), &st.grants, &[ext])?;
            let (side, most) = if mp4 { (1080, 1920) } else { (600, 1024) };
            let r = Renderer::new(&st.doc, int(a, "max_size").unwrap_or(side).clamp(64, most) as usize);
            let count = st.doc.anim.frames;
            if !mp4 && r.w * r.h * count as usize > 200_000_000 {
                return Err("That GIF is too large; lower max_size or frames.".into());
            }
            let fps = st.doc.anim.fps;
            if mp4 {
                // A video does not loop by itself, so a short animation is repeated to about 5 s.
                let loops = int(a, "loops").map(|n| n.clamp(1, 20) as u32).unwrap_or_else(|| (fps * 5).div_ceil(count.max(1)).clamp(1, 20));
                mp4::export(&target, r.w, r.h, count * loops, fps, |n| solid_frame(&st.doc, &r, n % count))?;
            } else {
                access::write_atomic(&target, &gif::encode(r.w, r.h, count, |n| solid_frame(&st.doc, &r, n), fps)?)?;
            }
            let bytes = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
            let target = target.to_string_lossy().into_owned();
            return Ok(text(json!({"ok": true, "path": target, "width": r.w, "height": r.h, "frames": count, "bytes": bytes, "shared_path": publish(&target)})));
        }
        "settings" => {
            if let Some(n) = int(a, "frames") {
                st.doc.anim.frames = n.clamp(1, MAX_FRAMES as i64) as u32;
            }
            if let Some(n) = int(a, "fps") {
                st.doc.anim.fps = n.clamp(1, 50) as u32;
            }
        }
        "key" => match a.get("keys").and_then(J::as_array) {
            Some(list) => {
                if list.is_empty() || list.len() > 500 {
                    return Err("Give 1 to 500 keys per call.".into());
                }
                // All or nothing.
                let before = st.doc.anim.clone();
                for (n, k) in list.iter().enumerate() {
                    if let Err(e) = set_key(st, k) {
                        st.doc.anim = before;
                        return Err(format!("key {n}: {e}"));
                    }
                }
            }
            None => set_key(st, a)?,
        },
        "text" => anim_text(st, a)?,
        "warp" => anim_warp(st, a)?,
        "delete_warp" => {
            let (_, id) = anim_layer(st, &a["layer"])?;
            let t = st.doc.anim.tracks.get_mut(&id).ok_or("That layer has no warp.")?;
            match int(a, "frame") {
                Some(f) => {
                    t.warps.remove(&(f.max(0) as u32)).ok_or("There is no warp on that frame.")?;
                }
                None => t.warps.clear(),
            }
        }
        "effect" => anim_effect(st, a)?,
        "delete_effect" => {
            let n = int(a, "number").filter(|n| *n >= 1 && *n as usize <= st.doc.anim.effects.len()).ok_or("\"number\" is the effect's number from info.")?;
            st.doc.anim.effects.remove(n as usize - 1);
        }
        "delete_key" => {
            let id = anim_target(st, a)?;
            let t = st.doc.anim.tracks.get_mut(&id).ok_or("That layer has no keys.")?;
            match int(a, "frame") {
                Some(f) => {
                    t.keys.remove(&(f.max(0) as u32)).ok_or("There is no key on that frame.")?;
                }
                None => t.keys.clear(),
            }
        }
        "pivot" => {
            let (_, id) = anim_layer(st, &a["layer"])?;
            let p = num(a, "x").zip(num(a, "y"));
            st.doc.anim.tracks.entry(id).or_default().pivot = p;
        }
        "parent" => {
            let (_, id) = anim_layer(st, &a["layer"])?;
            let parent = match a.get("parent").filter(|v| !v.is_null()) {
                Some(v) => Some(anim_layer(st, v)?.1),
                None => None,
            };
            if parent.is_some_and(|p| st.doc.anim.would_loop(id, p)) {
                return Err("A layer cannot follow itself or one of its own children.".into());
            }
            st.doc.anim.tracks.entry(id).or_default().parent = parent;
        }
        "clear" => {
            st.doc.anim.tracks.clear();
            st.doc.anim.effects.clear();
        }
        other => return Err(format!("Unknown animation action \"{other}\". Use info, settings, key, delete_key, pivot, parent, effect, delete_effect, text, warp, delete_warp, clear, view, export, export_frames or export_replay.")),
    }
    // Marks the project as changed so it is saved.
    let all = IRect::new(0, 0, st.doc.w as i32, st.doc.h as i32);
    st.doc.bump(all);
    if action != "text" {
        st.doc.anim.rev += 1;
    }
    Ok(text(anim_info(st)))
}

// ── draw_brush / draw_color / draw_symmetry ──────────────────────────────────

fn brush_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").unwrap_or("set");
    match action {
        "list" => Ok(text(json!({"presets": brush::presets().iter().map(brush_json).collect::<Vec<_>>(), "saved": st.custom.iter().map(brush_json).collect::<Vec<_>>()}))),
        "save" => {
            let name: String = string(a, "name").map(str::trim).filter(|n| !n.is_empty()).ok_or("\"name\" is required.")?.chars().take(40).collect();
            if brush::find_preset(&name).is_some() {
                return Err(format!("\"{name}\" is a built-in preset; choose another name."));
            }
            st.custom.retain(|b| !b.name.eq_ignore_ascii_case(&name));
            if st.custom.len() >= 32 {
                return Err("32 saved brushes is the limit; delete one first.".into());
            }
            st.custom.push(Brush { name, ..st.brush.clone() });
            // Makes the autosave rewrite its settings file.
            st.ref_epoch += 1;
            Ok(text(json!({"ok": true, "saved": st.custom.iter().map(|b| b.name.as_str()).collect::<Vec<_>>()})))
        }
        "delete" => {
            let name = string(a, "name").ok_or("\"name\" is required.")?;
            let before = st.custom.len();
            st.custom.retain(|b| !b.name.eq_ignore_ascii_case(name));
            if st.custom.len() == before {
                return Err(format!("No saved brush \"{name}\"."));
            }
            st.ref_epoch += 1;
            Ok(text(json!({"ok": true})))
        }
        "set" | "get" => {
            if action == "set" {
                let mut b = st.brush.clone();
                let saved = string(a, "preset").and_then(|p| st.custom.iter().find(|c| c.name.eq_ignore_ascii_case(p)));
                match saved {
                    Some(c) => {
                        b = c.clone();
                        let mut rest = a.clone();
                        rest.as_object_mut().map(|o| o.remove("preset"));
                        apply_brush(&mut b, &rest)?;
                    }
                    None => apply_brush(&mut b, a)?,
                }
                st.brush = b;
            }
            Ok(text(json!({"ok": true, "brush": brush_json(&st.brush)})))
        }
        other => Err(format!("Unknown brush action \"{other}\". Use set, get, list, save or delete.")),
    }
}

fn pick_color(st: &Studio, a: &J) -> R<Rgba> {
    let (x, y) = (int(a, "x").ok_or("\"x\" and \"y\" are required to pick a color.")?, int(a, "y").ok_or("\"x\" and \"y\" are required to pick a color.")?);
    let d = &st.doc;
    if x < 0 || y < 0 || x >= d.w as i64 || y >= d.h as i64 {
        return Err(format!("({x}, {y}) is outside the canvas."));
    }
    if string(a, "source") == Some("reference") {
        let r = st.reference.as_ref().ok_or(NO_REFERENCE)?;
        let radius = num(a, "radius").unwrap_or(0.0).clamp(0.0, 64.0);
        let c = r.sample(d.w, d.h, x as f32 + 0.5, y as f32 + 0.5, radius).ok_or("That point has no reference picture under it (the gray bars).")?;
        return Ok(Rgba::new(c[0], c[1], c[2], 255));
    }
    let rect = IRect::new(x as i32, y as i32, x as i32 + 1, y as i32 + 1);
    let mut px = [0u8; 4];
    let only = if string(a, "sample") == Some("layer") { Some(d.active) } else { None };
    d.composite_into(rect, &mut px, &CompositeOpts { paper: only.is_none(), only_layer: only });
    Ok(super::color::unpremul(px))
}

fn color_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").unwrap_or("set");
    match action {
        "set" => {
            if let Some(c) = color_arg(a, "color")? {
                st.color = c;
            }
            if let Some(c) = color_arg(a, "secondary")? {
                st.color2 = c;
            }
        }
        "get" => {}
        "swap" => st.swap_colors(),
        "pick" => {
            let c = pick_color(st, a)?;
            if boolean(a, "set") != Some(false) {
                st.color = c;
            }
            return Ok(text(json!({"ok": true, "picked": c.to_hex(), "color": st.color.to_hex()})));
        }
        "palette_add" => {
            let c = color_arg(a, "color")?.unwrap_or(st.color);
            st.add_swatch(c);
        }
        "palette_remove" => {
            let c = color_arg(a, "color")?.ok_or("\"color\" is required.")?;
            st.palette.retain(|p| *p != c);
        }
        "palette" | "palette_list" => {}
        "ramp" => {
            let steps = match string(a, "material") {
                Some(m) => palette::ramp(m).ok_or_else(|| format!("Unknown material \"{m}\". Use one of {}, or give \"color\" instead.", palette::names().join(", ")))?,
                None => palette::ramp_from(color_arg(a, "color")?.ok_or_else(|| format!("ramp needs \"material\" ({}) or a base \"color\".", palette::names().join(", ")))?),
            };
            if boolean(a, "add") == Some(true) {
                for (_, c) in &steps {
                    st.add_swatch(*c);
                }
            }
            let colors: Vec<J> = steps.iter().map(|(role, c)| json!({"role": role, "color": c.to_hex()})).collect();
            return Ok(text(json!({"ok": true, "ramp": colors, "materials": palette::names()})));
        }
        "guide" => {
            let parts: Vec<&str> = palette::PARTS.iter().map(|(n, _)| *n).collect();
            let part = string(a, "part").unwrap_or("skin");
            let guide = palette::guide(part).ok_or_else(|| format!("Unknown part \"{part}\". Use {}.", parts.join(", ")))?;
            return Ok(text(json!({"ok": true, "part": part, "guide": guide, "parts": parts})));
        }
        other => return Err(format!("Unknown color action \"{other}\". Use set, get, swap, pick, ramp, guide, palette_add or palette_remove.")),
    }
    Ok(text(json!({"ok": true, "color": st.color.to_hex(), "secondary": st.color2.to_hex(), "palette": st.palette.iter().map(|c| c.to_hex()).collect::<Vec<_>>()})))
}

fn symmetry_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let mode = string(a, "mode").unwrap_or("get");
    st.doc.symmetry = match mode {
        "get" => st.doc.symmetry,
        "none" | "off" => Symmetry::None,
        "horizontal" => Symmetry::Horizontal,
        "vertical" => Symmetry::Vertical,
        "both" => Symmetry::Both,
        "radial" => Symmetry::Radial(int(a, "count").unwrap_or(6).clamp(2, 16) as u8),
        other => return Err(format!("Unknown symmetry \"{other}\". Use none, horizontal, vertical, both or radial.")),
    };
    Ok(text(json!({"ok": true, "symmetry": st.doc.symmetry.name(), "note": "Strokes and shapes are mirrored across the canvas center (radial: rotated around it)."})))
}

// ── draw_stroke / draw_shape ─────────────────────────────────────────────────

/// `hand: {wobble, pressure, passes, seed}`, or `true` for gentle defaults.
fn hand_arg(v: Option<&J>) -> Option<Hand> {
    let v = v?;
    if v.as_bool() == Some(false) || v.is_null() {
        return None;
    }
    let h = Hand {
        wobble: num(v, "wobble").unwrap_or(1.5),
        pressure: num(v, "pressure").unwrap_or(0.5),
        passes: int(v, "passes").unwrap_or(1).max(1) as u32,
        seed: int(v, "seed").unwrap_or(1) as u32,
    };
    Some(h.clamped())
}

fn stroke(st: &mut Studio, a: &J) -> R<Vec<J>> {
    use_layer(st, a)?;
    let list = a.get("strokes").and_then(J::as_array).ok_or("\"strokes\" (an array of {points: [[x,y],...]}) is required.")?;
    if list.is_empty() || list.len() > MAX_STROKES {
        return Err(format!("Give 1 to {MAX_STROKES} strokes per call."));
    }
    let mut total = 0usize;
    let mut dirty = IRect::EMPTY;
    for (n, s) in list.iter().enumerate() {
        let mut pts = spoints(s.get("points").ok_or_else(|| format!("stroke {n}: \"points\" is required."))?).map_err(|e| format!("stroke {n}: {e}"))?;
        total += pts.len();
        if total > MAX_POINTS {
            return Err(format!("At most {MAX_POINTS} points per call."));
        }
        if pts.is_empty() {
            return Err(format!("stroke {n}: needs at least one point."));
        }
        if let Some(p) = num(s, "pressure") {
            for q in pts.iter_mut() {
                q.p = p.clamp(0.0, 1.0);
            }
        }
        let mut b = st.brush.clone();
        if let Some(extra) = s.get("brush") {
            apply_with_saved(&mut b, &st.custom, extra).map_err(|e| format!("stroke {n}: {e}"))?;
        }
        apply_with_saved(&mut b, &st.custom, s).map_err(|e| format!("stroke {n}: {e}"))?;
        let c = color_arg(s, "color").map_err(|e| format!("stroke {n}: {e}"))?.unwrap_or(st.color);
        let smooth = boolean(s, "smooth").or_else(|| boolean(a, "smooth")).unwrap_or(true);
        let hand = hand_arg(s.get("hand").or_else(|| a.get("hand")));
        let passes = hand.map_or(1, |h| h.passes);
        for k in 0..passes {
            let path = match &hand {
                Some(h) => hand::pass(&pts, h, n as u32, k, smooth),
                None => pts.clone(),
            };
            let r = brush::render_stroke(&mut st.doc, &b, c, &path, smooth, false).map_err(|e| format!("stroke {n}: {e}"))?;
            st.replay.record(&st.doc, r);
            dirty = dirty.union(r);
        }
    }
    done(st, dirty, json!({"strokes": list.len(), "points": total}))
}

struct Outline {
    pts: Vec<(f32, f32)>,
    closed: bool,
}

fn shape_outline(s: &J) -> R<Outline> {
    let kind = string(s, "type").ok_or("a shape needs \"type\": line, polyline, rect, ellipse, polygon, regular_polygon, star or bezier.")?;
    let box_of = |s: &J| -> R<(f32, f32, f32, f32)> {
        let (x, y) = (need_num(s, "x")?, need_num(s, "y")?);
        Ok((x, y, need_num(s, "width").or_else(|_| need_num(s, "w"))?, need_num(s, "height").or_else(|_| need_num(s, "h"))?))
    };
    Ok(match kind {
        "line" => {
            let from = xy(s.get("from").ok_or("a line needs \"from\" and \"to\".")?)?;
            let to = xy(s.get("to").ok_or("a line needs \"from\" and \"to\".")?)?;
            Outline { pts: vec![from, to], closed: false }
        }
        "polyline" => Outline { pts: points(s.get("points").ok_or("\"points\" is required.")?)?, closed: boolean(s, "closed") == Some(true) },
        "polygon" => Outline { pts: points(s.get("points").ok_or("\"points\" is required.")?)?, closed: true },
        "rect" => {
            let (x, y, w, h) = box_of(s)?;
            Outline { pts: raster::round_rect_points(x, y, x + w, y + h, num(s, "radius").unwrap_or(0.0)), closed: true }
        }
        "ellipse" => {
            let pts = if let (Some(cx), Some(cy), Some(rx), Some(ry)) = (num(s, "cx"), num(s, "cy"), num(s, "rx"), num(s, "ry")) {
                raster::ellipse_points(cx, cy, rx.abs(), ry.abs())
            } else {
                let (x, y, w, h) = box_of(s)?;
                raster::ellipse_points(x + w / 2.0, y + h / 2.0, w.abs() / 2.0, h.abs() / 2.0)
            };
            Outline { pts, closed: true }
        }
        "regular_polygon" | "star" => {
            let (cx, cy, r) = (need_num(s, "cx")?, need_num(s, "cy")?, need_num(s, "radius")?);
            let n = int(s, "sides").or_else(|| int(s, "points")).unwrap_or(if kind == "star" { 5 } else { 6 }).clamp(3, 64) as usize;
            let rot = num(s, "rotation").unwrap_or(-90.0).to_radians();
            let inner = num(s, "inner_ratio").unwrap_or(0.45).clamp(0.05, 0.95);
            let mut pts = Vec::new();
            let steps = if kind == "star" { n * 2 } else { n };
            for k in 0..steps {
                let rr = if kind == "star" && k % 2 == 1 { r * inner } else { r };
                let ang = rot + std::f32::consts::TAU * k as f32 / steps as f32;
                pts.push((cx + rr * ang.cos(), cy + rr * ang.sin()));
            }
            Outline { pts, closed: true }
        }
        "bezier" => {
            let p = points(s.get("points").ok_or("\"points\" is required: 4 points, or 3n+1 for a chain of cubic curves.")?)?;
            if p.len() < 4 || (p.len() - 1) % 3 != 0 {
                return Err("A bezier needs 4 points (start, control, control, end), or 3n+1 points for a chain.".into());
            }
            let mut pts: Vec<(f32, f32)> = Vec::new();
            for seg in p.windows(4).step_by(3) {
                let curve = raster::flatten_cubic([seg[0], seg[1], seg[2], seg[3]]);
                if pts.is_empty() {
                    pts.extend(curve);
                } else {
                    pts.extend(curve.into_iter().skip(1));
                }
            }
            Outline { pts, closed: boolean(s, "closed") == Some(true) }
        }
        other => return Err(format!("Unknown shape type \"{other}\".")),
    })
}

fn shape(st: &mut Studio, a: &J) -> R<Vec<J>> {
    use_layer(st, a)?;
    let list = a.get("shapes").and_then(J::as_array).ok_or("\"shapes\" (an array of shapes) is required.")?;
    if list.is_empty() || list.len() > MAX_SHAPES {
        return Err(format!("Give 1 to {MAX_SHAPES} shapes per call."));
    }
    let mut dirty = IRect::EMPTY;
    for (n, s) in list.iter().enumerate() {
        let wrap = |e: String| format!("shape {n}: {e}");
        let o = shape_outline(s).map_err(wrap)?;
        if o.pts.len() < 2 {
            return Err(format!("shape {n}: needs at least two points."));
        }
        let fill_c = color_arg(s, "fill").map_err(wrap)?;
        if let Some(c) = fill_c {
            if !o.closed && s.get("type").and_then(J::as_str) != Some("bezier") && s.get("type").and_then(J::as_str) != Some("polyline") {
                return Err(format!("shape {n}: only closed shapes can be filled."));
            }
            if o.pts.len() >= 3 {
                let r = fill::fill_polygon(&mut st.doc, &o.pts, c, num(s, "fill_opacity").unwrap_or(1.0)).map_err(wrap)?;
                dirty = dirty.union(r);
            }
        }
        let stroke_on = boolean(s, "stroke").unwrap_or(true);
        if stroke_on {
            let mut b = st.brush.clone();
            if let Some(extra) = s.get("brush") {
                apply_with_saved(&mut b, &st.custom, extra).map_err(wrap)?;
            }
            apply_with_saved(&mut b, &st.custom, s).map_err(wrap)?;
            let c = color_arg(s, "color").map_err(wrap)?.unwrap_or(st.color);
            let mut pts: Vec<SPoint> = o.pts.iter().map(|(x, y)| SPoint::new(*x, *y, 1.0)).collect();
            if o.closed {
                if let Some(first) = pts.first().copied() {
                    pts.push(first);
                }
            }
            let r = brush::render_stroke(&mut st.doc, &b, c, &pts, false, false).map_err(wrap)?;
            dirty = dirty.union(r);
        }
    }
    done(st, dirty, json!({"shapes": list.len()}))
}

// ── draw_fill ────────────────────────────────────────────────────────────────

fn fill_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    use_layer(st, a)?;
    let mode = string(a, "mode").unwrap_or("bucket");
    let color = color_arg(a, "color")?.unwrap_or(st.color);
    let opacity = num(a, "opacity").unwrap_or(1.0).clamp(0.0, 1.0);
    let dirty = match mode {
        "bucket" => {
            let (x, y) = (int(a, "x").ok_or("\"x\" and \"y\" are required for a bucket fill.")?, int(a, "y").ok_or("\"x\" and \"y\" are required for a bucket fill.")?);
            let o = BucketOpts {
                tolerance: int(a, "tolerance").unwrap_or(24).clamp(0, 255) as u8,
                contiguous: boolean(a, "contiguous").unwrap_or(true),
                sample_all: string(a, "sample") == Some("canvas"),
                expand: int(a, "expand").unwrap_or(1).clamp(0, 32) as usize,
                opacity,
            };
            fill::bucket(&mut st.doc, x as i32, y as i32, color, &o)?
        }
        "all" => fill::fill_all(&mut st.doc, color, opacity)?,
        "clear" => fill::clear(&mut st.doc)?,
        "gradient" => {
            let kind = match string(a, "kind").unwrap_or("linear") {
                "linear" => GradientKind::Linear,
                "radial" => GradientKind::Radial,
                _ => return Err("gradient kind is linear or radial.".into()),
            };
            let from = xy(a.get("from").ok_or("A gradient needs \"from\" and \"to\" points.")?)?;
            let to = xy(a.get("to").ok_or("A gradient needs \"from\" and \"to\" points.")?)?;
            let mut stops: Vec<(f32, Rgba)> = Vec::new();
            if let Some(list) = a.get("stops").and_then(J::as_array) {
                for (i, s) in list.iter().enumerate() {
                    let pos = num(s, "pos").or_else(|| num(s, "position")).unwrap_or(i as f32 / (list.len().max(2) - 1) as f32);
                    stops.push((pos, color_from(s.get("color").unwrap_or(s))?));
                }
            } else if let Some(list) = a.get("colors").and_then(J::as_array) {
                let n = list.len().max(2) - 1;
                for (i, c) in list.iter().enumerate() {
                    stops.push((i as f32 / n as f32, color_from(c)?));
                }
            } else {
                stops = vec![(0.0, st.color), (1.0, st.color2)];
            }
            fill::gradient(&mut st.doc, kind, from, to, &stops, opacity)?
        }
        other => return Err(format!("Unknown fill mode \"{other}\". Use bucket, all, clear or gradient.")),
    };
    done(st, dirty, json!({"mode": mode}))
}

// ── draw_select ──────────────────────────────────────────────────────────────

fn select_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").unwrap_or("info");
    let mode = match string(a, "mode") {
        Some(m) => Mode::from_name(m).ok_or("mode is replace, add, subtract or intersect.")?,
        None => Mode::Replace,
    };
    let (w, h) = (st.doc.w, st.doc.h);
    let combine = |st: &mut Studio, mask: Vec<u8>| {
        let sel = select::combine(st.doc.selection.as_ref(), mask, mode, w, h);
        st.doc.set_selection(Some(sel));
    };
    match action {
        "info" => {}
        "none" => st.doc.set_selection(None),
        "all" => st.doc.set_selection(Some(Selection::full(w, h))),
        "invert" => {
            let base = st.doc.selection.clone().unwrap_or_else(|| Selection::empty(w, h));
            st.doc.set_selection(Some(select::invert(&base)));
        }
        "rect" | "ellipse" => {
            let (x, y) = (need_num(a, "x")?, need_num(a, "y")?);
            let (bw, bh) = (need_num(a, "width").or_else(|_| need_num(a, "w"))?, need_num(a, "height").or_else(|_| need_num(a, "h"))?);
            let mask = if action == "rect" { select::rect(x, y, x + bw, y + bh, w, h) } else { select::ellipse(x, y, x + bw, y + bh, w, h) };
            combine(st, mask);
        }
        "polygon" | "lasso" => {
            let pts = points(a.get("points").ok_or("\"points\" is required.")?)?;
            if pts.len() < 3 {
                return Err("A polygon selection needs at least 3 points.".into());
            }
            combine(st, select::polygon(&pts, w, h));
        }
        "wand" => {
            use_layer(st, a)?;
            let (x, y) = (int(a, "x").ok_or("\"x\" and \"y\" are required.")?, int(a, "y").ok_or("\"x\" and \"y\" are required.")?);
            // flood_mask reads premultiplied pixels (and compares them as straight color).
            let reference = if string(a, "sample") == Some("canvas") {
                let mut px = st.doc.flatten_straight(&CompositeOpts { paper: true, only_layer: None });
                super::doc::straight_to_premul(&mut px);
                px
            } else {
                st.doc.active_layer().px.clone()
            };
            let mask = select::wand(&reference, w, h, x as i32, y as i32, int(a, "tolerance").unwrap_or(32).clamp(0, 255) as u8, boolean(a, "contiguous").unwrap_or(true))
                .ok_or_else(|| format!("({x}, {y}) is outside the canvas."))?;
            combine(st, mask);
        }
        "feather" | "grow" | "shrink" => {
            let base = st.doc.selection.clone().ok_or("There is no selection to change.")?;
            let n = int(a, "amount").or_else(|| int(a, "radius")).unwrap_or(2).clamp(1, 64) as usize;
            let s = match action {
                "feather" => select::feather(&base, w, h, n),
                "grow" => select::grow(&base, w, h, n),
                _ => select::shrink(&base, w, h, n),
            };
            st.doc.set_selection(Some(s));
        }
        other => return Err(format!("Unknown selection action \"{other}\". Use rect, ellipse, polygon, wand, all, none, invert, feather, grow or shrink.")),
    }
    Ok(text(json!({"ok": true, "selection": selection_json(st)})))
}

// ── draw_filter ──────────────────────────────────────────────────────────────

fn filter_from(a: &J) -> R<Filter> {
    let name = string(a, "filter").ok_or_else(|| format!("\"filter\" is required: {}.", FILTER_NAMES.join(", ")))?;
    Ok(match name {
        "gaussian_blur" | "blur" => Filter::GaussianBlur { radius: num(a, "radius").unwrap_or(4.0).clamp(0.0, 200.0) },
        "motion_blur" => Filter::MotionBlur { angle: num(a, "angle").unwrap_or(0.0), distance: num(a, "distance").unwrap_or(16.0).clamp(0.0, 400.0) },
        "sharpen" => Filter::Sharpen { amount: num(a, "amount").unwrap_or(1.0).clamp(0.0, 5.0), radius: num(a, "radius").unwrap_or(2.0).clamp(1.0, 50.0) },
        "brightness_contrast" => Filter::BrightnessContrast { brightness: num(a, "brightness").unwrap_or(0.0), contrast: num(a, "contrast").unwrap_or(0.0) },
        "hue_saturation" => Filter::HueSaturation { hue: num(a, "hue").unwrap_or(0.0), saturation: num(a, "saturation").unwrap_or(0.0), lightness: num(a, "lightness").unwrap_or(0.0) },
        "invert" => Filter::Invert,
        "grayscale" | "greyscale" => Filter::Grayscale,
        "posterize" => Filter::Posterize { levels: int(a, "levels").unwrap_or(4).clamp(2, 64) as u32 },
        "threshold" => Filter::Threshold { level: int(a, "level").unwrap_or(128).clamp(0, 255) as u8 },
        "levels" => Filter::Levels { black: num(a, "black").unwrap_or(0.0), white: num(a, "white").unwrap_or(1.0), gamma: num(a, "gamma").unwrap_or(1.0) },
        "noise" => Filter::Noise { amount: num(a, "amount").unwrap_or(0.1) },
        "pixelate" => Filter::Pixelate { size: int(a, "size").unwrap_or(8).clamp(1, 256) as u32 },
        other => return Err(format!("Unknown filter \"{other}\". Filters: {}.", FILTER_NAMES.join(", "))),
    })
}

fn filter_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    use_layer(st, a)?;
    let f = filter_from(a)?;
    let dirty = filters::apply(&mut st.doc, &f)?;
    done(st, dirty, json!({"filter": f.name()}))
}

// ── draw_transform ───────────────────────────────────────────────────────────

fn transform_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    use_layer(st, a)?;
    let op = string(a, "op").ok_or("\"op\" is required: move, rotate, scale or flip.")?;
    let (px, py) = match a.get("pivot") {
        Some(p) => xy(p)?,
        None => transform::pivot(&st.doc),
    };
    let smooth = boolean(a, "smooth");
    let (m, bilinear) = match op {
        "move" => {
            let (dx, dy) = (num(a, "dx").unwrap_or(0.0), num(a, "dy").unwrap_or(0.0));
            (Affine::translate(dx, dy), smooth.unwrap_or(dx.fract() != 0.0 || dy.fract() != 0.0))
        }
        "rotate" => (Affine::about(px, py, need_num(a, "degrees")?, 1.0, 1.0, 0.0, 0.0), smooth.unwrap_or(true)),
        "scale" => {
            let s = num(a, "scale");
            let (sx, sy) = (num(a, "sx").or(s).unwrap_or(1.0), num(a, "sy").or(s).unwrap_or(1.0));
            if sx.abs() < 0.01 || sy.abs() < 0.01 {
                return Err("The scale is too small.".into());
            }
            (Affine::about(px, py, 0.0, sx, sy, 0.0, 0.0), smooth.unwrap_or(true))
        }
        "flip" => {
            let horizontal = match string(a, "direction").unwrap_or("horizontal") {
                "horizontal" => true,
                "vertical" => false,
                _ => return Err("direction is horizontal or vertical.".into()),
            };
            (if horizontal { Affine::about(px, py, 0.0, -1.0, 1.0, 0.0, 0.0) } else { Affine::about(px, py, 0.0, 1.0, -1.0, 0.0, 0.0) }, false)
        }
        other => return Err(format!("Unknown transform \"{other}\". Use move, rotate, scale or flip.")),
    };
    let dirty = transform::transform_layer(&mut st.doc, &m, bilinear)?;
    done(st, dirty, json!({"op": op, "pivot": [px, py], "on": if st.doc.selection.is_some() { "selection" } else { "layer" }}))
}

// ── draw_edit ────────────────────────────────────────────────────────────────

fn edit_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let action = string(a, "action").ok_or("\"action\" is required: undo, redo, copy, cut, paste or delete.")?;
    match action {
        "undo" | "redo" => {
            let steps = int(a, "steps").unwrap_or(1).clamp(1, 200);
            let mut n = 0;
            for _ in 0..steps {
                let ok = if action == "undo" { st.doc.undo() } else { st.doc.redo() };
                if !ok {
                    break;
                }
                n += 1;
            }
            let (u, r) = st.doc.history_depth();
            Ok(text(json!({"ok": true, "steps": n, "history": {"undo": u, "redo": r}})))
        }
        "cut_to_layer" => {
            use_layer(st, a)?;
            let from = st.doc.active;
            let name = string(a, "name").map(String::from).unwrap_or_else(|| format!("{} part", st.doc.layers[from].name));
            let patch = a["patch"].as_bool().unwrap_or(true);
            let grow = int(a, "grow").unwrap_or(2).clamp(0, 12) as usize;
            let index = cut::cut_to_layer(&mut st.doc, from, &name, patch, grow)?;
            st.doc.selection = None;
            let all = IRect::new(0, 0, st.doc.w as i32, st.doc.h as i32);
            st.doc.bump(all);
            Ok(text(json!({"ok": true, "layer": index, "name": name, "patched": patch})))
        }
        "copy" | "cut" => {
            use_layer(st, a)?;
            let (w, h) = (st.doc.w, st.doc.h);
            let mut px = st.doc.active_layer().px.clone();
            if let Some(s) = &st.doc.selection {
                for i in 0..w * h {
                    let k = s.mask[i] as u32;
                    for c in 0..4 {
                        px[i * 4 + c] = ((px[i * 4 + c] as u32 * k + 127) / 255) as u8;
                    }
                }
            }
            st.clipboard = Some(Clip { px, w, h });
            if action == "cut" {
                fill::clear(&mut st.doc)?;
            }
            Ok(text(json!({"ok": true, "clipboard": true})))
        }
        "paste" => {
            let clip = st.clipboard.clone().ok_or("The clipboard is empty; copy something first.")?;
            if (clip.w, clip.h) != (st.doc.w, st.doc.h) {
                return Err("The clipboard was copied from a canvas of a different size.".into());
            }
            let i = st.doc.add_layer_with_pixels(string(a, "name").unwrap_or("Pasted"), clip.px)?;
            let (dx, dy) = (num(a, "dx").unwrap_or(0.0), num(a, "dy").unwrap_or(0.0));
            if dx != 0.0 || dy != 0.0 {
                let keep = st.doc.selection.take();
                transform::transform_layer(&mut st.doc, &Affine::translate(dx, dy), dx.fract() != 0.0 || dy.fract() != 0.0)?;
                st.doc.selection = keep;
            }
            Ok(text(json!({"ok": true, "layer": i})))
        }
        "delete" => {
            use_layer(st, a)?;
            let r = fill::clear(&mut st.doc)?;
            done(st, r, json!({}))
        }
        other => Err(format!("Unknown edit action \"{other}\". Use undo, redo, copy, cut, paste or delete.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> Studio {
        let mut s = Studio::default();
        s.replace_doc(super::super::doc::Drawing::new(64, 64, Some(Rgba::WHITE)).unwrap());
        s
    }

    fn run(s: &mut Studio, tool: &str, a: J) -> J {
        let r = call(s, tool, &a).unwrap_or_else(|e| panic!("{tool}: {e}"));
        serde_json::from_str(r[0]["text"].as_str().unwrap()).unwrap()
    }

    fn fails(s: &mut Studio, tool: &str, a: J) -> String {
        call(s, tool, &a).unwrap_err()
    }

    fn alpha(s: &Studio, x: usize, y: usize) -> u8 {
        s.doc.active_layer().px[(y * s.doc.w + x) * 4 + 3]
    }

    #[test]
    fn info_describes_the_whole_state() {
        let mut s = st();
        let v = run(&mut s, "draw_info", json!({"presets": true}));
        assert_eq!(v["canvas"]["width"], 64);
        assert_eq!(v["layers"].as_array().unwrap().len(), 1);
        assert_eq!(v["brush"]["name"], "G-Pen");
        assert!(v["brush_presets"].as_array().unwrap().len() >= 25);
        assert_eq!(v["blend_modes"].as_array().unwrap().len(), 19);
        assert_eq!(v["color"], "#000000");
    }

    #[test]
    fn a_stroke_call_draws_and_is_one_undo_step() {
        let mut s = st();
        let v = run(&mut s, "draw_stroke", json!({"strokes": [
            {"points": [[8, 20], [56, 20]], "brush": {"preset": "Technical Pen", "size": 6}, "color": "#ff0000"},
            {"points": [[8, 40], [56, 40]], "smooth": false, "size": 6, "color": "blue"}
        ]}));
        assert_eq!(v["strokes"], 2);
        assert_eq!(alpha(&s, 30, 20), 255);
        assert_eq!(alpha(&s, 30, 40), 255);
        assert_eq!(v["history"]["undo"], 1, "both strokes are one step");
        run(&mut s, "draw_edit", json!({"action": "undo"}));
        assert_eq!(alpha(&s, 30, 20), 0);
        assert_eq!(alpha(&s, 30, 40), 0);
        run(&mut s, "draw_edit", json!({"action": "redo"}));
        assert_eq!(alpha(&s, 30, 20), 255);
    }

    #[test]
    fn stroke_arguments_are_validated_with_useful_messages() {
        let mut s = st();
        assert!(fails(&mut s, "draw_stroke", json!({})).contains("strokes"));
        assert!(fails(&mut s, "draw_stroke", json!({"strokes": []})).contains("1 to"));
        assert!(fails(&mut s, "draw_stroke", json!({"strokes": [{"points": [[1, 2]], "brush": {"preset": "Nope"}}]})).contains("Presets:"));
        assert!(fails(&mut s, "draw_stroke", json!({"strokes": [{"points": [[1, 2]], "color": "not-a-color"}]})).contains("not a color"));
        assert!(fails(&mut s, "draw_stroke", json!({"strokes": [{"points": "x"}]})).contains("points"));
        assert!(fails(&mut s, "draw_stroke", json!({"strokes": [{"points": []}]})).contains("at least one"));
    }

    #[test]
    fn brush_and_color_state_is_set_and_reported() {
        let mut s = st();
        let v = run(&mut s, "draw_brush", json!({"preset": "Airbrush", "size": 33, "opacity": 0.5, "count": 3}));
        assert_eq!(v["brush"]["name"], "Airbrush");
        assert_eq!(v["brush"]["size"], 33.0);
        assert_eq!(v["brush"]["count"], 3);
        let e = run(&mut s, "draw_brush", json!({"eraser": true}));
        assert_eq!(e["brush"]["kind"], "eraser");
        assert!(fails(&mut s, "draw_brush", json!({"kind": "wand"})).contains("kind"));
        let c = run(&mut s, "draw_color", json!({"color": {"h": 120, "s": 1, "v": 1}, "secondary": [1, 2, 3]}));
        assert_eq!(c["color"], "#00ff00");
        assert_eq!(c["secondary"], "#010203");
        assert_eq!(run(&mut s, "draw_color", json!({"action": "swap"}))["color"], "#010203");
        run(&mut s, "draw_color", json!({"action": "palette_add", "color": "#123456"}));
        assert!(run(&mut s, "draw_color", json!({"action": "get"}))["palette"].as_array().unwrap().iter().any(|p| p == "#123456"));
    }

    #[test]
    fn the_eyedropper_reads_the_canvas() {
        let mut s = st();
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#336699"}));
        let v = run(&mut s, "draw_color", json!({"action": "pick", "x": 5, "y": 5}));
        assert_eq!(v["picked"], "#336699");
        assert_eq!(v["color"], "#336699");
        assert!(fails(&mut s, "draw_color", json!({"action": "pick", "x": 500, "y": 5})).contains("outside"));
    }

    #[test]
    fn layers_can_be_managed_and_targeted() {
        let mut s = st();
        run(&mut s, "draw_layer", json!({"action": "add", "name": "Ink", "opacity": 0.5, "blend": "multiply"}));
        let v = run(&mut s, "draw_layer", json!({"action": "list"}));
        let layers = v["layers"].as_array().unwrap();
        assert_eq!(layers.len(), 2);
        assert_eq!(layers[1]["name"], "Ink");
        assert_eq!(layers[1]["blend"], "multiply");
        assert_eq!(v["active_layer"], 1);
        run(&mut s, "draw_stroke", json!({"layer": 0, "strokes": [{"points": [[10, 10], [50, 10]], "size": 4}]}));
        assert_eq!(s.doc.layers[0].px[(10 * 64 + 30) * 4 + 3], 255);
        assert_eq!(s.doc.layers[1].px[(10 * 64 + 30) * 4 + 3], 0);
        run(&mut s, "draw_layer", json!({"action": "set", "layer": "Ink", "visible": false, "locked": true}));
        assert!(fails(&mut s, "draw_stroke", json!({"layer": "Ink", "strokes": [{"points": [[1, 1]]}]})).contains("locked"));
        run(&mut s, "draw_layer", json!({"action": "duplicate", "layer": 0}));
        run(&mut s, "draw_layer", json!({"action": "merge_down", "layer": 1}));
        assert_eq!(s.doc.layers.len(), 2);
        assert!(fails(&mut s, "draw_layer", json!({"action": "set", "layer": "Missing"})).contains("No layer named"));
        assert!(fails(&mut s, "draw_layer", json!({"action": "set", "blend": "sparkle"})).contains("Modes:"));
        assert!(fails(&mut s, "draw_layer", json!({"action": "delete", "layer": 9})).contains("no layer 9"));
    }

    #[test]
    fn shapes_fill_and_stroke() {
        let mut s = st();
        let v = run(&mut s, "draw_shape", json!({"shapes": [
            {"type": "rect", "x": 10, "y": 10, "width": 30, "height": 20, "fill": "#ff0000", "stroke": false},
            {"type": "ellipse", "cx": 32, "cy": 48, "rx": 10, "ry": 6, "color": "#0000ff", "size": 2},
            {"type": "star", "cx": 52, "cy": 12, "radius": 8, "fill": "#00ff00", "stroke": false},
            {"type": "bezier", "points": [[2, 60], [20, 40], [40, 80], [62, 60]], "size": 2},
            {"type": "line", "from": [0, 0], "to": [63, 0], "size": 2}
        ]}));
        assert_eq!(v["shapes"], 5);
        assert_eq!(v["history"]["undo"], 1);
        assert_eq!(alpha(&s, 20, 20), 255);
        assert_eq!(alpha(&s, 32, 48), 0, "an unfilled ellipse is hollow");
        assert_eq!(alpha(&s, 22, 48), 255, "its outline is drawn");
        assert_eq!(alpha(&s, 52, 12), 255);
        assert!(fails(&mut s, "draw_shape", json!({"shapes": [{"type": "hexagon"}]})).contains("Unknown shape"));
        assert!(fails(&mut s, "draw_shape", json!({"shapes": [{"type": "bezier", "points": [[0, 0], [1, 1]]}]})).contains("bezier"));
        assert!(fails(&mut s, "draw_shape", json!({"shapes": [{"type": "line", "from": [0, 0], "to": [5, 5], "fill": "red"}]})).contains("closed"));
    }

    #[test]
    fn fills_selections_and_filters_work_together() {
        let mut s = st();
        run(&mut s, "draw_select", json!({"action": "rect", "x": 0, "y": 0, "width": 32, "height": 64}));
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#ff0000"}));
        assert_eq!(alpha(&s, 10, 10), 255);
        assert_eq!(alpha(&s, 50, 10), 0, "the fill stays inside the selection");
        run(&mut s, "draw_filter", json!({"filter": "invert"}));
        assert_eq!(&s.doc.active_layer().px[(10 * 64 + 10) * 4..(10 * 64 + 10) * 4 + 3], &[0, 255, 255]);
        let sel = run(&mut s, "draw_select", json!({"action": "none"}));
        assert_eq!(sel["selection"]["active"], false);
        run(&mut s, "draw_fill", json!({"mode": "bucket", "x": 50, "y": 50, "color": "#00ff00", "expand": 0}));
        assert_eq!(alpha(&s, 50, 10), 255, "the bucket filled the empty region");
        let g = run(&mut s, "draw_fill", json!({"mode": "gradient", "from": [0, 0], "to": [63, 0], "colors": ["#000000", "#ffffff"]}));
        assert_eq!(g["mode"], "gradient");
        assert!(fails(&mut s, "draw_filter", json!({"filter": "sepia"})).contains("Filters:"));
        assert!(fails(&mut s, "draw_fill", json!({"mode": "bucket"})).contains("\"x\""));
    }

    #[test]
    fn the_wand_selects_by_color() {
        let mut s = st();
        run(&mut s, "draw_shape", json!({"shapes": [{"type": "rect", "x": 10, "y": 10, "width": 20, "height": 20, "fill": "#ff0000", "stroke": false}]}));
        let v = run(&mut s, "draw_select", json!({"action": "wand", "x": 20, "y": 20, "tolerance": 10}));
        assert_eq!(v["selection"]["bounds"]["width"], 20);
        let outside = fails(&mut s, "draw_select", json!({"action": "wand", "x": 99, "y": 1}));
        assert!(outside.contains("outside"));
    }

    #[test]
    fn transforms_move_content_and_respect_the_selection() {
        let mut s = st();
        run(&mut s, "draw_shape", json!({"shapes": [{"type": "rect", "x": 4, "y": 4, "width": 8, "height": 8, "fill": "#000000", "stroke": false}]}));
        run(&mut s, "draw_transform", json!({"op": "move", "dx": 20, "dy": 10}));
        assert_eq!(alpha(&s, 28, 18), 255);
        assert_eq!(alpha(&s, 6, 6), 0);
        run(&mut s, "draw_transform", json!({"op": "flip", "direction": "horizontal"}));
        assert_eq!(alpha(&s, 64 - 28 - 1, 18), 255);
        assert!(fails(&mut s, "draw_transform", json!({"op": "scale", "scale": 0})).contains("small"));
        assert!(fails(&mut s, "draw_transform", json!({})).contains("\"op\""));
    }

    #[test]
    fn copy_paste_and_delete() {
        let mut s = st();
        run(&mut s, "draw_shape", json!({"shapes": [{"type": "rect", "x": 4, "y": 4, "width": 8, "height": 8, "fill": "#000000", "stroke": false}]}));
        run(&mut s, "draw_edit", json!({"action": "copy"}));
        run(&mut s, "draw_edit", json!({"action": "paste", "dx": 30, "dy": 0, "name": "Copy"}));
        assert_eq!(s.doc.layers.len(), 2);
        assert_eq!(s.doc.layers[1].name, "Copy");
        assert_eq!(alpha(&s, 36, 6), 255);
        run(&mut s, "draw_edit", json!({"action": "delete"}));
        assert_eq!(alpha(&s, 36, 6), 0);
        let mut fresh = st();
        assert!(fails(&mut fresh, "draw_edit", json!({"action": "paste"})).contains("empty"));
    }

    #[test]
    fn symmetry_applies_to_strokes() {
        let mut s = st();
        run(&mut s, "draw_symmetry", json!({"mode": "horizontal"}));
        run(&mut s, "draw_stroke", json!({"strokes": [{"points": [[10, 30]], "size": 6}]}));
        assert_eq!(alpha(&s, 10, 30), 255);
        assert_eq!(alpha(&s, 53, 30), 255);
        assert!(fails(&mut s, "draw_symmetry", json!({"mode": "kaleidoscope"})).contains("Unknown symmetry"));
        assert_eq!(run(&mut s, "draw_symmetry", json!({"mode": "radial", "count": 5}))["symmetry"], "radial:5");
    }

    #[test]
    fn the_canvas_can_be_created_resized_and_saved() {
        let mut s = st();
        run(&mut s, "draw_canvas", json!({"action": "new", "width": 40, "height": 30, "paper": "transparent"}));
        assert_eq!((s.doc.w, s.doc.h, s.doc.paper), (40, 30, None));
        run(&mut s, "draw_canvas", json!({"action": "resize", "width": 80, "height": 60, "anchor": "top_left"}));
        assert_eq!((s.doc.w, s.doc.h), (80, 60));
        run(&mut s, "draw_canvas", json!({"action": "rotate", "degrees": 90}));
        assert_eq!((s.doc.w, s.doc.h), (60, 80));
        run(&mut s, "draw_canvas", json!({"action": "crop", "x": 0, "y": 0, "width": 20, "height": 20}));
        assert_eq!((s.doc.w, s.doc.h), (20, 20));
        assert!(fails(&mut s, "draw_canvas", json!({"action": "new", "width": 99999, "height": 5})).contains("too large"));
        let dir = std::env::temp_dir().join(format!("rustudio-api-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        s.grants.push(dir.clone());
        let p = dir.join("a.rsd");
        let v = run(&mut s, "draw_canvas", json!({"action": "save", "path": p.to_str().unwrap()}));
        assert_eq!(v["format"], "rsd");
        run(&mut s, "draw_canvas", json!({"action": "new", "width": 8, "height": 8}));
        let o = run(&mut s, "draw_canvas", json!({"action": "open", "path": p.to_str().unwrap()}));
        assert_eq!(o["canvas"]["width"], 20);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_saved_brush_is_listed_reused_and_deleted() {
        let mut s = st();
        run(&mut s, "draw_brush", json!({"preset": "Pencil", "size": 23}));
        run(&mut s, "draw_brush", json!({"action": "save", "name": "Sketch"}));
        assert!(fails(&mut s, "draw_brush", json!({"action": "save", "name": "pencil"})).contains("built-in"));
        run(&mut s, "draw_brush", json!({"preset": "Airbrush"}));
        let v = run(&mut s, "draw_brush", json!({"preset": "sketch"}));
        assert_eq!(v["brush"]["size"], 23.0);
        assert_eq!(run(&mut s, "draw_brush", json!({"action": "list"}))["saved"].as_array().unwrap().len(), 1);
        run(&mut s, "draw_brush", json!({"action": "delete", "name": "Sketch"}));
        assert!(fails(&mut s, "draw_brush", json!({"preset": "Sketch"})).contains("Presets:"));
        run(&mut s, "draw_brush", json!({"action": "save", "name": "Mine"}));
        run(&mut s, "draw_stroke", json!({"strokes": [{"points": [[5, 5], [40, 40]], "preset": "mine"}]}));
    }

    #[test]
    fn view_returns_a_png_image_and_a_note() {
        let mut s = st();
        run(&mut s, "draw_canvas", json!({"action": "new", "width": 128, "height": 128}));
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#ff0000"}));
        let r = call(&mut s, "draw_view", &json!({"max_size": 64, "grid": 8})).unwrap();
        assert_eq!(r[0]["type"], "image");
        assert_eq!(r[0]["mimeType"], "image/png");
        let png = b64::decode(r[0]["data"].as_str().unwrap()).unwrap();
        let (w, h, px) = io::decode_image(&png).unwrap();
        assert_eq!((w, h), (64, 64));
        assert_eq!(px[3], 255);
        let note: J = serde_json::from_str(r[1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(note["scale"], 0.5);
        let zoom = call(&mut s, "draw_view", &json!({"region": {"x": 0, "y": 0, "width": 8, "height": 8}, "max_size": 64})).unwrap();
        let note: J = serde_json::from_str(zoom[1]["text"].as_str().unwrap()).unwrap();
        assert_eq!(note["scale"], 8.0);
        assert!(call(&mut s, "draw_view", &json!({"region": {"x": 500, "y": 0, "width": 8, "height": 8}})).is_err());
    }

    #[test]
    fn a_read_only_call_leaves_no_history_and_unknown_tools_are_refused() {
        let mut s = st();
        run(&mut s, "draw_info", json!({}));
        let _ = call(&mut s, "draw_view", &json!({}));
        assert!(!s.doc.can_undo());
        assert!(call(&mut s, "draw_nothing", &json!({})).is_err());
        assert_eq!(TOOL_NAMES.len(), 15);
    }

    // ── reference workflow ───────────────────────────────────────────────────

    /// 64 x 48: blue background, a red disc in the middle.
    #[test]
    fn color_ramps_and_painting_guides() {
        let mut s = Studio::default();
        let v = run(&mut s, "draw_color", json!({"action": "ramp", "material": "skin_fair", "add": true}));
        assert!(v["ramp"].as_array().is_some_and(|r| r.iter().any(|c| c["role"] == "base" && c["color"] == "#f3c6ad")));
        assert!(s.palette.iter().any(|c| c.to_hex() == "#f3c6ad"));
        assert!(run(&mut s, "draw_color", json!({"action": "ramp", "color": "#336699"}))["ramp"].as_array().is_some_and(|r| r.len() == 6));
        assert!(run(&mut s, "draw_color", json!({"action": "guide", "part": "eyes"}))["guide"].as_str().is_some_and(|g| g.contains("catchlight")));
        assert!(fails(&mut s, "draw_color", json!({"action": "ramp", "material": "no"})).contains("skin_tan"));
    }

    #[test]
    fn study_views_flip_posterize_and_trace() {
        let mut px = vec![255u8, 0, 0, 255, 0, 0, 255, 255];
        viewfx::flip(&mut px, 2);
        assert_eq!(&px[..4], &[0, 0, 255, 255]);
        viewfx::values(&mut px);
        assert_eq!(&px[..4], &[32, 32, 32, 255]);
        // A hard black/white edge down the middle is traced in red.
        let reference: Vec<u8> = (0..8 * 8).flat_map(|i| if i % 8 < 4 { [0, 0, 0, 255] } else { [255; 4] }).collect();
        let mut under = vec![255u8; 8 * 8 * 4];
        viewfx::edge_lines(&mut under, &reference, 8, 8);
        assert_eq!(&under[(3 * 8 + 3) * 4..][..4], &[230, 40, 40, 255]);
        assert_eq!(&under[(3 * 8 + 1) * 4..][..4], &[255; 4]);
    }

    fn scene_png() -> String {
        let (w, h) = (64usize, 48usize);
        let mut px = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let inside = ((x as f32 - 32.0).powi(2) + (y as f32 - 24.0).powi(2)).sqrt() < 14.0;
                px.extend_from_slice(if inside { &[220u8, 30, 30, 255] } else { &[30u8, 60, 200, 255] });
            }
        }
        b64::encode(&io::encode_png(&px, w, h).unwrap())
    }

    fn image_size(r: &[J]) -> (usize, usize) {
        let png = b64::decode(r[0]["data"].as_str().unwrap()).unwrap();
        let (w, h, _) = io::decode_image(&png).unwrap();
        (w, h)
    }

    fn note(r: &[J]) -> J {
        serde_json::from_str(r.last().unwrap()["text"].as_str().unwrap()).unwrap()
    }

    #[test]
    fn a_reference_on_a_different_shaped_canvas_is_centered_with_a_warning() {
        let mut s = st();
        assert!(fails(&mut s, "draw_view", json!({"source": "reference"})).contains("No reference"));
        assert!(fails(&mut s, "draw_view", json!({"source": "diff"})).contains("No reference"));
        assert!(fails(&mut s, "draw_view", json!({"source": "sideways"})).contains("side_by_side"));
        assert!(fails(&mut s, "draw_color", json!({"action": "pick", "x": 1, "y": 1, "source": "reference"})).contains("No reference"));
        let v = run(&mut s, "draw_canvas", json!({"action": "reference_set", "data": scene_png(), "name": "scene"}));
        assert_eq!(v["reference"]["name"], "scene");
        assert_eq!(v["reference"]["fits_canvas"], J::Null);
        assert_eq!(v["reference"]["fills_canvas"], false);
        assert_eq!(v["reference"]["fit"], json!({"x": 0, "y": 8, "width": 64, "height": 48}));
        assert!(v["warning"].is_string());
        assert_eq!(v["reference"]["palette"].as_array().unwrap().len(), 8.min(v["reference"]["palette"].as_array().unwrap().len()));
        assert!(fails(&mut s, "draw_color", json!({"action": "pick", "x": 5, "y": 2, "source": "reference"})).contains("gray bars"));
        run(&mut s, "draw_canvas", json!({"action": "reference_clear"}));
        assert_eq!(run(&mut s, "draw_canvas", json!({"action": "reference_info"}))["reference"], J::Null);
    }

    #[test]
    fn match_makes_a_canvas_of_the_references_shape_but_only_on_an_empty_one() {
        let mut s = st();
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#000000"}));
        let e = fails(&mut s, "draw_canvas", json!({"action": "reference_set", "data": scene_png(), "canvas": "match"}));
        assert!(e.contains("empty"), "{e}");
        assert!(s.reference.is_none(), "a refused call changes nothing");
        run(&mut s, "draw_canvas", json!({"action": "new", "width": 10, "height": 10}));
        let v = run(&mut s, "draw_canvas", json!({"action": "reference_set", "data": scene_png(), "canvas": "match", "size": 128}));
        assert_eq!((s.doc.w, s.doc.h), (128, 96));
        assert_eq!(v["new_canvas"], json!({"width": 128, "height": 96}));
        assert_eq!(v["reference"]["fills_canvas"], true);
        assert!(v["warning"].is_null());
        assert!(fails(&mut s, "draw_canvas", json!({"action": "reference_set", "data": "!!!"})).contains("base64"));
        assert!(fails(&mut s, "draw_canvas", json!({"action": "reference_set", "data": scene_png(), "canvas": "stretch"})).contains("keep or match"));
    }

    #[test]
    fn the_whole_loop_reference_draw_compare_refine_raises_the_score() {
        let mut s = st();
        run(&mut s, "draw_canvas", json!({"action": "reference_set", "data": scene_png(), "canvas": "match", "size": 64}));
        assert_eq!((s.doc.w, s.doc.h), (64, 48));

        // Analyze: the agent can see the reference, and read its colors.
        let r = call(&mut s, "draw_view", &json!({"source": "reference", "max_size": 128, "grid": 16})).unwrap();
        assert_eq!(image_size(&r), (128, 96));
        let info = run(&mut s, "draw_info", json!({"palette": 2, "samples": [[32, 24], [2, 2]]}));
        let pal: Vec<&str> = info["reference"]["palette"].as_array().unwrap().iter().map(|p| p["color"].as_str().unwrap()).collect();
        assert!(pal.contains(&"#dc1e1e") && pal.contains(&"#1e3cc8"), "{pal:?}");
        assert_eq!(info["samples"][0]["reference"], "#dc1e1e");
        assert_eq!(info["samples"][1]["reference"], "#1e3cc8");
        assert_eq!(info["samples"][0]["canvas"], "#ffffff");
        assert_eq!(info["autosave"]["enabled"], false);
        let pick = run(&mut s, "draw_color", json!({"action": "pick", "x": 32, "y": 24, "source": "reference"}));
        assert_eq!(pick["picked"], "#dc1e1e");

        // Compare a blank canvas.
        let blank = call(&mut s, "draw_view", &json!({"source": "side_by_side", "max_size": 128})).unwrap();
        assert_eq!(image_size(&blank), (128 * 2 + 6, 96));
        let n0 = note(&blank);
        let before = n0["compare"]["similarity"].as_f64().unwrap();
        assert!(before < 70.0, "{before}");
        assert!(!n0["compare"]["worst_areas"].as_array().unwrap().is_empty());
        let w = &n0["compare"]["worst_areas"][0];
        assert!(w["hint"].as_str().unwrap().contains("canvas"), "{w}");
        assert_eq!(n0["compare"]["tiles"]["similarity_percent"].as_array().unwrap().len(), 8);

        // Draw with the picked colors and compare again.
        run(&mut s, "draw_fill", json!({"mode": "all", "color": pal.iter().find(|c| **c == "#1e3cc8").unwrap()}));
        let mid = note(&call(&mut s, "draw_view", &json!({"source": "diff", "max_size": 128, "image": false})).unwrap());
        let mid_score = mid["compare"]["similarity"].as_f64().unwrap();
        assert!(mid_score > before + 10.0, "{mid_score} vs {before}");
        let worst = &mid["compare"]["worst_areas"][0];
        let (wx, wy) = (worst["x"].as_i64().unwrap(), worst["y"].as_i64().unwrap());
        assert!((16..48).contains(&wx) && (10..38).contains(&wy), "the disc is what is missing: {worst}");
        run(&mut s, "draw_shape", json!({"shapes": [{"type": "ellipse", "cx": 32, "cy": 24, "rx": 14, "ry": 14, "fill": "#dc1e1e", "stroke": false}]}));
        let done = note(&call(&mut s, "draw_view", &json!({"metrics": true, "image": false})).unwrap());
        let after = done["compare"]["similarity"].as_f64().unwrap();
        assert!(after > 88.0 && after > mid_score + 5.0, "{after} vs {mid_score}");
        for w in done["compare"]["worst_areas"].as_array().unwrap() {
            let (x, y) = (w["x"].as_i64().unwrap(), w["y"].as_i64().unwrap());
            assert!((16..48).contains(&x) && (6..42).contains(&y), "what is left is only the soft edge of the disc: {w}");
        }

        // A zoom on one area, scored on its own.
        let zoom = note(&call(&mut s, "draw_view", &json!({"source": "overlay", "region": {"x": 16, "y": 8, "width": 32, "height": 32}, "max_size": 64, "grid": 8, "opacity": 0.4})).unwrap());
        assert_eq!(zoom["compare"]["compared_area"], json!({"x": 16, "y": 8, "width": 32, "height": 32}));
        assert!(zoom["compare"]["similarity"].as_f64().unwrap() > 80.0);
        assert!(fails(&mut s, "draw_view", json!({"source": "diff", "region": {"x": 0, "y": 0, "width": 0, "height": 5}})).contains("outside"));
    }

    #[test]
    fn a_region_off_the_reference_is_refused_for_scoring() {
        let mut s = st();
        run(&mut s, "draw_canvas", json!({"action": "reference_set", "data": scene_png()}));
        let e = fails(&mut s, "draw_view", json!({"source": "diff", "region": {"x": 0, "y": 0, "width": 64, "height": 6}}));
        assert!(e.contains("does not touch"), "{e}");
    }

    #[test]
    fn files_are_confined_to_the_drawings_folder_and_picked_folders() {
        let mut s = st();
        let outside = std::env::temp_dir().join(format!("rsd-outside-{}", std::process::id()));
        std::fs::create_dir_all(&outside).unwrap();
        let o = outside.join("x.png");
        std::fs::write(&o, io::encode_png(&[0u8; 16], 2, 2).unwrap()).unwrap();
        for (tool, a) in [
            ("draw_canvas", json!({"action": "open", "path": o.to_str().unwrap()})),
            ("draw_canvas", json!({"action": "import_image", "path": o.to_str().unwrap()})),
            ("draw_canvas", json!({"action": "reference_set", "path": o.to_str().unwrap()})),
            ("draw_canvas", json!({"action": "save", "path": outside.join("y.png").to_str().unwrap()})),
            ("draw_canvas", json!({"action": "save", "path": "../escape.png"})),
            ("draw_canvas", json!({"action": "save", "path": "notes.txt"})),
            ("draw_canvas", json!({"action": "open", "path": "/etc/passwd"})),
        ] {
            let e = fails(&mut s, tool, a.clone());
            assert!(e.contains("outside") || e.contains("..") || e.contains("Only .png"), "{a}: {e}");
        }
        assert!(!outside.join("y.png").exists());
        s.grants.push(outside.clone());
        run(&mut s, "draw_canvas", json!({"action": "reference_set", "path": o.to_str().unwrap()}));
        assert_eq!(s.reference.as_ref().unwrap().name, "x.png");
        let v = run(&mut s, "draw_canvas", json!({"action": "save", "path": "ref-test/relative.png"}));
        assert!(std::path::Path::new(v["path"].as_str().unwrap()).ends_with("ref-test/relative.png"), "{v}");
        let _ = std::fs::remove_dir_all(Studio::default_dir().join("ref-test"));
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn banded_rendering_equals_shrinking_the_whole_picture() {
        let mut s = st();
        run(&mut s, "draw_canvas", json!({"action": "new", "width": 700, "height": 530}));
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#204060"}));
        run(&mut s, "draw_shape", json!({"shapes": [{"type": "ellipse", "cx": 300, "cy": 250, "rx": 200, "ry": 120, "fill": "#e0a030", "stroke": false}, {"type": "star", "cx": 500, "cy": 400, "radius": 90, "fill": "#ffffff", "stroke": false}]}));
        let d = &s.doc;
        let region = IRect::new(37, 11, 690, 523);
        for target in [0.25f32, 0.4, 1.0] {
            let (rw, rh) = (region.width(), region.height());
            let (ow, oh) = (((rw as f32 * target).round() as usize).max(1), ((rh as f32 * target).round() as usize).max(1));
            let got = render_canvas(d, region, target, ow, oh, None, false);
            let mut px = vec![0u8; rw * rh * 4];
            d.composite_into(region, &mut px, &CompositeOpts { paper: true, only_layer: None });
            let f = if target < 1.0 { (1.0 / target).floor() as usize } else { 1 };
            let (src, sw, sh) = box_reduce(&px, rw, rh, f);
            let want = transform::resample(&src, sw, sh, ow, oh, &Affine::scale(sw as f32 / ow as f32, sh as f32 / oh as f32), true);
            assert_eq!(got.len(), want.len());
            for (g, w) in got.chunks_exact(4).zip(want.chunks_exact(4)) {
                assert_eq!(&g[0..3], &w[0..3], "target {target}");
            }
        }
    }

    #[test]
    fn workflow_stage_layers_and_hand_drawn_strokes() {
        let mut s = Studio::default();
        run(&mut s, "draw_layer", json!({"action": "stages", "skip": ["details"]}));
        let names: Vec<String> = s.doc.layers.iter().map(|l| l.name.clone()).collect();
        assert!(names.ends_with(&["Flats", "Shadows", "Highlights", "Construction", "Rough sketch", "Line art"].map(String::from)));
        assert_eq!(s.doc.layers[s.doc.active].name, "Construction");
        let n = s.doc.layers.len();
        run(&mut s, "draw_layer", json!({"action": "stages", "skip": ["details"]}));
        assert_eq!(s.doc.layers.len(), n, "running it twice adds nothing");
        assert!(fails(&mut s, "draw_layer", json!({"action": "stages", "skip": ["ink"]})).contains("Stages:"));
        run(&mut s, "draw_stroke", json!({"hand": {"passes": 3, "wobble": 4}, "strokes": [{"points": [[100, 100], [600, 300]]}]}));
        assert!(s.doc.layers[s.doc.active].px.iter().skip(3).step_by(4).any(|&a| a > 0));
        assert!(fails(&mut s, "draw_canvas", json!({"action": "save", "path": "art.ipv"})).contains("template"));
    }
}
