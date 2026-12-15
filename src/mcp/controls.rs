//! Optional controls inside the existing MCP dialog.
use super::{observe::color, ui::Tab};
use crate::app::Editor;
use rustudio_core::time::{Duration, Instant};

#[cfg(any(target_os = "android", target_os = "linux"))]
fn process_seconds() -> Option<f64> {
    // SAFETY: libc initializes the supplied timespec on success.
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) } != 0 {
        return None;
    }
    Some(time.tv_sec as f64 + time.tv_nsec as f64 * 1e-9)
}

impl Editor {
    #[cfg(target_os = "android")]
    pub(super) fn android_controls(&mut self, ui: &mut egui::Ui, changed: &mut bool) {
        use rustudio_core::android_ffi;
        ui.strong("Background editor");
        let running = android_ffi::keep_alive_running();
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(if running {
                    "Stop background work"
                } else {
                    "Start background work"
                })
                .clicked()
            {
                android_ffi::set_keep_alive(!running);
            }
            ui.label(if running {
                "Service active"
            } else {
                "Off · notifications required"
            });
        });
        ui.small("Only data operations run while minimized. Android can still end the session.");
        ui.add_space(8.);
        ui.collapsing("Permanent MCP gateway",|ui|{
            ui.small("Default: your Vercel gateway. Custom gateways must implement /api/register and /api/mcp/<code>. Only use a server you control: it receives the private code and tunnel token.");
            ui.small("LocalTunnel forwards requests over unencrypted TCP after HTTPS termination.");
            let s=&mut self.mcp.settings;
            ui.label("Gateway HTTPS origin");
            if ui.add_enabled(!s.gateway_enabled,egui::TextEdit::singleline(&mut s.gateway_origin).char_limit(260).hint_text(super::settings::DEFAULT_GATEWAY_ORIGIN)).changed(){*changed=true}
            if ui.add_enabled(!s.gateway_enabled,egui::Button::new("Use my Vercel default")).clicked(){
                s.gateway_origin=super::settings::DEFAULT_GATEWAY_ORIGIN.into(); *changed=true;
            }
            let valid_origin=super::policy::valid_gateway_origin(&s.gateway_origin);
            if !valid_origin {ui.small("Enter a bare HTTPS domain, without /api/mcp or other paths.");}
            if s.gateway_enabled {ui.small("Disable gateway before changing its address or code.");}
            if ui.add_enabled(!s.gateway_enabled,egui::TextEdit::singleline(&mut s.gateway_code).password(true).char_limit(128).hint_text("Private connect code")).changed(){*changed=true}
            let valid=super::policy::valid_code(&s.gateway_code);
            if !valid {ui.small("Use 32–128 letters, digits, underscores or hyphens.");}
            if !s.require_token {ui.small("Enable the bearer token to use this gateway.");}
            *changed|=ui.add_enabled(s.gateway_enabled || (s.require_token && valid && valid_origin),egui::Checkbox::new(&mut s.gateway_enabled,"Enable permanent URL")).changed();
            if let Some(g)=&self.mcp.gateway{
                ui.label(g.status());
            }
            if valid && valid_origin && ui.button("Copy permanent MCP URL").clicked(){
                super::ui::copy_text(ui.ctx(),format!("{}/api/mcp/{}",s.gateway_origin.trim_end_matches('/'),s.gateway_code));
            }
        });
        ui.add_space(12.);
        ui.separator();
    }

    fn metrics(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.mcp.observer;
        #[cfg(any(target_os = "android", target_os = "linux"))]
        if o.cpu
            .is_none_or(|(t, _)| t.elapsed() >= Duration::from_secs(1))
        {
            if let Some(now) = process_seconds() {
                if let Some((at, old)) = o.cpu.replace((Instant::now(), now)) {
                    o.percent = Some((now - old) * 100.0 / at.elapsed().as_secs_f64());
                }
            }
        }
        let mut stats = format!("{:.0} FPS", self.fps);
        if let Some((rss, _)) = rustudio_core::platform::memory_stats_mb() {
            stats += &format!("  ·  {rss} MiB RAM");
        }
        if let Some(cpu) = o.percent {
            stats += &format!("  ·  CPU {cpu:.0}%");
        }
        if let Some(ms) = self
            .mcp
            .activity
            .iter()
            .find(|a| a.executed && a.ms.is_some())
            .and_then(|a| a.ms)
        {
            stats += &format!("  ·  Last MCP {ms} ms");
        }
        ui.small(stats).on_hover_text("Process CPU per core. MCP measures editor queue to result, including approvals, excluding network time.");
        ui.ctx().request_repaint_after(Duration::from_secs(1));
    }

    pub(super) fn control_center(&mut self, ui: &mut egui::Ui) {
        ui.strong("AI Control Center");
        self.metrics(ui);
        let clients = self.mcp.clients();
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("{} recent client(s)", clients.len()));
            if let Some(status) = self.autosave.status_badge() {
                ui.small(status);
            }
        });
        for c in clients.iter().take(12) {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(color(&c.name), &c.name);
                let mut active = self.mcp.activity.iter()
                    .filter(|a| a.client == c.name && a.ok.is_none());
                if let Some(a) = active.next() {
                    let status = if a.executed { "Running" }
                        else if a.approval.is_some() { "Approval" }
                        else { "Queued" };
                    ui.label(format!("{status} · {}", a.tool));
                    let other = active.count();
                    if other > 0 { ui.small(format!("+{other} more")); }
                } else {
                    ui.small("No active call");
                }
            });
        }
        if clients.len() > 12 { ui.small("Additional clients are listed in Connect."); }
        ui.horizontal_wrapped(|ui| {
            let rt = &self.mcp.runtime;
            ui.label(format!(
                "{} queued · {} pending · {} approvals",
                rt.queue.len(),
                self.mcp.pending.len(),
                self.mcp.confirm.len()
            ));
            if ui.button("Permissions").clicked() {
                self.mcp.tab = Tab::Permissions;
            }
        });
        ui.horizontal_wrapped(|ui| {
            let paused = self.mcp.runtime.paused || self.mcp.runtime.taken;
            let ready = self.mcp.runtime.journal.error.is_none()
                && self.mcp.runtime.journal.recovered.is_empty();
            if ui
                .add_enabled(
                    !paused || ready,
                    egui::Button::new(if paused { "Resume" } else { "Pause" }),
                )
                .clicked()
            {
                self.mcp.runtime.paused = !paused;
                self.mcp.runtime.taken = false;
                self.mcp.persist_queue();
            }
            if ui.button("Take Over").clicked() {
                self.mcp.runtime.taken = true;
                self.mcp.runtime.paused = true;
                self.mcp.observer.spectate = false;
                self.mcp.observer.set_cursor_enabled(false);
                self.mcp.observer.clear_markers();
                self.mcp.allow_all = false;
                self.mcp
                    .reject_queue("The user took control. This operation did not run.");
            }
            if ui.button("Stop MCP").clicked() {
                self.mcp.settings.enabled = false;
                self.mcp.env_port = None;
                self.mcp.allow_all = false;
                self.mcp.stop_server();
                self.mcp.save_settings();
            }
            if let Some(act) = self.guarded_undo() {
                if ui.button(format!("Undo AI #{act}")).clicked()
                    && self.guarded_undo() == Some(act)
                {
                    self.mcp.observer.undo = None;
                    self.run_action("undo");
                }
            }
        });
        if self.mcp.runtime.taken {
            ui.label("You have control. New calls are declined.");
        }
        if !self.mcp.pending.is_empty() {
            ui.small("Already started operations may finish even after pause or takeover.");
        }
        ui.horizontal_wrapped(|ui| {
            let o = &mut self.mcp.observer;
            let mut cursor = o.cursor_enabled;
            if ui.checkbox(&mut cursor, "AI Control Cursor").changed() {
                o.set_cursor_enabled(cursor);
            }
            ui.checkbox(&mut o.spectate, "Spectate selections and edits");
            ui.add_enabled(
                o.spectate,
                egui::Checkbox::new(&mut o.follow, "Follow camera"),
            );
        });
        self.review_queue(ui);
        if !self.mcp.activity.is_empty() {
            ui.collapsing("Replay activity · view only", |ui| {
                let log = &self.mcp.activity;
                let selected = self
                    .mcp
                    .observer
                    .replay
                    .and_then(|id| log.iter().position(|a| a.id == id))
                    .unwrap_or(log.len() - 1);
                let mut index = log.len() - 1 - selected;
                ui.add(egui::Slider::new(&mut index, 0..=log.len() - 1).text("Event"));
                let event = &log[log.len() - 1 - index];
                self.mcp.observer.replay = Some(event.id);
                ui.colored_label(
                    color(&event.client),
                    format!("{} · {} · {}", event.at, event.client, event.tool),
                );
                if let Some(c) = &event.change {
                    ui.monospace(format!("{} → {}", c.before, c.after));
                }
                ui.label(&event.result);
            });
        }
        ui.separator();
    }

    fn review_queue(&mut self, ui: &mut egui::Ui) {
        let journal = &self.mcp.runtime.journal;
        if journal.error.is_none() && journal.recovered.is_empty() {
            return;
        }
        ui.strong("Interrupted session · check Auto Saves and the open project");
        if let Some(e) = &journal.error {
            ui.label(e);
        }
        let mut repeat = None;
        let project = self.project_key();
        for (i, r) in journal.recovered.iter().enumerate() {
            ui.label(format!(
                "{} · {} · revision {} · outcome unknown",
                r.tool, r.target, r.revision
            ));
            if r.read.is_some()
                && super::policy::recoverable(&r.tool, r.project.as_deref(), project.as_deref())
                && self.mcp.settings.groups.read
                && self.mcp.wanted()
                && !self.mcp.runtime.taken
                && ui
                    .button(format!("Inspect current state locally #{}", r.id))
                    .clicked()
            {
                repeat = Some(i)
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(i) = repeat {
            let record = &self.mcp.runtime.journal.recovered[i];
            let job = super::Job {
                tool: record.tool.clone(),
                args: record.read.clone().unwrap(),
                client: "Local review".into(),
                reply: super::ReplySink::Channel(std::sync::mpsc::channel().0),
            };
            if matches!(self.mcp_gate(&job), Ok(false)) {
                let act = self.mcp.log_start(&job);
                self.mcp_run(job, act);
            }
        }
        if ui.button("Dismiss interrupted records").clicked() {
            self.mcp.runtime.journal.recovered.clear();
            self.mcp.runtime.journal.error = None;
            self.mcp.persist_queue();
        }
    }
}
