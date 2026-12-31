//! The drawing document: layers, selection, symmetry, undo history and the
//! compositor. Pixels are premultiplied RGBA8, row-major, one `Vec<u8>` per
//! layer. Every change that reaches pixels goes through `Drawing::edit` (so
//! it respects locks and the selection and lands in the history) or through
//! the structural methods below.

use super::tiles::Tiles;
use super::blend::{blend_over, Blend};
use super::color::Rgba;

pub const MAX_DIM: usize = 8192;
/// A phone has far less memory than a desktop, so its canvas, layer and undo budgets are smaller.
pub const MAX_PIXELS: usize = if cfg!(target_os = "android") { 8_388_608 } else { 16_777_216 };
pub const MAX_LAYERS: usize = 64;
const HISTORY_BYTES: usize = if cfg!(target_os = "android") { 96 * 1024 * 1024 } else { 256 * 1024 * 1024 };
/// All layers of one drawing together.
const LAYER_BYTES: usize = if cfg!(target_os = "android") { 480_000_000 } else { 1_200_000_000 };

// ── Rectangles ───────────────────────────────────────────────────────────────

/// Half-open pixel rectangle; empty when x1 <= x0 or y1 <= y0.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct IRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl IRect {
    pub const EMPTY: IRect = IRect { x0: 0, y0: 0, x1: 0, y1: 0 };

    pub fn new(x0: i32, y0: i32, x1: i32, y1: i32) -> IRect {
        IRect { x0, y0, x1, y1 }
    }

    pub fn is_empty(&self) -> bool {
        self.x1 <= self.x0 || self.y1 <= self.y0
    }

    pub fn width(&self) -> usize {
        (self.x1 - self.x0).max(0) as usize
    }

    pub fn height(&self) -> usize {
        (self.y1 - self.y0).max(0) as usize
    }

    pub fn union(self, o: IRect) -> IRect {
        if self.is_empty() {
            return o;
        }
        if o.is_empty() {
            return self;
        }
        IRect::new(self.x0.min(o.x0), self.y0.min(o.y0), self.x1.max(o.x1), self.y1.max(o.y1))
    }

    pub fn intersect(self, o: IRect) -> IRect {
        let r = IRect::new(self.x0.max(o.x0), self.y0.max(o.y0), self.x1.min(o.x1), self.y1.min(o.y1));
        if r.is_empty() {
            IRect::EMPTY
        } else {
            r
        }
    }

    pub fn clamp_to(self, w: usize, h: usize) -> IRect {
        self.intersect(IRect::new(0, 0, w as i32, h as i32))
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x0 && x < self.x1 && y >= self.y0 && y < self.y1
    }
}

// ── Layers ───────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct LayerProps {
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: Blend,
    pub locked: bool,
    pub alpha_lock: bool,
    pub clip: bool,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u32,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,
    pub blend: Blend,
    /// No edits at all (like Ibis Paint's lock).
    pub locked: bool,
    /// Painting keeps the layer's existing transparency.
    pub alpha_lock: bool,
    /// Clipped to the alpha of the layer below it.
    pub clip: bool,
    pub px: Vec<u8>,
}

impl Layer {
    pub fn new(id: u32, name: &str, w: usize, h: usize) -> Layer {
        Layer {
            id,
            name: name.to_string(),
            visible: true,
            opacity: 1.0,
            blend: Blend::Normal,
            locked: false,
            alpha_lock: false,
            clip: false,
            px: vec![0; w * h * 4],
        }
    }

    pub fn props(&self) -> LayerProps {
        LayerProps {
            name: self.name.clone(),
            visible: self.visible,
            opacity: self.opacity,
            blend: self.blend,
            locked: self.locked,
            alpha_lock: self.alpha_lock,
            clip: self.clip,
        }
    }

    pub fn set_props(&mut self, p: &LayerProps) {
        self.name = p.name.clone();
        self.visible = p.visible;
        self.opacity = p.opacity;
        self.blend = p.blend;
        self.locked = p.locked;
        self.alpha_lock = p.alpha_lock;
        self.clip = p.clip;
    }
}

// ── Selection ────────────────────────────────────────────────────────────────

/// A canvas-sized coverage mask (0 = outside, 255 = fully selected).
#[derive(Clone, Debug, PartialEq)]
pub struct Selection {
    pub mask: Vec<u8>,
}

impl Selection {
    pub fn empty(w: usize, h: usize) -> Selection {
        Selection { mask: vec![0; w * h] }
    }

    pub fn full(w: usize, h: usize) -> Selection {
        Selection { mask: vec![255; w * h] }
    }

    pub fn is_empty(&self) -> bool {
        self.mask.iter().all(|m| *m == 0)
    }

    pub fn bounds(&self, w: usize, h: usize) -> IRect {
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for y in 0..h {
            let row = &self.mask[y * w..(y + 1) * w];
            if let Some(first) = row.iter().position(|m| *m != 0) {
                let last = row.iter().rposition(|m| *m != 0).unwrap_or(first);
                x0 = x0.min(first as i32);
                x1 = x1.max(last as i32 + 1);
                y0 = y0.min(y as i32);
                y1 = y1.max(y as i32 + 1);
            }
        }
        if x1 <= x0 {
            IRect::EMPTY
        } else {
            IRect::new(x0, y0, x1, y1)
        }
    }
}

// ── Symmetry ─────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Symmetry {
    None,
    /// Mirror left/right across the vertical center line.
    Horizontal,
    /// Mirror top/bottom across the horizontal center line.
    Vertical,
    Both,
    /// n copies rotated around the canvas center (2..=16).
    Radial(u8),
}

impl Symmetry {
    pub fn name(self) -> String {
        match self {
            Symmetry::None => "none".into(),
            Symmetry::Horizontal => "horizontal".into(),
            Symmetry::Vertical => "vertical".into(),
            Symmetry::Both => "both".into(),
            Symmetry::Radial(n) => format!("radial:{n}"),
        }
    }

    /// Every position a dab at (x, y) is also stamped at, with the tip's
    /// extra rotation in degrees and whether the tip is mirrored. The first
    /// entry is always the original.
    pub fn copies(self, w: usize, h: usize, x: f32, y: f32) -> Vec<(f32, f32, f32, bool)> {
        let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
        let mut v = vec![(x, y, 0.0, false)];
        match self {
            Symmetry::None => {}
            Symmetry::Horizontal => v.push((2.0 * cx - x, y, 0.0, true)),
            Symmetry::Vertical => v.push((x, 2.0 * cy - y, 0.0, true)),
            Symmetry::Both => {
                v.push((2.0 * cx - x, y, 0.0, true));
                v.push((x, 2.0 * cy - y, 0.0, true));
                v.push((2.0 * cx - x, 2.0 * cy - y, 180.0, false));
            }
            Symmetry::Radial(n) => {
                let n = n.clamp(2, 16) as usize;
                for k in 1..n {
                    let a = std::f32::consts::TAU * k as f32 / n as f32;
                    let (s, c) = a.sin_cos();
                    let (dx, dy) = (x - cx, y - cy);
                    v.push((cx + dx * c - dy * s, cy + dx * s + dy * c, a.to_degrees(), false));
                }
            }
        }
        v
    }
}

// ── History ──────────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct CanvasState {
    pub w: usize,
    pub h: usize,
    pub layers: Vec<Layer>,
    pub active: usize,
    pub selection: Option<Selection>,
}

/// A layer kept by the history, its pixels in sparse tiles.
struct Stash {
    bare: Layer,
    px: Tiles,
}

impl Stash {
    fn new(mut layer: Layer, w: usize, h: usize) -> Stash {
        let px = Tiles::from_dense(&std::mem::take(&mut layer.px), w, h);
        Stash { bare: layer, px }
    }
    fn restore(&self) -> Layer {
        let mut l = self.bare.clone();
        l.px = self.px.to_dense();
        l
    }
}

enum Entry {
    Pixels { layer: u32, rect: IRect, before: Vec<u8>, after: Vec<u8> },
    Props { layer: u32, before: LayerProps, after: LayerProps },
    Insert { index: usize, layer: Stash },
    Remove { index: usize, layer: Stash },
    Move { from: usize, to: usize },
    Canvas { before: Box<CanvasState>, after: Box<CanvasState> },
    Selection { before: Option<Selection>, after: Option<Selection> },
    Group(Vec<Entry>),
}

impl Entry {
    fn bytes(&self) -> usize {
        match self {
            Entry::Pixels { before, after, .. } => before.len() + after.len(),
            Entry::Insert { layer, .. } | Entry::Remove { layer, .. } => layer.px.memory_bytes(),
            Entry::Canvas { before, after } => {
                let n = |s: &CanvasState| s.layers.iter().map(|l| l.px.len()).sum::<usize>() + s.selection.as_ref().map_or(0, |m| m.mask.len());
                n(before) + n(after)
            }
            Entry::Selection { before, after } => before.as_ref().map_or(0, |m| m.mask.len()) + after.as_ref().map_or(0, |m| m.mask.len()),
            Entry::Group(v) => v.iter().map(Entry::bytes).sum(),
            _ => 64,
        }
    }
}

#[derive(Default)]
struct History {
    undo: Vec<Entry>,
    redo: Vec<Entry>,
    bytes: usize,
}

// ── The document ─────────────────────────────────────────────────────────────

pub struct Drawing {
    pub w: usize,
    pub h: usize,
    /// Bottom to top.
    pub layers: Vec<Layer>,
    pub active: usize,
    /// The paper under all layers; None shows as transparent.
    pub paper: Option<Rgba>,
    pub selection: Option<Selection>,
    pub symmetry: Symmetry,
    /// Timeline keys for tweening; not part of undo.
    pub anim: super::anim::Anim,
    /// Bumped by every change to pixels or structure.
    pub version: u64,
    /// Union of what changed since `take_dirty`.
    dirty: IRect,
    next_id: u32,
    history: History,
    group: Option<Vec<Entry>>,
    group_depth: u32,
}

pub fn check_size(w: usize, h: usize) -> Result<(), String> {
    if w == 0 || h == 0 {
        return Err("The canvas needs a width and height of at least 1.".into());
    }
    if w > MAX_DIM || h > MAX_DIM || w * h > MAX_PIXELS {
        return Err(format!("The canvas is too large: at most {MAX_DIM} px a side and {MAX_PIXELS} pixels in all."));
    }
    Ok(())
}

impl Drawing {
    pub fn new(w: usize, h: usize, paper: Option<Rgba>) -> Result<Drawing, String> {
        check_size(w, h)?;
        let mut d = Drawing {
            w,
            h,
            layers: Vec::new(),
            active: 0,
            paper,
            selection: None,
            symmetry: Symmetry::None,
            anim: Default::default(),
            version: 1,
            dirty: IRect::new(0, 0, w as i32, h as i32),
            next_id: 1,
            history: History::default(),
            group: None,
            group_depth: 0,
        };
        let id = d.alloc_id();
        d.layers.push(Layer::new(id, "Layer 1", w, h));
        Ok(d)
    }

    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub fn bump(&mut self, rect: IRect) {
        self.version += 1;
        self.dirty = self.dirty.union(rect.clamp_to(self.w, self.h));
    }

    fn bump_all(&mut self) {
        let r = IRect::new(0, 0, self.w as i32, self.h as i32);
        self.bump(r);
    }

    /// What changed since the last call (for partial texture uploads).
    pub fn take_dirty(&mut self) -> IRect {
        std::mem::take(&mut self.dirty)
    }

    pub fn layer_index(&self, id: u32) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    pub fn active_layer(&self) -> &Layer {
        &self.layers[self.active.min(self.layers.len() - 1)]
    }

    pub fn memory_bytes(&self) -> usize {
        self.layers.iter().map(|l| l.px.len()).sum()
    }

    // ── history plumbing ────────────────────────────────────────────────────

    fn record(&mut self, e: Entry) {
        if let Some(g) = self.group.as_mut() {
            g.push(e);
            return;
        }
        self.push_history(e);
    }

    fn push_history(&mut self, e: Entry) {
        self.history.redo.clear();
        self.history.bytes += e.bytes();
        self.history.undo.push(e);
        while self.history.bytes > HISTORY_BYTES && self.history.undo.len() > 1 {
            let old = self.history.undo.remove(0);
            self.history.bytes = self.history.bytes.saturating_sub(old.bytes());
        }
    }

    /// Everything recorded until the matching `end_group` is one undo step.
    /// Calls nest: only the outermost pair opens and closes the step.
    pub fn begin_group(&mut self) {
        if self.group_depth == 0 {
            self.group = Some(Vec::new());
        }
        self.group_depth += 1;
    }

    pub fn end_group(&mut self) {
        if self.group_depth == 0 {
            return;
        }
        self.group_depth -= 1;
        if self.group_depth == 0 {
            self.flush_group();
        }
    }

    /// Closes any open group now (undo and redo do this first).
    fn flush_group(&mut self) {
        self.group_depth = 0;
        if let Some(g) = self.group.take() {
            match g.len() {
                0 => {}
                1 => {
                    let mut g = g;
                    self.push_history(g.pop().unwrap());
                }
                _ => self.push_history(Entry::Group(g)),
            }
        }
    }

    fn pending_group(&self) -> usize {
        self.group.as_ref().map_or(0, |g| usize::from(!g.is_empty()))
    }

    pub fn can_undo(&self) -> bool {
        !self.history.undo.is_empty() || self.pending_group() > 0
    }

    pub fn can_redo(&self) -> bool {
        !self.history.redo.is_empty()
    }

    /// (undo steps, redo steps); an open group counts as the step it will become.
    pub fn history_depth(&self) -> (usize, usize) {
        (self.history.undo.len() + self.pending_group(), self.history.redo.len())
    }

    pub fn undo(&mut self) -> bool {
        self.flush_group();
        let Some(e) = self.history.undo.pop() else { return false };
        self.apply(&e, true);
        self.history.redo.push(e);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.flush_group();
        let Some(e) = self.history.redo.pop() else { return false };
        self.apply(&e, false);
        self.history.undo.push(e);
        true
    }

    fn restore_state(&mut self, s: &CanvasState) {
        self.w = s.w;
        self.h = s.h;
        self.layers = s.layers.clone();
        self.active = s.active.min(s.layers.len().saturating_sub(1));
        self.selection = s.selection.clone();
        self.bump_all();
    }

    fn apply(&mut self, e: &Entry, undo: bool) {
        match e {
            Entry::Pixels { layer, rect, before, after } => {
                if let Some(i) = self.layer_index(*layer) {
                    let src = if undo { before } else { after };
                    let w = self.w;
                    let rw = rect.width() * 4;
                    for (row, y) in (rect.y0..rect.y1).enumerate() {
                        let d = (y as usize * w + rect.x0 as usize) * 4;
                        self.layers[i].px[d..d + rw].copy_from_slice(&src[row * rw..(row + 1) * rw]);
                    }
                    self.bump(*rect);
                }
            }
            Entry::Props { layer, before, after } => {
                if let Some(i) = self.layer_index(*layer) {
                    self.layers[i].set_props(if undo { before } else { after });
                    self.bump_all();
                }
            }
            Entry::Insert { index, layer } => {
                if undo {
                    if *index < self.layers.len() {
                        self.layers.remove(*index);
                    }
                } else {
                    self.layers.insert((*index).min(self.layers.len()), layer.restore());
                }
                self.active = self.active.min(self.layers.len().saturating_sub(1));
                self.bump_all();
            }
            Entry::Remove { index, layer } => {
                if undo {
                    self.layers.insert((*index).min(self.layers.len()), layer.restore());
                } else if *index < self.layers.len() {
                    self.layers.remove(*index);
                }
                self.active = self.active.min(self.layers.len().saturating_sub(1));
                self.bump_all();
            }
            Entry::Move { from, to } => {
                let (a, b) = if undo { (*to, *from) } else { (*from, *to) };
                if a < self.layers.len() && b < self.layers.len() {
                    let l = self.layers.remove(a);
                    self.layers.insert(b, l);
                    self.active = b;
                }
                self.bump_all();
            }
            Entry::Canvas { before, after } => {
                let s = if undo { before } else { after };
                self.restore_state(s);
            }
            Entry::Selection { before, after } => {
                self.selection = if undo { before.clone() } else { after.clone() };
                self.bump_all();
            }
            Entry::Group(v) => {
                if undo {
                    for x in v.iter().rev() {
                        self.apply(x, true);
                    }
                } else {
                    for x in v {
                        self.apply(x, false);
                    }
                }
            }
        }
    }

    // ── pixel edits ─────────────────────────────────────────────────────────

    /// Runs `f` on the active layer. `f` gets the layer, the canvas size and
    /// the selection, and returns the rectangle it changed. Locked layers
    /// refuse. The change is one history entry (a patch of the changed rows).
    pub fn edit<F>(&mut self, f: F) -> Result<IRect, String>
    where
        F: FnOnce(&mut Layer, usize, usize, Option<&Selection>) -> IRect,
    {
        let idx = self.active.min(self.layers.len() - 1);
        if self.layers[idx].locked {
            return Err(format!("Layer \"{}\" is locked.", self.layers[idx].name));
        }
        let before = self.layers[idx].px.clone();
        let (w, h) = (self.w, self.h);
        let dirty = {
            let sel = self.selection.as_ref();
            let layer = &mut self.layers[idx];
            f(layer, w, h, sel)
        }
        .clamp_to(w, h);
        if dirty.is_empty() {
            return Ok(dirty);
        }
        self.commit_patch(idx, dirty, &before);
        Ok(dirty)
    }

    /// Records the difference between `before` (the whole layer as it was)
    /// and the layer now, inside `rect`.
    pub fn commit_patch(&mut self, idx: usize, rect: IRect, before: &[u8]) {
        let rect = rect.clamp_to(self.w, self.h);
        if rect.is_empty() {
            return;
        }
        let rw = rect.width() * 4;
        let mut b = Vec::with_capacity(rw * rect.height());
        let mut a = Vec::with_capacity(rw * rect.height());
        for y in rect.y0..rect.y1 {
            let o = (y as usize * self.w + rect.x0 as usize) * 4;
            b.extend_from_slice(&before[o..o + rw]);
            a.extend_from_slice(&self.layers[idx].px[o..o + rw]);
        }
        let id = self.layers[idx].id;
        self.record(Entry::Pixels { layer: id, rect, before: b, after: a });
        self.bump(rect);
    }

    // ── structure ───────────────────────────────────────────────────────────

    pub fn add_layer(&mut self, name: Option<&str>, at: Option<usize>) -> Result<usize, String> {
        if self.layers.len() >= MAX_LAYERS {
            return Err(format!("At most {MAX_LAYERS} layers."));
        }
        if (self.layers.len() + 1) * self.w * self.h * 4 > LAYER_BYTES {
            return Err("Not enough memory budget for another layer at this canvas size.".into());
        }
        let id = self.alloc_id();
        let name = name.map(String::from).unwrap_or_else(|| format!("Layer {}", id));
        let index = at.map(|a| a.min(self.layers.len())).unwrap_or(self.active + 1).min(self.layers.len());
        let layer = Layer::new(id, &name, self.w, self.h);
        self.layers.insert(index, layer.clone());
        self.record(Entry::Insert { index: index, layer: Stash::new(layer, self.w, self.h) });
        self.active = index;
        self.bump_all();
        Ok(index)
    }

    pub fn add_layer_with_pixels(&mut self, name: &str, px: Vec<u8>) -> Result<usize, String> {
        if px.len() != self.w * self.h * 4 {
            return Err("Layer pixel data does not match the canvas size.".into());
        }
        self.begin_group();
        let made = self.add_layer(Some(name), None);
        let i = match made {
            Ok(i) => i,
            Err(e) => {
                self.end_group();
                return Err(e);
            }
        };
        // The Insert entry holds the empty layer; the pixels are a second entry.
        let before = self.layers[i].px.clone();
        self.layers[i].px = px;
        let rect = IRect::new(0, 0, self.w as i32, self.h as i32);
        self.commit_patch(i, rect, &before);
        self.end_group();
        Ok(i)
    }

    pub fn delete_layer(&mut self, index: usize) -> Result<(), String> {
        if self.layers.len() <= 1 {
            return Err("A drawing needs at least one layer.".into());
        }
        if index >= self.layers.len() {
            return Err("No such layer.".into());
        }
        let layer = self.layers.remove(index);
        self.record(Entry::Remove { index: index, layer: Stash::new(layer, self.w, self.h) });
        self.active = self.active.min(self.layers.len() - 1);
        self.bump_all();
        Ok(())
    }

    pub fn duplicate_layer(&mut self, index: usize) -> Result<usize, String> {
        if index >= self.layers.len() {
            return Err("No such layer.".into());
        }
        if self.layers.len() >= MAX_LAYERS {
            return Err(format!("At most {MAX_LAYERS} layers."));
        }
        let mut l = self.layers[index].clone();
        l.id = self.alloc_id();
        l.name = format!("{} copy", l.name);
        let at = index + 1;
        self.layers.insert(at, l.clone());
        self.record(Entry::Insert { index: at, layer: Stash::new(l, self.w, self.h) });
        self.active = at;
        self.bump_all();
        Ok(at)
    }

    pub fn move_layer(&mut self, from: usize, to: usize) -> Result<(), String> {
        if from >= self.layers.len() || to >= self.layers.len() {
            return Err("No such layer position.".into());
        }
        if from == to {
            return Ok(());
        }
        let l = self.layers.remove(from);
        self.layers.insert(to, l);
        self.active = to;
        self.record(Entry::Move { from, to });
        self.bump_all();
        Ok(())
    }

    /// Changes a layer's properties as one history entry.
    pub fn set_layer_props(&mut self, index: usize, f: impl FnOnce(&mut LayerProps)) -> Result<(), String> {
        if index >= self.layers.len() {
            return Err("No such layer.".into());
        }
        let before = self.layers[index].props();
        let mut after = before.clone();
        f(&mut after);
        after.opacity = after.opacity.clamp(0.0, 1.0);
        if after == before {
            return Ok(());
        }
        let id = self.layers[index].id;
        self.layers[index].set_props(&after);
        self.record(Entry::Props { layer: id, before, after });
        self.bump_all();
        Ok(())
    }

    /// Merges layer `index` into the one below it (with its opacity, blend
    /// mode and clipping applied) and removes it.
    pub fn merge_down(&mut self, index: usize) -> Result<(), String> {
        if index == 0 || index >= self.layers.len() {
            return Err("There is no layer below to merge into.".into());
        }
        if self.layers[index - 1].locked {
            return Err(format!("Layer \"{}\" is locked.", self.layers[index - 1].name));
        }
        let (w, h) = (self.w, self.h);
        let top = self.layers[index].clone();
        let base_before = self.layers[index - 1].px.clone();
        let base_id = self.layers[index - 1].id;
        let base_visible_alpha_only = self.layers[index - 1].clone();
        let mut out = base_before.clone();
        if top.visible {
            for i in 0..w * h {
                let p = i * 4;
                let ta = top.px[p + 3];
                if ta == 0 {
                    continue;
                }
                let mut k = top.opacity;
                if top.clip {
                    k *= base_visible_alpha_only.px[p + 3] as f32 / 255.0;
                }
                if k <= 0.0 {
                    continue;
                }
                let d = [out[p] as f32 / 255.0, out[p + 1] as f32 / 255.0, out[p + 2] as f32 / 255.0, out[p + 3] as f32 / 255.0];
                let s = [
                    top.px[p] as f32 / 255.0 * k,
                    top.px[p + 1] as f32 / 255.0 * k,
                    top.px[p + 2] as f32 / 255.0 * k,
                    ta as f32 / 255.0 * k,
                ];
                let r = blend_over(d, s, top.blend);
                for c in 0..4 {
                    out[p + c] = (r[c] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        self.begin_group();
        self.layers[index - 1].px = out;
        let rect = IRect::new(0, 0, w as i32, h as i32);
        self.commit_patch(index - 1, rect, &base_before);
        let removed = self.layers.remove(index);
        self.record(Entry::Remove { index: index, layer: Stash::new(removed, self.w, self.h) });
        self.end_group();
        let _ = base_id;
        self.active = index - 1;
        self.bump_all();
        Ok(())
    }

    /// Flattens every visible layer into one (hidden layers are dropped).
    pub fn flatten(&mut self) -> Result<(), String> {
        let full = IRect::new(0, 0, self.w as i32, self.h as i32);
        let mut px = vec![0u8; self.w * self.h * 4];
        self.composite_into(full, &mut px, &CompositeOpts { paper: false, only_layer: None });
        let before = self.snapshot_state();
        let id = self.alloc_id();
        let mut l = Layer::new(id, "Flattened", self.w, self.h);
        l.px = px;
        self.layers = vec![l];
        self.active = 0;
        let after = self.snapshot_state();
        self.record(Entry::Canvas { before: Box::new(before), after: Box::new(after) });
        self.bump_all();
        Ok(())
    }

    pub fn snapshot_state(&self) -> CanvasState {
        CanvasState { w: self.w, h: self.h, layers: self.layers.clone(), active: self.active, selection: self.selection.clone() }
    }

    /// Replaces the whole canvas (resize, crop, rotate) as one undo step.
    pub fn replace_canvas(&mut self, after: CanvasState) -> Result<(), String> {
        check_size(after.w, after.h)?;
        let before = self.snapshot_state();
        self.restore_state(&after);
        self.record(Entry::Canvas { before: Box::new(before), after: Box::new(after) });
        Ok(())
    }

    pub fn set_selection(&mut self, sel: Option<Selection>) {
        let sel = sel.filter(|s| !s.is_empty());
        if sel == self.selection {
            return;
        }
        let before = self.selection.clone();
        self.selection = sel.clone();
        self.record(Entry::Selection { before, after: sel });
        self.bump_all();
    }

    // ── compositing ─────────────────────────────────────────────────────────

    /// Composites `rect` (clamped to the canvas) into `out`, which holds
    /// rect.width() * rect.height() premultiplied RGBA8 pixels.
    pub fn composite_into(&self, rect: IRect, out: &mut [u8], opts: &CompositeOpts) {
        let rect = rect.clamp_to(self.w, self.h);
        if rect.is_empty() {
            return;
        }
        let paper = match (opts.paper, self.paper) {
            (true, Some(p)) => {
                let q = p.premul();
                [q[0] as f32 / 255.0, q[1] as f32 / 255.0, q[2] as f32 / 255.0, q[3] as f32 / 255.0]
            }
            _ => [0.0; 4],
        };
        let row = rect.width() * 4;
        let rows = rect.height();
        #[cfg(not(target_arch = "wasm32"))]
        {
            let threads = std::thread::available_parallelism().map_or(1, |n| n.get()).min(8);
            if threads > 1 && rows >= 128 && rect.width() * rows >= 256 * 256 {
                let step = rows.div_ceil(threads);
                std::thread::scope(|sc| {
                    for (n, chunk) in out[..row * rows].chunks_mut(row * step).enumerate() {
                        let y0 = rect.y0 + (n * step) as i32;
                        let band = IRect::new(rect.x0, y0, rect.x1, (y0 + step as i32).min(rect.y1));
                        sc.spawn(move || self.composite_tiles(band, chunk, opts, paper));
                    }
                });
                return;
            }
        }
        self.composite_tiles(rect, out, opts, paper);
    }

    /// Composites `rect` tile by tile, leaving out layers that are empty in a tile.
    fn composite_tiles(&self, rect: IRect, out: &mut [u8], opts: &CompositeOpts, paper: [f32; 4]) {
        // A clipped layer takes its alpha from the layer below, empty or not, so then keep them all.
        let skip = !self.layers.iter().any(|l| l.clip);
        let rw = rect.width();
        let tile = super::tiles::TILE as i32;
        let mut ty = rect.y0;
        while ty < rect.y1 {
            let ty1 = ((ty / tile + 1) * tile).min(rect.y1);
            let mut tx = rect.x0;
            while tx < rect.x1 {
                let tx1 = ((tx / tile + 1) * tile).min(rect.x1);
                let used: Vec<usize> = (0..self.layers.len())
                    .filter(|&li| {
                        !skip || (ty..ty1).any(|y| {
                            let s = (y as usize * self.w + tx as usize) * 4;
                            self.layers[li].px[s..s + (tx1 - tx) as usize * 4].iter().skip(3).step_by(4).any(|a| *a != 0)
                        })
                    })
                    .collect();
                for y in ty..ty1 {
                    for x in tx..tx1 {
                        let i = (y as usize * self.w + x as usize) * 4;
                let mut acc = paper;
                let mut base_a = 0.0f32;
                for &li in &used {
                    let l = &self.layers[li];
                    if let Some(only) = opts.only_layer {
                        if only != li {
                            continue;
                        }
                    }
                    let a = l.px[i + 3];
                    if !l.clip {
                        base_a = if l.visible { a as f32 / 255.0 } else { 0.0 };
                    }
                    if (!l.visible && opts.only_layer.is_none()) || a == 0 {
                        continue;
                    }
                    let mut k = l.opacity;
                    if l.clip && opts.only_layer.is_none() {
                        k *= base_a;
                    }
                    if k <= 0.0 {
                        continue;
                    }
                    let s = [
                        l.px[i] as f32 / 255.0 * k,
                        l.px[i + 1] as f32 / 255.0 * k,
                        l.px[i + 2] as f32 / 255.0 * k,
                        a as f32 / 255.0 * k,
                    ];
                    let mode = if opts.only_layer.is_some() { Blend::Normal } else { l.blend };
                    acc = blend_over(acc, s, mode);
                }
                let o = ((y - rect.y0) as usize * rw + (x - rect.x0) as usize) * 4;
                for c in 0..4 {
                    out[o + c] = (acc[c] * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
                    }
                }
                tx = tx1;
            }
            ty = ty1;
        }
    }

    /// The whole picture as straight-alpha RGBA8 (paper included).
    pub fn flatten_straight(&self, opts: &CompositeOpts) -> Vec<u8> {
        let full = IRect::new(0, 0, self.w as i32, self.h as i32);
        let mut px = vec![0u8; self.w * self.h * 4];
        self.composite_into(full, &mut px, opts);
        premul_to_straight(&mut px);
        px
    }
}

#[derive(Clone, Copy, Debug)]
pub struct CompositeOpts {
    /// Put the paper color under the layers.
    pub paper: bool,
    /// Show only this layer (blend mode and clipping ignored; hidden is shown).
    pub only_layer: Option<usize>,
}

pub fn premul_to_straight(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a == 0 {
            p[0] = 0;
            p[1] = 0;
            p[2] = 0;
        } else if a < 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

pub fn straight_to_premul(px: &mut [u8]) {
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        if a < 255 {
            for c in 0..3 {
                p[c] = ((p[c] as u32 * a + 127) / 255) as u8;
            }
        }
    }
}

/// Mixes `rgb` into `px` (premultiplied RGBA8) at strength `a` (0..1).
/// `erase` removes instead; `alpha_lock` keeps the pixel's alpha.
pub fn put_color(px: &mut [u8], rgb: [u8; 3], a: f32, alpha_lock: bool, erase: bool) {
    if a <= 0.0 {
        return;
    }
    let a = a.min(1.0);
    let k = 1.0 - a;
    if erase {
        for c in 0..4 {
            px[c] = (px[c] as f32 * k + 0.5) as u8;
        }
        return;
    }
    if alpha_lock {
        let da = px[3] as f32 / 255.0;
        if da <= 0.0 {
            return;
        }
        for c in 0..3 {
            px[c] = (px[c] as f32 * k + rgb[c] as f32 * da * a + 0.5).min(255.0) as u8;
        }
        return;
    }
    for c in 0..3 {
        px[c] = (px[c] as f32 * k + rgb[c] as f32 * a + 0.5).min(255.0) as u8;
    }
    px[3] = (px[3] as f32 * k + 255.0 * a + 0.5).min(255.0) as u8;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(w: usize, h: usize) -> Drawing {
        Drawing::new(w, h, Some(Rgba::WHITE)).unwrap()
    }

    fn fill(l: &mut Layer, c: Rgba) {
        let p = c.premul();
        for px in l.px.chunks_exact_mut(4) {
            px.copy_from_slice(&p);
        }
    }

    #[test]
    fn a_new_drawing_has_one_empty_layer_and_validates_size() {
        let dr = d(8, 4);
        assert_eq!(dr.layers.len(), 1);
        assert_eq!(dr.layers[0].px.len(), 8 * 4 * 4);
        assert!(Drawing::new(0, 5, None).is_err());
        assert!(Drawing::new(5000, 5000, None).is_err());
    }

    #[test]
    fn edit_records_a_patch_and_undo_redo_restore_pixels() {
        let mut dr = d(4, 4);
        let r = dr
            .edit(|l, w, _h, _s| {
                l.px[(w + 1) * 4..(w + 1) * 4 + 4].copy_from_slice(&[10, 20, 30, 255]);
                IRect::new(1, 1, 2, 2)
            })
            .unwrap();
        assert_eq!(r, IRect::new(1, 1, 2, 2));
        assert_eq!(&dr.layers[0].px[20..24], &[10, 20, 30, 255]);
        assert!(dr.undo());
        assert_eq!(&dr.layers[0].px[20..24], &[0, 0, 0, 0]);
        assert!(dr.redo());
        assert_eq!(&dr.layers[0].px[20..24], &[10, 20, 30, 255]);
        assert!(!dr.redo());
    }

    #[test]
    fn a_locked_layer_refuses_edits() {
        let mut dr = d(2, 2);
        dr.set_layer_props(0, |p| p.locked = true).unwrap();
        assert!(dr.edit(|_, _, _, _| IRect::new(0, 0, 1, 1)).is_err());
    }

    #[test]
    fn a_group_is_one_undo_step() {
        let mut dr = d(4, 4);
        dr.begin_group();
        dr.edit(|l, _, _, _| {
            l.px[0] = 255;
            IRect::new(0, 0, 1, 1)
        })
        .unwrap();
        dr.add_layer(Some("Top"), None).unwrap();
        dr.end_group();
        assert_eq!(dr.history_depth().0, 1);
        assert_eq!(dr.layers.len(), 2);
        dr.undo();
        assert_eq!(dr.layers.len(), 1);
        assert_eq!(dr.layers[0].px[0], 0);
        dr.redo();
        assert_eq!(dr.layers.len(), 2);
        assert_eq!(dr.layers[0].px[0], 255);
    }

    #[test]
    fn layer_structure_changes_undo() {
        let mut dr = d(2, 2);
        dr.add_layer(Some("B"), None).unwrap();
        dr.add_layer(Some("C"), None).unwrap();
        assert_eq!(dr.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["Layer 1", "B", "C"]);
        dr.move_layer(2, 0).unwrap();
        assert_eq!(dr.layers[0].name, "C");
        dr.undo();
        assert_eq!(dr.layers[2].name, "C");
        dr.delete_layer(1).unwrap();
        assert_eq!(dr.layers.len(), 2);
        dr.undo();
        assert_eq!(dr.layers.len(), 3);
        assert_eq!(dr.layers[1].name, "B");
        assert!(d(2, 2).delete_layer(0).is_err());
    }

    #[test]
    fn property_changes_undo_and_opacity_clamps() {
        let mut dr = d(2, 2);
        dr.set_layer_props(0, |p| {
            p.opacity = 3.0;
            p.blend = Blend::Multiply;
        })
        .unwrap();
        assert_eq!(dr.layers[0].opacity, 1.0);
        assert_eq!(dr.layers[0].blend, Blend::Multiply);
        dr.undo();
        assert_eq!(dr.layers[0].blend, Blend::Normal);
    }

    #[test]
    fn compositing_respects_paper_opacity_and_visibility() {
        let mut dr = d(2, 1);
        fill(&mut dr.layers[0], Rgba::new(255, 0, 0, 255));
        dr.layers[0].opacity = 0.5;
        let mut out = vec![0u8; 2 * 4];
        dr.composite_into(IRect::new(0, 0, 2, 1), &mut out, &CompositeOpts { paper: true, only_layer: None });
        assert_eq!(out[3], 255);
        assert!((out[0] as i32 - 255).abs() <= 1 && (out[1] as i32 - 128).abs() <= 1, "{out:?}");
        dr.layers[0].visible = false;
        dr.composite_into(IRect::new(0, 0, 2, 1), &mut out, &CompositeOpts { paper: true, only_layer: None });
        assert_eq!(&out[0..4], &[255, 255, 255, 255]);
        dr.composite_into(IRect::new(0, 0, 2, 1), &mut out, &CompositeOpts { paper: false, only_layer: None });
        assert_eq!(&out[0..4], &[0, 0, 0, 0]);
    }

    #[test]
    fn a_clipped_layer_only_shows_where_the_layer_below_has_alpha() {
        let mut dr = d(2, 1);
        dr.layers[0].px[0..4].copy_from_slice(&[0, 0, 255, 255]);
        dr.add_layer(Some("Clip"), None).unwrap();
        fill(&mut dr.layers[1], Rgba::new(255, 0, 0, 255));
        dr.layers[1].clip = true;
        let mut out = vec![0u8; 8];
        dr.composite_into(IRect::new(0, 0, 2, 1), &mut out, &CompositeOpts { paper: false, only_layer: None });
        assert_eq!(&out[0..4], &[255, 0, 0, 255]);
        assert_eq!(&out[4..8], &[0, 0, 0, 0]);
    }

    #[test]
    fn merge_down_bakes_the_top_layer_in() {
        let mut dr = d(2, 1);
        fill(&mut dr.layers[0], Rgba::new(0, 0, 255, 255));
        dr.add_layer(Some("Top"), None).unwrap();
        dr.layers[1].px[0..4].copy_from_slice(&[255, 0, 0, 255]);
        dr.merge_down(1).unwrap();
        assert_eq!(dr.layers.len(), 1);
        assert_eq!(&dr.layers[0].px[0..4], &[255, 0, 0, 255]);
        assert_eq!(&dr.layers[0].px[4..8], &[0, 0, 255, 255]);
        dr.undo();
        assert_eq!(dr.layers.len(), 2);
        assert_eq!(&dr.layers[0].px[0..4], &[0, 0, 255, 255]);
    }

    #[test]
    fn flatten_collapses_to_one_layer_and_undoes() {
        let mut dr = d(2, 1);
        fill(&mut dr.layers[0], Rgba::new(0, 255, 0, 255));
        dr.add_layer(None, None).unwrap();
        dr.flatten().unwrap();
        assert_eq!(dr.layers.len(), 1);
        assert_eq!(&dr.layers[0].px[0..4], &[0, 255, 0, 255]);
        dr.undo();
        assert_eq!(dr.layers.len(), 2);
    }

    #[test]
    fn put_color_modes() {
        let mut p = [0u8, 0, 0, 0];
        put_color(&mut p, [255, 0, 0], 1.0, false, false);
        assert_eq!(p, [255, 0, 0, 255]);
        put_color(&mut p, [0, 0, 0], 0.5, false, true);
        assert_eq!(p[3], 128);
        let mut q = [0u8, 0, 0, 0];
        put_color(&mut q, [255, 0, 0], 1.0, true, false);
        assert_eq!(q, [0, 0, 0, 0], "alpha lock never adds alpha");
        let mut r = [100u8, 0, 0, 255];
        put_color(&mut r, [0, 200, 0], 1.0, true, false);
        assert_eq!(r, [0, 200, 0, 255]);
    }

    #[test]
    fn symmetry_copies() {
        assert_eq!(Symmetry::None.copies(10, 10, 1.0, 2.0).len(), 1);
        let h = Symmetry::Horizontal.copies(10, 10, 2.0, 3.0);
        assert_eq!(h[1].0, 8.0);
        assert_eq!(h[1].1, 3.0);
        assert_eq!(Symmetry::Both.copies(10, 10, 2.0, 3.0).len(), 4);
        assert_eq!(Symmetry::Radial(5).copies(10, 10, 5.0, 1.0).len(), 5);
    }

    #[test]
    fn selection_bounds() {
        let mut s = Selection::empty(4, 4);
        assert!(s.is_empty());
        assert_eq!(s.bounds(4, 4), IRect::EMPTY);
        s.mask[5] = 255;
        s.mask[10] = 255;
        assert_eq!(s.bounds(4, 4), IRect::new(1, 1, 3, 3));
    }
}
