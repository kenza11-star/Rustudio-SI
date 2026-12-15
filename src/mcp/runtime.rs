//! All queue transitions, confirmations and document access run on the editor thread.
use super::{
    journal::{Journal, Record},
    policy, tools, Job, Mcp, ToolResult,
};
use crate::app::Editor;
use rustudio_core::time::{Duration, Instant};
use std::collections::VecDeque;

pub struct Queued {
    job: Job,
    id: u64,
    started: Instant,
    stamp: (u64, u64),
    bytes: usize,
    confirmed: bool,
    live: bool,
}

#[derive(Default)]
pub struct Runtime {
    pub paused: bool,
    pub taken: bool,
    pub writer: Option<u64>,
    pub queue: VecDeque<Queued>,
    pub journal: Journal,
    pub last_save: Option<Instant>,
    pub checkpoint: bool,
    // Session-local restrictions, keyed by the client label supplied by transport.
    pub read_only_clients: std::collections::HashSet<String>,
    pub blocked_clients: std::collections::HashSet<String>,
}

impl Mcp {
    #[cfg(target_os = "android")]
    pub fn checkpoint_due(&self) -> bool {
        self.runtime.checkpoint
            && self
                .runtime
                .last_save
                .is_none_or(|t| t.elapsed() >= Duration::from_secs(30))
    }
    #[cfg(target_os = "android")]
    pub fn checkpoint_started(&mut self) {
        self.runtime.checkpoint = false;
        self.runtime.last_save = Some(Instant::now());
    }
    #[cfg(target_os = "android")]
    pub(crate) fn checkpoint_failed(&mut self) {
        self.runtime.checkpoint = true;
        self.runtime.last_save = None;
    }
    pub(super) fn persist_queue(&mut self) {
        if self
            .runtime
            .journal
            .flush(self.runtime.paused || self.runtime.taken)
            .is_err()
        {
            self.runtime.paused = true;
        }
    }
    pub(super) fn retire(&mut self, id: u64) {
        if self.runtime.writer == Some(id) {
            self.runtime.writer = None
        }
        let records = &mut self.runtime.journal.active;
        if let Some(i) = records.iter().position(|r| r.id == id) {
            records.remove(i);
            self.persist_queue();
        }
    }
    pub(super) fn reject_queue(&mut self, reason: &str) {
        let queued = std::mem::take(&mut self.runtime.queue);
        let confirmed = std::mem::take(&mut self.confirm);
        for (job, id) in queued
            .into_iter()
            .map(|q| (q.job, q.id))
            .chain(confirmed.into_iter().map(|(j, id, _)| (j, id)))
        {
            let reply = ToolResult::error(reason);
            self.log_end(id, &reply);
            self.deliver_reply(job.reply, reply);
        }
        self.persist_queue();
    }
    /// Cancel only calls that have not started. Never pretend to abort an
    /// in-flight write, upload or Luau execution.
    pub(super) fn cancel_client_queue(&mut self, client: &str) {
        let mut cancelled = Vec::new();
        let mut keep = VecDeque::new();
        for q in std::mem::take(&mut self.runtime.queue) {
            if q.job.client == client { cancelled.push((q.job, q.id)); }
            else { keep.push_back(q); }
        }
        self.runtime.queue = keep;
        let mut keep = VecDeque::new();
        for (job, id, at) in std::mem::take(&mut self.confirm) {
            if job.client == client { cancelled.push((job, id)); }
            else { keep.push_back((job, id, at)); }
        }
        self.confirm = keep;
        for (job, id) in cancelled {
            let reply = ToolResult::error("Cancelled by editor owner before execution.");
            self.log_end(id, &reply);
            self.deliver_reply(job.reply, reply);
        }
    }

    pub fn suspend_transports(&mut self) {
        if self.is_background_active() && (self.server_active() || self.has_work()) {
            self.stop_server();
        }
    }
    fn server_active(&self) -> bool {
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
}

impl Editor {
    pub(super) fn project_key(&self) -> Option<String> {
        let doc = &self.game.doc;
        if self.game.play.is_some() || self.start.visible || self.place_loading() {
            return None;
        }
        let key = if let Some(origin) = &doc.cloud {
            format!("place/{}", origin.place_id)
        } else {
            format!("file/{}", doc.path.as_ref()?.to_str()?)
        };
        Some(blake3::hash(key.as_bytes()).to_hex().to_string())
    }

    pub(super) fn admit(&mut self, job: Job) {
        let id = self.mcp.log_start(&job);
        let bytes = self.mcp.activity.front().map_or(0, |a| a.input_size);
        let rt = &self.mcp.runtime;
        let result = if rt.taken {
            Err("User has taken control of the editor.".into())
        } else if rt.journal.error.is_some() || !rt.journal.recovered.is_empty() {
            Err("Interrupted session requires recovery review before new calls.".into())
        } else if self.mcp.activity.iter().filter(|a| a.client == job.client && a.ok.is_none()).count() > 8 {
            Err("Client has eight outstanding operations. Wait for completion before retrying.".into())
        } else if rt.queue.len() + self.mcp.confirm.len() + self.mcp.pending.len() >= 32
            || rt.queue.iter().map(|q| q.bytes).sum::<usize>()
                + self
                    .mcp
                    .activity
                    .iter()
                    .filter(|a| a.approval.is_some() && a.ok.is_none() && !a.executed)
                    .map(|a| a.input_size)
                    .sum::<usize>()
                + bytes
                > 16 << 20
        {
            Err("MCP queue is full. Check the current operation before retrying.".into())
        } else if self.app_suspended && !policy::headless(&job.tool) {
            Err("This operation requires a visible editor.".into())
        } else {
            self.mcp_gate(&job)
        };
        if let Err(err) = result {
            self.mcp_finish(job.reply, id, ToolResult::error(err));
            return;
        }
        let stamp = (self.game.doc.id, self.game.doc.place_revision);
        let live = self.mcp_is_live();
        let writes = tools::find(&job.tool).is_some_and(|d| d.write);
        if cfg!(target_os = "android")
            && (writes || self.mcp.runtime.paused || self.mcp.runtime.writer.is_some())
        {
            let record = Record::new(id, &job.tool, &job.args, self.project_key(), stamp.1);
            self.mcp.runtime.journal.active.push(record);
            self.mcp.persist_queue();
            if self.mcp.runtime.journal.error.is_some() {
                self.mcp_finish(
                    job.reply,
                    id,
                    ToolResult::error(
                        "Operation journal unavailable. Review the queue before resuming.",
                    ),
                );
                return;
            }
        }
        self.mcp.runtime.queue.push_back(Queued {
            job,
            id,
            stamp,
            started: Instant::now(),
            bytes,
            confirmed: false,
            live,
        });
    }

    pub(super) fn pump(&mut self, ctx: &egui::Context) {
        let started = Instant::now();
        while self
            .mcp
            .runtime
            .queue
            .front()
            .is_some_and(|q| q.started.elapsed() > Duration::from_secs(90))
        {
            let q = self.mcp.runtime.queue.pop_front().unwrap();
            self.mcp_finish(
                q.job.reply,
                q.id,
                ToolResult::error("Expired in queue without running."),
            );
        }
        // Fairness is cooperative: a native tool is never torn down mid-transaction.
        for _ in 0..4 {
            if self.mcp.runtime.paused
                || self.mcp.runtime.taken
                || self.mcp.pending.len() >= 8
                || started.elapsed() >= Duration::from_millis(4)
            {
                break;
            }
            let Some(q) = self.mcp.runtime.queue.pop_front() else {
                break;
            };
            let write = tools::find(&q.job.tool).is_some_and(|d| d.write);
            if write && self.mcp.runtime.writer.is_some() {
                self.mcp.runtime.queue.push_front(q);
                break;
            }
            #[cfg(target_os = "android")]
            let low_memory = self.app_suspended && write && rustudio_core::android_ffi::low_memory();
            #[cfg(not(target_os = "android"))]
            let low_memory = false;
            let current = (self.game.doc.id, self.game.doc.place_revision);
            let gate = if !policy::valid_stamp(q.stamp, current, write)
                || (write && q.live != self.mcp_is_live())
            {
                Err("Project or revision changed while queued. Inspect current state before submitting again.".into())
            } else if self.app_suspended && !policy::headless(&q.job.tool) {
                Err("This operation requires a visible editor.".into())
            } else if !policy::background_write_allowed(self.app_suspended, write, low_memory) {
                Err("Android currently reports low system RAM (not disk storage). Background write did not run. Reads remain available; retry after RAM recovers.".into())
            } else if write
                && (self.drag.is_some() || self.pinch_scale.is_some() || self.place_loading())
            {
                Err("Editor busy. Finish the gesture or project load first.".into())
            } else {
                self.mcp_gate(&q.job)
            };
            match gate {
                Err(e) => self.mcp_finish(q.job.reply, q.id, ToolResult::error(e)),
                Ok(true) if !q.confirmed => {
                    if let Some(a) = self.mcp.activity.iter_mut().find(|a| a.id == q.id) {
                        a.approval = Some((q.stamp, q.live));
                    }
                    self.mcp.confirm.push_back((q.job, q.id, Instant::now()));
                    ctx.request_repaint();
                }
                Ok(_) => {
                    if write {
                        self.mcp.runtime.writer = Some(q.id)
                    }
                    self.mcp_run(q.job, q.id);
                }
            }
        }
        if !self.mcp.runtime.queue.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(if self.mcp.runtime.paused {
                500
            } else {
                25
            }));
        }
    }

    pub(super) fn approved(&mut self, job: Job, id: u64) {
        let Some((stamp, live)) = self
            .mcp
            .activity
            .iter()
            .find(|a| a.id == id)
            .and_then(|a| a.approval)
        else {
            self.mcp_finish(job.reply, id, ToolResult::error("Approval expired."));
            return;
        };
        let Some(a) = self.mcp.activity.iter_mut().find(|a| a.id == id) else {
            return;
        };
        a.approval = None;
        let bytes = a.input_size;
        self.mcp.runtime.queue.push_back(Queued {
            job,
            id,
            stamp,
            live,
            bytes,
            started: Instant::now(),
            confirmed: true,
        });
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::app::{Harness, RustudioApp};
    use crate::mcp::server::ReplySink;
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

    #[test]
    fn pause_then_real_create_and_guarded_undo() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.observer.spectate = true;
        ed.mcp.observer.follow = false;
        let selection_before = ed.game.doc.selection.clone();
        ed.mcp.runtime.paused = true;
        let rx = submit(
            ed,
            "create_instance",
            json!({"parent":"Workspace","class":"Part","name":"Observed"}),
        );
        ed.pump(&ctx);
        assert!(rx.try_recv().is_err());
        assert!(!ed.mcp.activity[0].executed);
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Observed").is_err());
        ed.mcp.runtime.paused = false;
        ed.pump(&ctx);
        let response = rx.try_recv().unwrap();
        assert!(!response.is_error, "{}", response.summary());
        assert!(ed.mcp.activity[0]
            .change
            .as_ref()
            .unwrap()
            .after
            .contains("Observed"));
        let observed = crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Observed").unwrap();
        assert!(ed.mcp.observer.has_marker(observed), "successful create must be observable");
        assert_eq!(ed.game.doc.selection, selection_before, "passive spectator must preserve user selection");
        assert!(ed.guarded_undo().is_some());
        let ws = ed.game.doc.workspace().unwrap();
        ed.game
            .doc
            .insert(ws, rbx_dom_weak::InstanceBuilder::new("Folder"));
        assert!(ed.guarded_undo().is_none());
    }

    #[test]
    fn camera_follow_selects_only_when_navigation_is_idle() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.observer.spectate = true;
        ed.mcp.observer.follow = true;
        let rx = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part","name":"Followed"}));
        ed.pump(&ctx);
        let response = rx.try_recv().unwrap();
        assert!(!response.is_error, "{}", response.summary());
        let followed = crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Followed").unwrap();
        assert_eq!(ed.game.doc.selection.as_slice(), &[followed]);
        ed.mobile_ui.joystick_active = true;
        let rx = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part","name":"WhileMoving"}));
        ed.pump(&ctx);
        let response = rx.try_recv().unwrap();
        assert!(!response.is_error, "{}", response.summary());
        let moving = crate::mcp::tree::resolve(&ed.game.doc, "Workspace.WhileMoving").unwrap();
        assert!(ed.mcp.observer.has_marker(moving));
        assert_eq!(ed.game.doc.selection.as_slice(), &[followed]);
    }

    #[test]
    fn native_transforms_preserve_unrelated_axes_and_selection_is_atomic() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        let ws = ed.game.doc.workspace().unwrap();
        let part = ed.game.doc.insert(
            ws,
            rbx_dom_weak::InstanceBuilder::new("Part").with_name("Target"),
        );
        let mut call = |tool: &str, args| {
            let rx = submit(ed, tool, args);
            ed.pump(&ctx);
            rx.try_recv().unwrap()
        };
        assert!(
            !call(
                "set_part_position",
                json!({"path":"Workspace.Target","position":[3,4,5]})
            )
            .is_error
        );
        assert!(
            !call(
                "set_part_orientation",
                json!({"path":"Workspace.Target","orientation":[0,90,0]})
            )
            .is_error
        );
        assert!(
            !call(
                "set_part_size",
                json!({"path":"Workspace.Target","size":[2,6,8]})
            )
            .is_error
        );
        assert!(
            call(
                "set_part_size",
                json!({"path":"Workspace.Target","size":[0,1,1]})
            )
            .is_error
        );
        assert!(!call("set_selection", json!({"paths":["Workspace.Target"]})).is_error);
        assert!(call("set_selection", json!({"paths":["Workspace","Missing"]})).is_error);
        assert_eq!(ed.game.doc.selection, vec![part]);
        let Some(rbx_dom_weak::types::Variant::CFrame(cf)) = ed.game.doc.prop(part, "CFrame")
        else {
            panic!()
        };
        let xf = rustudio_core::math::Xform::from_cframe(&cf);
        assert_eq!(xf.pos, glam::Vec3::new(3., 4., 5.));
        assert!((xf.orientation_deg().y - 90.).abs() < 0.001);
        assert_eq!(
            ed.game.doc.prop(part, "Size"),
            Some(rbx_dom_weak::types::Variant::Vector3(
                rbx_dom_weak::types::Vector3::new(2., 6., 8.)
            ))
        );
    }

    #[test]
    fn stale_approval_and_revoked_permissions_are_checked_at_dispatch() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.settings.confirm = crate::mcp::settings::Confirm::Writes;
        let args = json!({"parent":"Workspace","class":"Part","name":"Stale"});
        let rx = submit(ed, "create_instance", args.clone());
        ed.pump(&ctx);
        let id = ed.mcp.confirm.front().unwrap().1;
        let ws = ed.game.doc.workspace().unwrap();
        ed.game
            .doc
            .insert(ws, rbx_dom_weak::InstanceBuilder::new("Folder"));
        ed.mcp_answer(id, true);
        ed.pump(&ctx);
        assert!(rx.try_recv().unwrap().is_error);
        let denied = submit(ed, "create_instance", args);
        ed.mcp.settings.groups.edit = false;
        ed.pump(&ctx);
        assert!(denied.try_recv().unwrap().is_error);
        assert!(crate::mcp::tree::resolve(&ed.game.doc, "Workspace.Stale").is_err());
    }

    #[test]
    fn read_only_client_cannot_write_even_if_global_edit_is_on() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.runtime.read_only_clients.insert("native-test".into());
        let rev = ed.game.doc.place_revision;
        let write = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part"}));
        assert!(write.try_recv().unwrap().is_error);
        let read = submit(ed, "get_tree", json!({"path":"Workspace"}));
        ed.pump(&ctx);
        assert!(!read.try_recv().unwrap().is_error);
        assert_eq!(ed.game.doc.place_revision, rev);
        ed.mcp.runtime.read_only_clients.clear();
        let queued = submit(ed, "create_instance", json!({"parent":"Workspace","class":"Part"}));
        ed.mcp.runtime.read_only_clients.insert("native-test".into());
        ed.pump(&ctx);
        assert!(queued.try_recv().unwrap().is_error);
    }

    #[test]
    fn cancel_client_only_rejects_its_unstarted_calls() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.mcp.runtime.paused = true;
        let cancelled = submit(ed, "get_tree", json!({"path":"Workspace"}));
        let (tx, other) = channel();
        ed.admit(Job { tool: "get_tree".into(), client: "other-test".into(),
            args: json!({"path":"Workspace"}), reply: ReplySink::Channel(tx) });
        ed.mcp.cancel_client_queue("native-test");
        assert!(cancelled.try_recv().unwrap().is_error);
        assert!(other.try_recv().is_err());
        assert_eq!(ed.mcp.runtime.queue.len(), 1);
        ed.mcp.runtime.paused = false;
        ed.pump(&ctx);
        assert!(!other.try_recv().unwrap().is_error);
    }

    #[test]
    fn surface_rejection_and_takeover_leave_document_unchanged() {
        let ctx = egui::Context::default();
        let mut app = editor(&ctx);
        let ed = &mut app.ed;
        ed.app_suspended = true;
        let revision = ed.game.doc.place_revision;
        assert!(
            submit(ed, "screenshot", json!({}))
                .try_recv()
                .unwrap()
                .is_error
        );
        let read = submit(ed, "get_tree", json!({"path":"Workspace"}));
        ed.pump(&ctx);
        assert!(!read.try_recv().unwrap().is_error);
        let pending = submit(
            ed,
            "create_instance",
            json!({"parent":"Workspace","class":"Part"}),
        );
        ed.mcp.runtime.taken = true;
        ed.mcp.reject_queue("takeover");
        assert!(pending.try_recv().unwrap().is_error);
        assert!(
            submit(ed, "session_info", json!({}))
                .try_recv()
                .unwrap()
                .is_error
        );
        assert_eq!(ed.game.doc.place_revision, revision);
    }
}
