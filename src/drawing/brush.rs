//! Brushes and the stroke engine.
//!
//! A brush stamps "dabs" along a path. Paint and Eraser brushes accumulate
//! dab coverage in a per-stroke buffer and resolve it against the layer as it
//! was before the stroke, so a stroke at 50% opacity stays at 50% where it
//! overlaps itself (the way Ibis Paint's opacity behaves). Smudge and Blur
//! brushes work on the layer directly. A stroke is one undo step.

use super::color::Rgba;
use super::doc::{put_color, Drawing, IRect};
use super::raster::quad_point;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Paint,
    Eraser,
    Smudge,
    Blur,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Paint => "paint",
            Kind::Eraser => "eraser",
            Kind::Smudge => "smudge",
            Kind::Blur => "blur",
        }
    }

    pub fn from_name(s: &str) -> Option<Kind> {
        match s.trim().to_ascii_lowercase().as_str() {
            "paint" => Some(Kind::Paint),
            "eraser" | "erase" => Some(Kind::Eraser),
            "smudge" => Some(Kind::Smudge),
            "blur" => Some(Kind::Blur),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tip {
    Round,
    Square,
    /// Parallel bristles across the tip (fan and flat brushes).
    Bristle,
}

impl Tip {
    pub fn name(self) -> &'static str {
        match self {
            Tip::Round => "round",
            Tip::Square => "square",
            Tip::Bristle => "bristle",
        }
    }

    pub fn from_name(s: &str) -> Option<Tip> {
        match s.trim().to_ascii_lowercase().as_str() {
            "round" => Some(Tip::Round),
            "square" | "flat" => Some(Tip::Square),
            "bristle" => Some(Tip::Bristle),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Brush {
    pub name: String,
    pub kind: Kind,
    pub tip: Tip,
    /// Diameter in canvas pixels.
    pub size: f32,
    /// Stroke opacity cap, 0..1.
    pub opacity: f32,
    /// Per-dab strength, 0..1 (low values build up gradually, like an airbrush).
    pub flow: f32,
    /// 0 = fully soft edge, 1 = hard edge.
    pub hardness: f32,
    /// Distance between dabs as a fraction of the diameter.
    pub spacing: f32,
    /// Tip rotation in degrees.
    pub angle: f32,
    /// The tip turns to follow the stroke direction.
    pub angle_follow: bool,
    /// Minor axis over major axis, 0.05..1.
    pub roundness: f32,
    /// Random offset of each dab as a fraction of the diameter.
    pub scatter: f32,
    /// Dabs per spacing step (spray and splatter brushes).
    pub count: u32,
    pub size_jitter: f32,
    pub opacity_jitter: f32,
    pub angle_jitter: f32,
    /// How much pen pressure changes the size, 0..1.
    pub pressure_size: f32,
    /// How much pen pressure changes the opacity, 0..1.
    pub pressure_opacity: f32,
    /// Smallest size factor at zero pressure, 0..1.
    pub min_size: f32,
    /// Lag-smoothing of the pointer while drawing, 0..1.
    pub stabilization: f32,
    /// Stroke start / end thinning, 0..1 (0 = none).
    pub taper_start: f32,
    pub taper_end: f32,
    /// Paper-grain texture strength, 0..1, and its cell size in pixels.
    pub grain: f32,
    pub grain_scale: f32,
    /// Paint mixes with the color already on the canvas, 0..1 (oil, watercolor).
    pub mix: f32,
}

impl Default for Brush {
    fn default() -> Brush {
        Brush {
            name: "Round".into(),
            kind: Kind::Paint,
            tip: Tip::Round,
            size: 12.0,
            opacity: 1.0,
            flow: 1.0,
            hardness: 1.0,
            spacing: 0.1,
            angle: 0.0,
            angle_follow: false,
            roundness: 1.0,
            scatter: 0.0,
            count: 1,
            size_jitter: 0.0,
            opacity_jitter: 0.0,
            angle_jitter: 0.0,
            pressure_size: 0.0,
            pressure_opacity: 0.0,
            min_size: 0.1,
            stabilization: 0.0,
            taper_start: 0.0,
            taper_end: 0.0,
            grain: 0.0,
            grain_scale: 2.0,
            mix: 0.0,
        }
    }
}

impl Brush {
    /// Puts every field in its valid range.
    pub fn clamped(mut self) -> Brush {
        self.size = self.size.clamp(0.5, 1000.0);
        self.opacity = self.opacity.clamp(0.0, 1.0);
        self.flow = self.flow.clamp(0.0, 1.0);
        self.hardness = self.hardness.clamp(0.0, 1.0);
        self.spacing = self.spacing.clamp(0.01, 5.0);
        self.roundness = self.roundness.clamp(0.05, 1.0);
        self.scatter = self.scatter.clamp(0.0, 5.0);
        self.count = self.count.clamp(1, 40);
        for v in [&mut self.size_jitter, &mut self.opacity_jitter, &mut self.angle_jitter, &mut self.pressure_size, &mut self.pressure_opacity, &mut self.min_size, &mut self.stabilization, &mut self.taper_start, &mut self.taper_end, &mut self.grain, &mut self.mix] {
            *v = v.clamp(0.0, 1.0);
        }
        self.grain_scale = self.grain_scale.clamp(0.5, 64.0);
        if !self.angle.is_finite() {
            self.angle = 0.0;
        }
        self
    }
}

/// The built-in brushes, grouped like a paint app's brush list.
pub fn presets() -> Vec<Brush> {
    let d = Brush::default;
    let mut v = Vec::new();
    let mut add = |b: Brush| v.push(b);
    // Pens
    add(Brush { name: "Dip Pen".into(), size: 6.0, pressure_size: 0.85, min_size: 0.12, taper_start: 0.15, taper_end: 0.4, stabilization: 0.15, spacing: 0.08, ..d() });
    add(Brush { name: "G-Pen".into(), size: 9.0, pressure_size: 0.7, min_size: 0.2, taper_start: 0.1, taper_end: 0.3, spacing: 0.08, ..d() });
    add(Brush { name: "Felt Pen".into(), size: 14.0, opacity: 0.92, hardness: 0.92, pressure_size: 0.25, spacing: 0.1, ..d() });
    add(Brush { name: "Digital Pen".into(), size: 8.0, pressure_size: 0.5, min_size: 0.3, spacing: 0.08, ..d() });
    add(Brush { name: "Technical Pen".into(), size: 4.0, spacing: 0.06, ..d() });
    add(Brush { name: "Marker".into(), size: 22.0, tip: Tip::Square, opacity: 0.65, hardness: 1.0, roundness: 0.55, angle: 35.0, spacing: 0.06, ..d() });
    add(Brush { name: "Highlighter".into(), size: 30.0, tip: Tip::Square, opacity: 0.4, roundness: 0.35, angle: 0.0, spacing: 0.05, ..d() });
    add(Brush { name: "Calligraphy".into(), size: 16.0, tip: Tip::Square, roundness: 0.2, angle: 45.0, pressure_size: 0.2, spacing: 0.05, ..d() });
    add(Brush { name: "Manga Pen".into(), size: 7.0, pressure_size: 0.95, min_size: 0.05, taper_start: 0.25, taper_end: 0.55, stabilization: 0.25, spacing: 0.06, ..d() });
    add(Brush { name: "Ink Brush".into(), size: 18.0, pressure_size: 0.95, min_size: 0.08, taper_start: 0.2, taper_end: 0.6, hardness: 0.95, spacing: 0.05, ..d() });
    add(Brush { name: "Hair Strand".into(), size: 5.0, pressure_size: 0.9, min_size: 0.02, taper_start: 0.3, taper_end: 0.7, opacity: 0.9, spacing: 0.05, ..d() });
    // Pencils and dry media
    add(Brush { name: "Sketch 2B".into(), size: 6.0, hardness: 0.7, opacity: 0.65, pressure_opacity: 0.8, pressure_size: 0.4, grain: 0.45, grain_scale: 1.5, taper_start: 0.1, taper_end: 0.2, spacing: 0.09, ..d() });
    // Shading and blending
    add(Brush { name: "Soft Shade".into(), size: 70.0, hardness: 0.0, opacity: 0.6, flow: 0.1, pressure_opacity: 0.7, spacing: 0.06, ..d() });
    add(Brush { name: "Skin Blender".into(), size: 44.0, hardness: 0.15, opacity: 0.7, flow: 0.25, mix: 0.65, spacing: 0.08, ..d() });
    add(Brush { name: "Pencil".into(), size: 5.0, hardness: 0.85, opacity: 0.9, pressure_opacity: 0.7, pressure_size: 0.2, grain: 0.55, grain_scale: 1.6, spacing: 0.1, ..d() });
    add(Brush { name: "Mechanical Pencil".into(), size: 3.0, hardness: 0.95, opacity: 0.85, pressure_opacity: 0.5, grain: 0.25, grain_scale: 1.4, spacing: 0.1, ..d() });
    add(Brush { name: "Charcoal".into(), size: 28.0, hardness: 0.5, opacity: 0.85, flow: 0.7, pressure_opacity: 0.6, pressure_size: 0.3, grain: 0.85, grain_scale: 2.4, spacing: 0.12, ..d() });
    add(Brush { name: "Crayon".into(), size: 20.0, hardness: 0.8, opacity: 0.9, grain: 0.7, grain_scale: 2.0, pressure_opacity: 0.4, spacing: 0.1, ..d() });
    add(Brush { name: "Chalk".into(), size: 26.0, hardness: 0.7, opacity: 0.8, grain: 0.95, grain_scale: 1.8, spacing: 0.1, ..d() });
    // Paint
    add(Brush { name: "Round Brush".into(), size: 30.0, hardness: 0.55, pressure_size: 0.5, min_size: 0.25, spacing: 0.08, ..d() });
    add(Brush { name: "Flat Brush".into(), size: 34.0, tip: Tip::Square, roundness: 0.3, angle_follow: true, pressure_size: 0.3, hardness: 0.9, spacing: 0.07, ..d() });
    add(Brush { name: "Fan Brush".into(), size: 46.0, tip: Tip::Bristle, roundness: 0.35, angle_follow: true, hardness: 0.9, opacity: 0.9, spacing: 0.12, ..d() });
    add(Brush { name: "Oil Brush".into(), size: 32.0, tip: Tip::Bristle, roundness: 0.6, angle_follow: true, hardness: 0.8, mix: 0.45, flow: 0.6, spacing: 0.1, ..d() });
    add(Brush { name: "Acrylic".into(), size: 28.0, hardness: 0.75, mix: 0.18, flow: 0.8, pressure_size: 0.3, spacing: 0.08, ..d() });
    add(Brush { name: "Watercolor".into(), size: 40.0, hardness: 0.25, opacity: 0.8, flow: 0.18, mix: 0.4, grain: 0.25, grain_scale: 3.0, pressure_opacity: 0.4, spacing: 0.1, ..d() });
    // Airbrush and spray
    add(Brush { name: "Airbrush".into(), size: 60.0, hardness: 0.0, flow: 0.12, spacing: 0.06, pressure_opacity: 0.5, ..d() });
    add(Brush { name: "Soft Airbrush".into(), size: 90.0, hardness: 0.0, flow: 0.06, spacing: 0.05, ..d() });
    add(Brush { name: "Spray".into(), size: 8.0, hardness: 0.6, scatter: 3.5, count: 6, flow: 0.7, spacing: 0.5, size_jitter: 0.5, ..d() });
    add(Brush { name: "Splatter".into(), size: 10.0, hardness: 0.9, scatter: 5.0, count: 3, size_jitter: 0.85, opacity_jitter: 0.4, spacing: 1.2, ..d() });
    add(Brush { name: "Stipple".into(), size: 7.0, spacing: 1.6, scatter: 0.4, size_jitter: 0.3, ..d() });
    // Tools
    add(Brush { name: "Eraser".into(), kind: Kind::Eraser, size: 24.0, hardness: 1.0, spacing: 0.08, pressure_size: 0.2, ..d() });
    add(Brush { name: "Soft Eraser".into(), kind: Kind::Eraser, size: 40.0, hardness: 0.2, flow: 0.5, spacing: 0.08, ..d() });
    add(Brush { name: "Smudge".into(), kind: Kind::Smudge, size: 30.0, hardness: 0.6, opacity: 0.7, spacing: 0.12, pressure_opacity: 0.4, ..d() });
    add(Brush { name: "Blender".into(), kind: Kind::Smudge, size: 50.0, hardness: 0.2, opacity: 0.45, spacing: 0.1, ..d() });
    add(Brush { name: "Blur".into(), kind: Kind::Blur, size: 40.0, hardness: 0.4, opacity: 0.6, spacing: 0.12, ..d() });
    v
}

pub fn find_preset(name: &str) -> Option<Brush> {
    let k = name.trim().to_ascii_lowercase().replace(['_', '-'], " ");
    presets().into_iter().find(|b| b.name.to_ascii_lowercase().replace('-', " ") == k)
}

// ── Stroke engine ────────────────────────────────────────────────────────────

#[derive(Clone, Copy, Debug)]
pub struct SPoint {
    pub x: f32,
    pub y: f32,
    /// Pen pressure 0..1 (1 when the input has none).
    pub p: f32,
}

impl SPoint {
    pub fn new(x: f32, y: f32, p: f32) -> SPoint {
        SPoint { x, y, p: p.clamp(0.0, 1.0) }
    }
}

fn dist(a: SPoint, b: SPoint) -> f32 {
    ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt()
}

fn mid(a: SPoint, b: SPoint) -> SPoint {
    SPoint { x: (a.x + b.x) / 2.0, y: (a.y + b.y) / 2.0, p: (a.p + b.p) / 2.0 }
}

fn hash2(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x85eb_ca6b) ^ (y as u32).wrapping_mul(0xc2b2_ae35);
    h ^= h >> 13;
    h = h.wrapping_mul(0x27d4_eb2f);
    h ^= h >> 15;
    (h & 0x00FF_FFFF) as f32 / 16_777_215.0
}

fn value_noise(x: f32, y: f32) -> f32 {
    let (xi, yi) = (x.floor(), y.floor());
    let (fx, fy) = (x - xi, y - yi);
    let (sx, sy) = (fx * fx * (3.0 - 2.0 * fx), fy * fy * (3.0 - 2.0 * fy));
    let (xi, yi) = (xi as i32, yi as i32);
    let a = hash2(xi, yi);
    let b = hash2(xi + 1, yi);
    let c = hash2(xi, yi + 1);
    let d = hash2(xi + 1, yi + 1);
    let top = a + (b - a) * sx;
    let bot = c + (d - c) * sx;
    top + (bot - top) * sy
}

/// Paper-grain multiplier at a pixel: 1 with no grain.
fn grain_at(strength: f32, scale: f32, x: i32, y: i32) -> f32 {
    if strength <= 0.0 {
        return 1.0;
    }
    let (fx, fy) = (x as f32 / scale, y as f32 / scale);
    let n = value_noise(fx, fy) * 0.65 + value_noise(fx * 2.3 + 17.0, fy * 2.3 + 5.0) * 0.35;
    1.0 - strength * (1.0 - n)
}

/// Tip alpha at normalized tip coordinates (the radius is 1).
fn tip_alpha(tip: Tip, nu: f32, nv: f32, r_px: f32, hardness: f32) -> f32 {
    let d = match tip {
        Tip::Square => nu.abs().max(nv.abs()),
        _ => (nu * nu + nv * nv).sqrt(),
    };
    let aa = ((1.0 - d) * r_px + 0.5).clamp(0.0, 1.0);
    if aa <= 0.0 {
        return 0.0;
    }
    let mut a = if hardness >= 0.999 {
        1.0
    } else {
        let f = ((1.0 - d) / (1.0 - hardness)).clamp(0.0, 1.0);
        f * f * (3.0 - 2.0 * f)
    };
    a *= aa;
    if tip == Tip::Bristle {
        const N: f32 = 9.0;
        let k = (nv.clamp(-1.0, 1.0) * 0.5 + 0.5) * N;
        let idx = k.floor();
        let frac = k - idx;
        let ridge = 1.0 - ((frac - 0.5).abs() * 2.0).powi(4);
        let density = 0.5 + 0.5 * hash2(idx as i32, 91);
        a *= ridge * density;
    }
    a
}

pub struct StrokeSession {
    brush: Brush,
    color: Rgba,
    layer_idx: usize,
    before: Vec<u8>,
    cov: Vec<u8>,
    carry: Vec<f32>,
    carry_n: usize,
    carry_ready: bool,
    wet: Option<[f32; 3]>,
    raw: Vec<SPoint>,
    ring: Vec<SPoint>,
    cursor: SPoint,
    to_next: f32,
    travel: f32,
    known_total: Option<f32>,
    smooth: bool,
    stabilize: bool,
    stab_pos: Option<SPoint>,
    last_input: Option<SPoint>,
    rng: u32,
    dirty: IRect,
    started: bool,
    last_angle: f32,
}

impl StrokeSession {
    /// Starts a stroke on the active layer. `smooth`: curve between the
    /// points (off for straight polylines). `stabilize`: lag-smooth the
    /// pointer by the brush's stabilization.
    pub fn begin(d: &Drawing, brush: &Brush, color: Rgba, smooth: bool, stabilize: bool) -> Result<StrokeSession, String> {
        let idx = d.active.min(d.layers.len() - 1);
        if d.layers[idx].locked {
            return Err(format!("Layer \"{}\" is locked.", d.layers[idx].name));
        }
        let brush = brush.clone().clamped();
        let cov = if matches!(brush.kind, Kind::Paint | Kind::Eraser) { vec![0u8; d.w * d.h] } else { Vec::new() };
        Ok(StrokeSession {
            brush,
            color,
            layer_idx: idx,
            before: d.layers[idx].px.clone(),
            cov,
            carry: Vec::new(),
            carry_n: 0,
            carry_ready: false,
            wet: None,
            raw: Vec::new(),
            ring: Vec::new(),
            cursor: SPoint { x: 0.0, y: 0.0, p: 1.0 },
            to_next: 0.0,
            travel: 0.0,
            known_total: None,
            smooth,
            stabilize,
            stab_pos: None,
            last_input: None,
            rng: 0x9E37_79B9,
            dirty: IRect::EMPTY,
            started: false,
            last_angle: 0.0,
        })
    }

    pub fn dirty(&self) -> IRect {
        self.dirty
    }

    pub fn brush(&self) -> &Brush {
        &self.brush
    }

    fn rand(&mut self) -> f32 {
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x & 0x00FF_FFFF) as f32 / 16_777_215.0
    }

    /// Adds a pointer sample.
    pub fn add(&mut self, d: &mut Drawing, p: SPoint) {
        if !(p.x.is_finite() && p.y.is_finite()) {
            return;
        }
        self.raw.push(p);
        self.feed(d, p);
    }

    fn feed(&mut self, d: &mut Drawing, p_in: SPoint) {
        self.last_input = Some(p_in);
        let p = if self.stabilize && self.brush.stabilization > 0.0 {
            let f = (1.0 - self.brush.stabilization * 0.92).clamp(0.06, 1.0);
            let s = match self.stab_pos {
                None => p_in,
                Some(prev) => SPoint { x: prev.x + (p_in.x - prev.x) * f, y: prev.y + (p_in.y - prev.y) * f, p: prev.p + (p_in.p - prev.p) * f },
            };
            self.stab_pos = Some(s);
            s
        } else {
            p_in
        };
        if !self.started {
            self.started = true;
            self.ring.push(p);
            self.cursor = p;
            let gap = self.dab(d, p.x, p.y, p.p, 0.0);
            self.to_next = gap;
            return;
        }
        if !self.smooth {
            let from = self.cursor;
            self.walk(d, from, p);
            self.cursor = p;
            self.ring.clear();
            self.ring.push(p);
            return;
        }
        self.ring.push(p);
        if self.ring.len() == 2 {
            let m = mid(self.ring[0], self.ring[1]);
            let from = self.cursor;
            self.walk(d, from, m);
            self.cursor = m;
        } else if self.ring.len() >= 3 {
            let (c, e) = (self.ring[1], mid(self.ring[1], self.ring[2]));
            let s = self.cursor;
            self.curve(d, s, c, e);
            self.cursor = e;
            self.ring.remove(0);
        }
    }

    fn curve(&mut self, d: &mut Drawing, a: SPoint, c: SPoint, b: SPoint) {
        let est = dist(a, c) + dist(c, b);
        let n = ((est / 3.0).ceil() as usize).clamp(1, 64);
        let mut prev = a;
        for i in 1..=n {
            let t = i as f32 / n as f32;
            let (x, y) = quad_point((a.x, a.y), (c.x, c.y), (b.x, b.y), t);
            let u = 1.0 - t;
            let pr = u * u * a.p + 2.0 * u * t * c.p + t * t * b.p;
            let q = SPoint { x, y, p: pr };
            self.walk(d, prev, q);
            prev = q;
        }
    }

    fn walk(&mut self, d: &mut Drawing, a: SPoint, b: SPoint) {
        let seg = dist(a, b);
        if seg < 1e-4 {
            return;
        }
        let ang = (b.y - a.y).atan2(b.x - a.x).to_degrees();
        self.last_angle = ang;
        let mut pos = self.to_next;
        let travel0 = self.travel;
        while pos <= seg {
            let k = pos / seg;
            let (x, y) = (a.x + (b.x - a.x) * k, a.y + (b.y - a.y) * k);
            let pr = a.p + (b.p - a.p) * k;
            self.travel = travel0 + pos;
            let gap = self.dab(d, x, y, pr, ang);
            pos += gap.max(0.25);
        }
        self.travel = travel0 + seg;
        self.to_next = pos - seg;
    }

    fn taper_factor(&self) -> f32 {
        let b = &self.brush;
        let mut len_s = b.taper_start * 8.0 * b.size.max(1.0);
        let mut len_e = b.taper_end * 8.0 * b.size.max(1.0);
        if let Some(total) = self.known_total {
            // A tap, or a stroke shorter than its two tapers, still reaches full size.
            if total <= 0.0 {
                return 1.0;
            }
            if len_s + len_e > total {
                let k = total / (len_s + len_e);
                len_s *= k;
                len_e *= k;
            }
        }
        let mut tf = 1.0f32;
        if len_s > 0.0 {
            tf = tf.min(0.12 + 0.88 * (self.travel / len_s).clamp(0.0, 1.0));
        }
        if len_e > 0.0 {
            if let Some(total) = self.known_total {
                tf = tf.min(0.12 + 0.88 * ((total - self.travel).max(0.0) / len_e).clamp(0.0, 1.0));
            }
        }
        tf
    }

    /// Stamps one dab (and its symmetric copies). Returns the distance to the next dab.
    fn dab(&mut self, d: &mut Drawing, x: f32, y: f32, pressure: f32, dir_deg: f32) -> f32 {
        let b = self.brush.clone();
        let psz = (1.0 - b.pressure_size * (1.0 - pressure)).max(b.min_size.min(1.0));
        let nominal = (b.size * psz * self.taper_factor()).max(0.5);
        let sym = d.symmetry;
        let (w, h) = (d.w, d.h);
        let mut dirty = IRect::EMPTY;
        let n = if b.scatter > 0.0 || b.count > 1 { b.count.max(1) } else { 1 };
        for _ in 0..n {
            let mut diam = nominal;
            if b.size_jitter > 0.0 {
                diam *= 1.0 - b.size_jitter * self.rand();
            }
            diam = diam.max(0.5);
            let mut alpha = b.flow * (1.0 - b.pressure_opacity * (1.0 - pressure));
            if b.opacity_jitter > 0.0 {
                alpha *= 1.0 - b.opacity_jitter * self.rand();
            }
            let (mut ox, mut oy) = (0.0, 0.0);
            if b.scatter > 0.0 {
                let (r1, r2) = (self.rand(), self.rand());
                let rr = b.scatter * nominal * r1.sqrt();
                let th = std::f32::consts::TAU * r2;
                ox = rr * th.cos();
                oy = rr * th.sin();
            }
            let mut angle = b.angle + if b.angle_follow { dir_deg } else { 0.0 };
            if b.angle_jitter > 0.0 {
                angle += b.angle_jitter * 180.0 * (self.rand() - 0.5) * 2.0;
            }
            for (cx, cy, rot, mirror) in sym.copies(w, h, x + ox, y + oy) {
                let ang = if mirror { -angle } else { angle } + rot;
                let r = match b.kind {
                    Kind::Paint | Kind::Eraser => {
                        if b.mix > 0.0 && b.kind == Kind::Paint {
                            self.stamp_wet(d, cx, cy, diam, ang, alpha)
                        } else {
                            self.stamp_cov(d, cx, cy, diam, ang, alpha)
                        }
                    }
                    Kind::Smudge => self.stamp_smudge(d, cx, cy, diam, ang, alpha),
                    Kind::Blur => self.stamp_blur(d, cx, cy, diam, ang, alpha),
                };
                dirty = dirty.union(r);
            }
        }
        self.dirty = self.dirty.union(dirty);
        d.bump(dirty);
        (b.spacing * nominal).max(0.5)
    }

    fn dab_rect(&self, d: &Drawing, cx: f32, cy: f32, diam: f32) -> IRect {
        let rad = diam * 0.5 + 1.5;
        IRect::new((cx - rad).floor() as i32, (cy - rad).floor() as i32, (cx + rad).ceil() as i32 + 1, (cy + rad).ceil() as i32 + 1).clamp_to(d.w, d.h)
    }

    /// Paint and Eraser: accumulate coverage, resolve against `before`.
    fn stamp_cov(&mut self, d: &mut Drawing, cx: f32, cy: f32, diam: f32, angle: f32, alpha: f32) -> IRect {
        let rect = self.dab_rect(d, cx, cy, diam);
        if rect.is_empty() || alpha <= 0.0 {
            return IRect::EMPTY;
        }
        let w = d.w as i32;
        let r = (diam * 0.5).max(0.25);
        let (sn, cs) = angle.to_radians().sin_cos();
        let round = self.brush.roundness;
        let erase = self.brush.kind == Kind::Eraser;
        let rgb = [self.color.r, self.color.g, self.color.b];
        let opacity = self.brush.opacity * (self.color.a as f32 / 255.0);
        let (tip, hardness, grain, gscale) = (self.brush.tip, self.brush.hardness, self.brush.grain, self.brush.grain_scale);
        let sel = d.selection.as_ref();
        let layer = &mut d.layers[self.layer_idx];
        let alpha_lock = layer.alpha_lock;
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let u = dx * cs + dy * sn;
                let v = -dx * sn + dy * cs;
                let mut a = tip_alpha(tip, u / r, v / (r * round), r, hardness);
                if a <= 0.0 {
                    continue;
                }
                a *= grain_at(grain, gscale, x, y) * alpha;
                let i = (y * w + x) as usize;
                let c = self.cov[i] as f32 / 255.0;
                let nb = ((c + a * (1.0 - c)) * 255.0 + 0.5).min(255.0) as u8;
                if nb == self.cov[i] {
                    continue;
                }
                self.cov[i] = nb;
                let m = sel.map_or(1.0, |s| s.mask[i] as f32 / 255.0);
                let total = nb as f32 / 255.0 * opacity * m;
                let p = i * 4;
                let mut px = [self.before[p], self.before[p + 1], self.before[p + 2], self.before[p + 3]];
                put_color(&mut px, rgb, total, alpha_lock, erase);
                layer.px[p..p + 4].copy_from_slice(&px);
            }
        }
        rect
    }

    /// Paint that mixes with what is already on the canvas (oil, watercolor).
    fn stamp_wet(&mut self, d: &mut Drawing, cx: f32, cy: f32, diam: f32, angle: f32, alpha: f32) -> IRect {
        let rect = self.dab_rect(d, cx, cy, diam);
        if rect.is_empty() || alpha <= 0.0 {
            return IRect::EMPTY;
        }
        let w = d.w as i32;
        let r = (diam * 0.5).max(0.25);
        let (sn, cs) = angle.to_radians().sin_cos();
        let round = self.brush.roundness;
        let (tip, hardness, grain, gscale, mix) = (self.brush.tip, self.brush.hardness, self.brush.grain, self.brush.grain_scale, self.brush.mix);
        let opacity = self.brush.opacity * (self.color.a as f32 / 255.0);
        let base = [self.color.r as f32, self.color.g as f32, self.color.b as f32];
        // Sample the canvas under the dab (alpha-weighted, straight color).
        let layer_ro = &d.layers[self.layer_idx];
        let (mut sr, mut sg, mut sb, mut sa) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for k in 0..9 {
            let (ox, oy) = (((k % 3) as f32 - 1.0) * r * 0.45, ((k / 3) as f32 - 1.0) * r * 0.45);
            let (px, py) = (((cx + ox) as i32).clamp(0, d.w as i32 - 1), ((cy + oy) as i32).clamp(0, d.h as i32 - 1));
            let p = ((py * w + px) * 4) as usize;
            let a = layer_ro.px[p + 3] as f32 / 255.0;
            sr += layer_ro.px[p] as f32;
            sg += layer_ro.px[p + 1] as f32;
            sb += layer_ro.px[p + 2] as f32;
            sa += a;
        }
        let sampled = if sa > 0.15 { Some([sr / (sa * 255.0) * 255.0 / 1.0 / 1.0, sg / (sa * 255.0) * 255.0, sb / (sa * 255.0) * 255.0]) } else { None };
        let prev = self.wet.unwrap_or(base);
        let wet = match sampled {
            Some(s) => [prev[0] + (s[0].min(255.0) - prev[0]) * 0.35, prev[1] + (s[1].min(255.0) - prev[1]) * 0.35, prev[2] + (s[2].min(255.0) - prev[2]) * 0.35],
            None => prev,
        };
        self.wet = Some(wet);
        let col = [
            (base[0] + (wet[0] - base[0]) * mix).clamp(0.0, 255.0) as u8,
            (base[1] + (wet[1] - base[1]) * mix).clamp(0.0, 255.0) as u8,
            (base[2] + (wet[2] - base[2]) * mix).clamp(0.0, 255.0) as u8,
        ];
        let sel = d.selection.as_ref();
        let layer = &mut d.layers[self.layer_idx];
        let alpha_lock = layer.alpha_lock;
        for y in rect.y0..rect.y1 {
            for x in rect.x0..rect.x1 {
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let u = dx * cs + dy * sn;
                let v = -dx * sn + dy * cs;
                let mut a = tip_alpha(tip, u / r, v / (r * round), r, hardness);
                if a <= 0.0 {
                    continue;
                }
                a *= grain_at(grain, gscale, x, y) * alpha * opacity;
                let i = (y * w + x) as usize;
                a *= sel.map_or(1.0, |s| s.mask[i] as f32 / 255.0);
                let p = i * 4;
                let mut px = [layer.px[p], layer.px[p + 1], layer.px[p + 2], layer.px[p + 3]];
                put_color(&mut px, col, a, alpha_lock, false);
                layer.px[p..p + 4].copy_from_slice(&px);
            }
        }
        rect
    }

    fn stamp_smudge(&mut self, d: &mut Drawing, cx: f32, cy: f32, diam: f32, angle: f32, alpha: f32) -> IRect {
        let rect = self.dab_rect(d, cx, cy, diam);
        if rect.is_empty() {
            return IRect::EMPTY;
        }
        let n = diam.ceil() as usize + 3;
        let w = d.w as i32;
        let (x_org, y_org) = ((cx - n as f32 / 2.0).round() as i32, (cy - n as f32 / 2.0).round() as i32);
        let r = (diam * 0.5).max(0.25);
        let (sn, cs) = angle.to_radians().sin_cos();
        let round = self.brush.roundness;
        let (tip, hardness) = (self.brush.tip, self.brush.hardness);
        let strength = (self.brush.opacity * alpha.max(0.05)).clamp(0.0, 1.0);
        let sel = d.selection.as_ref();
        let layer = &mut d.layers[self.layer_idx];
        let alpha_lock = layer.alpha_lock;
        let (dw, dh) = (d.w as i32, d.h as i32);
        let read = |layer_px: &[u8], x: i32, y: i32| -> [f32; 4] {
            if x < 0 || y < 0 || x >= dw || y >= dh {
                return [0.0; 4];
            }
            let p = ((y * w + x) * 4) as usize;
            [layer_px[p] as f32, layer_px[p + 1] as f32, layer_px[p + 2] as f32, layer_px[p + 3] as f32]
        };
        if !self.carry_ready || self.carry_n != n {
            self.carry_n = n;
            self.carry = vec![0.0; n * n * 4];
            for j in 0..n {
                for i in 0..n {
                    let c = read(&layer.px, x_org + i as i32, y_org + j as i32);
                    self.carry[(j * n + i) * 4..(j * n + i) * 4 + 4].copy_from_slice(&c);
                }
            }
            self.carry_ready = true;
            return IRect::EMPTY;
        }
        for j in 0..n {
            for i in 0..n {
                let (x, y) = (x_org + i as i32, y_org + j as i32);
                if x < 0 || y < 0 || x >= dw || y >= dh {
                    continue;
                }
                let dx = x as f32 + 0.5 - cx;
                let dy = y as f32 + 0.5 - cy;
                let u = dx * cs + dy * sn;
                let v = -dx * sn + dy * cs;
                let mut a = tip_alpha(tip, u / r, v / (r * round), r, hardness) * strength;
                let pi = (y * w + x) as usize;
                a *= sel.map_or(1.0, |s| s.mask[pi] as f32 / 255.0);
                if a <= 0.0 {
                    continue;
                }
                let cur = read(&layer.px, x, y);
                let ci = (j * n + i) * 4;
                let mut out = [0.0f32; 4];
                for c in 0..4 {
                    out[c] = cur[c] * (1.0 - a) + self.carry[ci + c] * a;
                    self.carry[ci + c] = self.carry[ci + c] * (1.0 - 0.28 * a.min(1.0).max(0.2)) + cur[c] * (0.28 * a.min(1.0).max(0.2));
                }
                if alpha_lock {
                    let da = cur[3];
                    if out[3] > 0.0 {
                        let k = da / out[3];
                        for c in 0..3 {
                            out[c] *= k;
                        }
                    }
                    out[3] = da;
                }
                let p = pi * 4;
                for c in 0..4 {
                    layer.px[p + c] = (out[c] + 0.5).clamp(0.0, 255.0) as u8;
                }
                let m = layer.px[p + 3];
                for c in 0..3 {
                    if layer.px[p + c] > m {
                        layer.px[p + c] = m;
                    }
                }
            }
        }
        rect
    }

    fn stamp_blur(&mut self, d: &mut Drawing, cx: f32, cy: f32, diam: f32, angle: f32, alpha: f32) -> IRect {
        let rect = self.dab_rect(d, cx, cy, diam);
        if rect.is_empty() {
            return IRect::EMPTY;
        }
        let w = d.w as i32;
        let r = (diam * 0.5).max(0.25);
        let (sn, cs) = angle.to_radians().sin_cos();
        let round = self.brush.roundness;
        let (tip, hardness) = (self.brush.tip, self.brush.hardness);
        let strength = (self.brush.opacity * alpha.max(0.05)).clamp(0.0, 1.0);
        let k = ((diam * 0.12 * (0.4 + strength)).round() as i32).clamp(1, 12);
        let src: Vec<u8> = {
            let layer = &d.layers[self.layer_idx];
            let (rw, rh) = (rect.width(), rect.height());
            let mut v = Vec::with_capacity(rw * rh * 4);
            for y in rect.y0..rect.y1 {
                let o = ((y * w + rect.x0) * 4) as usize;
                v.extend_from_slice(&layer.px[o..o + rw * 4]);
            }
            v
        };
        let (rw, rh) = (rect.width() as i32, rect.height() as i32);
        let sel = d.selection.as_ref();
        let layer = &mut d.layers[self.layer_idx];
        let alpha_lock = layer.alpha_lock;
        for y in 0..rh {
            for x in 0..rw {
                let (gx, gy) = (rect.x0 + x, rect.y0 + y);
                let dx = gx as f32 + 0.5 - cx;
                let dy = gy as f32 + 0.5 - cy;
                let u = dx * cs + dy * sn;
                let v = -dx * sn + dy * cs;
                let mut a = tip_alpha(tip, u / r, v / (r * round), r, hardness) * strength;
                let pi = (gy * w + gx) as usize;
                a *= sel.map_or(1.0, |s| s.mask[pi] as f32 / 255.0);
                if a <= 0.0 {
                    continue;
                }
                let mut sum = [0.0f32; 4];
                let mut cnt = 0.0f32;
                for yy in (y - k).max(0)..=(y + k).min(rh - 1) {
                    for xx in (x - k).max(0)..=(x + k).min(rw - 1) {
                        let o = ((yy * rw + xx) * 4) as usize;
                        for c in 0..4 {
                            sum[c] += src[o + c] as f32;
                        }
                        cnt += 1.0;
                    }
                }
                let o = ((y * rw + x) * 4) as usize;
                let p = pi * 4;
                let mut out = [0.0f32; 4];
                for c in 0..4 {
                    out[c] = src[o + c] as f32 * (1.0 - a) + sum[c] / cnt * a;
                }
                if alpha_lock {
                    let da = src[o + 3] as f32;
                    if out[3] > 0.0 {
                        let kk = da / out[3];
                        for c in 0..3 {
                            out[c] *= kk;
                        }
                    }
                    out[3] = da;
                }
                for c in 0..4 {
                    layer.px[p + c] = (out[c] + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        }
        rect
    }

    /// Catches up with the pointer, applies the end taper, and records the
    /// stroke as one undo step. Returns what changed.
    pub fn finish(mut self, d: &mut Drawing) -> IRect {
        if let Some(last) = self.last_input {
            if self.stabilize && self.brush.stabilization > 0.0 {
                for _ in 0..60 {
                    let cur = self.stab_pos;
                    match cur {
                        Some(s) if dist(s, last) > 0.5 => self.feed(d, last),
                        _ => break,
                    }
                }
            }
            if self.smooth && self.ring.len() >= 2 {
                let end = *self.ring.last().unwrap();
                let from = self.cursor;
                self.walk(d, from, end);
                self.cursor = end;
            }
        }
        let tapers = self.brush.taper_start > 0.0 || self.brush.taper_end > 0.0;
        let replay = self.known_total.is_none() && tapers && ((self.brush.taper_end > 0.0 && self.raw.len() >= 2) || self.raw.len() == 1);
        if replay {
            // The end taper (and a tap's full size) needs the whole length: replay with it known.
            let total: f32 = self.raw.windows(2).map(|w| dist(w[0], w[1])).sum();
            let rect = self.dirty;
            if rect.is_empty() {
                return self.commit(d);
            }
            let w = d.w;
            let rw = rect.width() * 4;
            for y in rect.y0..rect.y1 {
                let o = (y as usize * w + rect.x0 as usize) * 4;
                d.layers[self.layer_idx].px[o..o + rw].copy_from_slice(&self.before[o..o + rw]);
            }
            let mut again = StrokeSession::begin(d, &self.brush, self.color, self.smooth, self.stabilize).unwrap_or_else(|_| unreachable_session());
            again.known_total = Some(total);
            again.before = std::mem::take(&mut self.before);
            for p in std::mem::take(&mut self.raw) {
                again.add(d, p);
            }
            again.dirty = again.dirty.union(rect);
            return again.commit(d);
        }
        self.commit(d)
    }

    fn commit(self, d: &mut Drawing) -> IRect {
        let rect = self.dirty.clamp_to(d.w, d.h);
        if !rect.is_empty() {
            d.commit_patch(self.layer_idx, rect, &self.before);
        }
        rect
    }

    /// Puts the layer back as it was before the stroke.
    pub fn cancel(self, d: &mut Drawing) {
        let rect = self.dirty.clamp_to(d.w, d.h);
        if rect.is_empty() {
            return;
        }
        let rw = rect.width() * 4;
        for y in rect.y0..rect.y1 {
            let o = (y as usize * d.w + rect.x0 as usize) * 4;
            d.layers[self.layer_idx].px[o..o + rw].copy_from_slice(&self.before[o..o + rw]);
        }
        d.bump(rect);
    }
}

/// `begin` only fails for a locked layer, which `finish` already checked.
fn unreachable_session() -> StrokeSession {
    panic!("a stroke session that began once cannot fail to begin again")
}

/// Draws a whole stroke through `pts` as one undo step.
pub fn render_stroke(d: &mut Drawing, brush: &Brush, color: Rgba, pts: &[SPoint], smooth: bool, stabilize: bool) -> Result<IRect, String> {
    if pts.is_empty() {
        return Err("A stroke needs at least one point.".into());
    }
    let mut s = StrokeSession::begin(d, brush, color, smooth, stabilize)?;
    s.known_total = Some(pts.windows(2).map(|w| dist(w[0], w[1])).sum());
    for p in pts {
        s.add(d, *p);
    }
    // known_total is set, so finish() never needs the replay path.
    Ok(s.finish(d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(w: usize, h: usize) -> Drawing {
        Drawing::new(w, h, None).unwrap()
    }

    fn line(a: (f32, f32), b: (f32, f32)) -> Vec<SPoint> {
        vec![SPoint::new(a.0, a.1, 1.0), SPoint::new(b.0, b.1, 1.0)]
    }

    fn alpha_at(dr: &Drawing, x: usize, y: usize) -> u8 {
        dr.layers[0].px[(y * dr.w + x) * 4 + 3]
    }

    fn pen(size: f32) -> Brush {
        Brush { size, ..Brush::default() }
    }

    #[test]
    fn a_hard_stroke_paints_its_path_and_not_far_from_it() {
        let mut dr = d(64, 64);
        render_stroke(&mut dr, &pen(6.0), Rgba::new(255, 0, 0, 255), &line((8.0, 32.0), (56.0, 32.0)), false, false).unwrap();
        assert_eq!(alpha_at(&dr, 30, 32), 255);
        assert_eq!(&dr.layers[0].px[(32 * 64 + 30) * 4..(32 * 64 + 30) * 4 + 3], &[255, 0, 0]);
        assert_eq!(alpha_at(&dr, 30, 45), 0);
        assert_eq!(alpha_at(&dr, 2, 32), 0);
    }

    #[test]
    fn one_stroke_is_one_undo_step() {
        let mut dr = d(32, 32);
        render_stroke(&mut dr, &pen(4.0), Rgba::BLACK, &line((4.0, 4.0), (28.0, 28.0)), true, false).unwrap();
        assert_eq!(dr.history_depth().0, 1);
        assert!(dr.undo());
        assert!(dr.layers[0].px.iter().all(|b| *b == 0));
    }

    #[test]
    fn opacity_caps_a_stroke_even_where_it_overlaps_itself() {
        let mut dr = d(48, 48);
        let b = Brush { size: 10.0, opacity: 0.5, ..Brush::default() };
        let pts = vec![SPoint::new(8.0, 24.0, 1.0), SPoint::new(40.0, 24.0, 1.0), SPoint::new(8.0, 24.0, 1.0), SPoint::new(40.0, 24.0, 1.0)];
        render_stroke(&mut dr, &b, Rgba::BLACK, &pts, false, false).unwrap();
        let a = alpha_at(&dr, 24, 24);
        assert!((a as i32 - 128).abs() <= 2, "alpha {a}");
    }

    #[test]
    fn a_low_flow_brush_builds_up_but_stays_under_the_opacity_cap() {
        let mut dr = d(48, 48);
        let b = Brush { size: 12.0, flow: 0.1, hardness: 1.0, ..Brush::default() };
        render_stroke(&mut dr, &b, Rgba::BLACK, &line((10.0, 24.0), (38.0, 24.0)), false, false).unwrap();
        let a = alpha_at(&dr, 24, 24);
        assert!(a > 30 && a <= 255, "alpha {a}");
    }

    #[test]
    fn the_eraser_removes_paint() {
        let mut dr = d(32, 32);
        render_stroke(&mut dr, &pen(20.0), Rgba::BLACK, &[SPoint::new(16.0, 16.0, 1.0)], false, false).unwrap();
        assert_eq!(alpha_at(&dr, 16, 16), 255);
        let e = Brush { kind: Kind::Eraser, size: 8.0, ..Brush::default() };
        render_stroke(&mut dr, &e, Rgba::BLACK, &[SPoint::new(16.0, 16.0, 1.0)], false, false).unwrap();
        assert_eq!(alpha_at(&dr, 16, 16), 0);
        assert_eq!(alpha_at(&dr, 16 + 8, 16), 255);
    }

    #[test]
    fn a_soft_brush_fades_toward_the_edge() {
        let mut dr = d(40, 40);
        let b = Brush { size: 30.0, hardness: 0.0, ..Brush::default() };
        render_stroke(&mut dr, &b, Rgba::BLACK, &[SPoint::new(20.0, 20.0, 1.0)], false, false).unwrap();
        let (c, m, e) = (alpha_at(&dr, 20, 20), alpha_at(&dr, 28, 20), alpha_at(&dr, 34, 20));
        assert!(c > m && m > e, "{c} {m} {e}");
    }

    #[test]
    fn pressure_changes_the_width() {
        let mut thin = d(64, 32);
        let mut thick = d(64, 32);
        let b = Brush { size: 16.0, pressure_size: 1.0, min_size: 0.1, ..Brush::default() };
        let lo = vec![SPoint::new(8.0, 16.0, 0.2), SPoint::new(56.0, 16.0, 0.2)];
        let hi = vec![SPoint::new(8.0, 16.0, 1.0), SPoint::new(56.0, 16.0, 1.0)];
        render_stroke(&mut thin, &b, Rgba::BLACK, &lo, false, false).unwrap();
        render_stroke(&mut thick, &b, Rgba::BLACK, &hi, false, false).unwrap();
        let count = |dr: &Drawing| (0..32).filter(|y| alpha_at(dr, 32, *y) > 128).count();
        assert!(count(&thick) > count(&thin) + 4, "{} vs {}", count(&thick), count(&thin));
    }

    #[test]
    fn taper_thins_the_ends() {
        let mut dr = d(120, 40);
        let b = Brush { size: 16.0, taper_start: 0.4, taper_end: 0.4, ..Brush::default() };
        render_stroke(&mut dr, &b, Rgba::BLACK, &line((6.0, 20.0), (114.0, 20.0)), false, false).unwrap();
        let width = |x: usize| (0..40).filter(|y| alpha_at(&dr, x, *y) > 128).count();
        assert!(width(60) > width(9) + 3, "{} vs {}", width(60), width(9));
        assert!(width(60) > width(111) + 3, "{} vs {}", width(60), width(111));
    }

    #[test]
    fn symmetry_mirrors_the_stroke() {
        let mut dr = d(64, 64);
        dr.symmetry = super::super::doc::Symmetry::Horizontal;
        render_stroke(&mut dr, &pen(6.0), Rgba::BLACK, &[SPoint::new(10.0, 20.0, 1.0)], false, false).unwrap();
        assert_eq!(alpha_at(&dr, 10, 20), 255);
        assert_eq!(alpha_at(&dr, 53, 20), 255);
        assert_eq!(alpha_at(&dr, 32, 20), 0);
    }

    #[test]
    fn the_selection_confines_the_stroke() {
        let mut dr = d(32, 32);
        let mut sel = super::super::doc::Selection::empty(32, 32);
        for y in 0..32 {
            for x in 0..16 {
                sel.mask[y * 32 + x] = 255;
            }
        }
        dr.set_selection(Some(sel));
        render_stroke(&mut dr, &pen(10.0), Rgba::BLACK, &line((4.0, 16.0), (28.0, 16.0)), false, false).unwrap();
        assert_eq!(alpha_at(&dr, 8, 16), 255);
        assert_eq!(alpha_at(&dr, 24, 16), 0);
    }

    #[test]
    fn alpha_lock_never_paints_outside_existing_pixels() {
        let mut dr = d(32, 32);
        render_stroke(&mut dr, &pen(8.0), Rgba::new(0, 0, 255, 255), &[SPoint::new(8.0, 16.0, 1.0)], false, false).unwrap();
        dr.layers[0].alpha_lock = true;
        render_stroke(&mut dr, &pen(40.0), Rgba::new(255, 0, 0, 255), &[SPoint::new(16.0, 16.0, 1.0)], false, false).unwrap();
        assert_eq!(alpha_at(&dr, 8, 16), 255);
        assert_eq!(&dr.layers[0].px[(16 * 32 + 8) * 4..(16 * 32 + 8) * 4 + 3], &[255, 0, 0]);
        assert_eq!(alpha_at(&dr, 24, 16), 0);
    }

    #[test]
    fn a_locked_layer_refuses_strokes() {
        let mut dr = d(16, 16);
        dr.set_layer_props(0, |p| p.locked = true).unwrap();
        assert!(render_stroke(&mut dr, &pen(4.0), Rgba::BLACK, &[SPoint::new(8.0, 8.0, 1.0)], false, false).is_err());
    }

    #[test]
    fn smudge_drags_color_along_the_stroke() {
        let mut dr = d(64, 32);
        for y in 0..32usize {
            for x in 0..32usize {
                let p = (y * 64 + x) * 4;
                dr.layers[0].px[p..p + 4].copy_from_slice(&[255, 0, 0, 255]);
            }
        }
        let b = Brush { kind: Kind::Smudge, size: 14.0, opacity: 1.0, hardness: 1.0, ..Brush::default() };
        render_stroke(&mut dr, &b, Rgba::BLACK, &line((24.0, 16.0), (52.0, 16.0)), false, false).unwrap();
        assert!(alpha_at(&dr, 44, 16) > 0, "the red was dragged into empty canvas");
    }

    #[test]
    fn blur_softens_a_hard_edge() {
        let mut dr = d(32, 32);
        for y in 0..32usize {
            for x in 0..16usize {
                let p = (y * 32 + x) * 4;
                dr.layers[0].px[p..p + 4].copy_from_slice(&[0, 0, 0, 255]);
            }
        }
        let before = alpha_at(&dr, 17, 16);
        assert_eq!(before, 0);
        let b = Brush { kind: Kind::Blur, size: 24.0, opacity: 1.0, hardness: 1.0, ..Brush::default() };
        render_stroke(&mut dr, &b, Rgba::BLACK, &[SPoint::new(16.0, 16.0, 1.0)], false, false).unwrap();
        assert!(alpha_at(&dr, 17, 16) > 0 && alpha_at(&dr, 14, 16) < 255);
    }

    #[test]
    fn presets_are_valid_and_findable() {
        let all = presets();
        assert!(all.len() >= 25);
        let mut names: Vec<_> = all.iter().map(|b| b.name.clone()).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), all.len(), "preset names are unique");
        for b in &all {
            assert_eq!(b, &b.clone().clamped(), "{} has an out-of-range field", b.name);
        }
        assert!(find_preset("g-pen").is_some());
        assert!(find_preset("Soft Airbrush").is_some());
        assert!(find_preset("nope").is_none());
        assert_eq!(find_preset("eraser").unwrap().kind, Kind::Eraser);
    }

    #[test]
    fn every_preset_can_draw_a_stroke_without_panicking() {
        for b in presets() {
            let mut dr = d(96, 64);
            dr.layers[0].px.iter_mut().for_each(|v| *v = 200);
            let pts = vec![SPoint::new(10.0, 10.0, 0.4), SPoint::new(40.0, 30.0, 0.9), SPoint::new(80.0, 20.0, 0.6), SPoint::new(90.0, 60.0, 1.0)];
            render_stroke(&mut dr, &b, Rgba::new(10, 120, 200, 255), &pts, true, true).unwrap_or_else(|e| panic!("{}: {e}", b.name));
        }
    }

    #[test]
    fn strokes_are_deterministic() {
        let run = || {
            let mut dr = d(64, 64);
            let b = find_preset("Spray").unwrap();
            render_stroke(&mut dr, &b, Rgba::BLACK, &line((8.0, 8.0), (56.0, 56.0)), true, false).unwrap();
            dr.layers[0].px.clone()
        };
        assert_eq!(run(), run());
    }
}
