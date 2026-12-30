//! The workspace launcher: the screen RuStudio-SI opens on. (Drawing
//! Studio's own screen is src/drawing/ui.rs.)
//!
//! Layout for landscape screens: a navigation rail on the left (brand,
//! Workspaces / Activity / Settings, the MCP server card), a header with the
//! MCP status, two workspace cards side by side, and a footer. On a narrow
//! window the cards stack and the page scrolls.
//!
//! Everything on screen does something or reports something real:
//! * "Open Workspace" calls `Editor::switch_workspace` (src/mcp/workspace_gate.rs),
//!   which makes that workspace the only active one. If the editor can't be
//!   left right now (Play running, a place loading, an MCP write in flight)
//!   the router refuses and its reason is shown on the page.
//! * The MCP pill and the server card read `Mcp::link()`, the state the one
//!   existing connection keeps. Nothing here connects, retries or pretends.
//! * Activity opens the MCP window on its Activity page, Settings opens
//!   Studio Settings.
//! * The two small pictures on the cards are illustrations, not controls.
//!
//! The router and its rules are src/workspace.rs.

use egui::{Align, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText, Sense, Stroke, StrokeKind, Vec2};
use rustudio_engine::{theme, ti};

use crate::android_bridge::{self, HapticKind};
#[cfg(any(target_os = "ios", target_os = "android"))]
use rustudio_core::ios_dialog as rfd;
use crate::app::Editor;
use crate::mcp::{Link, LinkState};
use crate::workspace::Workspace;

/// What a tap asked for. Collected while drawing, applied after, so the
/// panels never borrow the editor.
enum Act {
    Open(Workspace),
    Activity,
    Settings,
    Launcher,
}

fn i8c(v: f32) -> i8 {
    v.clamp(0.0, 120.0).round() as i8
}

/// (pill text, card status text, color) for the live MCP state.
pub(crate) fn link_look(link: &Link) -> (String, String, Color32) {
    let agents = |n: usize| if n == 1 { "1 agent".to_string() } else { format!("{n} agents") };
    match &link.state {
        LinkState::Off => ("MCP off".into(), "Off".into(), theme::text_dim()),
        LinkState::Starting => ("MCP starting".into(), "Starting".into(), theme::warn()),
        LinkState::Error(_) => ("MCP error".into(), "Error".into(), theme::error()),
        LinkState::Ready if link.clients == 0 => ("MCP ready · no agent yet".into(), "Ready".into(), theme::info()),
        LinkState::Ready => (format!("MCP connected · {}", agents(link.clients)), "Connected".into(), theme::success()),
    }
}

/// The hover text that explains the status: the error, or the gateway line.
pub(crate) fn link_detail(link: &Link) -> String {
    match (&link.state, &link.route) {
        (LinkState::Error(e), _) => e.clone(),
        (_, Some(route)) => route.clone(),
        (LinkState::Off, None) => "MCP is off in this window. Turn it on in the MCP window.".into(),
        _ => "The same MCP connection the editor uses. Open it for activity and permissions.".into(),
    }
}

impl Editor {
    /// Draws the launcher, or the Drawing Studio screen. False when
    /// neither is showing and the editor (or the Start Page) draws instead.
    pub fn workspace_ui(&mut self, ui: &mut egui::Ui) -> bool {
        // The drawing saves itself after a quiet moment, whichever workspace is showing.
        let now = ui.ctx().input(|i| i.time);
        self.drawing.autosave_tick(now);
        if self.drawing.autosave_status()["enabled"] == true && self.drawing.autosave_status()["saved"] == false {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(700));
        }
        let launcher = self.workspaces.launcher_open();
        let drawing = self.workspaces.shows_drawing();
        let motion = self.workspaces.shows_motion();
        self.motion.autosave_tick(now);
        if !launcher && !drawing && !motion {
            return false;
        }
        let ctx = ui.ctx().clone();
        let link = self.mcp.link();
        let notice = self.workspaces.notice.clone();
        let active = self.workspaces.active();
        let mut act: Option<Act> = None;
        if launcher {
            launcher_screen(ui, &link, notice.as_deref(), active, &mut act);
        } else if motion {
            let out = crate::motion::ui::show(&mut self.motion, ui, &link, notice.as_deref());
            if std::mem::take(&mut self.motion.ui.want_media_pick) {
                self.pick_motion_media();
            }
            if out.back {
                act = Some(Act::Launcher);
            } else if out.activity {
                act = Some(Act::Activity);
            }
        } else {
            let out = crate::drawing::ui::show(&mut self.drawing, ui, &link, notice.as_deref());
            if std::mem::take(&mut self.drawing.ui.want_reference_pick) {
                self.pick_drawing_reference();
            }
            if std::mem::take(&mut self.drawing.ui.want_open_pick) {
                self.pick_drawing_file();
            }
            if out.back {
                act = Some(Act::Launcher);
            } else if out.activity {
                act = Some(Act::Activity);
            }
        }
        // The pill and the server card follow the connection as it changes.
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
        if let Some(a) = act {
            android_bridge::haptic(HapticKind::Tick);
            match a {
                Act::Open(ws) => {
                    if self.switch_workspace(ws).is_ok() {
                        self.workspaces.close_launcher();
                    }
                }
                Act::Activity => self.mcp.open_activity_panel(),
                Act::Settings => self.ui.studio_settings.open = true,
                Act::Launcher => self.workspaces.open_launcher(),
            }
            ctx.request_repaint();
        }
        true
    }
}

impl Editor {
    /// Motion X > Add media: asks for an image, video or audio file.
    fn pick_motion_media(&mut self) {
        if self.harness.selftest.is_some() {
            return;
        }
        use crate::file_dialog::{Kind, Purpose};
        let d = rfd::AsyncFileDialog::new().add_filter("Media", &crate::motion::media::EXTENSIONS);
        self.dialogs.start(Purpose::MotionMedia, d, Kind::PickFile);
    }

    /// The media file chosen for Motion X. Only that file is opened up to the MCP
    /// file tools for this session.
    pub fn load_motion_media(&mut self, path: std::path::PathBuf) {
        let real = std::fs::canonicalize(&path).unwrap_or(path);
        if !self.motion.grants.contains(&real) {
            self.motion.grants.push(real.clone());
        }
        let args = serde_json::json!({"action": "import", "path": real.to_string_lossy()});
        match crate::motion::api::call(&mut self.motion, "motion_media", &args) {
            Ok(_) => self.motion.ui.say("Media imported".to_string()),
            Err(e) => self.motion.ui.say(e),
        }
    }

    /// Drawing Studio > File > Load reference: asks for the picture to redraw.
    fn pick_drawing_reference(&mut self) {
        if self.harness.selftest.is_some() {
            return;
        }
        use crate::file_dialog::{Kind, Purpose};
        let d = rfd::AsyncFileDialog::new().add_filter("Image", &["png", "jpg", "jpeg"]);
        self.dialogs.start(Purpose::DrawReference, d, Kind::PickFile);
    }

    /// Drawing Studio > File > Open file: a project, a picture or an ibisPaint .ipv.
    fn pick_drawing_file(&mut self) {
        if self.harness.selftest.is_some() {
            return;
        }
        use crate::file_dialog::{Kind, Purpose};
        let d = rfd::AsyncFileDialog::new().add_filter("Drawing", &["rsd", "png", "jpg", "jpeg", "ipv", "psd"]);
        self.dialogs.start(Purpose::DrawOpen, d, Kind::PickFile);
    }

    /// The file chosen to open. Like the reference, only that one file is opened
    /// up to the MCP file tools for this session.
    pub fn load_drawing_file(&mut self, path: std::path::PathBuf) {
        let real = std::fs::canonicalize(&path).unwrap_or(path);
        if !self.drawing.grants.contains(&real) {
            self.drawing.grants.push(real.clone());
        }
        crate::drawing::ui::open_file(&mut self.drawing, &real.to_string_lossy());
    }

    /// The picture chosen as the reference (src/file_dialog.rs). Only that one file is
    /// opened up to the MCP file tools for this session, not its folder.
    pub fn load_drawing_reference(&mut self, path: std::path::PathBuf) {
        let real = std::fs::canonicalize(&path).unwrap_or(path);
        if !self.drawing.grants.contains(&real) {
            self.drawing.grants.push(real.clone());
        }
        let args = serde_json::json!({"action": "reference_set", "path": real.to_string_lossy()});
        match crate::drawing::api::call(&mut self.drawing, "draw_canvas", &args) {
            Ok(_) => {
                let name = self.drawing.reference.as_ref().map(|r| r.name.clone()).unwrap_or_default();
                self.drawing.ui.ref_overlay = true;
                self.drawing.ui.say(format!("Reference: {name}"));
            }
            Err(e) => self.drawing.ui.say(e),
        }
    }
}

// ── The launcher ─────────────────────────────────────────────────────────────

fn launcher_screen(ui: &mut egui::Ui, link: &Link, notice: Option<&str>, active: Workspace, act: &mut Option<Act>) {
    let screen = ui.ctx().content_rect();
    let insets = android_bridge::safe_insets_for(ui.ctx());
    let compact_h = screen.height() < 460.0;
    let rail_w = (screen.width() * 0.2).clamp(168.0, 240.0) + insets[0];
    let (pill_text, card_status, status_color) = link_look(link);
    let detail = link_detail(link);

    egui::Panel::left("ws_rail")
        .exact_size(rail_w)
        .resizable(false)
        .frame(Frame::new().fill(theme::menu_bar()).inner_margin(Margin {
            left: i8c(insets[0].max(12.0)),
            right: 10,
            top: i8c(insets[1].max(if compact_h { 8.0 } else { 14.0 })),
            bottom: i8c(insets[3].max(10.0)),
        }))
        .show_separator_line(true)
        .show(ui, |ui| {
            let w = ui.available_width();
            ui.spacing_mut().item_spacing.y = 4.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                crate::icons::logo(ui, if compact_h { 30.0 } else { 40.0 });
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("RuStudio-SI").size(if compact_h { 16.0 } else { 19.0 }).strong().color(theme::text()));
                    if !compact_h {
                        ui.label(RichText::new("One MCP · Infinite Creativity").size(10.5).color(theme::text_dim()));
                    }
                });
            });
            ui.add_space(if compact_h { 8.0 } else { 16.0 });
            nav_row(ui, w, "layout-grid", "Workspaces", true);
            if nav_row(ui, w, "history", "Activity", false).on_hover_text("MCP calls, approvals and the queue").clicked() {
                *act = Some(Act::Activity);
            }
            if nav_row(ui, w, "settings", "Settings", false).clicked() {
                *act = Some(Act::Settings);
            }
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 66.0), Sense::click());
                let hot = resp.hovered() || resp.is_pointer_button_down_on();
                let p = ui.painter();
                let cr = CornerRadius::same(10);
                p.rect_filled(r, cr, if hot { theme::hover_bg() } else { theme::panel() });
                p.rect_stroke(r, cr, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
                ti::paint(p, Rect::from_center_size(Pos2::new(r.min.x + 22.0, r.min.y + 22.0), Vec2::splat(20.0)), "bolt", theme::accent());
                p.text(Pos2::new(r.min.x + 40.0, r.min.y + 22.0), Align2::LEFT_CENTER, "MCP Server", FontId::proportional(14.0), theme::text());
                p.circle_filled(Pos2::new(r.min.x + 16.0, r.min.y + 43.0), 4.0, status_color);
                p.text(Pos2::new(r.min.x + 28.0, r.min.y + 43.0), Align2::LEFT_CENTER, &card_status, FontId::proportional(12.5), status_color);
                p.text(
                    Pos2::new(r.max.x - 10.0, r.min.y + 43.0),
                    Align2::RIGHT_CENTER,
                    format!("v{}", env!("CARGO_PKG_VERSION")),
                    FontId::proportional(11.5),
                    theme::text_dim(),
                );
                if hot {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text(detail.clone()).clicked() {
                    *act = Some(Act::Activity);
                }
            });
        });

    egui::Panel::bottom("ws_footer")
        .exact_size(34.0 + insets[3])
        .frame(Frame::new().fill(theme::menu_bar()).inner_margin(Margin {
            left: i8c(16.0),
            right: i8c(insets[2].max(16.0)),
            top: 0,
            bottom: i8c(insets[3]),
        }))
        .show_separator_line(true)
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 34.0), Layout::left_to_right(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let (dot, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, status_color);
                let shared = if matches!(link.state, LinkState::Ready) { "Shared MCP connection" } else { pill_text.as_str() };
                ui.label(RichText::new(shared).size(13.0).color(theme::text()));
                ui.add_space(14.0);
                let (ic, _) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                ti::paint(ui.painter(), ic, "info-circle", theme::text_dim());
                ui.label(RichText::new("One workspace active at a time").size(13.0).color(theme::text_dim()));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.label(RichText::new(format!("RuStudio-SI v{}", env!("CARGO_PKG_VERSION"))).size(12.0).color(theme::text_dim()));
                });
            });
        });

    egui::CentralPanel::default()
        .frame(Frame::new().fill(theme::bg()).inner_margin(Margin {
            left: 20,
            right: i8c(insets[2].max(20.0)),
            top: i8c(insets[1].max(if compact_h { 10.0 } else { 18.0 })),
            bottom: 12,
        }))
        .show(ui, |ui| {
            // Header: the page title on the left, the live MCP status on the right.
            ui.allocate_ui_with_layout(Vec2::new(ui.available_width(), 44.0), Layout::left_to_right(Align::Center), |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("Workspaces").size(if compact_h { 22.0 } else { 28.0 }).strong().color(theme::text()));
                    ui.label(RichText::new("Choose where to work").size(13.5).color(theme::text_dim()));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if pill(ui, &pill_text, status_color, 34.0).on_hover_text(detail.clone()).clicked() {
                        *act = Some(Act::Activity);
                    }
                });
            });
            ui.add_space(10.0);
            if let Some(msg) = notice {
                Frame::new()
                    .fill(theme::warn().gamma_multiply(0.16))
                    .stroke(Stroke::new(1.0, theme::warn().gamma_multiply(0.7)))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.label(RichText::new(msg).size(13.0).color(theme::text()));
                    });
                ui.add_space(10.0);
            }
            egui::ScrollArea::vertical().id_salt("ws_cards_scroll").auto_shrink([false, false]).show(ui, |ui| {
                let area = ui.available_rect_before_wrap();
                let gap = 16.0;
                let n = Workspace::ALL.len() as f32;
                let stacked = area.width() < 700.0;
                let card_h = if stacked { 250.0 } else { area.height().clamp(210.0, 400.0) };
                let card_w = if stacked { area.width() } else { ((area.width() - gap * (n - 1.0)) / n).floor() };
                let rects: Vec<Rect> = (0..Workspace::ALL.len())
                    .map(|i| {
                        let step = i as f32;
                        let at = if stacked { Pos2::new(area.min.x, area.min.y + step * (card_h + gap)) } else { Pos2::new(area.min.x + step * (card_w + gap), area.min.y) };
                        Rect::from_min_size(at, Vec2::new(card_w, card_h))
                    })
                    .collect();
                let total = if stacked { card_h * n + gap * (n - 1.0) } else { card_h };
                ui.allocate_rect(Rect::from_min_size(area.min, Vec2::new(area.width(), total)), Sense::hover());
                for (rect, ws) in rects.into_iter().zip(Workspace::ALL) {
                    if workspace_card(ui, rect, ws, active == ws) {
                        *act = Some(Act::Open(ws));
                    }
                }
            });
        });
}

/// One workspace card. True when its Open Workspace button was tapped.
fn workspace_card(ui: &mut egui::Ui, rect: Rect, ws: Workspace, is_active: bool) -> bool {
    let pad = 14.0;
    let (icon, subtitle, features) = match ws {
        Workspace::RobloxStudio => ("cube", "Build and test experiences", "3D editor · Luau · Play test"),
        Workspace::DrawingStudio => ("palette", "Draw, paint and edit", "Canvas · Brushes · Layers"),
        Workspace::MotionX => ("movie", "Edit motion and video", "Timeline · Keyframes · Effects"),
    };
    let p = ui.painter().clone();
    let cr = CornerRadius::same(14);
    p.rect_filled(rect, cr, theme::panel());
    let stroke = if is_active { Stroke::new(2.0, theme::accent()) } else { Stroke::new(1.0, theme::divider()) };
    p.rect_stroke(rect, cr, stroke, StrokeKind::Inside);

    // Header: icon tile, title and subtitle, state badge.
    let tile = Rect::from_min_size(rect.min + Vec2::splat(pad), Vec2::splat(44.0));
    p.rect_filled(tile, CornerRadius::same(10), theme::accent().gamma_multiply(0.18));
    ti::paint(&p, Rect::from_center_size(tile.center(), Vec2::splat(26.0)), icon, theme::accent());
    let text_x = tile.max.x + 12.0;
    let badge_text = if is_active { "ACTIVE" } else { "AVAILABLE" };
    let badge_font = FontId::proportional(11.5);
    let badge_w = p.layout_no_wrap(badge_text.to_string(), badge_font.clone(), Color32::WHITE).size().x + 30.0;
    let badge = Rect::from_min_size(Pos2::new(rect.max.x - pad - badge_w, rect.min.y + pad + 4.0), Vec2::new(badge_w, 26.0));
    let (badge_fill, badge_fg) = if is_active { (theme::accent(), theme::on_accent()) } else { (theme::panel_alt(), theme::text_dim()) };
    p.rect_filled(badge, CornerRadius::same(13), badge_fill);
    if !is_active {
        p.rect_stroke(badge, CornerRadius::same(13), Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
    }
    p.circle_filled(Pos2::new(badge.min.x + 12.0, badge.center().y), 3.5, badge_fg);
    p.text(Pos2::new(badge.min.x + 22.0, badge.center().y), Align2::LEFT_CENTER, badge_text, badge_font, badge_fg);

    let title_max = (badge.min.x - 8.0 - text_x).max(40.0);
    let title_font = FontId::proportional(22.0);
    let sub_font = FontId::proportional(13.0);
    let title = elide(&p, ws.title(), &title_font, title_max);
    let sub = elide(&p, subtitle, &sub_font, (rect.max.x - pad - text_x).max(40.0));
    p.text(Pos2::new(text_x, tile.min.y + 2.0), Align2::LEFT_TOP, title, title_font, theme::text());
    p.text(Pos2::new(text_x, tile.max.y - 2.0), Align2::LEFT_BOTTOM, sub, sub_font, theme::text_dim());

    // Footer: features line and the button.
    let btn_h = 42.0;
    let btn = Rect::from_min_size(Pos2::new(rect.min.x + pad, rect.max.y - pad - btn_h), Vec2::new(rect.width() - pad * 2.0, btn_h));
    let feat_y = btn.min.y - 18.0;
    let feat_font = FontId::proportional(13.0);
    let feat = elide(&p, features, &feat_font, rect.width() - pad * 2.0 - 26.0);
    ti::paint(&p, Rect::from_center_size(Pos2::new(rect.min.x + pad + 9.0, feat_y), Vec2::splat(16.0)), icon, theme::text_dim());
    p.text(Pos2::new(rect.min.x + pad + 26.0, feat_y), Align2::LEFT_CENTER, feat, feat_font, theme::text_dim());

    // The illustration gets whatever height is left; a short card drops it.
    let top = tile.max.y + 10.0;
    let bottom = feat_y - 16.0;
    if bottom - top >= 64.0 {
        let pv = Rect::from_min_max(Pos2::new(rect.min.x + pad, top), Pos2::new(rect.max.x - pad, bottom));
        match ws {
            Workspace::RobloxStudio => paint_roblox_preview(&p, pv),
            Workspace::DrawingStudio => paint_drawing_preview(&p, pv),
            Workspace::MotionX => paint_motion_preview(&p, pv),
        }
    }

    let primary = is_active;
    big_button(ui, btn, egui::Id::new(("ws_open", ws.id())), "Open Workspace", primary)
}

// ── Small pieces ─────────────────────────────────────────────────────────────

fn nav_row(ui: &mut egui::Ui, w: f32, icon: &str, label: &str, selected: bool) -> egui::Response {
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, 42.0), Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let p = ui.painter();
    if selected {
        p.rect_filled(r, CornerRadius::same(8), theme::select_bg());
        p.rect_filled(Rect::from_min_size(r.min + Vec2::new(0.0, 8.0), Vec2::new(3.0, r.height() - 16.0)), CornerRadius::same(2), theme::accent());
    } else if hot {
        p.rect_filled(r, CornerRadius::same(8), theme::hover_bg());
    }
    let fg = if selected { theme::text() } else { theme::text_dim() };
    ti::paint(p, Rect::from_center_size(Pos2::new(r.min.x + 24.0, r.center().y), Vec2::splat(20.0)), icon, fg);
    p.text(Pos2::new(r.min.x + 46.0, r.center().y), Align2::LEFT_CENTER, label, FontId::proportional(15.0), fg);
    if hot && !selected {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A status pill: dot and text.
pub(crate) fn pill(ui: &mut egui::Ui, text: &str, dot: Color32, h: f32) -> egui::Response {
    let font = FontId::proportional(13.5);
    let w = ui.painter().layout_no_wrap(text.to_string(), font.clone(), theme::text()).size().x + 46.0;
    let (r, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let p = ui.painter();
    let cr = CornerRadius::same((h / 2.0) as u8);
    p.rect_filled(r, cr, if hot { theme::hover_bg() } else { theme::panel() });
    p.rect_stroke(r, cr, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
    p.circle_filled(Pos2::new(r.min.x + 18.0, r.center().y), 5.0, dot);
    p.text(Pos2::new(r.min.x + 32.0, r.center().y), Align2::LEFT_CENTER, text, font, theme::text());
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// A full-width button at a rect the caller chose.
fn big_button(ui: &mut egui::Ui, rect: Rect, id: egui::Id, label: &str, primary: bool) -> bool {
    let resp = ui.interact(rect, id, Sense::click());
    big_button_resp(ui, rect, &resp, label, primary)
}

fn big_button_resp(ui: &mut egui::Ui, rect: Rect, resp: &egui::Response, label: &str, primary: bool) -> bool {
    let hot = resp.hovered() || resp.is_pointer_button_down_on();
    let p = ui.painter();
    let cr = CornerRadius::same(10);
    let (fill, fg) = if primary {
        let f = if hot { theme::accent().gamma_multiply(0.9) } else { theme::accent() };
        (f, theme::text_on(f))
    } else {
        (if hot { theme::hover_bg() } else { theme::panel_alt() }, theme::text())
    };
    p.rect_filled(rect, cr, fill);
    if !primary {
        p.rect_stroke(rect, cr, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
    }
    p.text(rect.center(), Align2::CENTER_CENTER, label, FontId::proportional(15.5), fg);
    if hot {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

/// `s` cut with an ellipsis to fit `max` points.
fn elide(p: &egui::Painter, s: &str, font: &FontId, max: f32) -> String {
    let width = |t: &str| p.layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE).size().x;
    if width(s) <= max {
        return s.to_string();
    }
    let mut out = s.to_string();
    while !out.is_empty() && width(&format!("{out}…")) > max {
        out.pop();
    }
    format!("{out}…")
}

// ── Illustrations (not controls) ─────────────────────────────────────────────

/// A schematic of the Roblox Studio editor: ribbon, Explorer, viewport,
/// Properties. Decoration only.
fn paint_roblox_preview(p: &egui::Painter, r: Rect) {
    let cr = CornerRadius::same(8);
    p.rect_filled(r, cr, theme::panel_dark());
    p.rect_stroke(r, cr, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
    let inner = r.shrink(6.0);
    let rib = Rect::from_min_size(inner.min, Vec2::new(inner.width(), (inner.height() * 0.16).clamp(10.0, 22.0)));
    p.rect_filled(rib, CornerRadius::same(4), theme::panel_alt());
    let mut x = rib.min.x + 6.0;
    while x + 10.0 < rib.max.x - 6.0 {
        p.rect_filled(
            Rect::from_min_size(Pos2::new(x, rib.min.y + rib.height() * 0.25), Vec2::new(10.0, rib.height() * 0.5)),
            CornerRadius::same(2),
            theme::divider(),
        );
        x += 16.0;
    }
    let body = Rect::from_min_max(Pos2::new(inner.min.x, rib.max.y + 4.0), inner.max);
    if body.height() < 12.0 {
        return;
    }
    let side_w = (body.width() * 0.2).clamp(24.0, 70.0);
    let left = Rect::from_min_size(body.min, Vec2::new(side_w, body.height()));
    let right = Rect::from_min_max(Pos2::new(body.max.x - side_w, body.min.y), body.max);
    let mid = Rect::from_min_max(Pos2::new(left.max.x + 4.0, body.min.y), Pos2::new(right.min.x - 4.0, body.max.y));
    let widths = [0.8, 0.55, 0.7, 0.45, 0.65, 0.5, 0.75, 0.4];
    for side in [left, right] {
        p.rect_filled(side, CornerRadius::same(4), theme::panel_alt());
        let mut y = side.min.y + 6.0;
        for w in widths {
            if y + 3.0 > side.max.y - 4.0 {
                break;
            }
            p.rect_filled(Rect::from_min_size(Pos2::new(side.min.x + 5.0, y), Vec2::new((side.width() - 10.0) * w, 3.0)), CornerRadius::same(1), theme::divider());
            y += 8.0;
        }
    }
    // Viewport: sky, ground, a building and two trees.
    p.rect_filled(mid, CornerRadius::same(4), Color32::from_rgb(118, 168, 224));
    let ground = Rect::from_min_max(Pos2::new(mid.min.x, mid.min.y + mid.height() * 0.62), mid.max);
    p.rect_filled(ground, CornerRadius::same(0), Color32::from_rgb(96, 100, 108));
    let bw = mid.width() * 0.34;
    let bh = mid.height() * 0.42;
    let b = Rect::from_min_size(Pos2::new(mid.center().x - bw * 0.2, ground.min.y - bh), Vec2::new(bw, bh));
    p.rect_filled(b, CornerRadius::same(2), Color32::from_rgb(70, 76, 90));
    let mut wy = b.min.y + 4.0;
    while wy + 4.0 < b.max.y - 3.0 {
        let mut wx = b.min.x + 4.0;
        while wx + 5.0 < b.max.x - 3.0 {
            p.rect_filled(Rect::from_min_size(Pos2::new(wx, wy), Vec2::new(5.0, 4.0)), CornerRadius::same(0), Color32::from_rgb(150, 190, 230));
            wx += 9.0;
        }
        wy += 8.0;
    }
    for tx in [mid.min.x + mid.width() * 0.14, mid.min.x + mid.width() * 0.8] {
        p.rect_filled(Rect::from_min_size(Pos2::new(tx, ground.min.y - mid.height() * 0.2), Vec2::new(10.0, mid.height() * 0.2)), CornerRadius::same(2), Color32::from_rgb(52, 120, 70));
    }
}

/// A schematic canvas with a layers strip. Decoration only.
fn paint_motion_preview(p: &egui::Painter, r: Rect) {
    p.rect_filled(r, CornerRadius::same(6), Color32::from_rgb(24, 25, 30));
    let top = Rect::from_min_max(r.min + Vec2::new(10.0, 10.0), Pos2::new(r.max.x - 10.0, r.min.y + r.height() * 0.55));
    p.rect_filled(top, CornerRadius::same(4), Color32::from_rgb(8, 8, 10));
    p.circle_filled(top.center(), top.height() * 0.22, Color32::from_rgb(150, 110, 220));
    let colors = [Color32::from_rgb(224, 160, 60), Color32::from_rgb(150, 110, 220), Color32::from_rgb(90, 180, 90)];
    let y0 = top.max.y + 10.0;
    let row = ((r.max.y - 8.0 - y0) / 3.0).max(6.0);
    for (i, c) in colors.iter().enumerate() {
        let w = r.width() - 20.0;
        let x = r.min.x + 10.0 + w * 0.12 * i as f32;
        let bar = Rect::from_min_size(Pos2::new(x, y0 + row * i as f32 + 2.0), Vec2::new(w * (0.75 - 0.15 * i as f32), row - 4.0));
        p.rect_filled(bar, CornerRadius::same(3), *c);
    }
    let px = r.min.x + r.width() * 0.4;
    p.line_segment([Pos2::new(px, y0 - 4.0), Pos2::new(px, r.max.y - 4.0)], Stroke::new(1.5, Color32::from_rgb(240, 80, 70)));
}

fn paint_drawing_preview(p: &egui::Painter, r: Rect) {
    let cr = CornerRadius::same(8);
    p.rect_filled(r, cr, theme::panel_dark());
    p.rect_stroke(r, cr, Stroke::new(1.0, theme::divider()), StrokeKind::Inside);
    let inner = r.shrink(6.0);
    let strip_w = (inner.width() * 0.2).clamp(24.0, 70.0);
    let strip = Rect::from_min_max(Pos2::new(inner.max.x - strip_w, inner.min.y), inner.max);
    let canvas = Rect::from_min_max(inner.min, Pos2::new(strip.min.x - 4.0, inner.max.y));
    p.rect_filled(strip, CornerRadius::same(4), theme::panel_alt());
    for i in 0..3 {
        let y = strip.min.y + 6.0 + i as f32 * 14.0;
        if y + 10.0 > strip.max.y - 4.0 {
            break;
        }
        p.rect_filled(Rect::from_min_size(Pos2::new(strip.min.x + 5.0, y), Vec2::new(strip.width() - 10.0, 10.0)), CornerRadius::same(2), if i == 0 { theme::select_bg() } else { theme::divider() });
    }
    p.rect_filled(canvas, CornerRadius::same(4), Color32::from_gray(232));
    let c = canvas.center();
    let s = canvas.height().min(canvas.width()) * 0.28;
    let line = Stroke::new(1.5, Color32::from_gray(90));
    p.circle_stroke(c, s, line);
    p.line_segment([Pos2::new(c.x - s * 0.9, c.y + s * 1.2), Pos2::new(c.x - s * 0.3, c.y + s * 0.8)], line);
    p.line_segment([Pos2::new(c.x + s * 0.9, c.y + s * 1.2), Pos2::new(c.x + s * 0.3, c.y + s * 0.8)], line);
    p.line_segment([Pos2::new(c.x - s * 0.5, c.y - s * 0.1), Pos2::new(c.x - s * 0.2, c.y + s * 0.1)], line);
    p.line_segment([Pos2::new(c.x + s * 0.5, c.y - s * 0.1), Pos2::new(c.x + s * 0.2, c.y + s * 0.1)], line);
}
