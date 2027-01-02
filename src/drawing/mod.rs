//! Drawing Studio: a layered raster paint engine with brushes, eraser,
//! smudge and blur, paint bucket, gradients, shapes, selections, filters,
//! transforms, symmetry, undo/redo, and PNG/JPEG/.rsd files.
//!
//! The engine (everything except `ui`) is plain Rust with no GUI types, so
//! it runs the same from the on-screen tools and from MCP tool calls:
//! `api::call` is the MCP surface (tools named `draw_*`), `ui` is the
//! workspace screen. Both change one `Studio`, held by the editor.

pub mod access;
pub mod anim;
pub mod gif;
pub mod lettering;
pub mod palette;
pub mod mp4;
pub mod api;
pub mod b64;
#[cfg(test)]
mod bench;
pub mod blend;
pub mod brush;
pub mod color;
pub mod cut;
pub mod doc;
pub mod fill;
pub mod filters;
pub mod hand;
pub mod io;
pub mod ipv;
pub mod persist;
pub mod psd;
pub mod raster;
pub mod reference;
pub mod replay;
pub mod select;
pub mod tiles;
pub mod transform;
pub mod ui;
pub mod viewfx;

use brush::Brush;
use color::Rgba;
use doc::Drawing;
use reference::Reference;

/// Pixels copied from a layer (canvas-sized, premultiplied).
#[derive(Clone)]
pub struct Clip {
    pub px: Vec<u8>,
    pub w: usize,
    pub h: usize,
}

pub const DEFAULT_CANVAS: usize = 1024;

pub struct Studio {
    pub doc: Drawing,
    /// The working brush (a preset plus any changes).
    pub brush: Brush,
    pub color: Rgba,
    pub color2: Rgba,
    pub palette: Vec<Rgba>,
    /// Brushes the person or an agent saved by name.
    pub custom: Vec<brush::Brush>,
    pub clipboard: Option<Clip>,
    /// Where the picture was last saved or opened from.
    pub file: Option<String>,
    pub ui: ui::UiState,
    /// The picture the agent is asked to redraw; never part of the drawing.
    pub reference: Option<Reference>,
    /// Bumped whenever the reference is set or cleared.
    pub ref_epoch: u64,
    /// Bumped whenever the whole drawing is replaced.
    pub doc_epoch: u64,
    /// Folders the person picked on screen this session; MCP file tools may use them too.
    pub grants: Vec<std::path::PathBuf>,
    pub persist: persist::Persist,
    /// How the picture was made, step by step.
    pub replay: replay::Replay,
}

impl Default for Studio {
    fn default() -> Studio {
        let doc = Drawing::new(DEFAULT_CANVAS, DEFAULT_CANVAS, Some(Rgba::WHITE)).expect("the default canvas size is valid");
        Studio {
            doc,
            brush: brush::find_preset("G-Pen").unwrap_or_default(),
            color: Rgba::BLACK,
            color2: Rgba::WHITE,
            palette: default_palette(),
            custom: Vec::new(),
            clipboard: None,
            file: None,
            ui: ui::UiState::default(),
            reference: None,
            ref_epoch: 0,
            doc_epoch: 0,
            grants: Vec::new(),
            persist: persist::Persist::default(),
            replay: replay::Replay::default(),
        }
    }
}

pub fn default_palette() -> Vec<Rgba> {
    [
        "#000000", "#ffffff", "#e53935", "#fb8c00", "#fdd835", "#43a047", "#00acc1", "#1e88e5", "#5e35b1", "#d81b60", "#8d6e63", "#9e9e9e",
    ]
    .iter()
    .filter_map(|h| Rgba::from_hex(h))
    .collect()
}

impl Studio {
    /// Replaces the document (new canvas or opened file); tool settings stay.
    pub fn replace_doc(&mut self, doc: Drawing) {
        self.preserve_previous();
        self.doc = doc;
        self.doc_epoch += 1;
        self.ui.reset_view();
    }

    pub fn set_reference(&mut self, r: Option<Reference>) {
        self.reference = r;
        self.ref_epoch += 1;
    }

    pub fn swap_colors(&mut self) {
        std::mem::swap(&mut self.color, &mut self.color2);
    }

    pub fn add_swatch(&mut self, c: Rgba) {
        if !self.palette.contains(&c) {
            self.palette.push(c);
            if self.palette.len() > 64 {
                self.palette.remove(0);
            }
        }
    }

    /// Where drawings are kept by default.
    pub fn default_dir() -> std::path::PathBuf {
        rustudio_core::paths::data().join("drawings")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_studio_is_ready_to_draw() {
        let s = Studio::default();
        assert_eq!((s.doc.w, s.doc.h), (1024, 1024));
        assert_eq!(s.brush.name, "G-Pen");
        assert_eq!(s.color, Rgba::BLACK);
        assert!(s.palette.len() >= 12);
    }

    #[test]
    fn swatches_dedupe_and_swap_works() {
        let mut s = Studio::default();
        let n = s.palette.len();
        s.add_swatch(Rgba::BLACK);
        assert_eq!(s.palette.len(), n);
        s.add_swatch(Rgba::new(1, 2, 3, 255));
        assert_eq!(s.palette.len(), n + 1);
        s.swap_colors();
        assert_eq!(s.color, Rgba::WHITE);
    }
}
