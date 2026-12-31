//! The Drawing Studio screen: a tool strip, the canvas (pan, zoom, pen
//! pressure), layer / color / brush panels and a quick bar.
//!
//! This is a thin layer over the engine. Strokes use `StrokeSession`
//! directly (live drawing); everything else (fill, selections, transforms,
//! shapes, layers, files) calls `api::call`, the same entry point MCP agents
//! use, so a tap and a tool call take exactly the same path.

use egui::{Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};
use rustudio_engine::{theme, ti};
use serde_json::{json, Value as J};

use super::anim::{Ease, FxKind, Renderer, CAMERA, GRID, MAX_FRAMES};
use super::brush::{self, Brush, Kind, SPoint, StrokeSession};
use super::color::Rgba;
use super::doc::{CompositeOpts, IRect, Symmetry};
use super::select::Mode;
use super::{api, Studio};
use crate::android_bridge;
use crate::mcp::Link;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    #[default]
    Brush,
    Eraser,
    Smudge,
    Blur,
    Fill,
    Eyedropper,
    SelectRect,
    SelectEllipse,
    Lasso,
    Wand,
    Move,
    Line,
    Rect,
    Ellipse,
    Hand,
}

impl Tool {
    pub const ALL: [Tool; 15] = [
        Tool::Brush,
        Tool::Eraser,
        Tool::Smudge,
        Tool::Blur,
        Tool::Fill,
        Tool::Eyedropper,
        Tool::SelectRect,
        Tool::SelectEllipse,
        Tool::Lasso,
        Tool::Wand,
        Tool::Move,
        Tool::Line,
        Tool::Rect,
        Tool::Ellipse,
        Tool::Hand,
    ];

    pub fn icon(self) -> &'static str {
        match self {
            Tool::Brush => "brush",
            Tool::Eraser => "eraser",
            Tool::Smudge => "hand-finger",
            Tool::Blur => "droplet",
            Tool::Fill => "bucket-droplet",
            Tool::Eyedropper => "color-picker",
            Tool::SelectRect => "square-dashed",
            Tool::SelectEllipse => "circle-dashed",
            Tool::Lasso => "lasso",
            Tool::Wand => "wand",
            Tool::Move => "arrows-move",
            Tool::Line => "line",
            Tool::Rect => "square",
            Tool::Ellipse => "circle",
            Tool::Hand => "hand-grab",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Tool::Brush => "Brush",
            Tool::Eraser => "Eraser",
            Tool::Smudge => "Smudge",
            Tool::Blur => "Blur",
            Tool::Fill => "Fill",
            Tool::Eyedropper => "Eyedropper",
            Tool::SelectRect => "Rectangle select",
            Tool::SelectEllipse => "Ellipse select",
            Tool::Lasso => "Lasso select",
            Tool::Wand => "Magic wand",
            Tool::Move => "Move layer or selection",
            Tool::Line => "Line",
            Tool::Rect => "Rectangle",
            Tool::Ellipse => "Ellipse",
            Tool::Hand => "Pan",
        }
    }

    fn brush_kind(self) -> Option<Kind> {
        match self {
            Tool::Brush => Some(Kind::Paint),
            Tool::Eraser => Some(Kind::Eraser),
            Tool::Smudge => Some(Kind::Smudge),
            Tool::Blur => Some(Kind::Blur),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Panel {
    #[default]
    Layers,
    Color,
    Brush,
}

pub struct UiState {
    pub tool: Tool,
    /// Screen pixels per canvas pixel; 0 means "fit on the next frame".
    pub zoom: f32,
    /// Offset of the canvas origin from the viewport's top-left.
    pub pan: Vec2,
    pub panel: Panel,
    pub panel_open: bool,
    pub fill_tolerance: u8,
    pub fill_all_layers: bool,
    pub shape_fill: bool,
    pub sel_mode: Mode,
    tex: Option<egui::TextureHandle>,
    tex_size: [usize; 2],
    sel_tex: Option<egui::TextureHandle>,
    sel_version: u64,
    session: Option<StrokeSession>,
    press: bool,
    from: Option<(f32, f32)>,
    now: Option<(f32, f32)>,
    lasso: Vec<(f32, f32)>,
    slots: [Option<Brush>; 4],
    toast: Option<String>,
    toast_until: f64,
    hex: String,
    pressure: f32,
    opacity_drag: bool,
    brush_name: String,
    delete_armed: Option<std::path::PathBuf>,
    /// File > Load reference was pressed; the editor opens the file dialog.
    pub want_reference_pick: bool,
    /// File > Open file was pressed; the editor opens the file dialog.
    pub want_open_pick: bool,
    /// The timeline is open: the middle shows the animation, not the canvas.
    pub timeline_open: bool,
    anim_frame: u32,
    /// Warp points are shown on the preview and can be dragged.
    anim_warp: bool,
    anim_drag: Option<usize>,
    /// The timeline edits the camera instead of the active layer.
    anim_camera: bool,
    anim_text: String,
    anim_color_red: bool,
    anim_playing: bool,
    anim_next: f64,
    anim_cache: Option<((u64, u64), Renderer)>,
    anim_tex: Option<egui::TextureHandle>,
    anim_shown: Option<(u64, u64, u32)>,
    /// The replay window is open.
    pub replay_open: bool,
    replay_at: usize,
    replay_playing: bool,
    replay_next: f64,
    replay_speed: u32,
    replay_tex: Option<egui::TextureHandle>,
    replay_shown: Option<(usize, usize, u64)>,
    /// Show the reference over the canvas (on screen only; never part of the drawing).
    pub ref_overlay: bool,
    pub ref_opacity: f32,
    ref_tex: Option<egui::TextureHandle>,
    ref_tex_epoch: u64,
    ref_tex_size: [usize; 2],
}

impl Default for UiState {
    fn default() -> UiState {
        UiState {
            tool: Tool::Brush,
            zoom: 0.0,
            pan: Vec2::ZERO,
            panel: Panel::Layers,
            panel_open: true,
            fill_tolerance: 24,
            fill_all_layers: false,
            shape_fill: false,
            sel_mode: Mode::Replace,
            tex: None,
            tex_size: [0, 0],
            sel_tex: None,
            sel_version: 0,
            session: None,
            press: false,
            from: None,
            now: None,
            lasso: Vec::new(),
            slots: [None, None, None, None],
            toast: None,
            toast_until: 0.0,
            hex: String::new(),
            pressure: 1.0,
            opacity_drag: false,
            brush_name: String::new(),
            delete_armed: None,
            want_reference_pick: false,
            want_open_pick: false,
            timeline_open: false,
            anim_frame: 0,
            anim_warp: false,
            anim_drag: None,
            anim_camera: false,
            anim_text: String::new(),
            anim_color_red: true,
            anim_playing: false,
            anim_next: 0.0,
            anim_cache: None,
            anim_tex: None,
            anim_shown: None,
            replay_open: false,
            replay_at: 0,
            replay_playing: false,
            replay_next: 0.0,
            replay_speed: 2,
            replay_tex: None,
            replay_shown: None,
            ref_overlay: false,
            ref_opacity: 0.5,
            ref_tex: None,
            ref_tex_epoch: u64::MAX,
            ref_tex_size: [0, 0],
        }
    }
}

impl UiState {
    /// A different drawing is loaded: refit the view, drop cached textures.
    pub fn reset_view(&mut self) {
        self.zoom = 0.0;
        self.pan = Vec2::ZERO;
        self.tex = None;
        self.sel_tex = None;
        self.ref_tex = None;
        self.session = None;
        self.press = false;
        self.from = None;
        self.lasso.clear();
    }

    pub fn say(&mut self, msg: impl Into<String>) {
        self.toast = Some(msg.into());
        self.toast_until = 0.0;
    }
}

pub struct UiOut {
    pub back: bool,
    pub activity: bool,
}

fn i8c(v: f32) -> i8 {
    v.clamp(0.0, 120.0).round() as i8
}

fn c32(c: Rgba) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, c.a)
}

/// Runs an API tool, shows its error as a toast, and returns its JSON reply.
fn run(st: &mut Studio, tool: &str, args: J) -> Option<J> {
    match api::call(st, tool, &args) {
        Ok(c) => c.first().and_then(|x| x["text"].as_str()).and_then(|t| serde_json::from_str(t).ok()).or(Some(J::Null)),
        Err(e) => {
            st.ui.say(e);
            None
        }
    }
}

/// Opens a drawing or picture from the screen, and says what an import left out.
pub fn open_file(st: &mut Studio, path: &str) {
    cancel_stroke(st);
    if let Some(v) = run(st, "draw_canvas", json!({"action": "open", "path": path})) {
        let notes: Vec<&str> = v["import_notes"].as_array().map(|a| a.iter().filter_map(J::as_str).collect()).unwrap_or_default();
        match notes.len() {
            0 => {}
            1 => st.ui.say(notes[0]),
            n => st.ui.say(format!("{} (and {} more import notes)", notes[0], n - 1)),
        }
    }
}

fn kind_slot(k: Kind) -> usize {
    match k {
        Kind::Paint => 0,
        Kind::Eraser => 1,
        Kind::Smudge => 2,
        Kind::Blur => 3,
    }
}

fn default_preset(k: Kind) -> &'static str {
    match k {
        Kind::Paint => "G-Pen",
        Kind::Eraser => "Eraser",
        Kind::Smudge => "Smudge",
        Kind::Blur => "Blur",
    }
}

fn cancel_stroke(st: &mut Studio) {
    if let Some(s) = st.ui.session.take() {
        s.cancel(&mut st.doc);
    }
    st.ui.press = false;
    st.ui.from = None;
    st.ui.lasso.clear();
}

fn select_tool(st: &mut Studio, t: Tool) {
    cancel_stroke(st);
    let cur = kind_slot(st.brush.kind);
    st.ui.slots[cur] = Some(st.brush.clone());
    if let Some(k) = t.brush_kind() {
        st.brush = st.ui.slots[kind_slot(k)].clone().unwrap_or_else(|| brush::find_preset(default_preset(k)).unwrap_or_default());
    }
    st.ui.tool = t;
}

fn tool_for(k: Kind) -> Tool {
    match k {
        Kind::Paint => Tool::Brush,
        Kind::Eraser => Tool::Eraser,
        Kind::Smudge => Tool::Smudge,
        Kind::Blur => Tool::Blur,
    }
}

// ── The screen ───────────────────────────────────────────────────────────────

pub fn show(st: &mut Studio, ui: &mut egui::Ui, link: &Link, notice: Option<&str>) -> UiOut {
    let ctx = ui.ctx().clone();
    let screen = ctx.content_rect();
    let insets = android_bridge::safe_insets_for(&ctx);
    let compact = screen.height() < 460.0;
    let mut out = UiOut { back: false, activity: false };
    let now = ctx.input(|i| i.time);
    if st.ui.toast.is_some() {
        if st.ui.toast_until == 0.0 {
            st.ui.toast_until = now + 4.0;
        } else if now > st.ui.toast_until {
            st.ui.toast = None;
            st.ui.toast_until = 0.0;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(300));
    }

    egui::Panel::top("dr_top")
        .exact_size(if compact { 40.0 } else { 46.0 } + insets[1])
        .frame(Frame::new().fill(theme::menu_bar()).inner_margin(Margin { left: i8c(insets[0].max(8.0)), right: i8c(insets[2].max(8.0)), top: i8c(insets[1]), bottom: 0 }))
        .show_separator_line(true)
        .show(ui, |ui| top_bar(st, ui, link, notice, &mut out));

    egui::Panel::left("dr_tools")
        .exact_size(52.0 + insets[0])
        .resizable(false)
        .frame(Frame::new().fill(theme::menu_bar()).inner_margin(Margin { left: i8c(insets[0].max(4.0)), right: 4, top: 4, bottom: i8c(insets[3].max(4.0)) }))
        .show_separator_line(true)
        .show(ui, |ui| tool_strip(st, ui));

    if st.ui.panel_open {
        egui::Panel::right("dr_panel")
            .exact_size(if screen.width() < 760.0 { 236.0 } else { 280.0 } + insets[2])
            .resizable(false)
            .frame(Frame::new().fill(theme::panel()).inner_margin(Margin { left: 8, right: i8c(insets[2].max(8.0)), top: 6, bottom: i8c(insets[3].max(6.0)) }))
            .show_separator_line(true)
            .show(ui, |ui| right_panel(st, ui));
    }

    egui::Panel::bottom("dr_quick")
        .exact_size(44.0 + insets[3])
        .frame(Frame::new().fill(theme::menu_bar()).inner_margin(Margin { left: 10, right: 10, top: 0, bottom: i8c(insets[3]) }))
        .show_separator_line(true)
        .show(ui, |ui| quick_bar(st, ui));

    if st.ui.timeline_open {
        egui::Panel::bottom("dr_timeline")
            .frame(Frame::new().fill(theme::panel()).inner_margin(Margin { left: 10, right: 10, top: 6, bottom: 6 }))
            .show_separator_line(true)
            .show(ui, |ui| timeline_panel(st, ui));
    }

    if st.ui.replay_open {
        egui::Panel::bottom("dr_replay_bar")
            .frame(Frame::new().fill(theme::panel()).inner_margin(Margin { left: 12, right: 12, top: 8, bottom: 8 }))
            .show_separator_line(true)
            .show(ui, |ui| replay_bar(st, ui));
    }

    egui::CentralPanel::default().frame(Frame::new().fill(Color32::from_gray(34)).inner_margin(Margin::same(0))).show(ui, |ui| {
        if st.ui.replay_open {
            replay_view(st, ui);
        } else if st.ui.timeline_open {
            animation_view(st, ui);
        } else {
            canvas_view(st, ui);
        }
    });
    // Strokes drawn by hand, undo and redo are recorded once the pointer is up.
    if !st.ui.press {
        st.replay.sync(&st.doc, st.doc_epoch);
    }
    out
}

fn icon_btn(ui: &mut egui::Ui, icon: &str, size: f32, active: bool, tip: &str) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let p = ui.painter();
    let cr = CornerRadius::same(8);
    if active {
        p.rect_filled(r, cr, theme::accent().gamma_multiply(0.28));
        p.rect_stroke(r, cr, Stroke::new(1.5, theme::accent()), StrokeKind::Inside);
    } else if hot {
        p.rect_filled(r, cr, theme::hover_bg());
    }
    let fg = if active { theme::accent() } else { theme::text() };
    ti::paint(p, Rect::from_center_size(r.center(), Vec2::splat(size * 0.52)), icon, fg);
    resp.on_hover_text(tip)
}

fn text_btn(ui: &mut egui::Ui, label: &str, w: f32, h: f32, primary: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let p = ui.painter();
    let cr = CornerRadius::same((h / 2.0) as u8);
    let (fill, fg) = if primary { (theme::accent(), theme::on_accent()) } else if hot { (theme::hover_bg(), theme::text()) } else { (theme::panel_alt(), theme::text()) };
    p.rect_filled(r, cr, fill);
    if !primary {
        p.rect_stroke(r, cr, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
    }
    p.text(r.center(), Align2::CENTER_CENTER, label, FontId::proportional(13.5), fg);
    resp
}

fn top_bar(st: &mut Studio, ui: &mut egui::Ui, link: &Link, notice: Option<&str>, out: &mut UiOut) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), ui.available_height()), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        if text_btn(ui, "‹ Workspaces", 112.0, 32.0, false).clicked() {
            out.back = true;
        }
        ui.label(egui::RichText::new("Drawing Studio").strong().size(15.0).color(theme::text()));
        ui.add_space(6.0);
        if icon_btn(ui, "arrow-back-up", 34.0, false, "Undo").clicked() {
            cancel_stroke(st);
            st.doc.undo();
        }
        if icon_btn(ui, "arrow-forward-up", 34.0, false, "Redo").clicked() {
            cancel_stroke(st);
            st.doc.redo();
        }
        ui.add_space(4.0);
        if icon_btn(ui, "zoom-out", 34.0, false, "Zoom out").clicked() {
            st.ui.zoom = (st.ui.zoom / 1.25).max(0.02);
        }
        ui.label(egui::RichText::new(format!("{:.0}%", st.ui.zoom * 100.0)).size(13.0).color(theme::text_dim()));
        if icon_btn(ui, "zoom-in", 34.0, false, "Zoom in").clicked() {
            st.ui.zoom = (st.ui.zoom * 1.25).min(64.0);
        }
        if icon_btn(ui, "arrows-maximize", 34.0, false, "Fit to screen").clicked() {
            st.ui.zoom = 0.0;
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let (text, _, color) = crate::workspace_ui::link_look(link);
            let detail = crate::workspace_ui::link_detail(link);
            if crate::workspace_ui::pill(ui, &text, color, 30.0).on_hover_text(detail).clicked() {
                out.activity = true;
            }
            if icon_btn(ui, "layers-intersect", 34.0, st.ui.panel_open, "Panels").clicked() {
                st.ui.panel_open = !st.ui.panel_open;
            }
            ui.menu_button("File", |ui| file_menu(st, ui));
            if text_btn(ui, "Timeline", 76.0, 30.0, st.ui.timeline_open).clicked() {
                cancel_stroke(st);
                st.ui.press = false;
                st.ui.timeline_open = !st.ui.timeline_open;
                st.ui.anim_playing = false;
            }
            if let Some(msg) = notice {
                ui.label(egui::RichText::new(msg).size(12.0).color(theme::warn()));
            }
        });
    });
}

fn recent_files() -> Vec<std::path::PathBuf> {
    let mut v: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(Studio::default_dir())
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|x| x.to_str()).map(|x| matches!(x.to_ascii_lowercase().as_str(), "rsd" | "png" | "jpg" | "jpeg" | "ipv" | "psd")).unwrap_or(false))
                .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().take(8).map(|(_, p)| p).collect()
}

fn file_menu(st: &mut Studio, ui: &mut egui::Ui) {
    ui.set_min_width(220.0);
    ui.label(egui::RichText::new("New canvas").small().color(theme::text_dim()));
    for (label, w, h) in [("1024 x 1024", 1024, 1024), ("2048 x 2048", 2048, 2048), ("1920 x 1080", 1920, 1080), ("1080 x 1920", 1080, 1920), ("4096 x 4096", 4096, 4096)] {
        if w * h > super::doc::MAX_PIXELS {
            continue;
        }
        if ui.button(label).clicked() {
            cancel_stroke(st);
            run(st, "draw_canvas", json!({"action": "new", "width": w, "height": h}));
            ui.close();
        }
    }
    ui.separator();
    if ui.button("Save project (.rsd)").clicked() {
        let path = st.file.clone().filter(|p| p.ends_with(".rsd"));
        let args = match path {
            Some(p) => json!({"action": "save", "path": p}),
            None => json!({"action": "save", "format": "rsd"}),
        };
        if let Some(v) = run(st, "draw_canvas", args) {
            st.ui.say(format!("Saved {}", v["shared_path"].as_str().or(v["path"].as_str()).unwrap_or("")));
        }
        ui.close();
    }
    if ui.button("Replay drawing").clicked() {
        cancel_stroke(st);
        st.ui.press = false;
        st.replay.sync(&st.doc, st.doc_epoch);
        st.ui.replay_shown = None;
        st.ui.replay_open = true;
        st.ui.replay_at = 0;
        st.ui.replay_playing = true;
        ui.close();
    }
    for (label, fmt) in [("Export PNG", "png"), ("Export JPG", "jpg"), ("Export PSD", "psd")] {
        if ui.button(label).clicked() {
            if let Some(v) = run(st, "draw_canvas", json!({"action": "save", "format": fmt})) {
                st.ui.say(format!("Exported {}", v["shared_path"].as_str().or(v["path"].as_str()).unwrap_or("")));
            }
            ui.close();
        }
    }
    ui.separator();
    if ui.button("Open file...").clicked() {
        st.ui.want_open_pick = true;
        ui.close();
    }
    // Only a drawing opened from an .ipv can be written back to one.
    if st.file.as_ref().is_some_and(|p| p.to_ascii_lowercase().ends_with(".ipv")) && ui.button("Export IPV (copy)").clicked() {
        if let Some(v) = run(st, "draw_canvas", json!({"action": "save", "format": "ipv"})) {
            st.ui.say(format!("Exported {}", v["shared_path"].as_str().or(v["path"].as_str()).unwrap_or("")));
        }
        ui.close();
    }
    let files = recent_files();
    if !files.is_empty() {
        ui.separator();
        ui.label(egui::RichText::new("Open").small().color(theme::text_dim()));
        for f in files {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
            ui.horizontal(|ui| {
                if ui.button(&name).clicked() {
                    open_file(st, &f.to_string_lossy());
                    ui.close();
                }
                // Two taps: the first arms, the second deletes.
                let armed = st.ui.delete_armed.as_ref() == Some(&f);
                if ui.small_button(if armed { "Delete?" } else { "x" }).clicked() {
                    if armed {
                        match std::fs::remove_file(&f) {
                            Ok(()) => st.ui.say(format!("Deleted {name}")),
                            Err(e) => st.ui.say(format!("{name}: {e}")),
                        }
                        st.ui.delete_armed = None;
                    } else {
                        st.ui.delete_armed = Some(f.clone());
                    }
                }
            });
        }
    }
    ui.separator();
    ui.label(egui::RichText::new("Reference").small().color(theme::text_dim()));
    if ui.button("Load reference...").clicked() {
        st.ui.want_reference_pick = true;
        ui.close();
    }
    if let Some(r) = st.reference.as_ref() {
        ui.label(egui::RichText::new(format!("{} ({} x {})", r.name, r.original.0, r.original.1)).small());
        ui.checkbox(&mut st.ui.ref_overlay, "Show over canvas");
        if st.ui.ref_overlay {
            ui.add(egui::Slider::new(&mut st.ui.ref_opacity, 0.1..=1.0).text("Opacity"));
        }
        if ui.button("Clear reference").clicked() {
            run(st, "draw_canvas", json!({"action": "reference_clear"}));
            st.ui.ref_overlay = false;
            ui.close();
        }
    }
    ui.separator();
    let auto = st.autosave_status();
    let line = if auto["enabled"] != true {
        "Autosave is off".to_string()
    } else if auto["saved"] == true {
        "Autosaved".to_string()
    } else {
        "Autosave pending...".to_string()
    };
    ui.label(egui::RichText::new(line).small().color(theme::text_dim()));
    if let Some(e) = auto["error"].as_str() {
        ui.label(egui::RichText::new(e).small().color(Color32::from_rgb(230, 120, 100)));
    }
    ui.label(egui::RichText::new(format!("Files are in {}", Studio::default_dir().display())).small().color(theme::text_dim()));
}

fn tool_strip(st: &mut Studio, ui: &mut egui::Ui) {
    egui::ScrollArea::vertical().id_salt("dr_tool_scroll").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        for t in Tool::ALL {
            if icon_btn(ui, t.icon(), 44.0, st.ui.tool == t, t.label()).clicked() {
                android_bridge::haptic(android_bridge::HapticKind::Tick);
                select_tool(st, t);
            }
        }
    });
}

fn quick_bar(st: &mut Studio, ui: &mut egui::Ui) {
    ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 44.0), Layout::left_to_right(Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 10.0;
        // Color swatch: tap to open the color panel; secondary color behind it.
        let (r, resp) = ui.allocate_exact_size(Vec2::new(44.0, 34.0), Sense::click());
        let p = ui.painter();
        p.rect_filled(Rect::from_min_size(r.min + Vec2::new(14.0, 8.0), Vec2::new(28.0, 24.0)), CornerRadius::same(5), c32(st.color2));
        p.rect_filled(Rect::from_min_size(r.min, Vec2::new(28.0, 24.0)), CornerRadius::same(5), c32(st.color));
        p.rect_stroke(Rect::from_min_size(r.min, Vec2::new(28.0, 24.0)), CornerRadius::same(5), Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
        if resp.on_hover_text("Color (tap), swap with the secondary color on a long press").clicked() {
            st.ui.panel = Panel::Color;
            st.ui.panel_open = true;
        }
        if icon_btn(ui, "arrows-exchange", 32.0, false, "Swap colors").clicked() {
            st.swap_colors();
        }
        ui.label(egui::RichText::new(&st.brush.name).size(13.0).color(theme::text_dim()));
        ui.add_sized([150.0, 24.0], egui::Slider::new(&mut st.brush.size, 0.5..=300.0).logarithmic(true).text("Size"));
        ui.add_sized([130.0, 24.0], egui::Slider::new(&mut st.brush.opacity, 0.0..=1.0).text("Opacity"));
        match st.ui.tool {
            Tool::Fill => {
                let mut t = st.ui.fill_tolerance as i32;
                ui.add_sized([130.0, 24.0], egui::Slider::new(&mut t, 0..=255).text("Tolerance"));
                st.ui.fill_tolerance = t as u8;
                ui.checkbox(&mut st.ui.fill_all_layers, "All layers");
            }
            Tool::SelectRect | Tool::SelectEllipse | Tool::Lasso | Tool::Wand => {
                egui::ComboBox::from_id_salt("dr_selmode")
                    .selected_text(match st.ui.sel_mode {
                        Mode::Replace => "New",
                        Mode::Add => "Add",
                        Mode::Subtract => "Subtract",
                        Mode::Intersect => "Intersect",
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut st.ui.sel_mode, Mode::Replace, "New");
                        ui.selectable_value(&mut st.ui.sel_mode, Mode::Add, "Add");
                        ui.selectable_value(&mut st.ui.sel_mode, Mode::Subtract, "Subtract");
                        ui.selectable_value(&mut st.ui.sel_mode, Mode::Intersect, "Intersect");
                    });
                if st.ui.tool == Tool::Wand {
                    let mut t = st.ui.fill_tolerance as i32;
                    ui.add_sized([120.0, 24.0], egui::Slider::new(&mut t, 0..=255).text("Tolerance"));
                    st.ui.fill_tolerance = t as u8;
                }
            }
            Tool::Line | Tool::Rect | Tool::Ellipse => {
                ui.checkbox(&mut st.ui.shape_fill, "Fill");
            }
            _ => {}
        }
        if st.doc.selection.is_some() {
            if text_btn(ui, "Deselect", 76.0, 28.0, false).clicked() {
                run(st, "draw_select", json!({"action": "none"}));
            }
            if text_btn(ui, "Cut to layer", 96.0, 28.0, false).clicked() {
                run(st, "draw_edit", json!({"action": "cut_to_layer"}));
            }
            if text_btn(ui, "Invert", 60.0, 28.0, false).clicked() {
                run(st, "draw_select", json!({"action": "invert"}));
            }
            if text_btn(ui, "Fill", 50.0, 28.0, false).clicked() {
                run(st, "draw_fill", json!({"mode": "all"}));
            }
        }
    });
}

// ── Right panel ──────────────────────────────────────────────────────────────

fn right_panel(st: &mut Studio, ui: &mut egui::Ui) {
    ui.horizontal(|ui| {
        for (p, label) in [(Panel::Layers, "Layers"), (Panel::Color, "Color"), (Panel::Brush, "Brush")] {
            if text_btn(ui, label, 78.0, 28.0, st.ui.panel == p).clicked() {
                st.ui.panel = p;
            }
        }
    });
    ui.add_space(6.0);
    egui::ScrollArea::vertical().id_salt("dr_panel_scroll").auto_shrink([false, false]).show(ui, |ui| match st.ui.panel {
        Panel::Layers => layers_panel(st, ui),
        Panel::Color => color_panel(st, ui),
        Panel::Brush => brush_panel(st, ui),
    });
}

/// The frame the timeline is on, fitted into the middle of the screen.
fn animation_view(st: &mut Studio, ui: &mut egui::Ui) {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    let frames = st.doc.anim.frames;
    let now = ctx.input(|i| i.time);
    if st.ui.anim_playing {
        let step = 1.0 / st.doc.anim.fps as f64;
        if now >= st.ui.anim_next {
            st.ui.anim_frame = (st.ui.anim_frame + 1) % frames;
            st.ui.anim_next = now + step;
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(step));
    }
    st.ui.anim_frame = st.ui.anim_frame.min(frames - 1);
    let key = (st.doc_epoch, st.doc.version - st.doc.anim.rev);
    if st.ui.anim_cache.as_ref().map(|c| c.0) != Some(key) {
        st.ui.anim_cache = Some((key, Renderer::new(&st.doc, 640)));
    }
    let shown = (key.0, st.doc.version, st.ui.anim_frame);
    let Some((_, renderer)) = &st.ui.anim_cache else { return };
    if st.ui.anim_shown != Some(shown) {
        let image = egui::ColorImage::from_rgba_premultiplied([renderer.w, renderer.h], &renderer.frame(&st.doc, st.ui.anim_frame));
        st.ui.anim_tex = Some(ctx.load_texture("dr_anim", image, egui::TextureOptions::LINEAR));
        st.ui.anim_shown = Some(shown);
    }
    if let Some(tex) = &st.ui.anim_tex {
        let size = tex.size_vec2();
        let k = (rect.width() / size.x).min(rect.height() / size.y) * 0.95;
        let at = Rect::from_center_size(rect.center(), size * k);
        ui.painter().image(tex.id(), at, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
        if st.ui.anim_warp && !st.ui.anim_camera && !st.ui.anim_playing {
            warp_handles(st, ui, &resp, at);
        }
    }
}

/// Sixteen dots over the active layer; dragging one bends it on this frame.
fn warp_handles(st: &mut Studio, ui: &egui::Ui, resp: &egui::Response, at: Rect) {
    let Some((_, renderer)) = &st.ui.anim_cache else { return };
    let (active, frame) = (st.doc.active, st.ui.anim_frame);
    let (points, matrix) = renderer.handles(&st.doc, active, frame);
    // Canvas pixels to screen points (the camera is not applied to the dots).
    let scale = at.width() / st.doc.w as f32;
    let screen: Vec<Pos2> = points.iter().map(|p| at.min + Vec2::new(p.0, p.1) * scale).collect();
    if resp.drag_started() {
        let near = resp.interact_pointer_pos().map(|p| p - resp.drag_delta());
        st.ui.anim_drag = near.and_then(|p| {
            (0..screen.len()).filter(|&i| screen[i].distance(p) < 36.0).min_by(|&a, &b| screen[a].distance(p).total_cmp(&screen[b].distance(p)))
        });
    }
    if let Some(k) = st.ui.anim_drag.filter(|_| resp.dragged()) {
        let d = resp.drag_delta() / scale;
        if let (Some(inv), Some(l)) = (matrix.inverse(), st.doc.layers.get(active)) {
            let old = st.doc.anim.warp(l.id, frame)[k];
            let (dx, dy) = (inv.a * d.x + inv.c * d.y, inv.b * d.x + inv.d * d.y);
            if (dx, dy) != (0.0, 0.0) {
                run(st, "draw_anim", json!({"action": "warp", "layer": active, "frame": frame, "points": [{"col": k % GRID, "row": k / GRID, "dx": old.0 + dx, "dy": old.1 + dy}]}));
            }
        }
    }
    if resp.drag_stopped() {
        st.ui.anim_drag = None;
    }
    for (i, p) in screen.iter().enumerate() {
        let color = if st.ui.anim_drag == Some(i) { Color32::WHITE } else { theme::accent() };
        ui.painter().circle(*p, 7.0, color, Stroke::new(1.5, Color32::BLACK));
    }
}

/// Playback, the key strip of the active layer, and its pose on this frame.
/// Changing a value sets a key.
fn timeline_panel(st: &mut Studio, ui: &mut egui::Ui) {
    let (mut frames, mut fps) = (st.doc.anim.frames, st.doc.anim.fps);
    let active = st.doc.active.min(st.doc.layers.len() - 1);
    let camera = st.ui.anim_camera;
    let id = if camera { CAMERA } else { st.doc.layers[active].id };
    let name = if camera { "Camera".to_string() } else { format!("{}. {}", active + 1, st.doc.layers[active].name) };
    let target = if camera { json!("camera") } else { json!(active) };
    ui.horizontal_wrapped(|ui| {
        if ui.button(if st.ui.anim_playing { "Pause" } else { "Play" }).clicked() {
            st.ui.anim_playing = !st.ui.anim_playing;
        }
        ui.label(format!("Frame {} / {}", st.ui.anim_frame + 1, frames));
        ui.add(egui::DragValue::new(&mut frames).range(1..=MAX_FRAMES).suffix(" frames"));
        ui.add(egui::DragValue::new(&mut fps).range(1..=50).suffix(" fps"));
        if ui.button("Export PNG frames").clicked() {
            if let Some(v) = run(st, "draw_anim", json!({"action": "export_frames"})) {
                st.ui.say(format!("Saved {} frames in {}", v["frames"], v["folder"].as_str().unwrap_or("")));
            }
        }
        for (label, format) in [("Export GIF", "gif"), ("Export MP4", "mp4")] {
            if ui.button(label).clicked() {
                if let Some(v) = run(st, "draw_anim", json!({"action": "export", "format": format})) {
                    st.ui.say(format!("Exported {}", v["shared_path"].as_str().or(v["path"].as_str()).unwrap_or("")));
                }
            }
        }
    });
    if (frames, fps) != (st.doc.anim.frames, st.doc.anim.fps) {
        run(st, "draw_anim", json!({"action": "settings", "frames": frames, "fps": fps}));
    }

    // Key strip: tap or drag to move in time; squares are keys.
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 28.0), Sense::click_and_drag());
    let step = r.width() / frames as f32;
    if let Some(p) = resp.interact_pointer_pos() {
        st.ui.anim_frame = (((p.x - r.min.x) / step).max(0.0) as u32).min(frames - 1);
        st.ui.anim_playing = false;
    }
    let painter = ui.painter();
    painter.rect_filled(r, CornerRadius::same(6), theme::panel_alt());
    let x = |f: u32| r.min.x + (f as f32 + 0.5) * step;
    painter.rect_filled(Rect::from_center_size(Pos2::new(x(st.ui.anim_frame), r.center().y), Vec2::new(step.max(3.0), r.height())), CornerRadius::same(3), theme::select_bg());
    if let Some(t) = st.doc.anim.tracks.get(&id) {
        for f in t.keys.keys().filter(|f| **f < frames) {
            painter.rect_filled(Rect::from_center_size(Pos2::new(x(*f), r.center().y), Vec2::splat(9.0)), CornerRadius::same(2), theme::accent());
        }
    }

    let frame = st.ui.anim_frame;
    let old = st.doc.anim.pose(id, frame);
    let mut p = old;
    let mut parent = st.doc.anim.tracks.get(&id).and_then(|t| t.parent).and_then(|i| st.doc.layer_index(i));
    let old_parent = parent;
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut st.ui.anim_camera, "Camera");
        ui.add_enabled(!camera, egui::Checkbox::new(&mut st.ui.anim_warp, "Warp"));
        if st.ui.anim_warp && !camera && ui.button("Delete warp").clicked() {
            run(st, "draw_anim", json!({"action": "delete_warp", "layer": active, "frame": frame}));
        }
        ui.label(egui::RichText::new(&name).strong());
        ui.add(egui::DragValue::new(&mut p.bend).prefix("Bend "));
        ui.add(egui::DragValue::new(&mut p.x).prefix("X "));
        ui.add(egui::DragValue::new(&mut p.y).prefix("Y "));
        ui.add(egui::DragValue::new(&mut p.rotate).prefix("Turn "));
        ui.add(egui::DragValue::new(&mut p.scale_x).speed(0.01).prefix("W "));
        ui.add(egui::DragValue::new(&mut p.scale_y).speed(0.01).prefix("H "));
        ui.add(egui::DragValue::new(&mut p.opacity).speed(0.01).range(0.0..=1.0).prefix("Opacity "));
        egui::ComboBox::from_id_salt("dr_ease").selected_text(p.ease.name()).show_ui(ui, |ui| {
            for e in Ease::ALL {
                ui.selectable_value(&mut p.ease, e, e.name());
            }
        });
        ui.add_enabled_ui(!camera, |ui| egui::ComboBox::from_id_salt("dr_parent").selected_text(parent.map_or("Follows: none".to_string(), |i| format!("Follows: {}", i + 1))).show_ui(ui, |ui| {
            ui.selectable_value(&mut parent, None, "none");
            for (i, l) in st.doc.layers.iter().enumerate().filter(|(i, _)| *i != active) {
                ui.selectable_value(&mut parent, Some(i), format!("{}. {}", i + 1, l.name));
            }
        }));
        let add = ui.button("Add key").clicked();
        if add || p != old {
            run(st, "draw_anim", json!({"action": "key", "layer": target, "frame": frame, "x": p.x, "y": p.y, "rotate": p.rotate, "bend": p.bend, "scale_x": p.scale_x, "scale_y": p.scale_y, "opacity": p.opacity, "ease": p.ease.name()}));
        }
        let has = st.doc.anim.tracks.get(&id).is_some_and(|t| t.keys.contains_key(&frame));
        if ui.add_enabled(has, egui::Button::new("Delete key")).clicked() {
            run(st, "draw_anim", json!({"action": "delete_key", "layer": target, "frame": frame}));
        }
    });
    if parent != old_parent {
        run(st, "draw_anim", json!({"action": "parent", "layer": active, "parent": parent}));
    }
    ui.horizontal_wrapped(|ui| {
        ui.label("Effect here:");
        for kind in FxKind::ALL {
            if ui.button(kind.name()).clicked() {
                run(st, "draw_anim", json!({"action": "effect", "type": kind.name(), "start": frame, "end": frame + 5}));
            }
        }
        let here = st.doc.anim.effects.iter().position(|e| (e.start..=e.end).contains(&frame));
        if ui.add_enabled(here.is_some(), egui::Button::new("Remove effect")).clicked() {
            run(st, "draw_anim", json!({"action": "delete_effect", "number": here.unwrap_or(0) + 1}));
        }
        ui.add(egui::TextEdit::singleline(&mut st.ui.anim_text).hint_text("Words").desired_width(140.0));
        ui.checkbox(&mut st.ui.anim_color_red, "Red");
        if ui.button("Add text layer").clicked() && !st.ui.anim_text.trim().is_empty() {
            let color = if st.ui.anim_color_red { "#e01414" } else { "#ffffff" };
            run(st, "draw_anim", json!({"action": "text", "text": st.ui.anim_text, "color": color}));
        }
    });
}

/// The picture at the replay position, fitted into the middle of the screen.
fn replay_view(st: &mut Studio, ui: &mut egui::Ui) {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click());
    let ctx = ui.ctx().clone();
    let total = st.replay.steps();
    // A tap on the picture plays or pauses.
    if resp.clicked() {
        toggle_replay(st);
    }
    let now = ctx.input(|i| i.time);
    if st.ui.replay_playing && now >= st.ui.replay_next {
        // At 1x a whole drawing takes about 30 seconds.
        let jump = (total / 600).max(1) * st.ui.replay_speed as usize;
        st.ui.replay_at = (st.ui.replay_at + jump).min(total);
        st.ui.replay_playing = st.ui.replay_at < total;
        st.ui.replay_next = now + 0.05;
    }
    st.ui.replay_at = st.ui.replay_at.min(total);
    let shown = (st.ui.replay_at, total, st.doc.version);
    if st.ui.replay_shown != Some(shown) && st.replay.w > 0 {
        let image = egui::ColorImage::from_rgba_premultiplied([st.replay.w, st.replay.h], &st.replay.frame(st.ui.replay_at));
        st.ui.replay_tex = Some(ctx.load_texture("dr_replay", image, egui::TextureOptions::LINEAR));
        st.ui.replay_shown = Some(shown);
    }
    if let Some(tex) = &st.ui.replay_tex {
        let size = tex.size_vec2();
        let k = (rect.width() / size.x).min(rect.height() / size.y) * 0.94;
        let at = Rect::from_center_size(rect.center(), size * k);
        ui.painter().rect_filled(at.expand(6.0), CornerRadius::same(8), Color32::from_gray(18));
        ui.painter().image(tex.id(), at, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    if st.ui.replay_playing {
        ctx.request_repaint_after(std::time::Duration::from_millis(50));
    }
}

fn toggle_replay(st: &mut Studio) {
    st.ui.replay_playing = !st.ui.replay_playing;
    if st.ui.replay_playing && st.ui.replay_at >= st.replay.steps() {
        st.ui.replay_at = 0;
    }
}

/// Progress bar, playback speed and saving.
fn replay_bar(st: &mut Studio, ui: &mut egui::Ui) {
    let total = st.replay.steps();
    let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 22.0), Sense::click_and_drag());
    if let Some(p) = resp.interact_pointer_pos() {
        st.ui.replay_at = (((p.x - r.min.x) / r.width()).clamp(0.0, 1.0) * total as f32).round() as usize;
        st.ui.replay_playing = false;
    }
    let done = if total == 0 { 0.0 } else { st.ui.replay_at.min(total) as f32 / total as f32 };
    let track = Rect::from_center_size(r.center(), Vec2::new(r.width(), 6.0));
    ui.painter().rect_filled(track, CornerRadius::same(3), theme::panel_alt());
    ui.painter().rect_filled(Rect::from_min_size(track.min, Vec2::new(track.width() * done, 6.0)), CornerRadius::same(3), theme::accent());
    ui.painter().circle_filled(Pos2::new(track.min.x + track.width() * done, r.center().y), 9.0, Color32::WHITE);
    ui.horizontal_wrapped(|ui| {
        if ui.button(if st.ui.replay_playing { "Pause" } else { "Play" }).clicked() {
            toggle_replay(st);
        }
        if ui.button("Restart").clicked() {
            st.ui.replay_at = 0;
            st.ui.replay_playing = true;
        }
        for speed in [1, 2, 4, 8] {
            ui.selectable_value(&mut st.ui.replay_speed, speed, format!("{speed}x"));
        }
        ui.label(format!("{}%  ({} / {total} steps)", (done * 100.0).round(), st.ui.replay_at.min(total)));
        for (label, format) in [("Save MP4", "mp4"), ("Save GIF", "gif")] {
            if ui.add_enabled(total > 0, egui::Button::new(label)).clicked() {
                if let Some(v) = run(st, "draw_anim", json!({"action": "export_replay", "format": format})) {
                    st.ui.say(format!("Saved {}", v["shared_path"].as_str().or(v["path"].as_str()).unwrap_or("")));
                }
            }
        }
        if ui.button("Close").clicked() {
            st.ui.replay_open = false;
            st.ui.replay_playing = false;
        }
    });
    if total == 0 {
        ui.label("Draw something first; every stroke after opening the canvas is recorded.");
    }
    if st.replay.trimmed > 0 {
        ui.label(format!("The first {} steps are merged into the start picture.", st.replay.trimmed));
    }
}

fn layers_panel(st: &mut Studio, ui: &mut egui::Ui) {
    ui.label(egui::RichText::new(format!("Layers: {} total, active #{}", st.doc.layers.len(), st.doc.active + 1)).size(13.0).color(theme::text_dim()));
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let active = st.doc.active;
        if icon_btn(ui, "plus", 32.0, false, "New layer").clicked() {
            run(st, "draw_layer", json!({"action": "add"}));
        }
        if icon_btn(ui, "copy", 32.0, false, "Duplicate").clicked() {
            run(st, "draw_layer", json!({"action": "duplicate"}));
        }
        if icon_btn(ui, "arrow-up", 32.0, false, "Move up").clicked() && active + 1 < st.doc.layers.len() {
            run(st, "draw_layer", json!({"action": "move", "to": active + 1}));
        }
        if icon_btn(ui, "arrow-down", 32.0, false, "Move down").clicked() && active > 0 {
            run(st, "draw_layer", json!({"action": "move", "to": active - 1}));
        }
        if icon_btn(ui, "layers-subtract", 32.0, false, "Merge down").clicked() {
            run(st, "draw_layer", json!({"action": "merge_down"}));
        }
        if icon_btn(ui, "trash", 32.0, false, "Delete layer").clicked() {
            run(st, "draw_layer", json!({"action": "delete"}));
        }
    });
    ui.add_space(6.0);
    let n = st.doc.layers.len();
    let mut action: Option<(usize, bool)> = None; // (index, toggle visibility) or select
    for i in (0..n).rev() {
        let l = &st.doc.layers[i];
        let (r, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), Sense::click());
        let eye = Rect::from_min_size(r.min, Vec2::new(38.0, 38.0));
        let eye_resp = ui.interact(eye, egui::Id::new(("dr_eye", l.id)), Sense::click());
        let p = ui.painter();
        let selected = i == st.doc.active;
        p.rect_filled(r, CornerRadius::same(8), if selected { theme::select_bg() } else if resp.hovered() { theme::hover_bg() } else { theme::panel_alt() });
        if selected {
            p.rect_stroke(r, CornerRadius::same(8), Stroke::new(1.5, theme::accent()), StrokeKind::Inside);
        }
        ti::paint(p, Rect::from_center_size(eye.center(), Vec2::splat(20.0)), if l.visible { "eye" } else { "eye-off" }, if l.visible { theme::text() } else { theme::text_dim() });
        p.text(Pos2::new(r.min.x + 42.0, r.center().y), Align2::LEFT_CENTER, format!("{}. {}", i + 1, l.name), FontId::proportional(14.0), if l.visible { theme::text() } else { theme::text_dim() });
        let mut flags = String::new();
        if l.locked {
            flags.push('L');
        }
        if l.alpha_lock {
            flags.push('A');
        }
        if l.clip {
            flags.push('C');
        }
        if !flags.is_empty() {
            p.text(Pos2::new(r.max.x - 8.0, r.center().y), Align2::RIGHT_CENTER, flags, FontId::proportional(11.5), theme::accent());
        }
        if eye_resp.clicked() {
            action = Some((i, true));
        } else if resp.clicked() {
            action = Some((i, false));
        }
        ui.add_space(2.0);
    }
    if let Some((i, vis)) = action {
        if vis {
            let v = !st.doc.layers[i].visible;
            run(st, "draw_layer", json!({"action": "set", "layer": i, "visible": v}));
        } else {
            st.doc.active = i;
        }
    }
    ui.add_space(8.0);
    let i = st.doc.active.min(n - 1);
    let mut op = st.doc.layers[i].opacity;
    let r = ui.add(egui::Slider::new(&mut op, 0.0..=1.0).text("Opacity"));
    if r.drag_started() {
        st.doc.begin_group();
        st.ui.opacity_drag = true;
    }
    if r.changed() {
        let _ = st.doc.set_layer_props(i, |p| p.opacity = op);
    }
    if (r.drag_stopped() || !r.dragged()) && st.ui.opacity_drag {
        st.doc.end_group();
        st.ui.opacity_drag = false;
    }
    let cur = st.doc.layers[i].blend;
    egui::ComboBox::from_id_salt("dr_blend").selected_text(cur.name().replace('_', " ")).width(ui.available_width() - 8.0).show_ui(ui, |ui| {
        for b in super::blend::Blend::ALL {
            if ui.selectable_label(b == cur, b.name().replace('_', " ")).clicked() {
                let _ = st.doc.set_layer_props(i, |p| p.blend = b);
            }
        }
    });
    let (mut locked, mut alock, mut clip) = (st.doc.layers[i].locked, st.doc.layers[i].alpha_lock, st.doc.layers[i].clip);
    let mut changed = false;
    changed |= ui.checkbox(&mut locked, "Lock layer").changed();
    changed |= ui.checkbox(&mut alock, "Lock transparency").changed();
    changed |= ui.checkbox(&mut clip, "Clip to layer below").changed();
    if changed {
        let _ = st.doc.set_layer_props(i, |p| {
            p.locked = locked;
            p.alpha_lock = alock;
            p.clip = clip;
        });
    }
}

fn color_panel(st: &mut Studio, ui: &mut egui::Ui) {
    let mut c = Color32::from_rgb(st.color.r, st.color.g, st.color.b);
    if egui::color_picker::color_picker_color32(ui, &mut c, egui::color_picker::Alpha::Opaque) {
        st.color = Rgba::new(c.r(), c.g(), c.b(), st.color.a);
    }
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        if st.ui.hex.is_empty() {
            st.ui.hex = st.color.to_hex();
        }
        let resp = ui.add(egui::TextEdit::singleline(&mut st.ui.hex).desired_width(96.0));
        if resp.lost_focus() {
            if let Some(c) = Rgba::from_hex(&st.ui.hex) {
                st.color = c;
            }
            st.ui.hex = st.color.to_hex();
        } else if !resp.has_focus() {
            st.ui.hex = st.color.to_hex();
        }
        if text_btn(ui, "Add swatch", 90.0, 26.0, false).clicked() {
            let c = st.color;
            st.add_swatch(c);
        }
    });
    let mut a = st.color.a as i32;
    if ui.add(egui::Slider::new(&mut a, 0..=255).text("Alpha")).changed() {
        st.color.a = a as u8;
    }
    ui.add_space(6.0);
    let swatches = st.palette.clone();
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(5.0);
        for s in swatches {
            let (r, resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            let p = ui.painter();
            p.rect_filled(r, CornerRadius::same(6), c32(s));
            p.rect_stroke(r, CornerRadius::same(6), Stroke::new(if s == st.color { 2.0 } else { 1.0 }, if s == st.color { theme::accent() } else { theme::divider() }), StrokeKind::Inside);
            if resp.clicked() {
                st.color = s;
            }
        }
    });
}

fn brush_panel(st: &mut Studio, ui: &mut egui::Ui) {
    let presets = brush::presets();
    egui::ScrollArea::vertical().id_salt("dr_presets").max_height(190.0).show(ui, |ui| {
        for b in &presets {
            let sel = st.brush.name == b.name;
            if ui.selectable_label(sel, format!("{}  ·  {}", b.name, b.kind.name())).clicked() {
                cancel_stroke(st);
                st.ui.slots[kind_slot(st.brush.kind)] = Some(st.brush.clone());
                st.brush = b.clone();
                st.ui.tool = tool_for(b.kind);
            }
        }
    });
    if !st.custom.is_empty() {
        ui.label(egui::RichText::new("My brushes").small().color(theme::text_dim()));
        for b in st.custom.clone() {
            ui.horizontal(|ui| {
                if ui.selectable_label(st.brush.name == b.name, &b.name).clicked() {
                    cancel_stroke(st);
                    st.ui.tool = tool_for(b.kind);
                    st.brush = b.clone();
                }
                if ui.small_button("x").on_hover_text("Delete this saved brush").clicked() {
                    run(st, "draw_brush", json!({"action": "delete", "name": b.name}));
                }
            });
        }
    }
    ui.horizontal(|ui| {
        ui.add(egui::TextEdit::singleline(&mut st.ui.brush_name).hint_text("Brush name").desired_width(110.0));
        if ui.button("Save brush").clicked() {
            let name = st.ui.brush_name.trim().to_string();
            if run(st, "draw_brush", json!({"action": "save", "name": name})).is_some() {
                st.brush.name = name;
                st.ui.brush_name.clear();
            }
        }
    });
    ui.add_space(6.0);
    let b = &mut st.brush;
    ui.add(egui::Slider::new(&mut b.size, 0.5..=300.0).logarithmic(true).text("Size"));
    ui.add(egui::Slider::new(&mut b.opacity, 0.0..=1.0).text("Opacity"));
    ui.add(egui::Slider::new(&mut b.flow, 0.0..=1.0).text("Flow"));
    ui.add(egui::Slider::new(&mut b.hardness, 0.0..=1.0).text("Hardness"));
    ui.add(egui::Slider::new(&mut b.spacing, 0.01..=2.0).logarithmic(true).text("Spacing"));
    ui.add(egui::Slider::new(&mut b.stabilization, 0.0..=1.0).text("Stabilizer"));
    ui.add(egui::Slider::new(&mut b.pressure_size, 0.0..=1.0).text("Pressure: size"));
    ui.add(egui::Slider::new(&mut b.pressure_opacity, 0.0..=1.0).text("Pressure: opacity"));
    ui.add(egui::Slider::new(&mut b.taper_start, 0.0..=1.0).text("Taper start"));
    ui.add(egui::Slider::new(&mut b.taper_end, 0.0..=1.0).text("Taper end"));
    ui.add(egui::Slider::new(&mut b.grain, 0.0..=1.0).text("Grain"));
    ui.add(egui::Slider::new(&mut b.mix, 0.0..=1.0).text("Color mixing"));
    ui.add(egui::Slider::new(&mut b.scatter, 0.0..=5.0).text("Scatter"));
    ui.add(egui::Slider::new(&mut b.roundness, 0.05..=1.0).text("Roundness"));
    ui.add(egui::Slider::new(&mut b.angle, -180.0..=180.0).text("Angle"));
    ui.checkbox(&mut b.angle_follow, "Tip follows stroke direction");
    ui.add_space(6.0);
    let sym = st.doc.symmetry;
    egui::ComboBox::from_id_salt("dr_sym").selected_text(format!("Symmetry: {}", sym.name())).show_ui(ui, |ui| {
        for (label, s) in [("none", Symmetry::None), ("horizontal", Symmetry::Horizontal), ("vertical", Symmetry::Vertical), ("both", Symmetry::Both), ("radial 6", Symmetry::Radial(6)), ("radial 8", Symmetry::Radial(8))] {
            if ui.selectable_label(sym == s, label).clicked() {
                st.doc.symmetry = s;
            }
        }
    });
}

// ── The canvas ───────────────────────────────────────────────────────────────

fn fit_view(st: &mut Studio, rect: Rect) {
    let (w, h) = (st.doc.w as f32, st.doc.h as f32);
    let z = ((rect.width() - 24.0) / w).min((rect.height() - 24.0) / h).clamp(0.02, 64.0);
    st.ui.zoom = z;
    st.ui.pan = Vec2::new((rect.width() - w * z) / 2.0, (rect.height() - h * z) / 2.0);
}

fn zoom_about(st: &mut Studio, rect: Rect, focus: Pos2, factor: f32) {
    let old = st.ui.zoom;
    let new = (old * factor).clamp(0.02, 64.0);
    // Keep the canvas point under `focus` fixed.
    let origin = rect.min + st.ui.pan;
    let cx = (focus.x - origin.x) / old;
    let cy = (focus.y - origin.y) / old;
    st.ui.zoom = new;
    st.ui.pan = Vec2::new(focus.x - rect.min.x - cx * new, focus.y - rect.min.y - cy * new);
}

fn update_texture(st: &mut Studio, ctx: &egui::Context) {
    let (w, h) = (st.doc.w, st.doc.h);
    let dirty = st.doc.take_dirty();
    let need_full = st.ui.tex.is_none() || st.ui.tex_size != [w, h];
    if !need_full && dirty.is_empty() {
        return;
    }
    let rect = if need_full { IRect::new(0, 0, w as i32, h as i32) } else { dirty.clamp_to(w, h) };
    if rect.is_empty() {
        return;
    }
    let mut px = vec![0u8; rect.width() * rect.height() * 4];
    st.doc.composite_into(rect, &mut px, &CompositeOpts { paper: true, only_layer: None });
    let img = egui::ColorImage::from_rgba_premultiplied([rect.width(), rect.height()], &px);
    let opts = if st.ui.zoom >= 2.0 { egui::TextureOptions::NEAREST } else { egui::TextureOptions::LINEAR };
    match (&mut st.ui.tex, need_full) {
        (Some(t), false) => t.set_partial([rect.x0 as usize, rect.y0 as usize], img, opts),
        (Some(t), true) => t.set(img, opts),
        (None, _) => st.ui.tex = Some(ctx.load_texture("drawing-canvas", img, opts)),
    }
    st.ui.tex_size = [w, h];
    ctx.request_repaint();
}

/// The reference, drawn once at up to 1024 px over the area of the canvas it covers.
fn update_reference_texture(st: &mut Studio, ctx: &egui::Context) {
    if !st.ui.ref_overlay || st.reference.is_none() {
        st.ui.ref_tex = None;
        st.ui.ref_tex_epoch = u64::MAX;
        return;
    }
    if st.ui.ref_tex.is_some() && st.ui.ref_tex_epoch == st.ref_epoch && st.ui.ref_tex_size == [st.doc.w, st.doc.h] {
        return;
    }
    let Some(r) = st.reference.as_ref() else { return };
    let fit = r.fit_rect(st.doc.w, st.doc.h);
    if fit.is_empty() {
        return;
    }
    let k = (1024.0 / fit.width().max(fit.height()) as f32).min(1.0);
    let (ow, oh) = (((fit.width() as f32 * k).round() as usize).max(1), ((fit.height() as f32 * k).round() as usize).max(1));
    let px = r.render(st.doc.w, st.doc.h, fit, ow, oh);
    let img = egui::ColorImage::from_rgba_unmultiplied([ow, oh], &px);
    st.ui.ref_tex = Some(ctx.load_texture("drawing-reference", img, egui::TextureOptions::LINEAR));
    st.ui.ref_tex_epoch = st.ref_epoch;
    st.ui.ref_tex_size = [st.doc.w, st.doc.h];
}

fn update_selection_texture(st: &mut Studio, ctx: &egui::Context) {
    let Some(sel) = &st.doc.selection else {
        st.ui.sel_tex = None;
        return;
    };
    if st.ui.sel_tex.is_some() && st.ui.sel_version == st.doc.version {
        return;
    }
    let (w, h) = (st.doc.w, st.doc.h);
    let mut px = vec![0u8; w * h * 4];
    let at = |x: i32, y: i32| -> u8 {
        if x < 0 || y < 0 || x >= w as i32 || y >= h as i32 {
            0
        } else {
            sel.mask[y as usize * w + x as usize]
        }
    };
    for y in 0..h as i32 {
        for x in 0..w as i32 {
            let m = at(x, y);
            if m == 0 {
                continue;
            }
            let edge = m > 127 && (at(x - 1, y) <= 127 || at(x + 1, y) <= 127 || at(x, y - 1) <= 127 || at(x, y + 1) <= 127);
            let i = (y as usize * w + x as usize) * 4;
            if edge {
                let on = ((x + y) / 4) % 2 == 0;
                let v = if on { 255 } else { 0 };
                px[i..i + 4].copy_from_slice(&[v, v, v, 255]);
            } else {
                let a = (m as u32 * 50 / 255) as u8;
                px[i..i + 4].copy_from_slice(&[(40 * a as u32 / 255) as u8, (120 * a as u32 / 255) as u8, (255 * a as u32 / 255) as u8, a]);
            }
        }
    }
    let img = egui::ColorImage::from_rgba_premultiplied([w, h], &px);
    st.ui.sel_tex = Some(ctx.load_texture("drawing-selection", img, egui::TextureOptions::NEAREST));
    st.ui.sel_version = st.doc.version;
}

struct FrameInput {
    pressed: bool,
    down: bool,
    released: bool,
    pos: Option<Pos2>,
    moves: Vec<Pos2>,
    pointer_delta: Vec2,
}

fn read_input(ctx: &egui::Context, pressure: &mut f32) -> (FrameInput, bool, Vec2, f32, Vec2, Option<Pos2>) {
    ctx.input(|i| {
        let mut moves = Vec::new();
        for e in &i.events {
            match e {
                egui::Event::PointerMoved(p) => moves.push(*p),
                egui::Event::Touch { force, phase, .. } => {
                    match phase {
                        egui::TouchPhase::End | egui::TouchPhase::Cancel => *pressure = 1.0,
                        _ => {
                            if let Some(f) = force {
                                *pressure = (*f).clamp(0.02, 1.0);
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        let fi = FrameInput {
            pressed: i.pointer.primary_pressed(),
            down: i.pointer.primary_down(),
            released: i.pointer.primary_released(),
            pos: i.pointer.interact_pos(),
            moves,
            pointer_delta: i.pointer.delta(),
        };
        let mt = i.multi_touch();
        let (multi, mt_pan) = match &mt {
            Some(m) => (true, m.translation_delta),
            None => (false, Vec2::ZERO),
        };
        (fi, multi, mt_pan, i.zoom_delta(), i.smooth_scroll_delta, i.pointer.hover_pos())
    })
}

fn canvas_view(st: &mut Studio, ui: &mut egui::Ui) {
    let rect = ui.available_rect_before_wrap();
    let resp = ui.allocate_rect(rect, Sense::click_and_drag());
    let ctx = ui.ctx().clone();
    if st.ui.zoom <= 0.0 {
        fit_view(st, rect);
    }
    let mut pressure = st.ui.pressure;
    let (input, multi, mt_pan, zoom_delta, scroll, hover) = read_input(&ctx, &mut pressure);
    st.ui.pressure = pressure;

    // ── view gestures
    if multi {
        cancel_stroke(st);
        st.ui.pan += mt_pan;
    }
    if (zoom_delta - 1.0).abs() > 1e-4 && resp.hovered() {
        zoom_about(st, rect, hover.unwrap_or(rect.center()), zoom_delta);
    } else if scroll.y.abs() > 0.1 && resp.hovered() && !multi {
        zoom_about(st, rect, hover.unwrap_or(rect.center()), (scroll.y / 300.0).exp());
    }
    if resp.dragged_by(egui::PointerButton::Middle) || resp.dragged_by(egui::PointerButton::Secondary) {
        st.ui.pan += resp.drag_delta();
    }

    let origin = rect.min + st.ui.pan;
    let zoom = st.ui.zoom;
    let to_canvas = |p: Pos2| ((p.x - origin.x) / zoom, (p.y - origin.y) / zoom);

    // ── tools
    if !multi {
        if input.pressed && input.pos.is_some_and(|p| rect.contains(p)) && resp.hovered() {
            st.ui.press = true;
            if let Some(p) = input.pos {
                press_start(st, to_canvas(p));
            }
        }
        if st.ui.press {
            let mut pts = input.moves.clone();
            if let Some(p) = input.pos {
                if pts.last() != Some(&p) {
                    pts.push(p);
                }
            }
            if st.ui.tool == Tool::Hand {
                st.ui.pan += input.pointer_delta;
            } else if input.down || !pts.is_empty() {
                for p in pts {
                    press_move(st, to_canvas(p));
                }
            }
            if input.released || !input.down && !input.pressed {
                if let Some(p) = input.pos {
                    press_move(st, to_canvas(p));
                }
                press_end(st);
            }
        }
    }

    // ── paint
    update_texture(st, &ctx);
    update_selection_texture(st, &ctx);
    update_reference_texture(st, &ctx);
    let origin = rect.min + st.ui.pan;
    let zoom = st.ui.zoom;
    let (cw, ch) = (st.doc.w as f32, st.doc.h as f32);
    let img_rect = Rect::from_min_size(origin, Vec2::new(cw * zoom, ch * zoom));
    let painter = ui.painter_at(rect);
    if st.doc.paper.is_none() {
        painter.rect_filled(img_rect, CornerRadius::same(0), Color32::from_gray(225));
        let tile = 12.0;
        let vis = img_rect.intersect(rect);
        let (x0, y0) = (((vis.min.x - img_rect.min.x) / tile).floor() as i32, ((vis.min.y - img_rect.min.y) / tile).floor() as i32);
        let (x1, y1) = (((vis.max.x - img_rect.min.x) / tile).ceil() as i32, ((vis.max.y - img_rect.min.y) / tile).ceil() as i32);
        for ty in y0..y1 {
            for tx in x0..x1 {
                if (tx + ty) % 2 != 0 {
                    let r = Rect::from_min_size(img_rect.min + Vec2::new(tx as f32 * tile, ty as f32 * tile), Vec2::splat(tile)).intersect(img_rect);
                    painter.rect_filled(r, CornerRadius::same(0), Color32::from_gray(190));
                }
            }
        }
    }
    if let Some(t) = &st.ui.tex {
        painter.image(t.id(), img_rect, Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    if let (Some(t), Some(r)) = (&st.ui.ref_tex, st.reference.as_ref()) {
        let fit = r.fit_rect(st.doc.w, st.doc.h);
        let rr = Rect::from_min_max(origin + Vec2::new(fit.x0 as f32, fit.y0 as f32) * zoom, origin + Vec2::new(fit.x1 as f32, fit.y1 as f32) * zoom);
        painter.image(t.id(), rr, Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)), Color32::WHITE.gamma_multiply(st.ui.ref_opacity));
    }
    painter.rect_stroke(img_rect, CornerRadius::same(0), Stroke::new(1.0, Color32::from_gray(90)), StrokeKind::Outside);
    if let Some(t) = &st.ui.sel_tex {
        painter.image(t.id(), img_rect, Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)), Color32::WHITE);
    }
    draw_overlays(st, &painter, origin, zoom);
    if let Some(p) = hover {
        if rect.contains(p) && st.ui.tool.brush_kind().is_some() {
            let r = (st.brush.size * zoom / 2.0).max(1.5);
            painter.circle_stroke(p, r, Stroke::new(1.0, Color32::from_black_alpha(190)));
            painter.circle_stroke(p, r + 1.0, Stroke::new(1.0, Color32::from_white_alpha(150)));
        }
    }
    if let Some(msg) = st.ui.toast.clone() {
        let font = FontId::proportional(14.0);
        let w = painter.layout_no_wrap(msg.clone(), font.clone(), Color32::WHITE).size().x + 28.0;
        let r = Rect::from_center_size(Pos2::new(rect.center().x, rect.max.y - 30.0), Vec2::new(w.min(rect.width() - 20.0), 32.0));
        painter.rect_filled(r, CornerRadius::same(16), Color32::from_black_alpha(215));
        painter.text(r.center(), Align2::CENTER_CENTER, msg, font, Color32::WHITE);
    }
}

fn press_start(st: &mut Studio, p: (f32, f32)) {
    let tool = st.ui.tool;
    st.ui.from = Some(p);
    st.ui.now = Some(p);
    st.ui.lasso.clear();
    match tool {
        t if t.brush_kind().is_some() => {
            let stabilize = true;
            match StrokeSession::begin(&st.doc, &st.brush, st.color, true, stabilize) {
                Ok(mut s) => {
                    s.add(&mut st.doc, SPoint::new(p.0, p.1, st.ui.pressure));
                    st.ui.session = Some(s);
                }
                Err(e) => {
                    st.ui.say(e);
                    st.ui.press = false;
                }
            }
        }
        Tool::Fill => {
            let sample = if st.ui.fill_all_layers { "canvas" } else { "layer" };
            let tol = st.ui.fill_tolerance;
            run(st, "draw_fill", json!({"mode": "bucket", "x": p.0.floor() as i64, "y": p.1.floor() as i64, "tolerance": tol, "sample": sample}));
            st.ui.press = false;
        }
        Tool::Eyedropper => {
            run(st, "draw_color", json!({"action": "pick", "x": p.0.floor() as i64, "y": p.1.floor() as i64}));
        }
        Tool::Wand => {
            let mode = match st.ui.sel_mode {
                Mode::Replace => "replace",
                Mode::Add => "add",
                Mode::Subtract => "subtract",
                Mode::Intersect => "intersect",
            };
            let tol = st.ui.fill_tolerance;
            run(st, "draw_select", json!({"action": "wand", "x": p.0.floor() as i64, "y": p.1.floor() as i64, "tolerance": tol, "mode": mode}));
            st.ui.press = false;
        }
        Tool::Lasso => st.ui.lasso.push(p),
        _ => {}
    }
}

fn press_move(st: &mut Studio, p: (f32, f32)) {
    st.ui.now = Some(p);
    match st.ui.tool {
        t if t.brush_kind().is_some() => {
            let pr = st.ui.pressure;
            if let Some(mut s) = st.ui.session.take() {
                s.add(&mut st.doc, SPoint::new(p.0, p.1, pr));
                st.ui.session = Some(s);
            }
        }
        Tool::Eyedropper => {
            if p.0 >= 0.0 && p.1 >= 0.0 && p.0 < st.doc.w as f32 && p.1 < st.doc.h as f32 {
                run(st, "draw_color", json!({"action": "pick", "x": p.0.floor() as i64, "y": p.1.floor() as i64}));
            }
        }
        Tool::Lasso => {
            if st.ui.lasso.last().map_or(true, |l| (l.0 - p.0).abs() + (l.1 - p.1).abs() > 1.5) {
                st.ui.lasso.push(p);
            }
        }
        _ => {}
    }
}

fn press_end(st: &mut Studio) {
    let tool = st.ui.tool;
    let (from, now) = (st.ui.from.take(), st.ui.now.take());
    st.ui.press = false;
    if let Some(s) = st.ui.session.take() {
        s.finish(&mut st.doc);
        return;
    }
    let (Some(a), Some(b)) = (from, now) else { return };
    let (x0, y0, x1, y1) = (a.0.min(b.0), a.1.min(b.1), a.0.max(b.0), a.1.max(b.1));
    let moved = (b.0 - a.0).abs() + (b.1 - a.1).abs() >= 2.0;
    let mode = match st.ui.sel_mode {
        Mode::Replace => "replace",
        Mode::Add => "add",
        Mode::Subtract => "subtract",
        Mode::Intersect => "intersect",
    };
    match tool {
        Tool::SelectRect | Tool::SelectEllipse => {
            if moved {
                let action = if tool == Tool::SelectRect { "rect" } else { "ellipse" };
                run(st, "draw_select", json!({"action": action, "x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0, "mode": mode}));
            } else if st.ui.sel_mode == Mode::Replace {
                run(st, "draw_select", json!({"action": "none"}));
            }
        }
        Tool::Lasso => {
            let pts: Vec<J> = st.ui.lasso.iter().map(|p| json!([p.0, p.1])).collect();
            st.ui.lasso.clear();
            if pts.len() >= 3 {
                run(st, "draw_select", json!({"action": "polygon", "points": pts, "mode": mode}));
            }
        }
        Tool::Move => {
            let (dx, dy) = ((b.0 - a.0).round(), (b.1 - a.1).round());
            if dx != 0.0 || dy != 0.0 {
                run(st, "draw_transform", json!({"op": "move", "dx": dx, "dy": dy}));
            }
        }
        Tool::Line | Tool::Rect | Tool::Ellipse => {
            if !moved {
                return;
            }
            let fill = st.ui.shape_fill;
            let shape = match tool {
                Tool::Line => json!({"type": "line", "from": [a.0, a.1], "to": [b.0, b.1]}),
                Tool::Rect => json!({"type": "rect", "x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0}),
                _ => json!({"type": "ellipse", "x": x0, "y": y0, "width": x1 - x0, "height": y1 - y0}),
            };
            let mut shape = shape;
            if fill && tool != Tool::Line {
                shape["fill"] = json!(st.color.to_hex());
                shape["stroke"] = json!(false);
            }
            run(st, "draw_shape", json!({"shapes": [shape]}));
        }
        _ => {}
    }
}

/// Previews for drags that apply on release.
fn draw_overlays(st: &Studio, painter: &egui::Painter, origin: Pos2, zoom: f32) {
    let to_screen = |p: (f32, f32)| Pos2::new(origin.x + p.0 * zoom, origin.y + p.1 * zoom);
    let stroke = Stroke::new(1.5, Color32::from_rgb(255, 255, 255));
    let dark = Stroke::new(3.0, Color32::from_black_alpha(140));
    let (Some(a), Some(b)) = (st.ui.from, st.ui.now) else { return };
    if !st.ui.press {
        return;
    }
    let (sa, sb) = (to_screen(a), to_screen(b));
    let r = Rect::from_two_pos(sa, sb);
    match st.ui.tool {
        Tool::SelectRect | Tool::Rect => {
            painter.rect_stroke(r, CornerRadius::same(0), dark, StrokeKind::Middle);
            painter.rect_stroke(r, CornerRadius::same(0), stroke, StrokeKind::Middle);
        }
        Tool::SelectEllipse | Tool::Ellipse => {
            let (c, rx, ry) = (r.center(), r.width() / 2.0, r.height() / 2.0);
            let pts: Vec<Pos2> = (0..=64).map(|i| {
                let t = std::f32::consts::TAU * i as f32 / 64.0;
                Pos2::new(c.x + rx * t.cos(), c.y + ry * t.sin())
            }).collect();
            painter.add(egui::Shape::line(pts.clone(), dark));
            painter.add(egui::Shape::line(pts, stroke));
        }
        Tool::Line => {
            painter.line_segment([sa, sb], dark);
            painter.line_segment([sa, sb], stroke);
        }
        Tool::Lasso => {
            let pts: Vec<Pos2> = st.ui.lasso.iter().map(|p| to_screen(*p)).collect();
            if pts.len() >= 2 {
                painter.add(egui::Shape::line(pts.clone(), dark));
                painter.add(egui::Shape::line(pts, stroke));
            }
        }
        Tool::Move => {
            let off = sb - sa;
            let area = match &st.doc.selection {
                Some(s) => {
                    let bnd = s.bounds(st.doc.w, st.doc.h);
                    Rect::from_min_max(to_screen((bnd.x0 as f32, bnd.y0 as f32)), to_screen((bnd.x1 as f32, bnd.y1 as f32)))
                }
                None => Rect::from_min_max(origin, to_screen((st.doc.w as f32, st.doc.h as f32))),
            };
            painter.rect_stroke(area.translate(off), CornerRadius::same(0), stroke, StrokeKind::Middle);
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tool_has_an_icon_and_label_and_the_brush_tools_a_kind() {
        let mut icons: Vec<&str> = Tool::ALL.iter().map(|t| t.icon()).collect();
        icons.sort();
        icons.dedup();
        assert_eq!(icons.len(), Tool::ALL.len(), "icons are unique");
        assert!(Tool::ALL.iter().all(|t| !t.label().is_empty()));
        assert_eq!(Tool::Eraser.brush_kind(), Some(Kind::Eraser));
        assert_eq!(Tool::Fill.brush_kind(), None);
        assert_eq!(tool_for(Kind::Blur), Tool::Blur);
    }

    #[test]
    fn switching_tools_remembers_each_kinds_brush() {
        let mut st = Studio::default();
        st.brush.size = 77.0;
        select_tool(&mut st, Tool::Eraser);
        assert_eq!(st.brush.kind, Kind::Eraser);
        select_tool(&mut st, Tool::Brush);
        assert_eq!(st.brush.kind, Kind::Paint);
        assert_eq!(st.brush.size, 77.0, "the paint brush came back as it was left");
        select_tool(&mut st, Tool::Line);
        assert_eq!(st.brush.kind, Kind::Paint, "a shape tool keeps the brush");
    }

    #[test]
    fn a_press_draws_through_the_same_engine_and_is_undoable() {
        let mut st = Studio::default();
        st.replace_doc(super::super::doc::Drawing::new(64, 64, Some(Rgba::WHITE)).unwrap());
        st.brush = Brush { size: 8.0, ..Brush::default() };
        st.ui.press = true;
        press_start(&mut st, (20.0, 20.0));
        press_move(&mut st, (40.0, 20.0));
        press_end(&mut st);
        assert_eq!(st.doc.layers[0].px[(20 * 64 + 30) * 4 + 3], 255);
        assert!(st.doc.undo());
        assert_eq!(st.doc.layers[0].px[(20 * 64 + 30) * 4 + 3], 0);
    }

    #[test]
    fn the_fill_and_select_and_shape_tools_use_the_api() {
        let mut st = Studio::default();
        st.replace_doc(super::super::doc::Drawing::new(64, 64, Some(Rgba::WHITE)).unwrap());
        st.color = Rgba::new(255, 0, 0, 255);
        select_tool(&mut st, Tool::Fill);
        st.ui.press = true;
        press_start(&mut st, (5.0, 5.0));
        assert_eq!(st.doc.layers[0].px[3], 255, "bucket filled the empty layer");
        assert!(!st.ui.press, "a bucket tap is a single action");
        select_tool(&mut st, Tool::SelectRect);
        st.ui.press = true;
        press_start(&mut st, (10.0, 10.0));
        press_move(&mut st, (30.0, 30.0));
        press_end(&mut st);
        assert!(st.doc.selection.is_some());
        select_tool(&mut st, Tool::Rect);
        st.ui.shape_fill = true;
        st.ui.press = true;
        press_start(&mut st, (1.0, 1.0));
        press_move(&mut st, (9.0, 9.0));
        press_end(&mut st);
        assert!(st.doc.can_undo());
    }

    #[test]
    fn the_eyedropper_picks_and_a_locked_layer_refuses_with_a_message() {
        let mut st = Studio::default();
        st.replace_doc(super::super::doc::Drawing::new(32, 32, Some(Rgba::new(10, 20, 30, 255))).unwrap());
        select_tool(&mut st, Tool::Eyedropper);
        st.ui.press = true;
        press_start(&mut st, (4.0, 4.0));
        assert_eq!(st.color, Rgba::new(10, 20, 30, 255));
        press_end(&mut st);
        select_tool(&mut st, Tool::Brush);
        st.doc.set_layer_props(0, |p| p.locked = true).unwrap();
        st.ui.press = true;
        press_start(&mut st, (4.0, 4.0));
        assert!(!st.ui.press);
        assert!(st.ui.toast.as_deref().unwrap_or("").contains("locked"));
    }

    #[test]
    fn reset_view_drops_cached_state() {
        let mut st = Studio::default();
        st.ui.zoom = 3.0;
        st.ui.press = true;
        st.ui.reset_view();
        assert_eq!(st.ui.zoom, 0.0);
        assert!(!st.ui.press);
    }
}
