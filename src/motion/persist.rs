//! Motion X autosave: the scene is written to `<motionx>/autosave/` after a quiet moment,
//! when the workspace is left and when the app quits, and restored lazily.

use std::path::{Path, PathBuf};

use serde_json::{json, Value as J};

use super::{scene::Scene, Studio};
use crate::drawing::access;

pub const IDLE_SECS: f64 = 2.0;
const RETRY_SECS: f64 = 30.0;

#[derive(Default)]
pub struct Persist {
    pub enabled: bool,
    dir: PathBuf,
    loaded: bool,
    saved: Option<u64>,
    seen: u64,
    changed_at: f64,
    retry_at: f64,
    pub last_error: Option<String>,
}

impl Studio {
    pub fn enable_autosave(&mut self, dir: &Path) {
        self.persist.enabled = true;
        self.persist.dir = dir.join("autosave");
    }

    pub fn ensure_loaded(&mut self) {
        if !self.persist.enabled || self.persist.loaded {
            return;
        }
        self.persist.loaded = true;
        let file = self.persist.dir.join("current.xml");
        if !file.exists() {
            return;
        }
        match std::fs::read_to_string(&file).map_err(|e| e.to_string()).and_then(|t| Scene::from_xml(&t)) {
            Ok(scene) => {
                self.scene = scene;
                self.version += 1;
                self.persist.saved = Some(self.version);
                self.persist.seen = self.version;
                let meta: J = std::fs::read_to_string(self.persist.dir.join("meta.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(J::Null);
                if let Some(p) = meta["project"].as_str() {
                    self.project = super::safe_name(p, "untitled");
                }
                self.file = meta["file"].as_str().map(PathBuf::from);
            }
            Err(e) => {
                let _ = std::fs::rename(&file, self.persist.dir.join("current.corrupt.xml"));
                self.persist.last_error = Some(format!("The autosave could not be restored and was kept as current.corrupt.xml: {e}"));
            }
        }
    }

    pub fn autosave_tick(&mut self, now: f64) {
        if !self.persist.enabled || !self.persist.loaded || self.persist.saved == Some(self.version) {
            return;
        }
        if self.persist.seen != self.version {
            self.persist.seen = self.version;
            self.persist.changed_at = now;
            return;
        }
        if now - self.persist.changed_at < IDLE_SECS || now < self.persist.retry_at {
            return;
        }
        if self.flush_autosave().is_err() {
            self.persist.retry_at = now + RETRY_SECS;
        }
    }

    pub fn flush_autosave(&mut self) -> Result<(), String> {
        if !self.persist.enabled || !self.persist.loaded || self.persist.saved == Some(self.version) {
            return Ok(());
        }
        let dir = self.persist.dir.clone();
        let result = (|| {
            std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
            access::write_atomic(&dir.join("current.xml"), self.scene.to_xml().as_bytes())?;
            let meta = json!({"project": self.project, "file": self.file.as_ref().map(|p| p.to_string_lossy())});
            access::write_atomic(&dir.join("meta.json"), meta.to_string().as_bytes())
        })();
        match &result {
            Ok(()) => {
                self.persist.saved = Some(self.version);
                self.persist.last_error = None;
            }
            Err(e) => self.persist.last_error = Some(e.clone()),
        }
        result
    }

    pub fn autosave_status(&self) -> J {
        json!({
            "enabled": self.persist.enabled,
            "saved": self.persist.enabled && self.persist.saved == Some(self.version),
            "error": self.persist.last_error,
        })
    }
}
