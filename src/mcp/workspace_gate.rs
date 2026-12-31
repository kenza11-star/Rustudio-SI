//! Where the exclusive workspace router (src/workspace.rs) meets the MCP
//! scheduler. Nothing here opens a connection or starts a server: it reads
//! the state the one existing MCP connection already keeps, and it switches
//! the active workspace. The check that rejects calls aimed at an inactive
//! workspace is in `Editor::mcp_gate` (mod.rs), which `admit` and `pump`
//! both run, so it applies when a call arrives and again when it is about
//! to execute.

use super::{ui, Mcp};
use crate::workspace::Workspace;

/// How the MCP connection stands, read from what the transports report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LinkState {
    /// MCP is switched off in this window.
    Off,
    /// Switched on, the transport isn't up yet.
    Starting,
    /// The transport is up. Whether an agent is talking to it is `clients`.
    Ready,
    /// The server could not start or the settings could not be saved.
    Error(String),
}

#[derive(Clone, Debug)]
pub struct Link {
    pub state: LinkState,
    /// Agents heard from lately (the same list the MCP panel shows).
    pub clients: usize,
    /// The permanent gateway's own status line (Android), when there is one.
    pub route: Option<String>,
}

impl Mcp {
    /// The live state of the existing connection; no state of its own.
    pub fn link(&self) -> Link {
        let clients = self.clients().len();
        if let Some(e) = &self.error {
            return Link { state: LinkState::Error(e.clone()), clients, route: None };
        }
        #[cfg(target_os = "android")]
        let route = self.gateway.as_ref().map(|g| g.status());
        #[cfg(not(target_os = "android"))]
        let route: Option<String> = None;
        if !self.wanted() {
            return Link { state: LinkState::Off, clients, route };
        }
        let up = self.transport_is_up();
        Link { state: if up { LinkState::Ready } else { LinkState::Starting }, clients, route }
    }

    /// The same transports `server_active` (runtime.rs) looks at.
    fn transport_is_up(&self) -> bool {
        #[cfg(not(target_arch = "wasm32"))]
        if self.server.is_some() {
            return true;
        }
        #[cfg(any(target_arch = "wasm32", target_os = "android", target_os = "ios"))]
        if self.web.is_some() {
            return true;
        }
        false
    }

    /// The launcher's Activity entry: the MCP window on its Activity page.
    pub fn open_activity_panel(&mut self) {
        self.panel_open = true;
        self.tab = ui::Tab::Activity;
    }
}

impl crate::app::Editor {
    /// Why the editor can't be left right now, if it can't. Leaving it
    /// mid-Play, mid-load or mid-write would orphan work that is still
    /// running, so the switch waits instead.
    pub fn workspace_switch_blocker(&self) -> Option<&'static str> {
        if self.game.play.is_some() {
            Some("Play is running, stop it first")
        } else if self.place_loading() {
            Some("a place is still loading")
        } else if self.mcp.runtime.writer.is_some() || !self.mcp.pending.is_empty() {
            Some("an MCP operation is still running")
        } else {
            None
        }
    }

    /// Makes `to` the only active workspace. Calls that were queued or
    /// waiting for approval for the workspace being left are rejected with
    /// that reason instead of running later against the wrong one. The open
    /// place stays in memory; leaving Roblox Studio closes nothing.
    pub fn switch_workspace(&mut self, to: Workspace) -> Result<(), String> {
        let blocker = self.workspace_switch_blocker();
        let left = self.workspaces.active();
        let changed = self.workspaces.switch(to, blocker)?;
        if changed {
            if left == Workspace::DrawingStudio {
                // Leaving the drawing: it is in memory and now on disk too.
                let _ = self.drawing.flush_autosave();
            }
            if left == Workspace::MotionX {
                let _ = self.motion.flush_autosave();
            }
            self.mcp.reject_queue(&format!(
                "The active workspace changed from {} to {} before this call ran. Nothing was changed.",
                left.title(),
                to.title()
            ));
        }
        Ok(())
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::app::{Editor, Harness, RustudioApp};
    use crate::mcp::server::ReplySink;
    use crate::mcp::{Job, ToolResult};
    use serde_json::{json, Value};
    use std::sync::mpsc::{channel, Receiver};

    fn editor(ctx: &egui::Context) -> RustudioApp {
        let mut app = RustudioApp::new_in(ctx, None, None, None, Harness::test_empty(), false);
        app.ed.new_place();
        app
    }

    fn submit(ed: &mut Editor, tool: &str, args: Value) -> Receiver<ToolResult> {
        let (tx, rx) = channel();
        ed.admit(Job {
            tool: tool.into(),
            client: "native-test".into(),
            args,
            reply: ReplySink::Channel(tx),
        });
        rx
    }

    /// Runs one call through the real scheduler and returns its result.
    fn call(ed: &mut Editor, ctx: &egui::Context, tool: &str, args: Value) -> ToolResult {
        let rx = submit(ed, tool, args);
        ed.pump(ctx);
        rx.try_recv().expect("the call was answered in one pump")
    }

    #[test]
    fn roblox_calls_still_run_while_roblox_studio_is_active() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let r = call(ed, &ctx, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Router"}));
        assert!(!r.is_error, "{}", r.summary());
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Router").is_ok());
        assert!(!call(ed, &ctx, "get_tree", json!({"path":"Workspace"})).is_error);
        assert!(!call(ed, &ctx, "session_info", json!({})).is_error);
    }

    #[test]
    fn a_call_for_an_inactive_workspace_is_rejected_and_changes_nothing() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        let revision = ed.game.doc.place_revision;
        let r = call(ed, &ctx, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Nope"}));
        assert!(r.is_error);
        assert!(r.summary().contains("not the active workspace"), "{}", r.summary());
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Nope").is_err());
        assert_eq!(ed.game.doc.place_revision, revision);
        assert!(call(ed, &ctx, "get_tree", json!({"path":"Workspace"})).is_error);
        assert!(call(ed, &ctx, "run_luau", json!({"code":"return 1"})).is_error);
    }

    #[test]
    fn session_info_reports_the_active_workspace_in_both_states() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let r = call(ed, &ctx, "session_info", json!({}));
        assert!(!r.is_error, "{}", r.summary());
        assert!(r.summary().contains("roblox_studio"), "{}", r.summary());
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        let r = call(ed, &ctx, "session_info", json!({}));
        assert!(!r.is_error, "{}", r.summary());
        assert!(r.summary().contains("drawing_studio"), "{}", r.summary());
    }

    #[test]
    fn switching_back_restores_roblox_calls_and_the_open_place() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        assert!(!call(ed, &ctx, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Kept"})).is_error);
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        assert!(call(ed, &ctx, "get_tree", json!({})).is_error);
        ed.switch_workspace(Workspace::RobloxStudio).unwrap();
        let r = call(ed, &ctx, "get_tree", json!({"path":"Workspace"}));
        assert!(!r.is_error, "{}", r.summary());
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Kept").is_ok(), "leaving Roblox Studio must not touch the place");
    }

    #[test]
    fn the_workspace_argument_is_checked_then_hidden_from_the_handler() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let named = call(ed, &ctx, "create_instance", json!({"workspace":"roblox_studio","parent":"Workspace","class":"Part","name":"Named"}));
        assert!(!named.is_error, "{}", named.summary());
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Named").is_ok());
        // bee_* tools parse their arguments with deny_unknown_fields: the router
        // removes `workspace` before the handler, so naming it can't break them.
        let rx = submit(ed, "bee_inspect", json!({"workspace":"roblox_studio"}));
        ed.pump(&ctx);
        if let Ok(bee) = rx.try_recv() {
            assert!(!bee.summary().contains("unknown field"), "{}", bee.summary());
        }
        let wrong = call(ed, &ctx, "create_instance", json!({"workspace":"drawing_studio","parent":"Workspace","class":"Part","name":"Wrong"}));
        assert!(wrong.is_error);
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Wrong").is_err());
        let bad = call(ed, &ctx, "get_tree", json!({"workspace":"blender"}));
        assert!(bad.is_error && bad.summary().contains("Unknown workspace"), "{}", bad.summary());
    }

    #[test]
    fn a_call_queued_before_the_switch_is_rejected_not_run_later() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.runtime.paused = true;
        let queued = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Late"}));
        ed.pump(&ctx);
        assert!(queued.try_recv().is_err(), "paused: still waiting");
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        let r = queued.try_recv().expect("the switch answers every queued call");
        assert!(r.is_error);
        assert!(r.summary().contains("active workspace changed"), "{}", r.summary());
        ed.mcp.runtime.paused = false;
        ed.switch_workspace(Workspace::RobloxStudio).unwrap();
        ed.pump(&ctx);
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Late").is_err());
    }

    #[test]
    fn a_call_waiting_for_approval_is_rejected_when_the_workspace_changes() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.settings.confirm = crate::mcp::settings::Confirm::Writes;
        let rx = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Asked"}));
        ed.pump(&ctx);
        assert_eq!(ed.mcp.confirm.len(), 1, "waiting for the person's OK");
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        assert!(ed.mcp.confirm.is_empty());
        assert!(rx.try_recv().unwrap().is_error);
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Asked").is_err());
    }

    #[test]
    fn a_workspace_chosen_during_approval_cannot_be_bypassed_by_allowing_it() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.settings.confirm = crate::mcp::settings::Confirm::Writes;
        let rx = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Bypass"}));
        ed.pump(&ctx);
        let id = ed.mcp.confirm.front().unwrap().1;
        // The router changes without the queue being flushed (as if the call had
        // slipped in between): the gate runs again at dispatch and still refuses.
        ed.workspaces.switch(Workspace::DrawingStudio, None).unwrap();
        ed.mcp_answer(id, true);
        ed.pump(&ctx);
        assert!(rx.try_recv().unwrap().is_error);
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Bypass").is_err());
    }

    #[test]
    fn the_switch_waits_for_play_and_for_a_running_write() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.runtime.writer = Some(1);
        let err = ed.switch_workspace(Workspace::DrawingStudio).unwrap_err();
        assert!(err.contains("MCP operation"), "{err}");
        assert_eq!(ed.workspaces.active(), Workspace::RobloxStudio);
        ed.mcp.runtime.writer = None;
        assert!(ed.switch_workspace(Workspace::DrawingStudio).is_ok());
    }

    #[test]
    fn drawing_tools_run_only_while_drawing_studio_is_active() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let r = call(ed, &ctx, "draw_info", json!({}));
        assert!(r.is_error);
        assert!(r.summary().contains("Drawing Studio is not the active workspace"), "{}", r.summary());
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        let r = call(ed, &ctx, "draw_stroke", json!({"strokes": [{"points": [[100, 100], [300, 100]], "size": 8}]}));
        assert!(!r.is_error, "{}", r.summary());
        assert!(ed.drawing.doc.layers[0].px.iter().any(|b| *b != 0), "the stroke reached the drawing");
        assert!(call(ed, &ctx, "get_tree", json!({})).is_error, "Roblox tools are refused while drawing");
        let named = call(ed, &ctx, "draw_info", json!({"workspace": "drawing_studio"}));
        assert!(!named.is_error, "{}", named.summary());
        ed.switch_workspace(Workspace::RobloxStudio).unwrap();
        assert!(call(ed, &ctx, "draw_info", json!({})).is_error);
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        let again = call(ed, &ctx, "draw_edit", json!({"action": "undo"}));
        assert!(!again.is_error, "{}", again.summary());
        assert!(ed.drawing.doc.layers[0].px.iter().all(|b| *b == 0), "undo took the stroke back; the drawing survived the round trip");
    }

    #[test]
    fn drawing_results_can_carry_an_image() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();
        let r = call(ed, &ctx, "draw_view", json!({"max_size": 64}));
        assert!(!r.is_error, "{}", r.summary());
        assert!(r.content.iter().any(|c| c["type"] == "image" && c["mimeType"] == "image/png"));
    }

    #[test]
    fn all_fourteen_drawing_tools_work_through_the_gate_and_the_drawing_is_saved_on_leaving() {
        use crate::drawing::{b64, io};
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let dir = std::env::temp_dir().join(format!("rsd-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ed.drawing.enable_autosave(&dir);
        ed.switch_workspace(Workspace::DrawingStudio).unwrap();

        // A 40 x 30 reference: blue field, red square.
        let mut px = Vec::new();
        for y in 0..30 {
            for x in 0..40 {
                let red = (10..30).contains(&x) && (5..25).contains(&y);
                px.extend_from_slice(if red { &[200u8, 20, 20, 255] } else { &[20u8, 40, 190, 255] });
            }
        }
        let reference = b64::encode(&io::encode_png(&px, 40, 30).unwrap());

        let calls: Vec<(&str, Value)> = vec![
            ("draw_info", json!({})),
            ("draw_canvas", json!({"action": "new", "width": 400, "height": 300})),
            ("draw_canvas", json!({"action": "reference_set", "data": reference, "canvas": "keep"})),
            ("draw_layer", json!({"action": "add", "name": "Ink"})),
            ("draw_brush", json!({"preset": "G-Pen", "size": 6})),
            ("draw_color", json!({"action": "pick", "x": 5, "y": 5, "source": "reference"})),
            ("draw_fill", json!({"mode": "all", "color": "#1428be"})),
            ("draw_stroke", json!({"strokes": [{"points": [[20, 20], [380, 20]], "color": "#ffffff"}]})),
            ("draw_select", json!({"action": "rect", "x": 0, "y": 0, "width": 100, "height": 100})),
            ("draw_filter", json!({"filter": "invert"})),
            ("draw_select", json!({"action": "none"})),
            ("draw_transform", json!({"op": "move", "dx": 3, "dy": 2})),
            ("draw_symmetry", json!({"mode": "none"})),
            ("draw_anim", json!({"action": "settings", "frames": 6, "fps": 6})),
            ("draw_anim", json!({"action": "key", "keys": [{"layer": "Ink", "frame": 0}, {"layer": "Ink", "frame": 5, "x": 20}]})),
            ("draw_anim", json!({"action": "view", "count": 3, "max_size": 128})),
            ("draw_anim", json!({"action": "effect", "type": "glitch", "start": 0, "end": 2})),
            ("draw_anim", json!({"action": "warp", "layer": "Ink", "frame": 0, "points": [{"col": 0, "row": 0, "dx": 3, "dy": 1}]})),
            ("draw_anim", json!({"action": "export_replay", "seconds": 2})),
            ("draw_anim", json!({"action": "text", "text": "THAT OR THAT", "color": "#e01414"})),
            ("draw_edit", json!({"action": "undo"})),
            ("draw_edit", json!({"action": "redo"})),
            ("draw_view", json!({"source": "side_by_side", "max_size": 256, "grid": 50})),
            ("draw_view", json!({"source": "diff", "max_size": 128})),
        ];
        let mut used = std::collections::BTreeSet::new();
        for (tool, args) in calls {
            let r = call(ed, &ctx, tool, args.clone());
            assert!(!r.is_error, "{tool} {args}: {}", r.summary());
            used.insert(tool);
        }
        let shape = call(ed, &ctx, "draw_shape", json!({"person_asked_for_shapes": true, "shapes": [{"type": "rect", "x": 1, "y": 1, "width": 9, "height": 9}]}));
        assert!(shape.is_error, "agents cannot place shapes");
        used.insert("draw_shape");
        // Off the phone there is no video encoder, and MP4 says so instead of writing a broken file.
        if !cfg!(target_os = "android") {
            let mp4 = call(ed, &ctx, "draw_anim", json!({"action": "export_replay", "format": "mp4"}));
            assert!(mp4.is_error && mp4.summary().contains("Android"), "{}", mp4.summary());
        }
        let mut engine: Vec<&str> = crate::drawing::api::TOOL_NAMES.to_vec();
        engine.sort();
        assert_eq!(used.into_iter().collect::<Vec<_>>(), engine, "every one of the tools was exercised");
        let before: Vec<u8> = ed.drawing.doc.layers[1].px.clone();
        assert!(before.iter().any(|b| *b != 0));

        // The person switches away: the drawing is written, and comes back in a fresh app.
        ed.switch_workspace(Workspace::RobloxStudio).unwrap();
        assert!(dir.join("autosave/current.rsd").exists() && dir.join("autosave/reference.png").exists());
        assert!(!call(ed, &ctx, "get_tree", json!({"path": "Workspace"})).is_error, "Roblox tools are unaffected");
        let mut fresh = crate::drawing::Studio::default();
        fresh.enable_autosave(&dir);
        fresh.ensure_loaded();
        assert_eq!(fresh.doc.layers[1].px, before);
        assert_eq!(fresh.reference.as_ref().map(|r| (r.w, r.h)), Some((40, 30)));
        assert_eq!(ed.drawing.doc.layers[1].px, before, "and it never left memory");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn motion_x_works_through_the_gate_and_only_while_it_is_active() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let dir = std::env::temp_dir().join(format!("motion-gate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        ed.motion.enable_autosave(&dir);
        let off = call(ed, &ctx, "motion_info", json!({}));
        assert!(off.is_error && off.summary().contains("Motion X is not the active workspace"), "{}", off.summary());
        ed.switch_workspace(Workspace::MotionX).unwrap();
        for (tool, args) in [
            ("motion_info", json!({"presets": true})),
            ("motion_project", json!({"action": "settings", "duration": 4000})),
            ("motion_layers", json!({"action": "add", "type": "shape", "label": "box", "fill": "#ff0000"})),
            ("motion_props", json!({"action": "set", "layer": "box", "property": "opacity", "value": 0.8})),
            ("motion_keys", json!({"action": "add", "layer": "box", "property": "location", "t": 1.0, "value": [10, 10]})),
            ("motion_effects", json!({"action": "add", "layer": "box", "effect": "gaussianblur"})),
            ("motion_catalog", json!({"action": "search", "query": "glow"})),
            ("motion_animate", json!({"layer": "box", "preset": "fade_in"})),
            ("motion_media", json!({"action": "list"})),
            ("motion_view", json!({"source": "layout", "t": 500})),
        ] {
            let r = call(ed, &ctx, tool, args.clone());
            assert!(!r.is_error, "{tool} {args}: {}", r.summary());
        }
        let mut engine: Vec<&str> = crate::motion::api::TOOL_NAMES.to_vec();
        engine.sort();
        let mut catalog: Vec<&str> = crate::mcp::tools::TOOLS.iter().filter(|t| t.name.starts_with("motion_")).map(|t| t.name).collect();
        catalog.sort();
        assert_eq!(catalog, engine, "the MCP catalog lists exactly the tools the engine serves");
        for wrong in ["draw_info", "get_tree"] {
            let r = call(ed, &ctx, wrong, json!({"path": "Workspace"}));
            assert!(r.is_error && r.summary().contains("not the active workspace"), "{wrong}: {}", r.summary());
        }
        ed.switch_workspace(Workspace::RobloxStudio).unwrap();
        assert!(dir.join("autosave/current.xml").exists(), "leaving Motion X saves it");
        assert!(!call(ed, &ctx, "get_tree", json!({"path": "Workspace"})).is_error);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_catalog_lists_exactly_the_drawing_tools_the_engine_serves() {
        use crate::mcp::settings::Group;
        use crate::mcp::tools::TOOLS;
        let mut catalog: Vec<&str> = TOOLS.iter().filter(|t| t.name.starts_with("draw_")).map(|t| t.name).collect();
        catalog.sort();
        let mut engine: Vec<&str> = crate::drawing::api::TOOL_NAMES.to_vec();
        engine.sort();
        assert_eq!(catalog, engine);
        for t in TOOLS.iter().filter(|t| t.name.starts_with("draw_")) {
            assert_eq!(t.group, Group::Draw, "{}", t.name);
            assert!(!t.doc_write, "{} must not be refused during Play or Team Create", t.name);
            let props: Value = serde_json::from_str(t.props).unwrap_or_else(|e| panic!("{} schema: {e}", t.name));
            for r in t.required {
                assert!(props.get(*r).is_some(), "{} requires {r} but has no such property", t.name);
            }
            assert!(t.description.len() > 40, "{}", t.name);
            assert_eq!(crate::workspace::tool_workspace(t.name), Some(Workspace::DrawingStudio));
        }
        assert!(crate::mcp::policy::headless("draw_stroke"));
    }

    #[test]
    fn link_state_follows_the_mcp_settings_and_errors() {
        let mut mcp = Mcp::default();
        assert_eq!(mcp.link().state, LinkState::Off);
        mcp.settings.enabled = true;
        assert_eq!(mcp.link().state, LinkState::Starting, "on, but no transport is up");
        mcp.error = Some("port taken".into());
        assert_eq!(mcp.link().state, LinkState::Error("port taken".into()));
        assert_eq!(mcp.link().clients, 0);
    }
}
