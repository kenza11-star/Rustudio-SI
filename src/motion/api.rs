//! The Motion X MCP tools. Every change is one undo step.

use std::path::{Path, PathBuf};

use serde_json::{json, Value as J};

use super::anim::{self, Opts};
use super::catalog::catalog;
use super::scene::{shape_templates, Scene, EASING_NAMES};
use super::{media, safe_name, view, Studio};
use crate::drawing::{access, b64, io};

pub const TOOL_NAMES: [&str; 10] = ["motion_info", "motion_project", "motion_layers", "motion_props", "motion_keys", "motion_effects", "motion_catalog", "motion_animate", "motion_media", "motion_view"];

const ENGINE_NOTE: &str = "No rendering engine is connected: Motion X edits AbsentMotion scene files (layers, keyframes, effects, audio) but cannot preview or export video. motion_view shows a timeline chart and a layout sketch, not a render.";
const MAX_TEXT: usize = 200_000;

type R<T> = Result<T, String>;

fn text(v: J) -> Vec<J> {
    vec![json!({"type": "text", "text": v.to_string()})]
}

fn image(img: &view::Image) -> R<J> {
    let png = io::encode_png(&img.rgba, img.w, img.h)?;
    Ok(json!({"type": "image", "data": b64::encode(&png), "mimeType": "image/png"}))
}

fn s<'a>(a: &'a J, k: &str) -> Option<&'a str> {
    a.get(k).and_then(J::as_str).filter(|v| !v.is_empty())
}
fn int(a: &J, k: &str) -> Option<i64> {
    a.get(k).and_then(J::as_i64)
}
fn num(a: &J, k: &str) -> Option<f64> {
    a.get(k).and_then(J::as_f64).filter(|f| f.is_finite())
}
fn need<'a>(a: &'a J, k: &str) -> R<&'a J> {
    a.get(k).filter(|v| !v.is_null()).ok_or_else(|| format!("\"{k}\" is required."))
}
fn action(a: &J) -> R<&str> {
    s(a, "action").ok_or_else(|| "\"action\" is required.".to_string())
}

/// Read-only tools and actions (they never change the project or write files).
pub fn is_read_only(tool: &str, a: &J) -> bool {
    match tool {
        "motion_info" | "motion_catalog" | "motion_view" => true,
        "motion_layers" => matches!(s(a, "action"), Some("list" | "get" | "shapes")),
        "motion_props" => s(a, "action") == Some("get"),
        "motion_keys" => s(a, "action") == Some("list"),
        "motion_effects" => s(a, "action") == Some("list"),
        "motion_media" => s(a, "action") == Some("list"),
        "motion_project" => matches!(s(a, "action"), Some("list" | "export_xml")),
        _ => false,
    }
}

pub fn call(st: &mut Studio, tool: &str, a: &J) -> R<Vec<J>> {
    if !TOOL_NAMES.contains(&tool) {
        return Err(format!("Unknown tool {tool}."));
    }
    st.ensure_loaded();
    match tool {
        "motion_info" => info(st, a),
        "motion_project" => project(st, a),
        "motion_layers" => layers(st, a),
        "motion_props" => props(st, a),
        "motion_keys" => keys(st, a),
        "motion_effects" => effects(st, a),
        "motion_catalog" => effect_catalog(a),
        "motion_animate" => animate(st, a),
        "motion_media" => media_tool(st, a),
        "motion_view" => view_tool(st, a),
        _ => unreachable!(),
    }
}

fn scene_json(sc: &Scene) -> J {
    json!({"title": sc.title(), "width": sc.width(), "height": sc.height(), "fps": sc.fps(), "duration_ms": sc.total_ms(), "bgcolor": sc.root.get("bgcolor"), "bookmarks": sc.bookmarks()})
}

fn info(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let mut v = json!({
        "workspace": "motion_x",
        "project": st.project,
        "file": st.file.as_ref().map(|p| p.to_string_lossy()),
        "scene": scene_json(&st.scene),
        "layers": st.scene.layer_indices().len(),
        "media": st.media_nodes().count(),
        "effects_in_catalog": catalog().effects.len(),
        "can_undo": st.can_undo(),
        "can_redo": st.can_redo(),
        "autosave": st.autosave_status(),
        "rendering": {"connected": false, "note": ENGINE_NOTE},
        "units": "Scene and layer times are milliseconds; keyframe times are seconds from the layer's start; positions are canvas pixels; rotation degrees; colors #aarrggbb.",
    });
    if a.get("presets").and_then(J::as_bool) == Some(true) {
        v["animation_presets"] = json!(anim::PRESETS);
        v["easings"] = json!(EASING_NAMES.iter().map(|(n, c)| json!({"name": n, "numbers": c})).collect::<Vec<_>>());
        v["layer_types"] = json!(["shape", "text", "image", "video", "audio", "null", "camera", "light"]);
        v["properties"] = json!(["location", "scale", "rotation", "pivot", "skew", "opacity", "fillColor", "gain", "property.<name>", "effect.<effect>.<param>"]);
    }
    Ok(text(v))
}

fn projects_dir() -> PathBuf {
    Studio::default_dir().join("projects")
}

fn unused_project(name: &str) -> String {
    let base = safe_name(name, "project");
    let mut n = base.clone();
    let mut i = 2;
    while projects_dir().join(&n).join("scene.xml").exists() {
        n = format!("{base}-{i}");
        i += 1;
    }
    n
}

fn project(st: &mut Studio, a: &J) -> R<Vec<J>> {
    match action(a)? {
        "new" => {
            let title = s(a, "title").unwrap_or("Untitled");
            let scene = Scene::new(
                title,
                int(a, "width").unwrap_or(1080),
                int(a, "height").unwrap_or(1920),
                int(a, "fps").unwrap_or(30),
                int(a, "duration").unwrap_or(5000),
                s(a, "bgcolor").unwrap_or("#000000"),
            )?;
            let name = unused_project(s(a, "name").unwrap_or(title));
            st.edit(|sc| {
                *sc = scene;
                Ok(())
            })?;
            st.project = name;
            st.file = None;
            st.version += 1;
            Ok(text(json!({"ok": true, "project": st.project, "scene": scene_json(&st.scene), "note": "The previous project is one undo away until you save over it."})))
        }
        "open" => {
            let (xml_text, project, file) = if let Some(d) = s(a, "data") {
                (d.to_string(), unused_project("imported"), None)
            } else {
                let path = match (s(a, "path"), s(a, "name")) {
                    (Some(p), _) => p.to_string(),
                    (None, Some(n)) => projects_dir().join(safe_name(n, "project")).join("scene.xml").to_string_lossy().into_owned(),
                    _ => return Err("open needs \"name\" (see motion_project list), \"path\" or \"data\" (the XML text).".into()),
                };
                let real = access::resolve_read_ext(&path, &Studio::default_dir(), &st.grants, &["xml"], super::xml::MAX_BYTES as u64)?;
                let body = std::fs::read_to_string(&real).map_err(|e| format!("{}: {e}", real.display()))?;
                let project = real
                    .parent()
                    .filter(|p| p.parent().and_then(Path::file_name).is_some_and(|n| n == "projects"))
                    .and_then(Path::file_name)
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| unused_project(real.file_stem().and_then(|n| n.to_str()).unwrap_or("imported")));
                (body, project, Some(real))
            };
            let scene = Scene::from_xml(&xml_text)?;
            st.edit(|sc| {
                *sc = scene;
                Ok(())
            })?;
            st.project = project;
            st.file = file;
            st.version += 1;
            Ok(text(json!({"ok": true, "project": st.project, "scene": scene_json(&st.scene), "layers": st.scene.layer_indices().len()})))
        }
        "save" => {
            let path = match s(a, "path") {
                Some(p) => p.to_string(),
                None => st.project_dir().join("scene.xml").to_string_lossy().into_owned(),
            };
            let target = access::resolve_write_ext(&path, &Studio::default_dir(), &st.grants, &["xml"])?;
            let body = st.scene.to_xml();
            access::write_atomic(&target, body.as_bytes())?;
            st.file = Some(target.clone());
            Ok(text(json!({"ok": true, "path": target.to_string_lossy(), "bytes": body.len(), "note": "AbsentMotion scene XML. Media are referenced relative to the project folder (media/...); AbsentMotion may ask you to re-link them."})))
        }
        "settings" => {
            let changed = st.edit(|sc| sc.apply_settings(a))?;
            Ok(text(json!({"ok": true, "changed": changed, "scene": scene_json(&st.scene)})))
        }
        "undo" => {
            st.undo()?;
            Ok(text(json!({"ok": true, "scene": scene_json(&st.scene), "layers": st.scene.layer_indices().len()})))
        }
        "redo" => {
            st.redo()?;
            Ok(text(json!({"ok": true, "scene": scene_json(&st.scene), "layers": st.scene.layer_indices().len()})))
        }
        "bookmark_add" => {
            let t = int(a, "t").ok_or("\"t\" (milliseconds) is required.")?;
            st.edit(|sc| sc.add_bookmark(t))?;
            Ok(text(json!({"ok": true, "bookmarks": st.scene.bookmarks()})))
        }
        "bookmark_remove" => {
            let t = int(a, "t").ok_or("\"t\" (milliseconds) is required.")?;
            let had = st.edit(|sc| Ok(sc.remove_bookmark(t)))?;
            Ok(text(json!({"ok": true, "removed": had, "bookmarks": st.scene.bookmarks()})))
        }
        "export_xml" => {
            let body = st.scene.to_xml();
            let cut = body.len() > MAX_TEXT;
            let shown: String = if cut { body.chars().take(MAX_TEXT).collect() } else { body.clone() };
            Ok(text(json!({"ok": true, "bytes": body.len(), "truncated": cut, "xml": shown})))
        }
        "list" => {
            let mut v: Vec<String> = std::fs::read_dir(projects_dir())
                .map(|d| d.flatten().filter(|e| e.path().join("scene.xml").exists()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
                .unwrap_or_default();
            v.sort();
            Ok(text(json!({"projects": v, "current": st.project, "folder": projects_dir().to_string_lossy()})))
        }
        other => Err(format!("Unknown project action \"{other}\". Use new, open, save, settings, undo, redo, bookmark_add, bookmark_remove, export_xml or list.")),
    }
}

fn layer_arg(st: &Studio, a: &J) -> R<usize> {
    st.scene.resolve(need(a, "layer")?)
}

fn all_layers(st: &Studio) -> J {
    J::Array(st.scene.layer_indices().into_iter().map(|i| st.scene.summary(i)).collect())
}

fn layers(st: &mut Studio, a: &J) -> R<Vec<J>> {
    match action(a)? {
        "list" => Ok(text(json!({"layers": all_layers(st), "duration_ms": st.scene.total_ms(), "order": "index 0 is first in the file; later layers are drawn over earlier ones"}))),
        "shapes" => Ok(text(json!({"shapes": shape_templates().iter().filter_map(|t| t.get("name")).collect::<Vec<_>>()}))),
        "get" => {
            let ci = layer_arg(st, a)?;
            let mut v = st.scene.summary(ci);
            let mut p = serde_json::Map::new();
            for name in ["location", "scale", "rotation", "pivot", "skew", "opacity", "fillColor", "gain"] {
                let g = st.scene.get_property(ci, name)?;
                if g["set"] != false {
                    p.insert(name.into(), g);
                }
            }
            for c in st.scene.layer(ci).children.iter().filter(|c| c.name == "property") {
                if let Some(n) = c.get("name") {
                    p.insert(format!("property.{n}"), st.scene.get_property(ci, &format!("property.{n}"))?);
                }
            }
            v["properties"] = J::Object(p);
            v["effect_details"] = J::Array(st.scene.effects_json(ci));
            v["xml"] = json!(super::xml::write(st.scene.layer(ci)).chars().take(20_000).collect::<String>());
            Ok(text(v))
        }
        "add" => {
            let specs: Vec<J> = match a.get("layers") {
                Some(J::Array(l)) => l.clone(),
                _ => vec![a.clone()],
            };
            if specs.is_empty() || specs.len() > 200 {
                return Err("\"layers\" holds 1..200 layer specs.".into());
            }
            // Media lookups read the scene as it was before this step.
            let before = st.scene.clone();
            let ids = st.edit(|sc| {
                let mut ids = Vec::new();
                for spec in &specs {
                    let ci = sc.add_layer(spec, &|n| super::media_in(&before, n))?;
                    ids.push(sc.layer_id(ci));
                }
                Ok(ids)
            })?;
            Ok(text(json!({"ok": true, "ids": ids, "layers": all_layers(st)})))
        }
        "update" => {
            let ci = layer_arg(st, a)?;
            let changed = st.edit(|sc| sc.update_layer(ci, a))?;
            Ok(text(json!({"ok": true, "changed": changed, "layer": st.scene.summary(ci)})))
        }
        "delete" => {
            let ci = layer_arg(st, a)?;
            let id = st.edit(|sc| Ok(sc.delete_layer(ci)))?;
            Ok(text(json!({"ok": true, "deleted": id, "layers": all_layers(st)})))
        }
        "duplicate" => {
            let ci = layer_arg(st, a)?;
            let ni = st.edit(|sc| sc.duplicate_layer(ci))?;
            Ok(text(json!({"ok": true, "new_layer": st.scene.summary(ni)})))
        }
        "move" => {
            let ci = layer_arg(st, a)?;
            let to = need(a, "index")?.as_u64().ok_or("index is a whole number.")? as usize;
            st.edit(|sc| sc.move_layer(ci, to))?;
            Ok(text(json!({"ok": true, "layers": all_layers(st)})))
        }
        "split" => {
            let ci = layer_arg(st, a)?;
            let at = int(a, "at").ok_or("\"at\" (milliseconds on the timeline) is required.")?;
            let ni = st.edit(|sc| sc.split_layer(ci, at))?;
            Ok(text(json!({"ok": true, "first": st.scene.summary(ci), "second": st.scene.summary(ni)})))
        }
        "trim" => {
            let ci = layer_arg(st, a)?;
            let (s0, e0) = st.scene.layer_span(ci);
            let (from, to) = (int(a, "start").unwrap_or(s0), int(a, "end").unwrap_or(e0));
            st.edit(|sc| sc.trim(ci, from, to))?;
            Ok(text(json!({"ok": true, "layer": st.scene.summary(ci)})))
        }
        other => Err(format!("Unknown layer action \"{other}\". Use list, get, shapes, add, update, delete, duplicate, move, split or trim.")),
    }
}

fn props(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let ci = layer_arg(st, a)?;
    match action(a)? {
        "get" => match s(a, "property") {
            Some(p) => Ok(text(st.scene.get_property(ci, p)?)),
            None => Err("\"property\" is required (see motion_info presets).".into()),
        },
        "set" => {
            let mut pairs: Vec<(String, J)> = Vec::new();
            if let Some(o) = a.get("values").and_then(J::as_object) {
                pairs.extend(o.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
            if let Some(p) = s(a, "property") {
                pairs.push((p.to_string(), need(a, "value")?.clone()));
            }
            if pairs.is_empty() {
                return Err("set needs \"property\" and \"value\", or \"values\": {property: value}.".into());
            }
            let (at, easing) = (num(a, "at"), s(a, "easing"));
            let done = st.edit(|sc| pairs.iter().map(|(p, v)| sc.set_property(ci, p, v, at, easing)).collect::<R<Vec<_>>>())?;
            Ok(text(json!({"ok": true, "set": done})))
        }
        other => Err(format!("Unknown action \"{other}\". Use get or set.")),
    }
}

fn keys(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let ci = layer_arg(st, a)?;
    match action(a)? {
        "list" => {
            let names: Vec<String> = match s(a, "property") {
                Some(p) => vec![p.to_string()],
                None => {
                    let mut v: Vec<String> = ["location", "scale", "rotation", "pivot", "skew", "opacity", "fillColor", "gain"].iter().map(|x| x.to_string()).collect();
                    let l = st.scene.layer(ci);
                    v.extend(l.children.iter().filter(|c| c.name == "property").filter_map(|c| c.get("name")).map(|n| format!("property.{n}")));
                    for (i, e) in l.children.iter().filter(|c| c.name == "effect").enumerate() {
                        v.extend(e.children.iter().filter(|c| c.name == "property").filter_map(|c| c.get("name")).map(|n| format!("effect.{i}.{n}")));
                    }
                    v
                }
            };
            let mut out = Vec::new();
            for n in &names {
                let g = st.scene.get_property(ci, n)?;
                if g["animated"] == true || s(a, "property").is_some() {
                    out.push(g);
                }
            }
            Ok(text(json!({"layer": st.scene.summary(ci), "animated": out})))
        }
        "add" => {
            let p = need(a, "property")?.as_str().ok_or("property is a name.")?.to_string();
            let easing = s(a, "easing");
            let list: Vec<(f64, J, Option<String>)> = match a.get("keys") {
                Some(J::Array(k)) => k
                    .iter()
                    .map(|k| Ok((num(k, "t").ok_or("each key needs t (seconds)")?, need(k, "value")?.clone(), s(k, "easing").or(easing).map(String::from))))
                    .collect::<R<Vec<_>>>()?,
                _ => vec![(num(a, "t").or_else(|| num(a, "at")).ok_or("\"t\" (seconds from the layer start) is required.")?, need(a, "value")?.clone(), easing.map(String::from))],
            };
            if list.is_empty() || list.len() > 1000 {
                return Err("\"keys\" holds 1..1000 keyframes.".into());
            }
            let done = st.edit(|sc| list.iter().map(|(t, v, e)| sc.set_property(ci, &p, v, Some(*t), e.as_deref())).collect::<R<Vec<_>>>())?;
            Ok(text(json!({"ok": true, "added": done.len(), "property": st.scene.get_property(ci, &p)?})))
        }
        "remove" => {
            let p = need(a, "property")?.as_str().ok_or("property is a name.")?;
            let t = num(a, "t").ok_or("\"t\" (seconds) is required.")?;
            st.edit(|sc| sc.remove_keyframe(ci, p, t))?;
            Ok(text(json!({"ok": true, "property": st.scene.get_property(ci, p)?})))
        }
        "clear" => {
            let p = need(a, "property")?.as_str().ok_or("property is a name.")?;
            let n = st.edit(|sc| sc.clear_keyframes(ci, p, a.get("value")))?;
            Ok(text(json!({"ok": true, "removed": n, "property": st.scene.get_property(ci, p)?})))
        }
        other => Err(format!("Unknown keyframe action \"{other}\". Use list, add, remove or clear.")),
    }
}

fn effects(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let ci = layer_arg(st, a)?;
    let which = |a: &J| -> R<String> {
        match need(a, "effect")? {
            J::String(s) => Ok(s.clone()),
            J::Number(n) => Ok(n.to_string()),
            _ => Err("effect is an id, a name or a position.".into()),
        }
    };
    let done = |st: &Studio, mut v: J| {
        v["effects"] = J::Array(st.scene.effects_json(ci));
        Ok(text(v))
    };
    match action(a)? {
        "list" => done(st, json!({"layer": st.scene.summary(ci)})),
        "add" => {
            let id = which(a)?;
            let params = a.get("params").cloned().unwrap_or_else(|| json!({}));
            let pos = a.get("position").and_then(J::as_u64).map(|p| p as usize);
            let (at, warnings) = st.edit(|sc| sc.add_effect(ci, &id, &params, pos))?;
            done(st, json!({"ok": true, "position": at, "warnings": warnings}))
        }
        "set" => {
            let id = which(a)?;
            let params = need(a, "params")?.clone();
            let (at, easing) = (num(a, "at"), s(a, "easing"));
            let r = st.edit(|sc| sc.set_effect_params(ci, &id, &params, at, easing))?;
            done(st, json!({"ok": true, "set": r}))
        }
        "remove" => {
            let id = which(a)?;
            let r = st.edit(|sc| sc.remove_effect(ci, &id))?;
            done(st, json!({"ok": true, "removed": r}))
        }
        "move" => {
            let id = which(a)?;
            let to = need(a, "position")?.as_u64().ok_or("position is a whole number.")? as usize;
            st.edit(|sc| sc.move_effect(ci, &id, to))?;
            done(st, json!({"ok": true}))
        }
        x @ ("hide" | "show") => {
            let id = which(a)?;
            st.edit(|sc| sc.set_effect_hidden(ci, &id, x == "hide"))?;
            done(st, json!({"ok": true}))
        }
        other => Err(format!("Unknown effect action \"{other}\". Use list, add, set, remove, move, hide or show.")),
    }
}

fn effect_catalog(a: &J) -> R<Vec<J>> {
    let c = catalog();
    match s(a, "action").unwrap_or("search") {
        "categories" => Ok(text(json!({"categories": c.categories().into_iter().map(|(n, k)| json!({"name": n, "effects": k})).collect::<Vec<_>>()}))),
        "get" => {
            let id = s(a, "id").ok_or("\"id\" is required.")?;
            let e = c.find(id).ok_or_else(|| format!("No effect \"{id}\". Use search."))?;
            Ok(text(e.to_json(true)))
        }
        "search" => {
            let limit = int(a, "limit").unwrap_or(20).clamp(1, 300) as usize;
            let r = c.search(s(a, "query").unwrap_or(""), s(a, "category"), limit);
            Ok(text(json!({"found": r.len(), "effects": r.iter().map(|e| e.to_json(false)).collect::<Vec<_>>(), "note": "motion_catalog get {id} gives parameter types and ranges."})))
        }
        other => Err(format!("Unknown catalog action \"{other}\". Use search, get or categories.")),
    }
}

fn animate(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let preset = s(a, "preset").ok_or_else(|| format!("\"preset\" is required: {}.", anim::PRESETS.join(", ")))?.to_string();
    let targets: Vec<usize> = match a.get("layers") {
        Some(J::Array(l)) => l.iter().map(|k| st.scene.resolve(k)).collect::<R<Vec<_>>>()?,
        _ => vec![layer_arg(st, a)?],
    };
    if targets.is_empty() || targets.len() > 200 {
        return Err("Choose 1..200 layers.".into());
    }
    let stagger = int(a, "stagger").unwrap_or(0).max(0);
    let base = Opts::from_json(a);
    let notes = st.edit(|sc| {
        let mut all = Vec::new();
        for (n, ci) in targets.iter().enumerate() {
            let o = Opts { delay_ms: base.delay_ms + stagger * n as i64, ..Opts::from_json(a) };
            all.extend(anim::apply(sc, *ci, &preset, &o)?);
        }
        Ok(all)
    })?;
    Ok(text(json!({"ok": true, "written": notes, "layers": all_layers(st)})))
}

fn next_media_name(dir: &Path, wanted: &str) -> String {
    let p = Path::new(wanted);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("media");
    let ext = media::ext_of(wanted);
    let mut name = format!("{stem}.{ext}");
    let mut i = 2;
    while dir.join(&name).exists() {
        name = format!("{stem}-{i}.{ext}");
        i += 1;
    }
    name
}

fn media_json(st: &Studio) -> J {
    J::Array(
        st.media_nodes()
            .map(|m| json!({"name": m.get("title"), "type": m.get("type"), "width": m.get("width"), "height": m.get("height"), "duration_ms": m.get("duration"), "bytes": m.get("size"), "uri": m.get("uri")}))
            .collect(),
    )
}

fn media_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    match action(a)? {
        "list" => Ok(text(json!({"media": media_json(st), "folder": st.project_dir().join("media").to_string_lossy()}))),
        "import" => {
            let dir = st.project_dir().join("media");
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            let (name, target) = if let Some(path) = s(a, "path") {
                // Drawings can be brought into a video, so that folder is readable too.
                let mut grants = st.grants.clone();
                grants.push(crate::drawing::Studio::default_dir());
                let real = access::resolve_read_ext(path, &Studio::default_dir(), &grants, &media::EXTENSIONS, media::MAX_MEDIA_BYTES)?;
                let wanted = s(a, "name").map(String::from).unwrap_or_else(|| real.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
                let wanted = if media::ext_of(&wanted).is_empty() { format!("{wanted}.{}", media::ext_of(&real.to_string_lossy())) } else { wanted };
                if media::ext_of(&wanted) != media::ext_of(&real.to_string_lossy()) {
                    return Err("\"name\" must keep the file's extension.".into());
                }
                let name = next_media_name(&dir, &safe_name(&wanted, "media"));
                let target = dir.join(&name);
                std::fs::copy(&real, &target).map_err(|e| format!("copy: {e}"))?;
                (name, target)
            } else if let Some(d) = s(a, "data") {
                let wanted = s(a, "name").ok_or("\"name\" with an extension (for example clip.mp4) is required with data.")?;
                if !media::EXTENSIONS.contains(&media::ext_of(wanted).as_str()) {
                    return Err(format!("\"name\" needs one of these extensions: {}.", media::EXTENSIONS.join(", ")));
                }
                if d.len() as u64 > access::MAX_READ_BYTES * 4 / 3 + 16 {
                    return Err("\"data\" is too large; put the file in the drawings or motionx folder and pass \"path\".".into());
                }
                let bytes = b64::decode(d).ok_or("\"data\" is not valid base64.")?;
                let name = next_media_name(&dir, &safe_name(wanted, "media"));
                let target = dir.join(&name);
                access::write_atomic(&target, &bytes)?;
                (name, target)
            } else {
                return Err("import needs \"path\" or \"data\" (base64).".into());
            };
            let finish = (|| -> R<J> {
                let p = media::probe(&target, &name)?;
                let duration = p.duration_ms.or_else(|| int(a, "duration_ms"));
                if p.kind != "image" && duration.is_none_or(|d| d <= 0) {
                    return Err("The length of this file cannot be measured here; pass \"duration_ms\".".into());
                }
                let size = std::fs::metadata(&target).map_err(|e| e.to_string())?.len();
                let mut node = super::xml::Node::new("media")
                    .with("uri", format!("media/{name}"))
                    .with("filename", name.clone())
                    .with("title", name.clone())
                    .with("type", p.mime)
                    .with("size", size.to_string());
                if let (Some(w), Some(h)) = (p.width, p.height) {
                    node.set("width", w.to_string());
                    node.set("height", h.to_string());
                }
                if let Some(d) = duration {
                    node.set("duration", d.to_string());
                }
                st.edit(|sc| {
                    sc.root.children.insert(0, node);
                    Ok(())
                })?;
                Ok(json!({"ok": true, "name": name, "kind": p.kind, "width": p.width, "height": p.height, "duration_ms": duration}))
            })();
            if finish.is_err() {
                let _ = std::fs::remove_file(&target);
            }
            Ok(text(finish?))
        }
        "remove" => {
            let name = s(a, "name").ok_or("\"name\" is required.")?.to_string();
            let m = st.media(&name).ok_or_else(|| format!("No media named \"{name}\"."))?;
            let used: Vec<i64> = st
                .scene
                .layer_indices()
                .into_iter()
                .filter(|i| {
                    let l = st.scene.layer(*i);
                    ["fillImage", "fillVideo", "src"].iter().any(|k| l.get(k) == Some(&m.uri))
                })
                .map(|i| st.scene.layer_id(i))
                .collect();
            if !used.is_empty() {
                return Err(format!("\"{name}\" is used by layers {used:?}; delete those first."));
            }
            let uri = m.uri.clone();
            st.edit(|sc| {
                sc.root.children.retain(|c| !(c.name == "media" && c.get("uri") == Some(uri.as_str())));
                Ok(())
            })?;
            // The file stays on disk so that undo works.
            Ok(text(json!({"ok": true, "media": media_json(st)})))
        }
        other => Err(format!("Unknown media action \"{other}\". Use import, list or remove.")),
    }
}

fn view_tool(st: &mut Studio, a: &J) -> R<Vec<J>> {
    let total = st.scene.total_ms();
    let t = int(a, "t").unwrap_or(0).clamp(0, total);
    let source = s(a, "source").unwrap_or("timeline");
    let size = int(a, "max_size").unwrap_or(if source == "layout" { 720 } else { 960 }).clamp(64, 1600) as usize;
    let (img, note) = match source {
        "timeline" => (view::timeline(&st.scene, t, size), "Rows from top: the last layer (drawn over the others) first; numbers on the left are layer indexes; numbers on top are seconds; white ticks are keyframes; the red line is t."),
        "layout" => (view::layout(&st.scene, t, size, &st.project_dir()), "Layout sketch at t: boxes and ellipses at their animated position, scale and opacity, with layer indexes. Not a render: no effects, rotation, fonts or media pixels."),
        other => return Err(format!("source is timeline or layout, not \"{other}\".")),
    };
    let body = json!({"t_ms": t, "duration_ms": total, "image": {"width": img.w, "height": img.h}, "note": note, "layers": all_layers(st)});
    Ok(vec![image(&img)?, json!({"type": "text", "text": body.to_string()})])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st() -> Studio {
        Studio::default()
    }

    fn run(s: &mut Studio, tool: &str, a: J) -> J {
        let r = call(s, tool, &a).unwrap_or_else(|e| panic!("{tool} {a}: {e}"));
        serde_json::from_str(r.last().unwrap()["text"].as_str().unwrap()).unwrap()
    }

    fn fails(s: &mut Studio, tool: &str, a: J) -> String {
        call(s, tool, &a).err().unwrap_or_else(|| panic!("{tool} {a} should have failed"))
    }

    fn unique(n: &str) -> String {
        format!("{n}-{}", std::process::id())
    }

    #[test]
    fn a_video_is_built_edited_saved_and_reopened_through_the_tools() {
        let mut s = st();
        let name = unique("e2e");
        let v = run(&mut s, "motion_project", json!({"action": "new", "title": "Promo", "name": name, "width": 720, "height": 1280, "duration": 6000}));
        let project = v["project"].as_str().unwrap().to_string();
        assert!(project.starts_with("e2e-"), "{project}");
        let v = run(&mut s, "motion_layers", json!({"action": "add", "layers": [
            {"type": "shape", "label": "bg", "shape": "Rectangle", "width": 720, "height": 1280, "fill": "#202040"},
            {"type": "text", "label": "title", "text": "Hello", "y": 300},
            {"type": "shape", "label": "dot", "shape": "Circle", "width": 200, "height": 200, "start": 1000, "end": 5000}
        ]}));
        assert_eq!(v["ids"], json!([1001, 1002, 1003]));
        let found = run(&mut s, "motion_catalog", json!({"action": "search", "query": "gaussian blur"}));
        assert_eq!(found["effects"][0]["id"], "gaussianblur");
        let detail = run(&mut s, "motion_catalog", json!({"action": "get", "id": "gaussianblur"}));
        let param = detail["params"][0]["id"].as_str().unwrap().to_string();
        run(&mut s, "motion_effects", json!({"action": "add", "layer": "bg", "effect": "gaussianblur", "params": {param.clone(): 0.2}}));
        run(&mut s, "motion_effects", json!({"action": "set", "layer": "bg", "effect": 0, "params": {param.clone(): 0.8}, "at": 2.0}));
        run(&mut s, "motion_animate", json!({"layers": ["title", "dot"], "preset": "fade_in", "duration": 400, "stagger": 200}));
        run(&mut s, "motion_keys", json!({"action": "add", "layer": "dot", "property": "location", "keys": [{"t": 0.0, "value": [100, 100]}, {"t": 2.0, "value": [600, 1100], "easing": "cubicBezier 0.42 0 0.58 1"}]}));
        run(&mut s, "motion_props", json!({"action": "set", "layer": "title", "values": {"scale": 1.5, "rotation": 10}}));
        run(&mut s, "motion_project", json!({"action": "bookmark_add", "t": 1500}));
        let info = run(&mut s, "motion_info", json!({"presets": true}));
        assert_eq!(info["layers"], 3);
        assert_eq!(info["rendering"]["connected"], false, "it says plainly that nothing renders");
        assert_eq!(info["animation_presets"].as_array().unwrap().len(), 14);

        for source in ["timeline", "layout"] {
            let r = call(&mut s, "motion_view", &json!({"source": source, "t": 1500, "max_size": 640})).unwrap();
            assert_eq!(r[0]["type"], "image");
            let png = b64::decode(r[0]["data"].as_str().unwrap()).unwrap();
            let (w, h, px) = io::decode_image(&png).unwrap();
            assert!(w > 100 && h > 40, "{source} {w}x{h}");
            assert!(px.chunks_exact(4).any(|p| p[0..3] != px[0..3]), "{source} draws something");
        }

        let saved = run(&mut s, "motion_project", json!({"action": "save"}));
        let path = saved["path"].as_str().unwrap().to_string();
        assert!(path.ends_with("scene.xml"));
        let xml = std::fs::read_to_string(&path).unwrap();
        assert!(xml.contains("<effect id=\"gaussianblur\">") && xml.contains("<bookmark t=\"1500\""), "{xml}");
        let listed = run(&mut s, "motion_project", json!({"action": "list"}));
        assert!(listed["projects"].as_array().unwrap().iter().any(|p| p.as_str() == Some(project.as_str())));

        let mut again = st();
        run(&mut again, "motion_project", json!({"action": "open", "name": project}));
        assert_eq!(again.scene.to_xml(), s.scene.to_xml());
        assert_eq!(again.project, s.project);
        let _ = std::fs::remove_dir_all(Studio::default_dir().join("projects").join(&project));
    }

    #[test]
    fn undo_and_redo_cover_every_change_and_failures_change_nothing() {
        let mut s = st();
        run(&mut s, "motion_layers", json!({"action": "add", "type": "shape", "label": "a"}));
        let v1 = s.scene.to_xml();
        run(&mut s, "motion_props", json!({"action": "set", "layer": "a", "property": "opacity", "value": 0.5}));
        let v2 = s.scene.to_xml();
        assert!(fails(&mut s, "motion_props", json!({"action": "set", "layer": "a", "values": {"opacity": 0.9, "scale": "huge"}})).contains("scale"));
        assert_eq!(s.scene.to_xml(), v2, "a half-failed batch changes nothing");
        assert!(fails(&mut s, "motion_layers", json!({"action": "add", "layers": [{"type": "shape"}, {"type": "nothing"}]})).contains("Unknown layer type"));
        assert_eq!(s.scene.to_xml(), v2);
        run(&mut s, "motion_project", json!({"action": "undo"}));
        assert_eq!(s.scene.to_xml(), v1);
        run(&mut s, "motion_project", json!({"action": "redo"}));
        assert_eq!(s.scene.to_xml(), v2);
        run(&mut s, "motion_project", json!({"action": "undo"}));
        run(&mut s, "motion_project", json!({"action": "undo"}));
        assert!(s.scene.layer_indices().is_empty());
        assert!(fails(&mut s, "motion_project", json!({"action": "undo"})).contains("Nothing to undo"));
    }

    #[test]
    fn media_is_imported_from_data_and_drawings_and_used_in_layers() {
        let mut s = st();
        run(&mut s, "motion_project", json!({"action": "new", "name": unique("media"), "title": "m"}));
        let png = b64::encode(&io::encode_png(&[9u8; 4 * 12], 4, 3).unwrap());
        let v = run(&mut s, "motion_media", json!({"action": "import", "data": png, "name": "pic.png"}));
        assert_eq!((v["kind"].clone(), v["width"].clone(), v["height"].clone()), (json!("image"), json!(4), json!(3)));
        run(&mut s, "motion_layers", json!({"action": "add", "type": "image", "media": "pic.png"}));
        let again = run(&mut s, "motion_media", json!({"action": "import", "data": png, "name": "pic.png"}));
        assert_eq!(again["name"], "pic-2.png", "nothing is overwritten");
        assert!(fails(&mut s, "motion_media", json!({"action": "remove", "name": "pic.png"})).contains("used by layers"));
        run(&mut s, "motion_media", json!({"action": "remove", "name": "pic-2.png"}));
        assert!(fails(&mut s, "motion_media", json!({"action": "import", "data": "bm90IGFuIGltYWdl", "name": "x.png"})).contains("image"));
        assert!(fails(&mut s, "motion_media", json!({"action": "import", "data": "SUQz", "name": "song.mp3"})).contains("duration_ms"));
        let ok = run(&mut s, "motion_media", json!({"action": "import", "data": "SUQz", "name": "song.mp3", "duration_ms": 2500}));
        assert_eq!(ok["duration_ms"], 2500);
        run(&mut s, "motion_layers", json!({"action": "add", "type": "audio", "media": "song.mp3"}));
        assert!(!s.project_dir().join("media").join("x.png").exists(), "a failed import leaves no file");
        assert!(fails(&mut s, "motion_media", json!({"action": "import", "data": png, "name": "evil.sh"})).contains("extensions"));
        let _ = std::fs::remove_dir_all(s.project_dir());
    }

    #[test]
    fn an_imported_picture_is_really_drawn_in_the_layout() {
        let mut s = st();
        run(&mut s, "motion_project", json!({"action": "new", "name": unique("pix"), "title": "p", "width": 100, "height": 100}));
        let red: Vec<u8> = [220u8, 10, 10, 255].repeat(16);
        run(&mut s, "motion_media", json!({"action": "import", "data": b64::encode(&io::encode_png(&red, 4, 4).unwrap()), "name": "r.png"}));
        run(&mut s, "motion_layers", json!({"action": "add", "type": "image", "media": "r.png"}));
        let img = view::layout(&s.scene, 0, 100, &s.project_dir());
        let i = (50 * img.w + 50) * 4;
        assert_eq!(&img.rgba[i..i + 3], &[220, 10, 10]);
        let _ = std::fs::remove_dir_all(s.project_dir());
    }

    #[test]
    fn files_outside_the_allowed_folders_are_refused() {
        let mut s = st();
        let outside = std::env::temp_dir().join(unique("motion-outside"));
        std::fs::create_dir_all(&outside).unwrap();
        let f = outside.join("s.xml");
        std::fs::write(&f, Scene::new("x", 100, 100, 30, 1000, "#000000").unwrap().to_xml()).unwrap();
        for a in [
            json!({"action": "open", "path": f.to_str().unwrap()}),
            json!({"action": "save", "path": outside.join("o.xml").to_str().unwrap()}),
            json!({"action": "save", "path": "../escape.xml"}),
            json!({"action": "open", "path": "/etc/passwd"}),
        ] {
            let e = fails(&mut s, "motion_project", a.clone());
            assert!(e.contains("outside") || e.contains("..") || e.contains("Only"), "{a}: {e}");
        }
        assert!(fails(&mut s, "motion_media", json!({"action": "import", "path": f.to_str().unwrap()})).contains("Only"));
        s.grants.push(f.clone());
        run(&mut s, "motion_project", json!({"action": "open", "path": f.to_str().unwrap()}));
        assert_eq!(s.scene.title(), "x");
        let _ = std::fs::remove_dir_all(&outside);
    }

    #[test]
    fn autosave_restores_the_project_after_a_restart() {
        let dir = std::env::temp_dir().join(unique("motion-autosave"));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = st();
        s.enable_autosave(&dir);
        run(&mut s, "motion_layers", json!({"action": "add", "type": "text", "text": "keep me"}));
        s.autosave_tick(0.0);
        s.autosave_tick(1.0);
        assert_eq!(s.autosave_status()["saved"], false);
        s.autosave_tick(4.0);
        assert_eq!(s.autosave_status()["saved"], true, "{}", s.autosave_status());
        let mut back = st();
        back.enable_autosave(&dir);
        back.ensure_loaded();
        assert_eq!(back.scene.to_xml(), s.scene.to_xml());
        assert_eq!(back.autosave_status()["saved"], true);
        std::fs::write(dir.join("autosave/current.xml"), "<broken").unwrap();
        let mut bad = st();
        bad.enable_autosave(&dir);
        bad.ensure_loaded();
        assert!(dir.join("autosave/current.corrupt.xml").exists());
        assert!(bad.autosave_status()["error"].as_str().unwrap().contains("corrupt"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn every_tool_is_served_and_unknown_things_say_what_is_allowed() {
        let mut s = st();
        for t in TOOL_NAMES {
            assert!(call(&mut s, t, &json!({})).map(|_| true).unwrap_or_else(|e| e.contains("required") || e.contains("layer") || e.contains("preset")), "{t}");
        }
        assert!(fails(&mut s, "motion_nothing", json!({})).contains("Unknown tool"));
        assert!(fails(&mut s, "motion_project", json!({"action": "render"})).contains("Use new, open, save"));
        assert!(is_read_only("motion_view", &json!({})) && is_read_only("motion_layers", &json!({"action": "list"})));
        assert!(!is_read_only("motion_layers", &json!({"action": "delete"})) && !is_read_only("motion_animate", &json!({})));
    }
}
