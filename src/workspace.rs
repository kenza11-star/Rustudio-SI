//! Exclusive workspace router.
//!
//! RuStudio-SI opens on a workspace launcher with two entries: Roblox Studio
//! (the whole existing editor) and Drawing Studio (a placeholder for now).
//! Exactly one workspace is active at a time. The router is the single place
//! that knows which one it is, and it holds nothing else: no connection, no
//! server, no queue. The one MCP connection (src/mcp) asks it before a call
//! is allowed to reach a handler (`Router::authorize`, called from
//! `Editor::mcp_gate`), so a call aimed at a workspace that is not active is
//! rejected before it runs.
//!
//! The launcher itself (screens, buttons) is src/workspace_ui.rs. How the
//! router meets the MCP scheduler is src/mcp/workspace_gate.rs.

use serde_json::{json, Value as J};

/// A place to work. Add a variant here, then to `ALL`, `id`, `title` and
/// `tool_workspace`; nothing else decides what a workspace is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Workspace {
    RobloxStudio,
    DrawingStudio,
    MotionX,
}

impl Workspace {
    pub const ALL: [Workspace; 3] = [Workspace::RobloxStudio, Workspace::DrawingStudio, Workspace::MotionX];

    /// The name an MCP client writes in a `workspace` argument.
    pub fn id(self) -> &'static str {
        match self {
            Workspace::RobloxStudio => "roblox_studio",
            Workspace::DrawingStudio => "drawing_studio",
            Workspace::MotionX => "motion_x",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Workspace::RobloxStudio => "Roblox Studio",
            Workspace::DrawingStudio => "Drawing Studio",
            Workspace::MotionX => "Motion X",
        }
    }

    /// `roblox_studio` / `roblox`, `drawing_studio` / `drawing`, `motion_x` / `motion` (any case).
    pub fn from_id(id: &str) -> Option<Workspace> {
        match id.trim().to_ascii_lowercase().as_str() {
            "roblox_studio" | "roblox" => Some(Workspace::RobloxStudio),
            "drawing_studio" | "drawing" => Some(Workspace::DrawingStudio),
            "motion_x" | "motion" | "motionx" => Some(Workspace::MotionX),
            _ => None,
        }
    }
}

/// The workspace an MCP tool belongs to. `None`: it only reports state and
/// answers whichever workspace is active (`session_info`, which is how an
/// agent finds out which workspace is active). The `draw_*` tools drive
/// Drawing Studio; every other tool in src/mcp/tools.rs drives the Roblox
/// Studio editor.
pub fn tool_workspace(tool: &str) -> Option<Workspace> {
    match tool {
        "session_info" => None,
        t if t.starts_with("draw_") => Some(Workspace::DrawingStudio),
        t if t.starts_with("motion_") => Some(Workspace::MotionX),
        _ => Some(Workspace::RobloxStudio),
    }
}

/// Which workspace is active, and whether the launcher is on screen.
#[derive(Clone, Debug)]
pub struct Router {
    active: Workspace,
    launcher: bool,
    enabled: bool,
    /// The last refused switch, shown on the launcher until the next try.
    pub notice: Option<String>,
}

impl Default for Router {
    /// Roblox Studio is active from the start, so every existing flow
    /// (MCP included) behaves as it did before the launcher existed.
    fn default() -> Self {
        Router { active: Workspace::RobloxStudio, launcher: false, enabled: false, notice: None }
    }
}

impl Router {
    pub fn active(&self) -> Workspace {
        self.active
    }

    pub fn is_active(&self, ws: Workspace) -> bool {
        self.active == ws
    }

    /// The launcher is part of this run (Android, or RUSTUDIO_WORKSPACES=1).
    /// Elsewhere the router still gates MCP calls, but Roblox Studio stays
    /// the only reachable workspace and nothing about the UI changes.
    pub fn enabled(&self) -> bool {
        self.enabled
    }

    pub fn enable(&mut self) {
        self.enabled = true;
    }

    pub fn launcher_open(&self) -> bool {
        self.enabled && self.launcher
    }

    pub fn open_launcher(&mut self) {
        if self.enabled {
            self.launcher = true;
            self.notice = None;
        }
    }

    pub fn close_launcher(&mut self) {
        self.launcher = false;
    }

    /// The Drawing Studio placeholder replaces the editor while it is the
    /// active workspace and the launcher is not covering it.
    pub fn shows_drawing(&self) -> bool {
        self.enabled && !self.launcher && self.active == Workspace::DrawingStudio
    }

    /// The Motion X screen, on the same rule.
    pub fn shows_motion(&self) -> bool {
        self.enabled && !self.launcher && self.active == Workspace::MotionX
    }

    /// Makes `to` the active workspace; the one that was active stops being
    /// active in the same step (there is one field, so two can't be).
    /// `blocker`: why the editor can't be left right now (Play running, a
    /// place loading, an MCP edit in flight). Ok(true): it changed,
    /// Ok(false): `to` was already active.
    pub fn switch(&mut self, to: Workspace, blocker: Option<&str>) -> Result<bool, String> {
        if to == self.active {
            self.notice = None;
            return Ok(false);
        }
        if let Some(why) = blocker {
            let msg = format!("Can't switch to {}: {why}.", to.title());
            self.notice = Some(msg.clone());
            return Err(msg);
        }
        self.active = to;
        self.notice = None;
        Ok(true)
    }

    /// Whether an MCP call may run now. Err(why not): the call is refused
    /// with that text and nothing has been changed.
    ///
    /// The target is the tool's own workspace, or the `workspace` argument
    /// when the client names one. A client that names a workspace the tool
    /// doesn't belong to is refused as well, so an agent that thinks it is
    /// drawing can't edit a place by accident.
    pub fn authorize(&self, tool: &str, args: &J) -> Result<(), String> {
        let named = match args.get("workspace") {
            None | Some(J::Null) => None,
            Some(J::String(s)) => Some(Workspace::from_id(s).ok_or_else(|| {
                format!(
                    "Unknown workspace \"{s}\". Use \"{}\", \"{}\" or \"{}\".",
                    Workspace::RobloxStudio.id(),
                    Workspace::DrawingStudio.id(),
                    Workspace::MotionX.id()
                )
            })?),
            Some(_) => return Err("\"workspace\" must be a string.".into()),
        };
        let owner = tool_workspace(tool);
        if let (Some(owner), Some(named)) = (owner, named) {
            if owner != named {
                return Err(format!(
                    "\"{tool}\" belongs to {}, not {}. Rejected before it ran; nothing was changed.",
                    owner.title(),
                    named.title()
                ));
            }
        }
        match named.or(owner) {
            Some(target) if target != self.active => Err(format!(
                "{} is not the active workspace (active: {}). Rejected before it ran; nothing was changed. \
                 Switch workspace on the device, then call again.",
                target.title(),
                self.active.title()
            )),
            _ => Ok(()),
        }
    }

    /// For `session_info`: what an agent needs to address the right workspace.
    pub fn status_json(&self) -> J {
        json!({
            "active": self.active.id(),
            "available": Workspace::ALL.iter().map(|w| w.id()).collect::<Vec<_>>(),
            "exclusive": true,
            "launcher": self.launcher_open(),
            "note": "Tools named draw_* drive drawing_studio, motion_* drive motion_x; every other tool drives roblox_studio. \
                     A call is rejected while its workspace is not the active one.",
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn router() -> Router {
        Router::default()
    }

    #[test]
    fn roblox_studio_is_active_by_default() {
        let r = router();
        assert_eq!(r.active(), Workspace::RobloxStudio);
        assert!(r.is_active(Workspace::RobloxStudio));
        assert!(!r.is_active(Workspace::DrawingStudio));
        assert!(!r.launcher_open(), "the launcher is off until a run enables it");
    }

    #[test]
    fn exactly_one_workspace_is_active_after_every_switch() {
        let mut r = router();
        for to in [Workspace::DrawingStudio, Workspace::RobloxStudio, Workspace::DrawingStudio, Workspace::DrawingStudio] {
            let _ = r.switch(to, None);
            let active = Workspace::ALL.iter().filter(|w| r.is_active(**w)).count();
            assert_eq!(active, 1);
            assert_eq!(r.active(), to);
        }
    }

    #[test]
    fn switching_to_the_active_workspace_changes_nothing() {
        let mut r = router();
        assert_eq!(r.switch(Workspace::RobloxStudio, None), Ok(false));
        // Not even a blocker matters: nothing is being left.
        assert_eq!(r.switch(Workspace::RobloxStudio, Some("Play is running")), Ok(false));
        assert_eq!(r.switch(Workspace::DrawingStudio, None), Ok(true));
        assert_eq!(r.switch(Workspace::DrawingStudio, None), Ok(false));
    }

    #[test]
    fn a_blocked_switch_keeps_the_active_workspace_and_says_why() {
        let mut r = router();
        let err = r.switch(Workspace::DrawingStudio, Some("Play is running")).unwrap_err();
        assert!(err.contains("Drawing Studio") && err.contains("Play is running"), "{err}");
        assert_eq!(r.active(), Workspace::RobloxStudio);
        assert_eq!(r.notice.as_deref(), Some(err.as_str()));
        assert_eq!(r.switch(Workspace::DrawingStudio, None), Ok(true));
        assert!(r.notice.is_none(), "a successful switch clears the old notice");
    }

    #[test]
    fn the_launcher_only_opens_when_the_run_enables_it() {
        let mut r = router();
        r.open_launcher();
        assert!(!r.launcher_open());
        r.enable();
        r.open_launcher();
        assert!(r.launcher_open());
        r.close_launcher();
        assert!(!r.launcher_open());
    }

    #[test]
    fn the_drawing_placeholder_shows_only_for_the_active_drawing_workspace() {
        let mut r = router();
        r.enable();
        assert!(!r.shows_drawing());
        r.switch(Workspace::DrawingStudio, None).unwrap();
        assert!(r.shows_drawing());
        r.open_launcher();
        assert!(!r.shows_drawing(), "the launcher covers it");
        r.close_launcher();
        r.switch(Workspace::RobloxStudio, None).unwrap();
        assert!(!r.shows_drawing());
    }

    #[test]
    fn workspace_ids_round_trip_and_accept_short_names() {
        for w in Workspace::ALL {
            assert_eq!(Workspace::from_id(w.id()), Some(w));
        }
        assert_eq!(Workspace::from_id(" Roblox "), Some(Workspace::RobloxStudio));
        assert_eq!(Workspace::from_id("DRAWING"), Some(Workspace::DrawingStudio));
        assert_eq!(Workspace::from_id("blender"), None);
        assert_eq!(Workspace::from_id(""), None);
    }

    #[test]
    fn roblox_tools_run_only_while_roblox_studio_is_active() {
        let mut r = router();
        assert!(r.authorize("get_tree", &json!({})).is_ok());
        assert!(r.authorize("create_instance", &json!({"parent": "Workspace"})).is_ok());
        r.switch(Workspace::DrawingStudio, None).unwrap();
        for tool in ["get_tree", "create_instance", "run_luau", "screenshot", "set_source", "unknown_tool"] {
            let err = r.authorize(tool, &json!({})).unwrap_err();
            assert!(err.contains("Roblox Studio is not the active workspace"), "{tool}: {err}");
            assert!(err.contains("active: Drawing Studio"), "{err}");
            assert!(err.contains("nothing was changed"), "{err}");
        }
        r.switch(Workspace::RobloxStudio, None).unwrap();
        assert!(r.authorize("get_tree", &json!({})).is_ok());
    }

    #[test]
    fn draw_tools_belong_to_drawing_studio() {
        assert_eq!(tool_workspace("draw_stroke"), Some(Workspace::DrawingStudio));
        assert_eq!(tool_workspace("draw_view"), Some(Workspace::DrawingStudio));
        assert_eq!(tool_workspace("get_tree"), Some(Workspace::RobloxStudio));
        let mut r = router();
        let err = r.authorize("draw_stroke", &json!({})).unwrap_err();
        assert!(err.contains("Drawing Studio is not the active workspace"), "{err}");
        r.switch(Workspace::DrawingStudio, None).unwrap();
        assert!(r.authorize("draw_stroke", &json!({})).is_ok());
        assert!(r.authorize("draw_stroke", &json!({"workspace": "drawing"})).is_ok());
        let wrong = r.authorize("draw_stroke", &json!({"workspace": "roblox_studio"})).unwrap_err();
        assert!(wrong.contains("belongs to Drawing Studio, not Roblox Studio"), "{wrong}");
        assert!(r.authorize("get_tree", &json!({})).is_err());
    }

    #[test]
    fn session_info_answers_whichever_workspace_is_active() {
        let mut r = router();
        assert!(r.authorize("session_info", &json!({})).is_ok());
        r.switch(Workspace::DrawingStudio, None).unwrap();
        assert!(r.authorize("session_info", &json!({})).is_ok());
        assert!(r.authorize("session_info", &json!({"workspace": "drawing_studio"})).is_ok());
        let err = r.authorize("session_info", &json!({"workspace": "roblox_studio"})).unwrap_err();
        assert!(err.contains("not the active workspace"), "{err}");
    }

    #[test]
    fn a_named_workspace_must_match_the_tool_and_the_active_workspace() {
        let mut r = router();
        assert!(r.authorize("get_tree", &json!({"workspace": "roblox_studio"})).is_ok());
        assert!(r.authorize("get_tree", &json!({"workspace": "roblox"})).is_ok());
        let wrong = r.authorize("get_tree", &json!({"workspace": "drawing_studio"})).unwrap_err();
        assert!(wrong.contains("belongs to Roblox Studio, not Drawing Studio"), "{wrong}");
        // Drawing active and named, but the tool is Roblox's: still refused.
        r.switch(Workspace::DrawingStudio, None).unwrap();
        let wrong = r.authorize("get_tree", &json!({"workspace": "drawing_studio"})).unwrap_err();
        assert!(wrong.contains("belongs to Roblox Studio"), "{wrong}");
    }

    #[test]
    fn a_malformed_workspace_argument_is_refused_not_ignored() {
        let r = router();
        let unknown = r.authorize("get_tree", &json!({"workspace": "blender"})).unwrap_err();
        assert!(unknown.contains("Unknown workspace \"blender\""), "{unknown}");
        assert!(r.authorize("get_tree", &json!({"workspace": 7})).is_err());
        assert!(r.authorize("get_tree", &json!({"workspace": ["roblox_studio"]})).is_err());
        // An absent or null argument is simply "the tool's own workspace".
        assert!(r.authorize("get_tree", &json!({"workspace": null})).is_ok());
    }

    #[test]
    fn status_json_names_the_active_workspace() {
        let mut r = router();
        assert_eq!(r.status_json()["active"], "roblox_studio");
        assert_eq!(r.status_json()["exclusive"], true);
        r.switch(Workspace::DrawingStudio, None).unwrap();
        assert_eq!(r.status_json()["active"], "drawing_studio");
        assert_eq!(r.status_json()["available"], json!(["roblox_studio", "drawing_studio", "motion_x"]));
    }
}
