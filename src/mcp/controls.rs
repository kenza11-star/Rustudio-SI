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

// Classify only client-reported names. Never infer the underlying model.
pub(super) fn platform_label(client: &str) -> &'static str {
    let n = client.to_ascii_lowercase();
    if n.contains("claude-code") || n.contains("claude code") { "Claude Code" }
    else if n.contains("codex") { "Codex" }
    else if n.contains("chatgpt") || n.contains("openai") { "ChatGPT / OpenAI" }
    else if n.contains("claude") || n.contains("anthropic") { "Claude" }
    else if n.contains("antigravity") { "Antigravity" }
    else if n.contains("gemini") { "Gemini" }
    else if n.contains("cursor") { "Cursor" }
    else if n.contains("windsurf") { "Windsurf" }
    else if n.contains("copilot") { "GitHub Copilot" }
    else if n.contains("opencode") { "OpenCode" }
    else if n.contains("cline") { "Cline" }
    else { "Unknown platform" }
}

pub(super) fn action_label(tool: &str) -> &'static str {
    match tool {
        "save_place" => "Save place",
        "save_to_roblox" | "publish_to_roblox" => "Save / publish to Roblox",
        "run_luau" => "Run Luau",
        "set_source" => "Edit script",
        "get_source" => "Read script",
        "set_selection" => "Select objects",
        "set_part_position" => "Move part",
        "set_part_orientation" => "Rotate part",
        "set_part_size" => "Resize part",
        "create_instance" => "Create instance",
        "clone_instance" => "Clone instance",
        "delete_instances" => "Delete instances",
        "set_properties" => "Edit properties",
        "get_tree" => "Inspect hierarchy",
        "get_properties" => "Read properties",
        "upload_asset" => "Upload asset",
        "set_camera" => "Move camera",
        _ if tool.starts_with("get_") => "Read editor data",
        _ => "MCP operation",
    }
}

pub(super) fn operation_target(args: &serde_json::Value) -> String {
    let mut target = ["path", "file", "parent", "project", "name"]
        .iter().find_map(|key| args.get(*key).and_then(|v| v.as_str()))
        .unwrap_or("").to_owned();
    // Keep the summary bounded and single-line. Never display script bodies or credentials here.
    target = target.replace(['\n', '\r', '\t'], " ");
    super::clip_text(&mut target, 160);
    target
}

#[cfg(test)]
mod display_tests {
    use super::*;
    #[test]
    fn labels_distinguish_known_clients_from_unknown_models() {
        assert_eq!(platform_label("claude-code 2.0 · abc123"), "Claude Code");
        assert_eq!(platform_label("Codex"), "Codex");
        assert_eq!(platform_label("generic MCP client"), "Unknown platform");
        assert_eq!(action_label("save_place"), "Save place");
        assert_eq!(action_label("run_luau"), "Run Luau");
    }
    #[test]
    fn target_summary_excludes_source_and_tokens() {
        let args = serde_json::json!({"path":"Workspace.Door","source":"secret","token":"secret"});
        assert_eq!(operation_target(&args), "Workspace.Door");
        assert_eq!(operation_target(&serde_json::json!({"source":"secret"})), "");
    }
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
            } else if android_ffi::keep_alive_starting() {
                "Starting service…"
            } else {
                "Off · notifications required"
            });
        });
        ui.small("Only data operations run while minimized. Android can still end the session. Stop background work to save battery.");
        if let Some((used, available)) = rustudio_core::platform::memory_stats_mb() {
            ui.small(format!("App RAM: {used} MiB · Available system RAM: {available} MiB"));
        }
        if let Some(available) = android_ffi::available_storage_mb() {
            ui.small(format!("Available storage: {available} MiB"));
        }
        if running && android_ffi::low_memory() {
            ui.label("System RAM pressure (not storage): minimized writes temporarily blocked. Reads remain available.");
        }
        ui.add_space(8.);
        ui.strong("Kyn-X permanent MCP");
        ui.label(&self.mcp.settings.gateway_origin);
        ui.collapsing("Custom MCP gateway", |ui| {
            ui.small("Use only a compatible gateway you control. It receives your private connection identity. Stop MCP before applying changes.");
            if self.mcp.wanted() { ui.small("Turn MCP off to change the gateway."); return; }
            let id = egui::Id::new("custom_gateway_origin");
            let mut input = ui.ctx().data(|d| d.get_temp::<String>(id))
                .unwrap_or_else(|| self.mcp.settings.gateway_origin.clone());
            ui.add(egui::TextEdit::singleline(&mut input).char_limit(260).hint_text("https://your-gateway.example"));
            let valid = super::policy::valid_gateway_origin(input.trim());
            if ui.add_enabled(valid, egui::Button::new("Apply custom gateway")).clicked() {
                self.mcp.settings.gateway_origin = input.trim().trim_end_matches('/').to_owned();
                *changed = true;
            }
            if ui.button("Restore my Vercel default").clicked() {
                input = super::gateway::ORIGIN.into();
                self.mcp.settings.gateway_origin = input.clone();
                *changed = true;
            }
            if !valid { ui.small("Enter a bare HTTPS domain; no /api/mcp suffix."); }
            ui.ctx().data_mut(|d| d.insert_temp(id, input));
        });
        ui.small("Private URL generated and saved on this device. Use a trusted network; the tunnel provider terminates TLS.");
        if let Some(g) = &self.mcp.gateway { ui.label(g.status()); }
        if let Some(url) = self.mcp.url() {
            if ui.button("Copy permanent MCP URL").clicked() {
                super::ui::copy_text(ui.ctx(), url);
            }
        } else {
            ui.small("Gateway identity unavailable. Check settings storage.");
        }
        ui.collapsing("Use existing permanent URL (optional)", |ui| {
            ui.small("Only needed once when moving from another installation. Stop the old MCP server first.");
            if self.mcp.wanted() {
                ui.small("Turn MCP Server off above before importing.");
                return;
            }
            let id = egui::Id::new("mcp_import_private_url");
            let mut input = ui.ctx().data(|d| d.get_temp::<String>(id)).unwrap_or_default();
            ui.add(egui::TextEdit::singleline(&mut input).password(true).char_limit(256).hint_text("Paste old permanent URL"));
            let code = super::policy::imported_gateway_code(&input).map(str::to_owned);
            if ui.add_enabled(code.is_some(), egui::Button::new("Use this URL")).clicked() {
                if let Some(code) = code {
                    self.mcp.settings.gateway_origin = super::gateway::ORIGIN.into();
                    self.mcp.settings.gateway_code = code;
                    self.mcp.settings.gateway_enabled = true;
                    self.mcp.settings.require_token = true;
                    *changed = true;
                    input.clear();
                }
            }
            if ui.button("Clear").clicked() { input.clear(); }
            ui.ctx().data_mut(|d| d.insert_temp(id, input));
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

    pub(super) fn mcp_recovery_status(&mut self, ui: &mut egui::Ui) {
        ui.strong("Save & recovery");
        let enabled = self.autosave.enabled && crate::studio_settings::auto_recovery_enabled();
        let status = if !enabled { "Off".into() }
            else if self.autosave.is_saving() { "Saving recovery snapshot".into() }
            else if let Some(age) = self.autosave.last_snapshot_age() {
                format!("Last successful snapshot · {}s ago", age.as_secs())
            } else { "No successful snapshot recorded in this session".into() };
        ui.label(status);
        if let Some(error) = self.autosave.last_snapshot_error() { ui.small(error); }
        if enabled {
            ui.small(format!("Auto-recovery interval: {}s", crate::autosave::autosave_interval().as_secs()));
        }
        #[cfg(not(target_arch = "wasm32"))]
        ui.horizontal_wrapped(|ui| {
            if ui.add_enabled(enabled && !self.autosave.is_saving(), egui::Button::new("Save recovery now")).clicked() {
                self.trigger_autosave_now();
            }
            if ui.button("Auto Saves").clicked() { self.autosave.open_browser(); }
        });
        ui.small("Recovery snapshots are local; they do not publish to Roblox.");
        ui.separator();
    }

    pub(super) fn control_center(&mut self, ui: &mut egui::Ui) {
        self.metrics(ui);
        if let Some(status) = self.autosave.status_badge() { ui.small(status); }
        ui.strong("Connected sessions");
        let clients = self.mcp.clients();
        if clients.is_empty() { ui.small("No recent MCP clients."); }
        for client in clients.iter().take(16) {
            let active = self.mcp.activity.iter().find(|a| a.client == client.name && a.ok.is_none());
            let last = self.mcp.activity.iter().find(|a| a.client == client.name);
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(color(&client.name), &client.name);
                    ui.small(platform_label(&client.name));
                });
                if let Some(a) = active {
                    let state = if a.executed { "Running" } else if a.approval.is_some() { "Waiting approval" } else { "Queued" };
                    ui.label(format!("{state} · {} · {:.1}s", action_label(&a.tool), a.started.elapsed().as_secs_f32()));
                    ui.small(&a.tool);
                    if !a.target.is_empty() { ui.small(&a.target); }
                } else if let Some(a) = last {
                    ui.small(format!("Idle · last: {} ({})", action_label(&a.tool), if a.ok == Some(true) { "OK" } else { "Failed" }));
                } else { ui.small("Idle · no recorded calls"); }
            });
        }
        if clients.len() > 16 { ui.small(format!("+{} more recent clients", clients.len() - 16)); }
        ui.collapsing("Client access & workload", |ui| {
            ui.small("Session labels are not authenticated model identities. Global permissions still apply. Started calls may finish.");
            for client in clients.iter().take(16) {
                let n = &client.name;
                let mut blocked = self.mcp.runtime.blocked_clients.contains(n);
                let mut read_only = self.mcp.runtime.read_only_clients.contains(n);
                let active = self.mcp.activity.iter().filter(|a| &a.client == n && a.ok.is_none()).count();
                ui.label(format!("{n} · {active} outstanding"));
                ui.horizontal_wrapped(|ui| {
                    if ui.checkbox(&mut blocked, "Block calls").changed() {
                        if blocked { self.mcp.runtime.blocked_clients.insert(n.clone()); }
                        else { self.mcp.runtime.blocked_clients.remove(n); }
                    }
                    if ui.checkbox(&mut read_only, "Read only").changed() {
                        if read_only { self.mcp.runtime.read_only_clients.insert(n.clone()); }
                        else { self.mcp.runtime.read_only_clients.remove(n); }
                    }
                    if ui.add_enabled(active > 0, egui::Button::new("Cancel queued calls")).clicked() {
                        self.mcp.cancel_client_queue(n);
                    }
                });
            }
            if ui.button("Reset session restrictions").clicked() {
                self.mcp.runtime.blocked_clients.clear();
                self.mcp.runtime.read_only_clients.clear();
            }
        });
        #[cfg(target_os = "android")]
        ui.collapsing("Graphics & battery presets", |ui| {
            use rustudio_core::rustudio_settings as settings;
            ui.small("Applies real renderer settings. These are persistent presets, not a measured battery-saving claim.");
            ui.label(format!("Quality: {} · Resolution: {}% · FPS: {}",
                settings::performance_value("quality"), settings::performance_value("resolution"),
                settings::performance_value("fps")));
            for (label, quality, resolution, detail, ssao, fps) in [
                ("Adaptive", "automatic", "75", "medium", "off", "60"),
                ("Battery saver", "manual", "50", "low", "off", "30"),
                ("High quality", "manual", "100", "high", "on", "60"),
            ] {
                if ui.button(label).clicked() {
                    for (key, value) in [("quality", quality), ("resolution", resolution),
                        ("detail", detail), ("ssao", ssao), ("fps", fps)] {
                        settings::set(key, Some(serde_json::Value::String(value.into())));
                    }
                    settings::flush();
                }
            }
        });
        ui.small("Names are reported by clients; exact AI model may not be available.");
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
            ui.checkbox(&mut o.spectate, "AI Control Cursor");
            ui.add_enabled(
                o.spectate,
                egui::Checkbox::new(&mut o.follow, "Follow camera"),
            );
            ui.add_enabled(
                o.spectate,
                egui::Checkbox::new(&mut o.instant_cursor, "Instant cursor (reduce motion)"),
            );
        });
        ui.separator();
        ui.strong("Live operations");
        let mut shown = 0;
        let mut hidden = 0;
        for a in self.mcp.activity.iter().filter(|a| a.ok.is_none()) {
            if shown == 5 {
                hidden += 1;
                continue;
            }
            shown += 1;
            let state = if a.executed {
                "Running"
            } else if a.approval.is_some() {
                "Waiting approval"
            } else {
                "Queued"
            };
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(color(&a.client), &a.client);
                ui.label(action_label(&a.tool));
                ui.small(format!("{state} · {:.1}s", a.started.elapsed().as_secs_f32()));
                if !a.target.is_empty() { ui.small(&a.target); }
            });
        }
        if shown == 0 {
            ui.small("No outstanding MCP operations.");
        } else {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        if hidden > 0 {
            ui.small(format!("+{hidden} more in the activity timeline"));
        }
        if let Some(a) = self.mcp.activity.iter().find(|a| a.background && a.ok.is_some()) {
            ui.small(format!("Last background operation · {} · {} · {} · {}",
                a.at, a.client, a.tool, if a.ok == Some(true) { "Completed" } else { "Failed" }));
        }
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
