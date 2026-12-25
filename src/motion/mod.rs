//! Motion X: a video-editing workspace built on AbsentMotion's scene format and effect
//! catalog (Apache-2.0, see docs/MOTIONX.md).
//!
//! This is the editing side only: projects, layers, keyframes, effects, animation and
//! media, saved as AbsentMotion scene files. It does not render video; AbsentMotion's
//! C++/Skia engine is not part of this app.

pub mod anim;
pub mod api;
pub mod catalog;
pub mod fx;
pub mod gpu;
pub mod media;
pub mod persist;
pub mod scene;
pub mod ui;
pub mod view;
pub mod xml;

use std::path::PathBuf;

use scene::{MediaInfo, Scene};
use xml::Node;

const HISTORY_STEPS: usize = 100;
/// Undo memory, counted in XML elements across all snapshots.
const HISTORY_NODES: usize = if cfg!(target_os = "android") { 60_000 } else { 250_000 };

pub struct Studio {
    pub scene: Scene,
    undo: Vec<Node>,
    redo: Vec<Node>,
    /// Bumped by every change to the scene.
    pub version: u64,
    /// The project's folder name under `projects/`.
    pub project: String,
    pub file: Option<PathBuf>,
    /// Files or folders the person picked on screen this session.
    pub grants: Vec<PathBuf>,
    pub persist: persist::Persist,
    pub ui: ui::UiState,
}

impl Default for Studio {
    fn default() -> Self {
        Studio {
            scene: Scene::new("Untitled", 1080, 1920, 30, 5000, "#000000").expect("the default scene is valid"),
            undo: Vec::new(),
            redo: Vec::new(),
            version: 1,
            project: "untitled".into(),
            file: None,
            grants: Vec::new(),
            persist: persist::Persist::default(),
            ui: ui::UiState::default(),
        }
    }
}

/// A folder or file name made of letters, digits, spaces, `-`, `_` and `.`.
pub fn safe_name(s: &str, fallback: &str) -> String {
    let t: String = s.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') { c } else { '_' }).take(80).collect();
    let t = t.trim_matches(|c| c == '.' || c == ' ').to_string();
    if t.is_empty() {
        fallback.to_string()
    } else {
        t
    }
}

impl Studio {
    pub fn default_dir() -> PathBuf {
        rustudio_core::paths::data().join("motionx")
    }

    pub fn project_dir(&self) -> PathBuf {
        Self::default_dir().join("projects").join(&self.project)
    }

    /// Runs a change as one undo step. When it fails nothing changes.
    pub fn edit<T>(&mut self, f: impl FnOnce(&mut Scene) -> Result<T, String>) -> Result<T, String> {
        let before = self.scene.root.clone();
        match f(&mut self.scene) {
            Ok(v) => {
                if self.scene.root != before {
                    self.undo.push(before);
                    self.redo.clear();
                    self.trim_history();
                    self.version += 1;
                }
                Ok(v)
            }
            Err(e) => {
                self.scene.root = before;
                Err(e)
            }
        }
    }

    fn trim_history(&mut self) {
        let mut total: usize = self.undo.iter().map(Node::count).sum();
        while self.undo.len() > 1 && (self.undo.len() > HISTORY_STEPS || total > HISTORY_NODES) {
            total -= self.undo.remove(0).count();
        }
    }

    pub fn undo(&mut self) -> Result<(), String> {
        let prev = self.undo.pop().ok_or("Nothing to undo.")?;
        self.redo.push(std::mem::replace(&mut self.scene.root, prev));
        self.version += 1;
        Ok(())
    }

    pub fn redo(&mut self) -> Result<(), String> {
        let next = self.redo.pop().ok_or("Nothing to redo.")?;
        self.undo.push(std::mem::replace(&mut self.scene.root, next));
        self.version += 1;
        Ok(())
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    pub fn media_nodes(&self) -> impl Iterator<Item = &Node> {
        self.scene.root.children.iter().filter(|c| c.name == "media")
    }

    pub fn media(&self, name: &str) -> Option<MediaInfo> {
        media_in(&self.scene, name)
    }
}

/// The media entry named `name` (its title, or its uri).
pub fn media_in(scene: &Scene, name: &str) -> Option<MediaInfo> {
    let m = scene.root.children.iter().find(|c| c.name == "media" && (c.get("title").is_some_and(|t| t.eq_ignore_ascii_case(name)) || c.get("uri") == Some(name)))?;
    let int = |k: &str| m.get(k).and_then(|v| v.parse::<i64>().ok());
    let mime = m.get("type").unwrap_or("");
    let kind = if mime.starts_with("video") { "video" } else if mime.starts_with("audio") { "audio" } else { "image" };
    Some(MediaInfo { kind: kind.into(), uri: m.get("uri").unwrap_or_default().to_string(), width: int("width"), height: int("height"), duration_ms: int("duration") })
}
