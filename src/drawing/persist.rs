//! Keeps the drawing on disk so it survives a restart, a crash and Android
//! killing the app in the background.
//!
//! Everything goes to `<drawings folder>/autosave/`:
//! `current.rsd` (the layered drawing), `reference.png` (the reference picture),
//! `meta.json` (colors, palette, reference name) and `previous.rsd` (the drawing
//! that a `new` or `open` replaced, kept as a one-step safety net).
//!
//! Saving is off the hot path: it waits until the picture has been quiet for
//! `IDLE_SECS`, then encodes ONE layer per `autosave_tick` (fast PNG), so a frame
//! never pays for more than one layer, and no copy of the pixels is made. Any
//! change while a save is in progress starts it over. Files are written through a
//! temporary file and a rename. The caller supplies the clock (`now`, seconds), so
//! nothing here needs `Instant`.
//!
//! Loading is lazy (`ensure_loaded`, called by the first `draw_*` call or when the
//! screen opens), so the Roblox Studio workspace never pays for it.

use std::path::{Path, PathBuf};

use serde_json::{json, Value as J};

use super::color::Rgba;
use super::reference::Reference;
use super::{access, io, Studio};

pub const IDLE_SECS: f64 = 2.5;
const RETRY_SECS: f64 = 30.0;
const MAX_RESTORE_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Default)]
pub struct Persist {
    pub enabled: bool,
    dir: PathBuf,
    loaded: bool,
    saved: Option<(u64, u64)>,
    saved_ref: u64,
    seen: (u64, u64, u64),
    changed_at: f64,
    retry_at: f64,
    job: Option<Job>,
    pub last_error: Option<String>,
    pub last_saved: Option<f64>,
}

struct Job {
    key: (u64, u64),
    ref_epoch: u64,
    dirty_doc: bool,
    dirty_ref: bool,
    pngs: Vec<Vec<u8>>,
    ref_png: Option<Vec<u8>>,
    ref_done: bool,
}

fn has_content(d: &super::doc::Drawing) -> bool {
    d.layers.len() > 1 || d.layers.iter().any(|l| l.px.iter().skip(3).step_by(4).any(|a| *a != 0))
}

fn write_file(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    access::write_atomic(&dir.join(name), bytes)
}

impl Studio {
    /// Turns autosave on, keeping its files in `<dir>/autosave`.
    pub fn enable_autosave(&mut self, dir: &Path) {
        self.persist.enabled = true;
        self.persist.dir = dir.join("autosave");
    }

    fn autosave_dirty(&self) -> (bool, bool) {
        (self.persist.saved != Some((self.doc_epoch, self.doc.version)), self.persist.saved_ref != self.ref_epoch)
    }

    /// Loads the last autosave once (the drawing, reference and colors). A drawing
    /// that is already open is replaced only on this first call.
    pub fn ensure_loaded(&mut self) {
        if !self.persist.enabled || self.persist.loaded {
            return;
        }
        self.persist.loaded = true;
        let dir = self.persist.dir.clone();
        let rsd = dir.join("current.rsd");
        if rsd.exists() {
            match std::fs::metadata(&rsd).map_err(|e| e.to_string()).and_then(|m| if m.len() > MAX_RESTORE_BYTES { Err("the autosave is too large to restore".to_string()) } else { Ok(()) }).and_then(|_| std::fs::read_to_string(&rsd).map_err(|e| e.to_string())).and_then(|t| io::from_rsd(&t)) {
                Ok(doc) => {
                    self.doc = doc;
                    self.doc_epoch += 1;
                    self.ui.reset_view();
                    self.persist.saved = Some((self.doc_epoch, self.doc.version));
                }
                Err(e) => {
                    let _ = std::fs::rename(&rsd, dir.join("current.corrupt.rsd"));
                    self.persist.last_error = Some(format!("The autosave could not be restored and was kept as current.corrupt.rsd: {e}"));
                }
            }
        }
        let meta: J = std::fs::read_to_string(dir.join("meta.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(J::Null);
        if let Some(c) = meta["color"].as_str().and_then(Rgba::from_hex) {
            self.color = c;
        }
        if let Some(c) = meta["color2"].as_str().and_then(Rgba::from_hex) {
            self.color2 = c;
        }
        for saved in meta["brushes"].as_array().into_iter().flatten().take(32) {
            let mut b = self.brush.clone();
            let mut settings = saved.clone();
            settings.as_object_mut().map(|o| o.remove("preset"));
            if super::api::apply_brush(&mut b, &settings).is_ok() {
                if let Some(n) = saved["name"].as_str() {
                    b.name = n.to_string();
                    self.custom.push(b);
                }
            }
        }
        if let Some(p) = meta["palette"].as_array() {
            let v: Vec<Rgba> = p.iter().filter_map(|c| c.as_str().and_then(Rgba::from_hex)).take(64).collect();
            if !v.is_empty() {
                self.palette = v;
            }
        }
        if meta["file"].is_string() {
            self.file = meta["file"].as_str().map(String::from);
        }
        let png = dir.join("reference.png");
        if png.exists() && meta["reference"].is_object() {
            let loaded = std::fs::metadata(&png)
                .map_err(|e| e.to_string())
                .and_then(|m| if m.len() > access::MAX_READ_BYTES { Err("too large".to_string()) } else { std::fs::read(&png).map_err(|e| e.to_string()) })
                .and_then(|b| io::decode_image(&b))
                .and_then(|(w, h, px)| Reference::new(meta["reference"]["name"].as_str().unwrap_or("reference"), meta["reference"]["source"].as_str().map(String::from), w, h, &px));
            match loaded {
                Ok(mut r) => {
                    if let Some(o) = meta["reference"]["original"].as_array() {
                        if let (Some(w), Some(h)) = (o.first().and_then(J::as_u64), o.get(1).and_then(J::as_u64)) {
                            r.original = (w as usize, h as usize);
                        }
                    }
                    self.reference = Some(r);
                    self.ref_epoch += 1;
                    self.persist.saved_ref = self.ref_epoch;
                }
                Err(e) => self.persist.last_error = Some(format!("The reference could not be restored: {e}")),
            }
        }
        self.persist.seen = (self.doc_epoch, self.doc.version, self.ref_epoch);
    }

    /// Called every frame (cheap when nothing changed) with the clock in seconds.
    pub fn autosave_tick(&mut self, now: f64) {
        if !self.persist.enabled || !self.persist.loaded {
            return;
        }
        let (dirty_doc, dirty_ref) = self.autosave_dirty();
        if !dirty_doc && !dirty_ref {
            self.persist.job = None;
            return;
        }
        let seen = (self.doc_epoch, self.doc.version, self.ref_epoch);
        if self.persist.seen != seen {
            self.persist.seen = seen;
            self.persist.changed_at = now;
            self.persist.job = None;
            return;
        }
        if now - self.persist.changed_at < IDLE_SECS || now < self.persist.retry_at {
            return;
        }
        if self.persist.job.is_none() {
            self.persist.job = Some(Job { key: (self.doc_epoch, self.doc.version), ref_epoch: self.ref_epoch, dirty_doc, dirty_ref, pngs: Vec::new(), ref_png: None, ref_done: !dirty_ref });
        }
        let mut job = self.persist.job.take().expect("the job was just made");
        let step = self.autosave_step(&mut job);
        match step {
            Ok(false) => self.persist.job = Some(job),
            Ok(true) => match self.autosave_commit(job) {
                Ok(()) => {
                    self.persist.last_error = None;
                    self.persist.last_saved = Some(now);
                }
                Err(e) => {
                    self.persist.last_error = Some(e);
                    self.persist.retry_at = now + RETRY_SECS;
                }
            },
            Err(e) => {
                self.persist.last_error = Some(e);
                self.persist.retry_at = now + RETRY_SECS;
            }
        }
    }

    /// One unit of work. True when everything is encoded.
    fn autosave_step(&self, job: &mut Job) -> Result<bool, String> {
        if job.dirty_doc && job.pngs.len() < self.doc.layers.len() {
            job.pngs.push(io::layer_png(&self.doc, job.pngs.len(), true)?);
            return Ok(false);
        }
        if !job.ref_done {
            job.ref_png = match &self.reference {
                Some(r) => Some(io::encode_png_fast(&r.to_rgba(), r.w, r.h)?),
                None => None,
            };
            job.ref_done = true;
            return Ok(false);
        }
        Ok(true)
    }

    fn autosave_commit(&mut self, job: Job) -> Result<(), String> {
        let dir = self.persist.dir.clone();
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if job.dirty_doc {
            let text = io::assemble_rsd(&self.doc, &job.pngs)?;
            write_file(&dir, "current.rsd", text.as_bytes())?;
        }
        if job.dirty_ref {
            match &job.ref_png {
                Some(png) => write_file(&dir, "reference.png", png)?,
                None => {
                    let _ = std::fs::remove_file(dir.join("reference.png"));
                }
            }
        }
        let meta = json!({
            "format": "rustudio-drawing-autosave",
            "version": 1,
            "color": self.color.to_hex(),
            "color2": self.color2.to_hex(),
            "palette": self.palette.iter().map(|c| c.to_hex()).collect::<Vec<_>>(),
            "brushes": self.custom.iter().map(super::api::brush_json).collect::<Vec<_>>(),
            "file": self.file,
            "reference": self.reference.as_ref().map(|r| json!({"name": r.name, "source": r.source, "original": [r.original.0, r.original.1]})),
        });
        write_file(&dir, "meta.json", meta.to_string().as_bytes())?;
        self.persist.saved = Some(job.key);
        self.persist.saved_ref = job.ref_epoch;
        Ok(())
    }

    /// Saves now, all at once, if anything is unsaved. For leaving the workspace and
    /// before a drawing is replaced.
    pub fn flush_autosave(&mut self) -> Result<(), String> {
        if !self.persist.enabled || !self.persist.loaded {
            return Ok(());
        }
        let (dirty_doc, dirty_ref) = self.autosave_dirty();
        if !dirty_doc && !dirty_ref {
            return Ok(());
        }
        let mut job = Job { key: (self.doc_epoch, self.doc.version), ref_epoch: self.ref_epoch, dirty_doc, dirty_ref, pngs: Vec::new(), ref_png: None, ref_done: !dirty_ref };
        let r = (|| {
            while !self.autosave_step(&mut job)? {}
            self.autosave_commit(job)
        })();
        match &r {
            Ok(()) => self.persist.last_error = None,
            Err(e) => self.persist.last_error = Some(e.clone()),
        }
        r
    }

    /// Before a new or opened drawing replaces this one: save it, then keep the old
    /// file as previous.rsd (only when it has something on it).
    pub(super) fn preserve_previous(&mut self) {
        if !self.persist.enabled || !self.persist.loaded || !has_content(&self.doc) {
            return;
        }
        if self.flush_autosave().is_ok() {
            let dir = &self.persist.dir;
            let _ = std::fs::rename(dir.join("current.rsd"), dir.join("previous.rsd"));
            // current.rsd is gone until the new drawing is saved; make that happen.
            self.persist.saved = None;
        }
    }

    pub fn autosave_status(&self) -> J {
        let (dd, dr) = self.autosave_dirty();
        json!({
            "enabled": self.persist.enabled,
            "saved": self.persist.enabled && !dd && !dr,
            "folder": self.persist.dir.to_string_lossy(),
            "previous_drawing": self.persist.enabled && self.persist.dir.join("previous.rsd").exists(),
            "error": self.persist.last_error,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::api;
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rsd-persist-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn studio(d: &Path) -> Studio {
        let mut s = Studio::default();
        s.replace_doc(super::super::doc::Drawing::new(48, 32, Some(Rgba::WHITE)).unwrap());
        s.enable_autosave(d);
        s.ensure_loaded();
        s
    }

    fn run(s: &mut Studio, tool: &str, a: J) {
        api::call(s, tool, &a).unwrap_or_else(|e| panic!("{tool}: {e}"));
    }

    fn tick_until_saved(s: &mut Studio, start: f64) -> f64 {
        let mut now = start;
        for _ in 0..40 {
            now += 1.0;
            s.autosave_tick(now);
            if s.autosave_status()["saved"] == true {
                return now;
            }
        }
        panic!("never saved: {}", s.autosave_status());
    }

    #[test]
    fn a_drawing_is_saved_after_a_quiet_moment_and_comes_back() {
        let d = dir("roundtrip");
        let mut s = studio(&d);
        s.autosave_tick(0.0);
        run(&mut s, "draw_layer", json!({"action": "add", "name": "Top"}));
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#336699"}));
        run(&mut s, "draw_color", json!({"color": "#aa5500", "secondary": "#00aa55"}));
        run(&mut s, "draw_brush", json!({"preset": "Charcoal", "size": 31}));
        run(&mut s, "draw_brush", json!({"action": "save", "name": "Mine"}));
        s.autosave_tick(1.0);
        s.autosave_tick(2.0);
        assert!(!d.join("autosave/current.rsd").exists(), "nothing is written while the picture is still changing");
        let now = tick_until_saved(&mut s, 3.0);
        assert!(now >= 3.0 + IDLE_SECS - 1.0);
        assert!(d.join("autosave/current.rsd").exists() && d.join("autosave/meta.json").exists());
        assert!(!d.join("autosave/reference.png").exists());

        let mut back = Studio::default();
        back.enable_autosave(&d);
        back.ensure_loaded();
        assert_eq!((back.doc.w, back.doc.h, back.doc.layers.len()), (48, 32, 2));
        assert_eq!(back.doc.layers[1].px, s.doc.layers[1].px, "every pixel is back");
        assert_eq!(back.color.to_hex(), "#aa5500");
        assert_eq!(back.custom, s.custom, "saved brushes come back exactly");
        assert_eq!(back.color2.to_hex(), "#00aa55");
        assert_eq!(back.autosave_status()["saved"], true, "what was just restored is not saved again");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_change_during_a_save_starts_it_over_and_the_last_picture_wins() {
        let d = dir("restart");
        let mut s = studio(&d);
        s.autosave_tick(0.0);
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#ff0000"}));
        s.autosave_tick(1.0);
        s.autosave_tick(10.0);
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#00ff00"}));
        tick_until_saved(&mut s, 11.0);
        let mut back = Studio::default();
        back.enable_autosave(&d);
        back.ensure_loaded();
        assert_eq!(&back.doc.layers[0].px[0..4], &[0, 255, 0, 255]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_reference_is_saved_and_restored_with_its_name() {
        let d = dir("reference");
        let mut s = studio(&d);
        let rgba: Vec<u8> = (0..4 * 4).flat_map(|_| [10u8, 200, 30, 255]).collect();
        s.reference = Some(Reference::new("cat.png", Some("/x/cat.png".into()), 4, 4, &rgba).unwrap());
        s.ref_epoch += 1;
        s.autosave_tick(0.0);
        tick_until_saved(&mut s, 1.0);
        assert!(d.join("autosave/reference.png").exists());
        let mut back = Studio::default();
        back.enable_autosave(&d);
        back.ensure_loaded();
        let r = back.reference.as_ref().expect("the reference came back");
        assert_eq!((r.name.as_str(), r.w, r.h), ("cat.png", 4, 4));
        assert_eq!(r.sample(4, 4, 1.0, 1.0, 0.0), Some([10, 200, 30]));
        s.reference = None;
        s.ref_epoch += 1;
        s.autosave_tick(100.0);
        tick_until_saved(&mut s, 101.0);
        assert!(!d.join("autosave/reference.png").exists(), "clearing the reference clears the file");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn replacing_a_drawing_keeps_the_old_one_as_previous() {
        let d = dir("previous");
        let mut s = studio(&d);
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#123456"}));
        s.replace_doc(super::super::doc::Drawing::new(16, 16, Some(Rgba::WHITE)).unwrap());
        assert!(d.join("autosave/previous.rsd").exists(), "the work that was just replaced is kept even if it was never idle");
        let kept = io::from_rsd(&std::fs::read_to_string(d.join("autosave/previous.rsd")).unwrap()).unwrap();
        assert_eq!(&kept.layers[0].px[0..4], &[0x12, 0x34, 0x56, 255]);
        s.replace_doc(super::super::doc::Drawing::new(8, 8, Some(Rgba::WHITE)).unwrap());
        let still = io::from_rsd(&std::fs::read_to_string(d.join("autosave/previous.rsd")).unwrap()).unwrap();
        assert_eq!(still.w, 48, "replacing an empty drawing does not overwrite the safety copy");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn a_damaged_autosave_is_set_aside_not_overwritten() {
        let d = dir("corrupt");
        std::fs::create_dir_all(d.join("autosave")).unwrap();
        std::fs::write(d.join("autosave/current.rsd"), "{broken").unwrap();
        let mut s = Studio::default();
        s.enable_autosave(&d);
        s.ensure_loaded();
        assert!(d.join("autosave/current.corrupt.rsd").exists());
        assert!(s.autosave_status()["error"].as_str().unwrap().contains("corrupt"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn flush_saves_everything_at_once_and_off_means_off() {
        let d = dir("flush");
        let mut s = studio(&d);
        run(&mut s, "draw_fill", json!({"mode": "all", "color": "#ff00ff"}));
        s.flush_autosave().unwrap();
        assert_eq!(s.autosave_status()["saved"], true);
        let mut off = Studio::default();
        off.autosave_tick(0.0);
        off.ensure_loaded();
        assert!(off.flush_autosave().is_ok());
        assert_eq!(off.autosave_status()["enabled"], false);
        let _ = std::fs::remove_dir_all(&d);
    }
}
