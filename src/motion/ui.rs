//! The Motion X screen: layers and media on the left, a layout preview in the middle, the
//! selected layer's properties, animation and effects on the right, the timeline below.
//!
//! Every edit goes through `api::call`, the same entry point MCP agents use, so a tap and a
//! tool call take the same path and share one undo history. The preview is a layout sketch:
//! there is no rendering engine in this app.

use std::collections::HashMap;

use egui::{Align, Color32, CornerRadius, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use rustudio_engine::theme;
use serde_json::{json, Value as J};

use super::catalog::catalog;
use super::{anim, api, gpu, view, Studio};
use crate::android_bridge;
use crate::mcp::Link;

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Tab {
    #[default]
    Layers,
    Media,
    Effects,
}

#[derive(Default)]
pub struct UiState {
    selected: Option<i64>,
    t_ms: i64,
    playing: bool,
    tab: Tab,
    search: String,
    category: Option<String>,
    /// "Add media" was pressed; the editor opens the file dialog.
    pub want_media_pick: bool,
    toast: Option<String>,
    toast_until: f64,
    preview: Option<egui::TextureHandle>,
    preview_key: (u64, i64),
    thumbs: HashMap<String, egui::TextureHandle>,
    /// Values being dragged, committed as one undo step when the drag ends.
    drafts: HashMap<String, f64>,
    new_text: String,
    /// The screen's GPU, for Concat's compositor.
    pub device: Option<(concat_render::wgpu::Device, concat_render::wgpu::Queue)>,
    compositor: Option<concat_render::WgpuCompositor>,
    gpu_preview: bool,
}

impl UiState {
    pub fn say(&mut self, msg: String) {
        self.toast = Some(msg);
        self.toast_until = 0.0;
    }

    pub fn reset_view(&mut self) {
        self.preview = None;
        self.thumbs.clear();
        self.selected = None;
    }
}

pub struct UiOut {
    pub back: bool,
    pub activity: bool,
}

/// Runs a tool exactly as an agent would; errors are shown to the person.
fn run(st: &mut Studio, tool: &str, a: J) -> bool {
    match api::call(st, tool, &a) {
        Ok(_) => true,
        Err(e) => {
            st.ui.say(e);
            false
        }
    }
}

fn i8c(v: f32) -> i8 {
    v.clamp(0.0, 120.0) as i8
}

fn btn(ui: &mut egui::Ui, label: &str) -> egui::Response {
    ui.add(egui::Button::new(egui::RichText::new(label).size(13.0)).min_size(Vec2::new(34.0, 30.0)))
}

fn selected_child(st: &Studio) -> Option<usize> {
    st.ui.selected.and_then(|id| st.scene.resolve(&json!(id)).ok())
}

pub fn show(st: &mut Studio, ui: &mut egui::Ui, link: &Link, notice: Option<&str>) -> UiOut {
    st.ensure_loaded();
    let ctx = ui.ctx().clone();
    let insets = android_bridge::safe_insets_for(&ctx);
    let screen = ctx.content_rect();
    let mut out = UiOut { back: false, activity: false };
    let now = ctx.input(|i| i.time);
    if st.ui.toast.is_some() {
        if st.ui.toast_until == 0.0 {
            st.ui.toast_until = now + 5.0;
        } else if now > st.ui.toast_until {
            st.ui.toast = None;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    }
    let total = st.scene.total_ms();
    if st.ui.playing {
        let dt = ctx.input(|i| i.stable_dt).min(0.1);
        st.ui.t_ms = (st.ui.t_ms + (dt * 1000.0) as i64).max(0);
        if st.ui.t_ms >= total {
            st.ui.t_ms = 0;
        }
        ctx.request_repaint();
    }
    st.ui.t_ms = st.ui.t_ms.clamp(0, total);
    if st.ui.selected.is_some() && selected_child(st).is_none() {
        st.ui.selected = None;
    }

    egui::Panel::top("mx_top")
        .exact_size(42.0 + insets[1])
        .frame(Frame::new().fill(theme::menu_bar()).inner_margin(Margin { left: i8c(insets[0].max(8.0)), right: i8c(insets[2].max(8.0)), top: i8c(insets[1]), bottom: 0 }))
        .show(ui, |ui| top_bar(st, ui, link, notice, &mut out));
    let side = if screen.width() < 760.0 { 180.0 } else { 232.0 };
    let timeline_h = (screen.height() * 0.32).clamp(96.0, 260.0);
    egui::Panel::bottom("mx_timeline")
        .exact_size(timeline_h + insets[3])
        .frame(Frame::new().fill(theme::panel()).inner_margin(Margin { left: i8c(insets[0].max(6.0)), right: i8c(insets[2].max(6.0)), top: 4, bottom: i8c(insets[3].max(4.0)) }))
        .show(ui, |ui| timeline(st, ui));
    egui::Panel::left("mx_left")
        .exact_size(side + insets[0])
        .resizable(false)
        .frame(Frame::new().fill(theme::panel()).inner_margin(Margin { left: i8c(insets[0].max(6.0)), right: 6, top: 4, bottom: 4 }))
        .show(ui, |ui| left_panel(st, ui));
    egui::Panel::right("mx_right")
        .exact_size(side + 30.0 + insets[2])
        .resizable(false)
        .frame(Frame::new().fill(theme::panel()).inner_margin(Margin { left: 8, right: i8c(insets[2].max(8.0)), top: 4, bottom: 4 }))
        .show(ui, |ui| {
            egui::ScrollArea::vertical().id_salt("mx_props").auto_shrink([false, false]).show(ui, |ui| properties(st, ui));
        });
    egui::CentralPanel::default().frame(Frame::new().fill(Color32::from_rgb(14, 15, 18)).inner_margin(Margin::same(8))).show(ui, |ui| preview(st, ui));
    out
}

fn top_bar(st: &mut Studio, ui: &mut egui::Ui, link: &Link, notice: Option<&str>, out: &mut UiOut) {
    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
        if btn(ui, "‹ Workspaces").clicked() {
            out.back = true;
        }
        ui.label(egui::RichText::new("Motion X").strong().size(15.0).color(theme::text()));
        ui.label(egui::RichText::new(&st.project).size(12.0).color(theme::text_dim()));
        if ui.add_enabled(st.can_undo(), egui::Button::new("Undo")).clicked() {
            run(st, "motion_project", json!({"action": "undo"}));
        }
        if ui.add_enabled(st.can_redo(), egui::Button::new("Redo")).clicked() {
            run(st, "motion_project", json!({"action": "redo"}));
        }
        ui.menu_button("+ Add", |ui| {
            let add = |ui: &mut egui::Ui, label: &str, spec: J, st: &mut Studio| {
                if ui.button(label).clicked() {
                    let mut a = spec;
                    a["action"] = json!("add");
                    a["start"] = json!(st.ui.t_ms.min(st.scene.total_ms() - 1));
                    run(st, "motion_layers", a);
                    ui.close();
                }
            };
            add(ui, "Rectangle", json!({"type": "shape", "shape": "Rectangle", "width": 400, "height": 400, "fill": "#4ea1ff"}), st);
            add(ui, "Circle", json!({"type": "shape", "shape": "Circle", "width": 400, "height": 400, "fill": "#ff8c42"}), st);
            add(ui, "Text", json!({"type": "text", "text": "Text", "font_size": 64}), st);
            add(ui, "Null", json!({"type": "null"}), st);
            add(ui, "Camera", json!({"type": "camera"}), st);
            ui.separator();
            if ui.button("Import media...").clicked() {
                st.ui.want_media_pick = true;
                ui.close();
            }
        });
        ui.menu_button("Project", |ui| {
            if ui.button("New").clicked() {
                run(st, "motion_project", json!({"action": "new", "title": "Untitled"}));
                st.ui.reset_view();
                ui.close();
            }
            if ui.button("Save").clicked() {
                if run(st, "motion_project", json!({"action": "save"})) {
                    st.ui.say("Saved scene.xml".into());
                }
                ui.close();
            }
            let dir = Studio::default_dir().join("projects");
            let names: Vec<String> = std::fs::read_dir(dir).map(|d| d.flatten().filter(|e| e.path().join("scene.xml").exists()).map(|e| e.file_name().to_string_lossy().into_owned()).take(30).collect()).unwrap_or_default();
            if !names.is_empty() {
                ui.separator();
                ui.label("Open");
                for n in names {
                    if ui.button(&n).clicked() {
                        run(st, "motion_project", json!({"action": "open", "name": n}));
                        st.ui.reset_view();
                        ui.close();
                    }
                }
            }
            ui.separator();
            ui.label(egui::RichText::new("Scene format and effect catalog: AbsentMotion by the AbsentMotion authors (Apache-2.0).").small());
        });
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (text, _, color) = crate::workspace_ui::link_look(link);
            let detail = crate::workspace_ui::link_detail(link);
            if crate::workspace_ui::pill(ui, &text, color, 28.0).on_hover_text(detail).clicked() {
                out.activity = true;
            }
            if let Some(msg) = st.ui.toast.as_deref().or(notice) {
                ui.label(egui::RichText::new(msg).size(12.0).color(theme::warn()));
            }
        });
    });
}

fn left_panel(st: &mut Studio, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        for (t, name) in [(Tab::Layers, "Layers"), (Tab::Media, "Media"), (Tab::Effects, "Effects")] {
            if ui.selectable_label(st.ui.tab == t, name).clicked() {
                st.ui.tab = t;
            }
        }
    });
    ui.separator();
    match st.ui.tab {
        Tab::Layers => {
            let layers: Vec<J> = st.scene.layer_indices().into_iter().map(|i| st.scene.summary(i)).collect();
            egui::ScrollArea::vertical().id_salt("mx_layers").auto_shrink([false, false]).show(ui, |ui| {
                if layers.is_empty() {
                    ui.label("No layers yet. Use + Add.");
                }
                for l in layers.iter().rev() {
                    let id = l["id"].as_i64().unwrap_or(0);
                    let title = format!("{}  {}", l["type"].as_str().unwrap_or(""), l["label"].as_str().unwrap_or(""));
                    if ui.selectable_label(st.ui.selected == Some(id), title).clicked() {
                        st.ui.selected = Some(id);
                    }
                }
            });
        }
        Tab::Media => {
            if ui.button("Import media...").clicked() {
                st.ui.want_media_pick = true;
            }
            let list: Vec<(String, String)> = st.media_nodes().map(|m| (m.get("title").unwrap_or("").to_string(), m.get("type").unwrap_or("").to_string())).collect();
            egui::ScrollArea::vertical().id_salt("mx_media").auto_shrink([false, false]).show(ui, |ui| {
                for (name, mime) in list {
                    ui.horizontal(|ui| {
                        if ui.button("+").on_hover_text("Add to the timeline").clicked() {
                            let kind = if mime.starts_with("video") { "video" } else if mime.starts_with("audio") { "audio" } else { "image" };
                            if run(st, "motion_layers", json!({"action": "add", "type": kind, "media": name})) {
                                st.ui.t_ms = 0;
                            }
                        }
                        let path = st.project_dir().join("media").join(&name);
                        if !st.ui.thumbs.contains_key(&name) && mime.starts_with("image") {
                            if let Some(p) = view::picture(&path) {
                                let img = egui::ColorImage::from_rgba_unmultiplied([p.0, p.1], &p.2);
                                let tex = ui.ctx().load_texture(&name, img, egui::TextureOptions::LINEAR);
                                st.ui.thumbs.insert(name.clone(), tex);
                            }
                        }
                        match st.ui.thumbs.get(&name) {
                            Some(t) => {
                                let size = t.size_vec2();
                                ui.image((t.id(), size * (96.0 / size.x.max(size.y)))).on_hover_text(&name);
                            }
                            None => {
                                ui.label(&name);
                            }
                        }
                    });
                }
            });
        }
        Tab::Effects => {
            ui.add(egui::TextEdit::singleline(&mut st.ui.search).hint_text("Search effects"));
            let cats = catalog().categories();
            egui::ComboBox::from_id_salt("mx_cat").selected_text(st.ui.category.clone().unwrap_or_else(|| "All categories".into())).show_ui(ui, |ui| {
                ui.selectable_value(&mut st.ui.category, None, "All categories");
                for (c, n) in cats {
                    ui.selectable_value(&mut st.ui.category, Some(c.clone()), format!("{c} ({n})"));
                }
            });
            let found = catalog().search(&st.ui.search, st.ui.category.as_deref(), 60);
            egui::ScrollArea::vertical().id_salt("mx_fx").auto_shrink([false, false]).show(ui, |ui| {
                for e in found {
                    if ui.button(&e.name).on_hover_text(&e.description).clicked() {
                        match st.ui.selected {
                            Some(id) => {
                                run(st, "motion_effects", json!({"action": "add", "layer": id, "effect": e.id}));
                            }
                            None => st.ui.say("Select a layer first.".into()),
                        }
                    }
                }
            });
        }
    }
}

/// A number the person can drag; the change is applied once the drag or typing ends.
fn value_row(ui: &mut egui::Ui, drafts: &mut HashMap<String, f64>, key: &str, label: &str, current: f64, speed: f64, range: Option<(f64, f64)>) -> Option<f64> {
    let mut v = drafts.get(key).copied().unwrap_or(current);
    let mut commit = None;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(12.0));
        let mut d = egui::DragValue::new(&mut v).speed(speed);
        if let Some((lo, hi)) = range {
            d = d.range(lo..=hi);
        }
        let r = ui.add(d);
        if r.changed() {
            drafts.insert(key.to_string(), v);
        }
        if (r.drag_stopped() || r.lost_focus()) && drafts.contains_key(key) {
            commit = drafts.remove(key);
        }
    });
    commit
}

/// The property's value at the playhead (animated) or its static value.
fn current(st: &Studio, ci: usize, name: &str, t_local: f64, default: &[f64]) -> (Vec<f64>, bool) {
    let p = st.scene.get_property(ci, name).unwrap_or(J::Null);
    if p["animated"] == true {
        let layer = st.scene.layer(ci);
        let v = anim::transform_at(layer, name, t_local).unwrap_or_else(|| default.to_vec());
        (v, true)
    } else {
        let v = match &p["value"] {
            J::Array(a) => a.iter().filter_map(J::as_f64).collect(),
            x => x.as_f64().map(|f| vec![f]).unwrap_or_default(),
        };
        (if v.is_empty() { default.to_vec() } else { v }, false)
    }
}

fn properties(st: &mut Studio, ui: &mut egui::Ui) {
    let Some(ci) = selected_child(st) else {
        ui.label("Select a layer to edit it.");
        ui.separator();
        ui.label(egui::RichText::new(format!("{} x {} · {} fps · {:.1} s", st.scene.width(), st.scene.height(), st.scene.fps(), st.scene.total_ms() as f64 / 1000.0)).size(12.0));
        let mut drafts = std::mem::take(&mut st.ui.drafts);
        if let Some(d) = value_row(ui, &mut drafts, "duration", "Duration (s)", st.scene.total_ms() as f64 / 1000.0, 0.1, Some((0.5, 21600.0))) {
            run(st, "motion_project", json!({"action": "settings", "duration": (d * 1000.0) as i64}));
        }
        st.ui.drafts = drafts;
        return;
    };
    let id = st.scene.layer_id(ci);
    let summary = st.scene.summary(ci);
    let (start, end) = st.scene.layer_span(ci);
    let t_local = ((st.ui.t_ms - start).clamp(0, end - start)) as f64 / 1000.0;
    ui.label(egui::RichText::new(format!("{} · {}", summary["type"].as_str().unwrap_or(""), summary["label"].as_str().unwrap_or(""))).strong());
    let mut drafts = std::mem::take(&mut st.ui.drafts);
    let k = |n: &str| format!("{id}:{n}");
    if let Some(v) = value_row(ui, &mut drafts, &k("start"), "Start (s)", start as f64 / 1000.0, 0.05, Some((0.0, end as f64 / 1000.0))) {
        run(st, "motion_layers", json!({"action": "trim", "layer": id, "start": (v * 1000.0) as i64}));
    }
    if let Some(v) = value_row(ui, &mut drafts, &k("end"), "End (s)", end as f64 / 1000.0, 0.05, Some((0.0, st.scene.total_ms() as f64 / 1000.0))) {
        run(st, "motion_layers", json!({"action": "trim", "layer": id, "end": (v * 1000.0) as i64}));
    }
    ui.horizontal(|ui| {
        if ui.button("Duplicate").clicked() {
            run(st, "motion_layers", json!({"action": "duplicate", "layer": id}));
        }
        if ui.button("Split").on_hover_text("Cut at the playhead (layers without keyframes)").clicked() {
            run(st, "motion_layers", json!({"action": "split", "layer": id, "at": st.ui.t_ms}));
        }
        if ui.button("Delete").clicked() {
            run(st, "motion_layers", json!({"action": "delete", "layer": id}));
        }
    });
    let Some(ci) = selected_child(st) else {
        st.ui.drafts = drafts;
        return;
    };

    if summary["type"] == "text" {
        let current_text = summary["text"].as_str().unwrap_or("").to_string();
        if !ui.memory(|m| m.has_focus(egui::Id::new(("mx_text", id)))) {
            st.ui.new_text = current_text.clone();
        }
        let r = ui.add(egui::TextEdit::multiline(&mut st.ui.new_text).id(egui::Id::new(("mx_text", id))).desired_rows(2));
        if r.lost_focus() && st.ui.new_text != current_text {
            let t = st.ui.new_text.clone();
            run(st, "motion_layers", json!({"action": "update", "layer": id, "text": t}));
        }
    }

    if summary["type"] != "audio" {
        ui.separator();
        ui.label(egui::RichText::new("Transform  (◆ = keyframed at the playhead)").size(12.0).color(theme::text_dim()));
        let fields: [(&str, &[f64], &[&str], f64); 4] = [("location", &[0.0, 0.0, 0.0], &["X", "Y"], 1.0), ("scale", &[1.0, 1.0], &["Scale X", "Scale Y"], 0.01), ("rotation", &[0.0], &["Rotation"], 0.5), ("opacity", &[1.0], &["Opacity"], 0.01)];
        for (name, default, labels, speed) in fields {
            let (vals, animated) = current(st, ci, name, t_local, default);
            for (i, label) in labels.iter().enumerate() {
                let shown = format!("{label}{}", if animated { " ◆" } else { "" });
                let range = (name == "opacity").then_some((0.0, 1.0));
                if let Some(v) = value_row(ui, &mut drafts, &k(&format!("{name}{i}")), &shown, vals.get(i).copied().unwrap_or(0.0), speed, range) {
                    let mut all = vals.clone();
                    if i < all.len() {
                        all[i] = v;
                    }
                    let value = if all.len() == 1 { json!(all[0]) } else { json!(all) };
                    let mut a = json!({"action": "set", "layer": id, "property": name, "value": value});
                    if animated {
                        a["at"] = json!(t_local);
                    }
                    run(st, "motion_props", a);
                }
            }
            if ui.small_button(format!("◆ key {name}")).clicked() {
                let value = if vals.len() == 1 { json!(vals[0]) } else { json!(vals) };
                run(st, "motion_keys", json!({"action": "add", "layer": id, "property": name, "t": t_local, "value": value}));
            }
        }
        ui.menu_button("Animate...", |ui| {
            for p in anim::PRESETS {
                if ui.button(p).clicked() {
                    run(st, "motion_animate", json!({"layer": id, "preset": p, "replace": true}));
                    ui.close();
                }
            }
        });
    }

    let Some(ci) = selected_child(st) else {
        st.ui.drafts = drafts;
        return;
    };
    ui.separator();
    ui.label(egui::RichText::new("Effects (add from the Effects tab)").size(12.0).color(theme::text_dim()));
    for e in st.scene.effects_json(ci) {
        let pos = e["position"].as_u64().unwrap_or(0);
        let eid = e["id"].as_str().unwrap_or("").to_string();
        let hidden = e["hidden"] == true;
        egui::CollapsingHeader::new(format!("{}{}", e["name"].as_str().unwrap_or(""), if hidden { " (off)" } else { "" })).id_salt(("mx_eff", id, pos)).show(ui, |ui| {
            ui.horizontal(|ui| {
                if ui.button(if hidden { "Turn on" } else { "Turn off" }).clicked() {
                    run(st, "motion_effects", json!({"action": if hidden { "show" } else { "hide" }, "layer": id, "effect": pos}));
                }
                if ui.button("Remove").clicked() {
                    run(st, "motion_effects", json!({"action": "remove", "layer": id, "effect": pos}));
                }
            });
            let Some(def) = catalog().find(&eid) else { return };
            for p in def.params.iter().filter(|p| !p.hidden) {
                let now = &e["params"][p.id.as_str()];
                let key = format!("{id}:e{pos}:{}", p.id);
                if now.is_object() && now["animated"] == true {
                    ui.label(format!("{}: keyframed", p.label));
                    continue;
                }
                let set = |st: &mut Studio, v: J| {
                    run(st, "motion_effects", json!({"action": "set", "layer": id, "effect": pos, "params": {p.id.clone(): v}}));
                };
                match p.kind.as_str() {
                    "float" | "angle" => {
                        let cur = now.as_f64().or_else(|| p.default.as_f64()).unwrap_or(0.0);
                        let range = p.min.zip(p.max);
                        if let Some(v) = value_row(ui, &mut drafts, &key, &p.label, cur, p.step.unwrap_or(0.01), range) {
                            set(st, json!(v));
                        }
                    }
                    "switch" => {
                        let mut b = now.as_bool().or_else(|| p.default.as_bool()).unwrap_or(false);
                        if ui.checkbox(&mut b, &p.label).changed() {
                            set(st, json!(b));
                        }
                    }
                    "choice" => {
                        let cur = now.as_f64().or_else(|| p.default.as_f64()).unwrap_or(0.0) as usize;
                        egui::ComboBox::from_id_salt(&key).selected_text(p.options.get(cur).cloned().unwrap_or_else(|| p.label.clone())).show_ui(ui, |ui| {
                            for (i, o) in p.options.iter().enumerate() {
                                if ui.selectable_label(i == cur, o).clicked() {
                                    set(st, json!(i));
                                }
                            }
                        });
                    }
                    _ => {
                        ui.label(format!("{}: {}", p.label, now));
                    }
                }
            }
        });
    }
    st.ui.drafts = drafts;
}

/// The frame from Concat's GPU compositor, when it is switched on and can draw every visible layer.
fn gpu_frame(st: &mut Studio) -> Option<egui::ColorImage> {
    if !st.ui.gpu_preview || !gpu::can_draw(&st.scene, st.ui.t_ms) {
        return None;
    }
    let (device, queue) = st.ui.device.clone()?;
    let k = 640.0 / st.scene.width().max(st.scene.height()) as f64;
    let (w, h) = (((st.scene.width() as f64 * k) as u32).max(2), ((st.scene.height() as f64 * k) as u32).max(2));
    let base = st.project_dir();
    let compositor = st.ui.compositor.get_or_insert_with(|| concat_render::WgpuCompositor::with_device(device, queue));
    let frame = gpu::render(compositor, &st.scene, st.ui.t_ms, w, h, &base)?;
    let px = frame.pixels();
    (px.len() == (w * h * 4) as usize).then(|| egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], px))
}

fn preview(st: &mut Studio, ui: &mut egui::Ui) {
    if st.ui.device.is_some() && ui.checkbox(&mut st.ui.gpu_preview, "GPU preview (Concat, trial: images only)").changed() {
        st.ui.preview = None;
    }
    let ctx = ui.ctx().clone();
    let key = (st.version, st.ui.t_ms);
    if st.ui.preview.is_none() || st.ui.preview_key != key {
        let color = gpu_frame(st).unwrap_or_else(|| {
            let img = view::layout(&st.scene, st.ui.t_ms, 640, &st.project_dir());
            egui::ColorImage::from_rgba_unmultiplied([img.w, img.h], &img.rgba)
        });
        match st.ui.preview.as_mut() {
            Some(t) => t.set(color, egui::TextureOptions::LINEAR),
            None => st.ui.preview = Some(ctx.load_texture("motion-preview", color, egui::TextureOptions::LINEAR)),
        }
        st.ui.preview_key = key;
    }
    let area = ui.available_rect_before_wrap();
    let text_h = 18.0;
    let avail = Vec2::new(area.width(), (area.height() - text_h).max(8.0));
    let (sw, sh) = (st.scene.width() as f32, st.scene.height() as f32);
    let k = (avail.x / sw).min(avail.y / sh);
    let rect = Rect::from_center_size(Pos2::new(area.center().x, area.min.y + avail.y / 2.0), Vec2::new(sw * k, sh * k));
    if let Some(t) = &st.ui.preview {
        ui.painter().image(t.id(), rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    ui.painter().rect_stroke(rect, CornerRadius::ZERO, Stroke::new(1.0, Color32::from_gray(80)), StrokeKind::Outside);
    ui.painter().text(Pos2::new(area.center().x, area.max.y - 2.0), egui::Align2::CENTER_BOTTOM, "Preview · color, blur, RGB split and vignette on images; video is not rendered", egui::FontId::proportional(11.0), theme::text_dim());
}

fn timeline(st: &mut Studio, ui: &mut egui::Ui) {
    let total = st.scene.total_ms().max(1);
    ui.horizontal(|ui| {
        if btn(ui, if st.ui.playing { "Pause" } else { "Play" }).clicked() {
            st.ui.playing = !st.ui.playing;
        }
        if btn(ui, "⏮").clicked() {
            st.ui.t_ms = 0;
        }
        ui.label(egui::RichText::new(format!("{:.2} / {:.2} s", st.ui.t_ms as f64 / 1000.0, total as f64 / 1000.0)).monospace());
        if btn(ui, "Bookmark").clicked() {
            run(st, "motion_project", json!({"action": "bookmark_add", "t": st.ui.t_ms}));
        }
    });
    let label_w = 90.0;
    let row_h = 26.0;
    let layers: Vec<usize> = st.scene.layer_indices().into_iter().rev().collect();
    egui::ScrollArea::vertical().id_salt("mx_tl").auto_shrink([false, false]).show(ui, |ui| {
        let w = ui.available_width();
        let h = (layers.len().max(1) as f32 * row_h).max(ui.available_height());
        let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click_and_drag());
        let painter = ui.painter_at(rect);
        let track = Rect::from_min_max(Pos2::new(rect.min.x + label_w, rect.min.y), rect.max);
        let x_of = |ms: i64| track.min.x + track.width() * ms as f32 / total as f32;
        for (row, ci) in layers.iter().enumerate() {
            let y = rect.min.y + row as f32 * row_h;
            let layer = st.scene.layer(*ci);
            let id = st.scene.layer_id(*ci);
            let (a, b) = st.scene.layer_span(*ci);
            let sel = st.ui.selected == Some(id);
            painter.text(Pos2::new(rect.min.x + 4.0, y + row_h / 2.0), egui::Align2::LEFT_CENTER, layer.get("label").unwrap_or(""), egui::FontId::proportional(12.0), theme::text());
            let c = view::type_color(layer);
            let bar = Rect::from_min_max(Pos2::new(x_of(a), y + 3.0), Pos2::new(x_of(b).max(x_of(a) + 3.0), y + row_h - 3.0));
            painter.rect_filled(bar, CornerRadius::same(4), Color32::from_rgb(c[0], c[1], c[2]).gamma_multiply(if sel { 1.0 } else { 0.7 }));
            if sel {
                painter.rect_stroke(bar, CornerRadius::same(4), Stroke::new(1.5, Color32::WHITE), StrokeKind::Outside);
            }
            for t in view::key_times(&st.scene, *ci) {
                painter.circle_filled(Pos2::new(x_of(t), y + row_h / 2.0), 3.0, Color32::WHITE);
            }
        }
        for t in st.scene.bookmarks() {
            painter.line_segment([Pos2::new(x_of(t), rect.min.y), Pos2::new(x_of(t), rect.max.y)], Stroke::new(1.0, Color32::from_rgb(240, 200, 60)));
        }
        let px = x_of(st.ui.t_ms);
        painter.line_segment([Pos2::new(px, rect.min.y), Pos2::new(px, rect.max.y)], Stroke::new(2.0, Color32::from_rgb(240, 80, 70)));
        if let Some(p) = resp.interact_pointer_pos() {
            let row = ((p.y - rect.min.y) / row_h) as usize;
            if resp.clicked() {
                if let Some(ci) = layers.get(row) {
                    st.ui.selected = Some(st.scene.layer_id(*ci));
                }
            }
            if (resp.clicked() || resp.dragged()) && p.x >= track.min.x {
                st.ui.t_ms = (((p.x - track.min.x) / track.width()).clamp(0.0, 1.0) as f64 * total as f64) as i64;
                st.ui.playing = false;
            }
        }
    });
}
