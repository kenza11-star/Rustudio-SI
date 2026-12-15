//! Editor-side observations. We never infer work from a prompt, a socket
//! connection or a queued call. Only measured changes create viewport markers.
use super::{clip_text, tree, Job, ToolResult};
use crate::app::{Editor, Tool};
use egui::{Color32, Stroke};
use rbx_dom_weak::types::{CFrame, Ref, Variant, Vector3};
use rustudio_core::{
    doc::Document,
    time::{Duration, Instant},
};
use serde_json::Value;

#[derive(Default)]
pub struct Observer {
    pub cursor_enabled: bool,
    pub spectate: bool,
    pub follow: bool,
    pub replay: Option<u64>,
    pub cpu: Option<(Instant, f64)>,
    pub percent: Option<f64>,
    pub undo: Option<Undo>,
    markers: Vec<Marker>,
}

pub struct Change {
    pub before: String,
    pub after: String,
}
pub struct Undo {
    pub act: u64,
    doc: u64,
    revision: u64,
    count: usize,
    label: String,
}
pub struct Before {
    targets: Vec<Ref>,
    summary: String,
    doc: u64,
    revision: u64,
    undo: usize,
    source: Option<String>,
    frame: Option<(CFrame, Vector3)>,
}
struct Marker {
    r: Ref,
    doc: u64,
    at: Instant,
    who: String,
    gizmo: Option<Tool>,
    script_line: Option<usize>,
    previous: Option<Ref>,
    tool: String,
}

const CURSOR_MOVE_SECONDS: f32 = 0.3;
const MARKER_VISIBLE: Duration = Duration::from_secs(5);
const MARKER_HISTORY: Duration = Duration::from_secs(30);

impl Observer {
    pub(super) fn set_cursor_enabled(&mut self, enabled: bool) {
        if self.cursor_enabled != enabled {
            self.cursor_enabled = enabled;
            self.markers.clear();
        }
    }

    pub(super) fn clear_markers(&mut self) {
        self.markers.clear();
    }
}

// Interpolate only between observed targets. Never synthesize editor input.
fn cursor_position(from: egui::Pos2, to: egui::Pos2, elapsed: f32) -> egui::Pos2 {
    let t = (elapsed / CURSOR_MOVE_SECONDS).clamp(0.0, 1.0);
    let eased = t * t * (3.0 - 2.0 * t);
    from + (to - from) * eased
}

pub fn color(client: &str) -> Color32 {
    let h = blake3::hash(client.as_bytes());
    egui::ecolor::Hsva::new(f32::from(h.as_bytes()[0]) / 256.0, 0.64, 1.0, 1.0).into()
}

fn source(doc: &Document, r: Ref) -> Option<String> {
    match doc.prop(r, "Source")? {
        Variant::String(s) => Some(s),
        _ => None,
    }
}
fn first_changed_line(before: &str, after: &str) -> Option<usize> {
    if before == after {
        return None;
    }
    Some(
        1 + before
            .split_inclusive('\n')
            .zip(after.split_inclusive('\n'))
            .take_while(|(a, b)| a == b)
            .count(),
    )
}
fn frame(doc: &Document, r: Ref) -> Option<(CFrame, Vector3)> {
    let Variant::CFrame(cf) = doc.prop(r, "CFrame")? else {
        return None;
    };
    let Variant::Vector3(size) = doc.prop(r, "Size")? else {
        return None;
    };
    Some((cf, size))
}
fn transform(old: (CFrame, Vector3), new: (CFrame, Vector3)) -> Option<Tool> {
    if old.1 != new.1 {
        return Some(Tool::Scale);
    }
    match (
        old.0.position != new.0.position,
        old.0.orientation != new.0.orientation,
    ) {
        (true, false) => Some(Tool::Move),
        (false, true) => Some(Tool::Rotate),
        (true, true) => Some(Tool::Transform),
        _ => None,
    }
}
fn summary(doc: &Document, targets: &[Ref], args: &Value) -> String {
    let mut s = String::new();
    for &r in targets.iter().take(8) {
        let Some(inst) = doc.dom.get_by_ref(r) else {
            s.push_str("Removed\n");
            continue;
        };
        s.push_str(&format!("{} · {}\n", tree::path(doc, r), inst.class));
        let mut keys: Vec<_> = args["properties"]
            .as_object()
            .into_iter()
            .flat_map(|p| p.keys())
            .map(String::as_str)
            .take(12)
            .collect();
        if keys.is_empty() && rustudio_core::doc::is_a(inst.class.as_str(), "BasePart") {
            keys.extend(["CFrame", "Size", "Color"])
        }
        if rustudio_core::doc::is_a(inst.class.as_str(), "LuaSourceContainer")
            && !keys.contains(&"Source")
        {
            keys.push("Source")
        }
        for name in keys {
            let Some(v) = doc.prop(r, name) else { continue };
            let mut val = match (&v, name) {
                (Variant::String(text), "Source") => format!(
                    "{} lines · {} bytes · {}",
                    text.lines().count(),
                    text.len(),
                    &blake3::hash(text.as_bytes()).to_hex()[..8]
                ),
                _ => tree::value_json(inst.class.as_str(), name, &v).to_string(),
            };
            clip_text(&mut val, 180);
            s.push_str(&format!("{name}  {val}\n"));
        }
        if s.len() > 1400 {
            break;
        }
    }
    clip_text(&mut s, 1500);
    s
}

impl Editor {
    pub(super) fn observe_before(&mut self, job: &Job, act: u64) -> Before {
        if let Some(a) = self.mcp.activity.iter_mut().find(|a| a.id == act) {
            a.executed = true;
        }
        let doc = &self.game.doc;
        let paths = job.args["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str);
        let targets: Vec<_> = if matches!(job.tool.as_str(), "create_instance" | "clone_instance") {
            Vec::new()
        } else if matches!(
            job.tool.as_str(),
            "get_properties"
                | "get_source"
                | "move_instance"
                | "set_selection"
                | "set_part_position"
                | "set_part_orientation"
                | "set_part_size"
                | "set_properties"
                | "set_source"
                | "delete_instances"
        ) {
            job.args["path"]
                .as_str()
                .into_iter()
                .chain(paths)
                .take(8)
                .filter_map(|p| tree::resolve(doc, p).ok())
                .collect()
        } else {
            Vec::new()
        };
        let first = targets.first().copied();
        let source = first
            .filter(|_| job.tool == "set_source" || job.args["properties"].get("Source").is_some())
            .and_then(|r| source(doc, r));
        let frame = first
            .filter(|_| job.tool == "set_properties" || job.tool.starts_with("set_part_"))
            .and_then(|r| frame(doc, r));
        Before {
            summary: summary(doc, &targets, &job.args),
            targets,
            source,
            frame,
            doc: doc.id,
            revision: doc.place_revision,
            undo: doc.undo_len(),
        }
    }
    pub(super) fn observe_after(&mut self, job: &Job, act: u64, b: Before, result: &ToolResult) {
        let doc = &self.game.doc;
        if b.doc != doc.id {
            return;
        }
        let changed = doc.place_revision != b.revision;
        if changed {
            self.mcp.runtime.checkpoint = true;
            self.mcp.observer.undo = None;
            if !self.mcp_is_live()
                && self.game.play.is_none()
                && doc.undo_len() == b.undo + 1
                && matches!(
                    job.tool.as_str(),
                    "set_properties"
                        | "set_part_position"
                        | "set_part_orientation"
                        | "set_part_size"
                        | "create_instance"
                        | "move_instance"
                        | "delete_instances"
                        | "clone_instance"
                )
                && b.source.is_none()
            {
                if let Some(label) = doc.can_undo() {
                    self.mcp.observer.undo = Some(Undo {
                        act,
                        doc: doc.id,
                        revision: doc.revision,
                        count: doc.undo_len(),
                        label: label.into(),
                    });
                }
            }
        }
        let mut targets = b.targets;
        if matches!(job.tool.as_str(), "create_instance" | "clone_instance") {
            if let Ok(v) = serde_json::from_str::<Value>(&result.summary()) {
                if let Some(r) = v["id"].as_str().and_then(|id| tree::resolve(doc, id).ok()) {
                    targets.push(r)
                }
            }
        }
        let Some(&r) = targets.first() else { return };
        let script_line = b
            .source
            .as_deref()
            .and_then(|old| first_changed_line(old, &source(doc, r)?));
        let mut after = summary(doc, &targets, &job.args);
        if let Some(line) = script_line {
            after.push_str(&format!("First changed line {line}"))
        }
        if let Some(a) = self.mcp.activity.iter_mut().find(|a| a.id == act) {
            a.change = Some(Change {
                before: b.summary,
                after,
            });
        }
        if self.app_suspended
            || !(self.mcp.observer.spectate || self.mcp.observer.cursor_enabled)
            || self.mcp.runtime.taken
            || self.drag.is_some()
            || self.game.play.is_some()
        {
            return;
        }
        if doc.dom.get_by_ref(r).is_none() {
            return;
        }
        let gizmo = b.frame.and_then(|old| transform(old, frame(doc, r)?));
        let id = doc.id;
        let previous = self.mcp.observer.markers.iter().find(|m| {
            m.doc == id && m.who == job.client && m.at.elapsed() < MARKER_HISTORY
        }).map(|m| m.r).filter(|old| *old != r);
        self.mcp.observer.markers.retain(|m| {
            m.doc == id && m.who != job.client && m.at.elapsed() < MARKER_HISTORY
        });
        if self.mcp.observer.markers.len() >= 8 {
            self.mcp.observer.markers.remove(0);
        }
        self.mcp.observer.markers.push(Marker {
            r,
            doc: id,
            who: job.client.clone(),
            at: Instant::now(),
            gizmo,
            script_line,
            previous,
            tool: job.tool.clone(),
        });
        // The cursor-only mode never selects objects or moves the camera.
        if !self.mcp.observer.spectate {
            return;
        }
        if job.tool != "set_selection" {
            self.select(vec![r]);
        }
        if let Some(line) = script_line {
            self.open_script.push(r);
            self.scripts.goto.insert(r, line);
        } else if self.mcp.observer.follow {
            self.game.scene.sync(&mut self.game.doc);
            if let Some(p) = self.game.scene.get(r) {
                self.game.cam.frame(p.xf.pos, p.size.length() * 0.5);
            }
        }
    }
    pub(super) fn guarded_undo(&self) -> Option<u64> {
        let d = &self.game.doc;
        let u = self.mcp.observer.undo.as_ref()?;
        (self.game.play.is_none()
            && !self.mcp_is_live()
            && !self.place_loading()
            && self.drag.is_none()
            && self.mcp.runtime.writer.is_none()
            && d.id == u.doc
            && d.revision == u.revision
            && d.undo_len() == u.count
            && d.can_undo() == Some(u.label.as_str()))
        .then_some(u.act)
    }
    pub(crate) fn mcp_script_marker(&self, ui: &mut egui::Ui, r: Ref) {
        if !(self.mcp.observer.spectate || self.mcp.observer.cursor_enabled) {
            return;
        }
        for m in &self.mcp.observer.markers {
            if m.r == r && m.doc == self.game.doc.id && m.at.elapsed() < MARKER_VISIBLE {
                if let Some(line) = m.script_line {
                    ui.colored_label(color(&m.who), format!("{} edited from line {line}", m.who));
                    ui.ctx().request_repaint_after(
                        MARKER_VISIBLE.saturating_sub(m.at.elapsed()),
                    );
                }
            }
        }
    }
    pub(crate) fn mcp_markers(&self, painter: &egui::Painter, rect: egui::Rect) {
        if !(self.mcp.observer.spectate || self.mcp.observer.cursor_enabled)
            || self.game.play.is_some() || self.mcp.runtime.taken {
            return;
        }
        let p = painter.with_clip_rect(rect);
        for m in &self.mcp.observer.markers {
            if m.doc != self.game.doc.id || m.at.elapsed() >= MARKER_VISIBLE {
                continue;
            }
            let Some(part) = self.game.scene.get(m.r) else {
                continue;
            };
            let Some(pos) = self.game.cam.project(rect, part.xf.pos) else {
                continue;
            };
            let c = color(&m.who);
            self.draw_box(&p, rect, &part.xf, part.size, Stroke::new(1.4, c));
            if let Some(tool) = m.gizmo {
                self.mcp_gizmo(&p, rect, tool, part);
            }
            if self.mcp.observer.cursor_enabled {
                let elapsed = m.at.elapsed().as_secs_f32();
                let from = m.previous
                    .and_then(|r| self.game.scene.get(r))
                    .and_then(|part| self.game.cam.project(rect, part.xf.pos));
                let cursor = from.map_or(pos, |from| cursor_position(from, pos, elapsed));
                p.add(egui::Shape::convex_polygon(
                    vec![cursor, cursor + egui::vec2(4., 18.),
                        cursor + egui::vec2(9., 12.), cursor + egui::vec2(16., 10.)],
                    c,
                    Stroke::new(1.5, Color32::BLACK),
                ));
                let mut label = format!("{} · {}", m.who, m.tool);
                clip_text(&mut label, 70);
                let label_pos = cursor + egui::vec2(18., 13.);
                let galley = p.layout_no_wrap(label, egui::FontId::proportional(12.), Color32::WHITE);
                let size = galley.size() + egui::vec2(12., 8.);
                let top_left = egui::pos2(
                    label_pos.x.clamp(rect.min.x, (rect.max.x - size.x).max(rect.min.x)),
                    label_pos.y.clamp(rect.min.y, (rect.max.y - size.y).max(rect.min.y)),
                );
                let label_rect = egui::Rect::from_min_size(top_left, size);
                p.rect_filled(label_rect, 4.0, Color32::from_black_alpha(230));
                p.rect_filled(egui::Rect::from_min_size(top_left, egui::vec2(3., size.y)), 1.0, c);
                p.galley(top_left + egui::vec2(7., 4.), galley, Color32::WHITE);
                if from.is_some() && elapsed < CURSOR_MOVE_SECONDS {
                    p.ctx().request_repaint_after(Duration::from_millis(16));
                }
            }
            p.ctx().request_repaint_after(MARKER_VISIBLE.saturating_sub(m.at.elapsed()));
        }
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn cursor_transition_is_bounded_and_reaches_real_target() {
        let from = egui::pos2(10.0, 20.0);
        let to = egui::pos2(110.0, 80.0);
        assert_eq!(super::cursor_position(from, to, -1.0), from);
        assert_eq!(super::cursor_position(from, to, 0.0), from);
        assert_eq!(super::cursor_position(from, to, 0.15), egui::pos2(60.0, 50.0));
        assert_eq!(super::cursor_position(from, to, 0.3), to);
        assert_eq!(super::cursor_position(from, to, 3.0), to);
    }

    #[test]
    fn cursor_can_be_disabled_independently_of_spectate() {
        let mut observer = super::Observer::default();
        observer.spectate = true;
        assert!(!observer.cursor_enabled);
        observer.set_cursor_enabled(true);
        assert!(observer.cursor_enabled && observer.spectate);
        observer.set_cursor_enabled(false);
        assert!(!observer.cursor_enabled && observer.spectate);
    }

    #[test]
    fn script_diffs_use_actual_lines() {
        assert_eq!(super::first_changed_line("a\nb", "a\nβ"), Some(2));
        assert_eq!(super::first_changed_line("a\n", "a\nb"), Some(2));
        assert_eq!(super::first_changed_line("a", "a"), None);
    }
}
