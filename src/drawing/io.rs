//! Reading and writing pictures: PNG and JPEG export, image import, and the
//! layered project format (.rsd: JSON with one PNG per layer).

use serde_json::{json, Value as J};

use super::anim::{Ease, Fx, FxKind, Pose, Track, CAMERA, MAX_FRAMES};

use super::b64;
use super::blend::Blend;
use super::color::Rgba;
use super::ipv::IpvEdit;
use super::psd::{self, PsdLayer};
use super::doc::{check_size, straight_to_premul, CompositeOpts, Drawing, Layer, MAX_LAYERS};
use super::transform::{resample, Affine};

const MAX_FILE_BYTES: usize = 128 * 1024 * 1024;
/// A decoded picture is held as 4 bytes a pixel, so the phone allows less.
const MAX_IMPORT_PIXELS: usize = if cfg!(target_os = "android") { 25_000_000 } else { 50_000_000 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Png,
    Jpeg,
    /// The layered project file.
    Rsd,
    Psd,
    /// ibisPaint; written only over an existing .ipv (`export_ipv`).
    Ipv,
}

impl Format {
    pub fn from_name(s: &str) -> Option<Format> {
        match s.trim().trim_start_matches('.').to_ascii_lowercase().as_str() {
            "png" => Some(Format::Png),
            "jpg" | "jpeg" => Some(Format::Jpeg),
            "rsd" | "project" => Some(Format::Rsd),
            "psd" => Some(Format::Psd),
            "ipv" => Some(Format::Ipv),
            _ => None,
        }
    }

    pub fn from_path(p: &str) -> Option<Format> {
        std::path::Path::new(p).extension().and_then(|e| e.to_str()).and_then(Format::from_name)
    }

    pub fn extension(self) -> &'static str {
        match self {
            Format::Png => "png",
            Format::Jpeg => "jpg",
            Format::Rsd => "rsd",
            Format::Psd => "psd",
            Format::Ipv => "ipv",
        }
    }
}

pub fn encode_png(straight: &[u8], w: usize, h: usize) -> Result<Vec<u8>, String> {
    let img = image::RgbaImage::from_raw(w as u32, h as u32, straight.to_vec()).ok_or("The pixel buffer does not match the size.")?;
    let mut cur = std::io::Cursor::new(Vec::new());
    img.write_to(&mut cur, image::ImageFormat::Png).map_err(|e| format!("PNG: {e}"))?;
    Ok(cur.into_inner())
}

/// The same with the fastest compression, for the background autosave.
pub fn encode_png_fast(straight: &[u8], w: usize, h: usize) -> Result<Vec<u8>, String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::ImageEncoder;
    let mut out = Vec::new();
    PngEncoder::new_with_quality(&mut out, CompressionType::Fast, FilterType::Sub)
        .write_image(straight, w as u32, h as u32, image::ExtendedColorType::Rgba8)
        .map_err(|e| format!("PNG: {e}"))?;
    Ok(out)
}

/// JPEG has no alpha: the picture is laid over white.
pub fn encode_jpeg(straight: &[u8], w: usize, h: usize) -> Result<Vec<u8>, String> {
    let mut rgb = Vec::with_capacity(w * h * 3);
    for p in straight.chunks_exact(4) {
        let a = p[3] as u32;
        for c in 0..3 {
            rgb.push(((p[c] as u32 * a + 255 * (255 - a) + 127) / 255) as u8);
        }
    }
    let img = image::RgbImage::from_raw(w as u32, h as u32, rgb).ok_or("The pixel buffer does not match the size.")?;
    let mut cur = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img).write_to(&mut cur, image::ImageFormat::Jpeg).map_err(|e| format!("JPEG: {e}"))?;
    Ok(cur.into_inner())
}

/// Straight-alpha RGBA8 of a PNG, JPEG or other format the image crate reads.
pub fn decode_image(bytes: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("The image file is too large.".into());
    }
    let img = image::load_from_memory(bytes).map_err(|e| format!("Could not read the image: {e}"))?.to_rgba8();
    let (w, h) = (img.width() as usize, img.height() as usize);
    if w * h > MAX_IMPORT_PIXELS {
        return Err(format!("The image is too large ({w} x {h})."));
    }
    Ok((w, h, img.into_raw()))
}

/// The finished picture in `fmt`.
pub fn export(d: &Drawing, fmt: Format, opts: &CompositeOpts) -> Result<Vec<u8>, String> {
    match fmt {
        Format::Png => encode_png(&d.flatten_straight(opts), d.w, d.h),
        Format::Jpeg => encode_jpeg(&d.flatten_straight(&CompositeOpts { paper: true, ..*opts }), d.w, d.h),
        Format::Rsd => to_rsd(d).map(String::into_bytes),
        Format::Psd => to_psd(d),
        Format::Ipv => Err("Writing .ipv needs an existing .ipv to base it on.".into()),
    }
}

const PAPER_LAYER: &str = "Paper";

fn straight(px: &[u8]) -> Vec<u8> {
    let mut v = px.to_vec();
    super::doc::premul_to_straight(&mut v);
    v
}

/// The picture as other programs preview it: flattened over white.
fn over_white(d: &Drawing) -> Vec<u8> {
    let mut px = d.flatten_straight(&CompositeOpts { paper: true, only_layer: None });
    for p in px.chunks_exact_mut(4) {
        let a = p[3] as u32;
        for c in &mut p[..3] {
            *c = ((*c as u32 * a + 255 * (255 - a) + 127) / 255) as u8;
        }
        p[3] = 255;
    }
    px
}

/// Every layer with its settings; the paper becomes a solid bottom layer.
pub fn to_psd(d: &Drawing) -> Result<Vec<u8>, String> {
    let mut layers = Vec::new();
    if let Some(c) = d.paper {
        let px = [c.r, c.g, c.b, 255].repeat(d.w * d.h);
        layers.push(PsdLayer { name: PAPER_LAYER.into(), visible: true, opacity: 1.0, blend: "normal", clip: false, alpha_lock: false, px });
    }
    for l in &d.layers {
        layers.push(PsdLayer {
            name: l.name.clone(),
            visible: l.visible,
            opacity: l.opacity,
            blend: l.blend.name(),
            clip: l.clip,
            alpha_lock: l.alpha_lock,
            px: straight(&l.px),
        });
    }
    psd::write(d.w, d.h, &layers, &over_white(d))
}

fn from_psd(bytes: &[u8]) -> Result<(Drawing, Vec<String>), String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("The .psd file is too large.".into());
    }
    let mut file = psd::parse(bytes)?;
    check_size(file.w, file.h)?;
    let mut paper = None;
    if file.layers.len() > 1 {
        let l = &file.layers[0];
        let p = &l.px[..4];
        if l.name == PAPER_LAYER && l.visible && l.opacity >= 1.0 && l.blend == "normal" && p[3] == 255 && l.px.chunks_exact(4).all(|q| q == p) {
            paper = Some(Rgba::new(p[0], p[1], p[2], 255));
            file.layers.remove(0);
        }
    }
    if file.layers.len() > MAX_LAYERS {
        return Err(format!("The .psd file has {} layers; the limit is {MAX_LAYERS}.", file.layers.len()));
    }
    let mut d = Drawing::new(file.w, file.h, paper)?;
    d.layers.clear();
    for layer in file.layers {
        let id = d.alloc_id();
        let mut l = Layer::new(id, &layer.name, 0, 0);
        l.px = layer.px;
        straight_to_premul(&mut l.px);
        l.visible = layer.visible;
        l.opacity = layer.opacity;
        l.blend = Blend::from_name(layer.blend).unwrap_or(Blend::Normal);
        l.clip = layer.clip;
        l.alpha_lock = layer.alpha_lock;
        d.layers.push(l);
    }
    d.active = d.layers.len() - 1;
    d.bump(super::doc::IRect::new(0, 0, file.w as i32, file.h as i32));
    Ok((d, file.notes))
}

/// The drawing written over `template`, the .ipv it was opened from. Layers
/// that were not painted on keep the template's exact bytes.
pub fn export_ipv(d: &Drawing, template: &[u8]) -> Result<Vec<u8>, String> {
    let old = super::ipv::parse(template, &decode_image)?;
    if (old.w, old.h) != (d.w, d.h) {
        return Err(format!("The .ipv canvas is {} x {} but the drawing is {} x {}.", old.w, old.h, d.w, d.h));
    }
    if d.paper.is_some_and(|c| c != Rgba::WHITE) {
        return Err("The paper color cannot be changed in an .ipv export; use white or transparent.".into());
    }
    if d.layers.iter().any(|l| l.blend != Blend::Normal || l.clip) {
        return Err("Blend modes and clipping cannot be written to .ipv yet. Set those layers to normal, or save as .psd.".into());
    }
    let edits = d
        .layers
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let same = old.layers.get(i).is_some_and(|o| {
                let mut px = o.px.clone();
                straight_to_premul(&mut px);
                px == l.px
            });
            IpvEdit { name: l.name.clone(), visible: l.visible, opacity: l.opacity, px: (!same).then(|| straight(&l.px)) }
        })
        .collect::<Vec<_>>();
    let preview = encode_png(&over_white(d), d.w, d.h)?;
    let encode = |w: usize, h: usize, px: &[u8]| encode_png(px, w, h);
    super::ipv::rewrite(template, &edits, d.paper.is_some(), &preview, &decode_image, &encode)
}

pub fn to_rsd(d: &Drawing) -> Result<String, String> {
    let mut pngs = Vec::with_capacity(d.layers.len());
    for i in 0..d.layers.len() {
        pngs.push(layer_png(d, i, false)?);
    }
    assemble_rsd(d, &pngs)
}

/// One layer as a PNG (straight alpha). `fast` trades size for time.
pub fn layer_png(d: &Drawing, i: usize, fast: bool) -> Result<Vec<u8>, String> {
    let l = d.layers.get(i).ok_or("No such layer.")?;
    let mut straight = l.px.clone();
    super::doc::premul_to_straight(&mut straight);
    if fast {
        encode_png_fast(&straight, d.w, d.h)
    } else {
        encode_png(&straight, d.w, d.h)
    }
}

/// The project text from the layers' PNGs (one per layer, bottom to top).
pub fn assemble_rsd(d: &Drawing, pngs: &[Vec<u8>]) -> Result<String, String> {
    if pngs.len() != d.layers.len() {
        return Err("The layers changed while saving.".into());
    }
    let mut layers = Vec::new();
    for (l, png) in d.layers.iter().zip(pngs) {
        layers.push(json!({
            "name": l.name,
            "visible": l.visible,
            "opacity": l.opacity,
            "blend": l.blend.name(),
            "locked": l.locked,
            "alpha_lock": l.alpha_lock,
            "clip": l.clip,
            "png": b64::encode(png),
        }));
    }
    let doc = json!({
        "format": "rustudio-drawing",
        "version": 1,
        "width": d.w,
        "height": d.h,
        "paper": d.paper.map(|p| p.to_hex()),
        "active": d.active,
        "layers": layers,
        "anim": anim_json(d),
    });
    serde_json::to_string(&doc).map_err(|e| e.to_string())
}

pub fn from_rsd(text: &str) -> Result<Drawing, String> {
    let v: J = serde_json::from_str(text).map_err(|e| format!("Not a drawing project: {e}"))?;
    if v["format"] != "rustudio-drawing" {
        return Err("Not a RuStudio drawing project (.rsd).".into());
    }
    let w = v["width"].as_u64().unwrap_or(0) as usize;
    let h = v["height"].as_u64().unwrap_or(0) as usize;
    check_size(w, h)?;
    let paper = match v["paper"].as_str() {
        Some(s) => Some(Rgba::from_hex(s).ok_or("The project has an invalid paper color.")?),
        None => None,
    };
    let entries = v["layers"].as_array().ok_or("The project has no layers.")?;
    if entries.is_empty() || entries.len() > MAX_LAYERS {
        return Err(format!("A project has 1 to {MAX_LAYERS} layers."));
    }
    let mut d = Drawing::new(w, h, paper)?;
    d.layers.clear();
    for e in entries {
        let png = b64::decode(e["png"].as_str().ok_or("A layer has no image data.")?).ok_or("A layer's image data is not valid base64.")?;
        let (lw, lh, mut px) = decode_image(&png)?;
        if (lw, lh) != (w, h) {
            return Err(format!("A layer is {lw} x {lh} but the canvas is {w} x {h}."));
        }
        straight_to_premul(&mut px);
        let id = d.alloc_id();
        let mut l = Layer::new(id, e["name"].as_str().unwrap_or("Layer"), 0, 0);
        l.px = px;
        l.visible = e["visible"].as_bool().unwrap_or(true);
        l.opacity = e["opacity"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0) as f32;
        l.blend = e["blend"].as_str().and_then(Blend::from_name).unwrap_or(Blend::Normal);
        l.locked = e["locked"].as_bool().unwrap_or(false);
        l.alpha_lock = e["alpha_lock"].as_bool().unwrap_or(false);
        l.clip = e["clip"].as_bool().unwrap_or(false);
        d.layers.push(l);
    }
    d.active = (v["active"].as_u64().unwrap_or(0) as usize).min(d.layers.len() - 1);
    anim_from_json(&mut d, &v["anim"]);
    d.bump(super::doc::IRect::new(0, 0, w as i32, h as i32));
    Ok(d)
}

/// Layer ids are not stored, so tracks and parents are saved by layer index.
fn anim_json(d: &Drawing) -> J {
    let tracks: Vec<J> = d
        .layers
        .iter()
        .enumerate()
        .filter_map(|(i, l)| {
            let t = d.anim.tracks.get(&l.id)?;
            let keys = keys_json(t);
            let warps: Vec<J> = t.warps.iter().map(|(f, w)| json!([f, w.iter().flat_map(|p| [p.0, p.1]).collect::<Vec<f32>>()])).collect();
            Some(json!({"warps": warps, "layer": i, "pivot": t.pivot.map(|p| [p.0, p.1]), "parent": t.parent.and_then(|id| d.layer_index(id)), "keys": keys}))
        })
        .collect();
    let effects: Vec<J> = d.anim.effects.iter().map(|e| json!([e.kind.name(), e.start, e.end, e.strength])).collect();
    let camera = d.anim.tracks.get(&CAMERA).map(keys_json);
    json!({"frames": d.anim.frames, "fps": d.anim.fps, "tracks": tracks, "camera": camera, "effects": effects})
}

fn keys_json(t: &Track) -> Vec<J> {
    t.keys.iter().map(|(f, p)| json!([f, p.x, p.y, p.rotate, p.scale_x, p.scale_y, p.opacity, p.ease.name(), p.bend])).collect()
}

fn read_keys(track: &mut Track, v: &J) {
    for k in v.as_array().into_iter().flatten() {
        let n = |i: usize| k[i].as_f64().unwrap_or(f64::NAN) as f32;
        let Some(frame) = k[0].as_u64().filter(|f| *f < MAX_FRAMES as u64) else { continue };
        let pose = Pose { x: n(1), y: n(2), rotate: n(3), scale_x: n(4), scale_y: n(5), opacity: n(6), ease: k[7].as_str().and_then(Ease::from_name).unwrap_or(Ease::InOut), bend: n(8) };
        track.keys.insert(frame as u32, pose.clamped());
    }
}

fn anim_from_json(d: &mut Drawing, v: &J) {
    d.anim.frames = v["frames"].as_u64().map_or(d.anim.frames, |n| (n as u32).clamp(1, MAX_FRAMES));
    d.anim.fps = v["fps"].as_u64().map_or(d.anim.fps, |n| (n as u32).clamp(1, 50));
    for t in v["tracks"].as_array().into_iter().flatten() {
        let index = |k: &str| t[k].as_u64().and_then(|i| d.layers.get(i as usize)).map(|l| l.id);
        let Some(id) = index("layer") else { continue };
        let parent = index("parent").filter(|p| !d.anim.would_loop(id, *p));
        let mut track = Track { parent, pivot: t["pivot"][0].as_f64().zip(t["pivot"][1].as_f64()).map(|(x, y)| (x as f32, y as f32)), ..Track::default() };
        read_keys(&mut track, &t["keys"]);
        for w in t["warps"].as_array().into_iter().flatten() {
            let Some(frame) = w[0].as_u64().filter(|f| *f < MAX_FRAMES as u64) else { continue };
            let n = |i: usize| w[1][i].as_f64().filter(|v| v.is_finite()).unwrap_or(0.0).clamp(-4096.0, 4096.0) as f32;
            track.warps.insert(frame as u32, std::array::from_fn(|k| (n(k * 2), n(k * 2 + 1))));
        }
        d.anim.tracks.insert(id, track);
    }
    if v["camera"].is_array() {
        read_keys(d.anim.tracks.entry(CAMERA).or_default(), &v["camera"]);
    }
    for e in v["effects"].as_array().into_iter().flatten().take(100) {
        let Some(kind) = e[0].as_str().and_then(FxKind::from_name) else { continue };
        let start = e[1].as_u64().unwrap_or(0).min(MAX_FRAMES as u64 - 1) as u32;
        let end = e[2].as_u64().unwrap_or(0).clamp(start as u64, MAX_FRAMES as u64 - 1) as u32;
        let strength = e[3].as_f64().unwrap_or(0.0).clamp(0.0, 256.0) as f32;
        d.anim.effects.push(Fx { kind, start, end, strength });
    }
}

/// Writes the picture to `path` (the format comes from the extension unless
/// given). Returns the format and the number of bytes written.
pub fn save_to_path(d: &Drawing, path: &str, fmt: Option<Format>, opts: &CompositeOpts) -> Result<(Format, usize), String> {
    let fmt = fmt.or_else(|| Format::from_path(path)).ok_or("Use a .png, .jpg, .rsd or .psd file name.")?;
    let bytes = export(d, fmt, opts)?;
    if let Some(parent) = std::path::Path::new(path).parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
    }
    super::access::write_atomic(std::path::Path::new(path), &bytes)?;
    Ok((fmt, bytes.len()))
}

/// Opens a project, or a picture as a new one-layer drawing.
pub fn load_from_path(path: &str) -> Result<Drawing, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    load_from_bytes(&bytes, Format::from_path(path))
}

pub fn load_from_bytes(bytes: &[u8], hint: Option<Format>) -> Result<Drawing, String> {
    load_with_notes(bytes, hint).map(|(d, _)| d)
}

/// An ibisPaint artwork as a drawing, with what could not be carried over.
fn from_ipv(bytes: &[u8]) -> Result<(Drawing, Vec<String>), String> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err("The .ipv file is too large.".into());
    }
    let file = super::ipv::parse(bytes, &decode_image)?;
    check_size(file.w, file.h)?;
    if file.layers.len() > MAX_LAYERS {
        return Err(format!("The .ipv file has {} layers; the limit is {MAX_LAYERS}.", file.layers.len()));
    }
    let mut d = Drawing::new(file.w, file.h, file.paper_visible.then_some(Rgba::WHITE))?;
    d.layers.clear();
    for layer in file.layers {
        let id = d.alloc_id();
        let mut l = Layer::new(id, &layer.name, 0, 0);
        l.px = layer.px;
        straight_to_premul(&mut l.px);
        l.visible = layer.visible;
        l.opacity = layer.opacity;
        d.layers.push(l);
    }
    d.active = d.layers.len() - 1;
    d.bump(super::doc::IRect::new(0, 0, file.w as i32, file.h as i32));
    Ok((d, file.notes))
}

/// `load_from_bytes`, also returning import warnings (only .ipv has any).
pub fn load_with_notes(bytes: &[u8], hint: Option<Format>) -> Result<(Drawing, Vec<String>), String> {
    if psd::looks_like_psd(bytes) {
        return from_psd(bytes);
    }
    if super::ipv::looks_like_ipv(bytes) {
        return from_ipv(bytes);
    }
    if hint == Some(Format::Rsd) || bytes.first() == Some(&b'{') {
        let text = std::str::from_utf8(bytes).map_err(|_| "The project file is not text.")?;
        return from_rsd(text).map(|d| (d, Vec::new()));
    }
    let (w, h, mut px) = decode_image(bytes)?;
    check_size(w, h)?;
    straight_to_premul(&mut px);
    let mut d = Drawing::new(w, h, Some(Rgba::WHITE))?;
    d.layers[0].px = px;
    d.layers[0].name = "Image".into();
    Ok((d, Vec::new()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fit {
    Contain,
    Cover,
    Stretch,
    Original,
}

impl Fit {
    pub fn from_name(s: &str) -> Option<Fit> {
        match s.trim().to_ascii_lowercase().as_str() {
            "contain" | "fit" => Some(Fit::Contain),
            "cover" | "fill" => Some(Fit::Cover),
            "stretch" => Some(Fit::Stretch),
            "original" | "none" => Some(Fit::Original),
            _ => None,
        }
    }
}

/// Adds a picture (straight RGBA) as a new layer, scaled onto the canvas by `fit`.
pub fn place_image(d: &mut Drawing, iw: usize, ih: usize, mut px: Vec<u8>, name: &str, fit: Fit) -> Result<usize, String> {
    if iw == 0 || ih == 0 || px.len() != iw * ih * 4 {
        return Err("The image has no pixels.".into());
    }
    straight_to_premul(&mut px);
    let (cw, ch) = (d.w as f32, d.h as f32);
    let (sx, sy) = match fit {
        Fit::Contain => {
            let s = (cw / iw as f32).min(ch / ih as f32);
            (s, s)
        }
        Fit::Cover => {
            let s = (cw / iw as f32).max(ch / ih as f32);
            (s, s)
        }
        Fit::Stretch => (cw / iw as f32, ch / ih as f32),
        Fit::Original => (1.0, 1.0),
    };
    let (ox, oy) = ((cw - iw as f32 * sx) / 2.0, (ch - ih as f32 * sy) / 2.0);
    let inv = Affine::scale(sx, sy).then(Affine::translate(ox, oy)).inverse().ok_or("Bad image scale.")?;
    let bilinear = (sx - 1.0).abs() > 1e-3 || (sy - 1.0).abs() > 1e-3;
    let layer_px = resample(&px, iw, ih, d.w, d.h, &inv, bilinear);
    d.add_layer_with_pixels(name, layer_px)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Drawing {
        let mut d = Drawing::new(6, 4, Some(Rgba::new(250, 240, 230, 255))).unwrap();
        d.layers[0].px[0..4].copy_from_slice(&[255, 0, 0, 255]);
        d.layers[0].px[4..8].copy_from_slice(&Rgba::new(0, 0, 255, 128).premul());
        d.add_layer(Some("Shade"), None).unwrap();
        let i = d.active;
        d.layers[i].blend = Blend::Multiply;
        d.layers[i].opacity = 0.4;
        d.layers[i].alpha_lock = true;
        d.layers[i].clip = true;
        d.layers[i].visible = false;
        d
    }

    #[test]
    fn an_ipv_opens_as_layers_with_real_pngs_inside() {
        let bytes = super::super::ipv::tests::sample(|w, h, px| encode_png(px, w, h).unwrap());
        let (d, notes) = load_with_notes(&bytes, None).unwrap();
        assert_eq!((d.w, d.h, d.layers.len()), (4, 3, 1));
        assert_eq!(d.layers[0].name, "Ink");
        assert!(!d.layers[0].visible && !d.can_undo());
        assert_eq!(&d.layers[0].px[(4 + 1) * 4..(4 + 1) * 4 + 4], &[255, 0, 0, 255]);
        assert_eq!(notes.len(), 2, "blend mode and folder");
    }

    #[test]
    fn psd_keeps_layers_and_paper_through_the_app_loader() {
        let d = sample();
        let (back, notes) = load_with_notes(&export(&d, Format::Psd, &CompositeOpts { paper: true, only_layer: None }).unwrap(), None).unwrap();
        assert!(notes.is_empty());
        assert_eq!(back.paper, d.paper);
        assert_eq!(back.layers.len(), 2);
        assert_eq!(back.layers[0].px, d.layers[0].px);
        let l = &back.layers[1];
        assert!(l.name == "Shade" && l.blend == Blend::Multiply && l.alpha_lock && l.clip && !l.visible);
    }

    #[test]
    fn ipv_is_written_back_over_its_template() {
        let template = super::super::ipv::tests::sample(|w, h, px| encode_png(px, w, h).unwrap());
        let (mut d, _) = load_with_notes(&template, None).unwrap();
        assert!(export_ipv(&d, &template).unwrap() == template, "nothing changed, so nothing differs");
        d.layers[0].px[0..4].copy_from_slice(&[0, 255, 0, 255]);
        let out = export_ipv(&d, &template).unwrap();
        let (back, _) = load_with_notes(&out, None).unwrap();
        assert_eq!(back.layers[0].px, d.layers[0].px);
        d.add_layer(Some("Extra"), None).unwrap();
        assert!(export_ipv(&d, &template).unwrap_err().contains("add, remove"));
    }

    #[test]
    fn png_round_trips_pixels() {
        let (w, h) = (3, 2);
        let px: Vec<u8> = (0..w * h * 4).map(|i| (i * 7 % 256) as u8).collect();
        let png = encode_png(&px, w, h).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        let (dw, dh, back) = decode_image(&png).unwrap();
        assert_eq!((dw, dh), (w, h));
        assert_eq!(back, px);
        assert!(encode_png(&px[..5], w, h).is_err());
    }

    #[test]
    fn jpeg_encodes_over_white_and_decodes() {
        let px = vec![0u8; 8 * 8 * 4];
        let jpg = encode_jpeg(&px, 8, 8).unwrap();
        let (w, h, back) = decode_image(&jpg).unwrap();
        assert_eq!((w, h), (8, 8));
        assert!(back[0] > 240, "a transparent picture becomes white");
    }

    #[test]
    fn the_project_format_keeps_layers_and_their_settings() {
        let d = sample();
        let text = to_rsd(&d).unwrap();
        let back = from_rsd(&text).unwrap();
        assert_eq!((back.w, back.h), (6, 4));
        assert_eq!(back.paper, Some(Rgba::new(250, 240, 230, 255)));
        assert_eq!(back.layers.len(), 2);
        assert_eq!(back.layers[0].px, d.layers[0].px);
        let l = &back.layers[1];
        assert_eq!(l.name, "Shade");
        assert_eq!(l.blend, Blend::Multiply);
        assert!((l.opacity - 0.4).abs() < 1e-6);
        assert!(l.alpha_lock && l.clip && !l.visible);
        assert_eq!(back.active, 1);
        assert!(!back.can_undo(), "a loaded drawing starts with a clean history");
    }

    #[test]
    fn the_project_keeps_the_timeline() {
        let mut d = sample();
        d.add_layer(Some("eye"), None).unwrap();
        let (a, b) = (d.layers[0].id, d.layers[d.layers.len() - 1].id);
        d.anim.frames = 36;
        let t = d.anim.tracks.entry(b).or_default();
        t.parent = Some(a);
        t.pivot = Some((3.0, 4.0));
        t.warps.insert(7, std::array::from_fn(|k| (k as f32, -1.5)));
        t.keys.insert(5, Pose { x: 2.5, rotate: 10.0, bend: 3.0, ease: Ease::Hold, ..Pose::default() });
        d.anim.tracks.entry(CAMERA).or_default().keys.insert(0, Pose { scale_x: 1.5, ..Pose::default() });
        d.anim.effects.push(Fx { kind: FxKind::Glitch, start: 2, end: 4, strength: 6.0 });
        let back = from_rsd(&to_rsd(&d).unwrap()).unwrap();
        let t = &back.anim.tracks[&back.layers[back.layers.len() - 1].id];
        assert_eq!((back.anim.frames, t.parent, t.pivot), (36, Some(back.layers[0].id), Some((3.0, 4.0))));
        assert_eq!(t.keys[&5], d.anim.tracks[&b].keys[&5]);
        assert_eq!(t.warps, d.anim.tracks[&b].warps);
        assert_eq!((back.anim.effects.clone(), back.anim.tracks[&CAMERA].clone()), (d.anim.effects.clone(), d.anim.tracks[&CAMERA].clone()));
    }

    #[test]
    fn bad_projects_are_refused_with_a_reason() {
        assert!(from_rsd("not json").is_err());
        assert!(from_rsd("{\"format\":\"other\"}").err().expect("must fail").contains("RuStudio drawing"));
        assert!(from_rsd("{\"format\":\"rustudio-drawing\",\"width\":0,\"height\":4,\"layers\":[]}").is_err());
        assert!(from_rsd("{\"format\":\"rustudio-drawing\",\"width\":4,\"height\":4,\"layers\":[]}").is_err());
        let d = sample();
        let mut v: J = serde_json::from_str(&to_rsd(&d).unwrap()).unwrap();
        v["width"] = json!(7);
        assert!(from_rsd(&v.to_string()).err().expect("must fail").contains("canvas"));
    }

    #[test]
    fn export_formats() {
        let d = sample();
        let png = export(&d, Format::Png, &CompositeOpts { paper: true, only_layer: None }).unwrap();
        let (w, h, px) = decode_image(&png).unwrap();
        assert_eq!((w, h), (6, 4));
        assert_eq!(&px[0..4], &[255, 0, 0, 255]);
        assert_eq!(&px[8..12], &[250, 240, 230, 255], "paper shows where nothing is drawn");
        let rsd = export(&d, Format::Rsd, &CompositeOpts { paper: true, only_layer: None }).unwrap();
        assert_eq!(rsd[0], b'{');
        assert_eq!(Format::from_path("a/b.PNG"), Some(Format::Png));
        assert_eq!(Format::from_path("x.jpeg"), Some(Format::Jpeg));
        assert_eq!(Format::from_path("x"), None);
    }

    #[test]
    fn save_and_load_through_files() {
        let dir = std::env::temp_dir().join(format!("rustudio-drawing-test-{}", std::process::id()));
        let path = dir.join("nested").join("pic.rsd");
        let p = path.to_str().unwrap();
        let (fmt, n) = save_to_path(&sample(), p, None, &CompositeOpts { paper: true, only_layer: None }).unwrap();
        assert_eq!(fmt, Format::Rsd);
        assert!(n > 10);
        let back = load_from_path(p).unwrap();
        assert_eq!(back.layers.len(), 2);
        let png_path = dir.join("pic.png");
        save_to_path(&sample(), png_path.to_str().unwrap(), None, &CompositeOpts { paper: true, only_layer: None }).unwrap();
        let img = load_from_path(png_path.to_str().unwrap()).unwrap();
        assert_eq!((img.w, img.h, img.layers.len()), (6, 4, 1));
        assert!(save_to_path(&sample(), dir.join("pic.xyz").to_str().unwrap(), None, &CompositeOpts { paper: true, only_layer: None }).is_err());
        assert!(load_from_path(dir.join("missing.png").to_str().unwrap()).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn placing_an_image_fits_it_onto_the_canvas() {
        let mut d = Drawing::new(20, 10, None).unwrap();
        let px = vec![255u8; 4 * 4 * 4];
        place_image(&mut d, 4, 4, px.clone(), "Contain", Fit::Contain).unwrap();
        let l = &d.layers[d.active];
        assert_eq!(l.name, "Contain");
        let a = |x: usize, y: usize| l.px[(y * 20 + x) * 4 + 3];
        assert_eq!(a(10, 5), 255);
        assert_eq!(a(2, 5), 0, "contain leaves the sides empty");
        place_image(&mut d, 4, 4, px.clone(), "Stretch", Fit::Stretch).unwrap();
        let l = &d.layers[d.active];
        assert_eq!(l.px[(5 * 20 + 2) * 4 + 3], 255);
        place_image(&mut d, 4, 4, px, "Original", Fit::Original).unwrap();
        let l = &d.layers[d.active];
        assert_eq!(l.px[(5 * 20 + 10) * 4 + 3], 255);
        assert_eq!(l.px[(0 * 20 + 0) * 4 + 3], 0);
        assert!(place_image(&mut d, 0, 0, vec![], "x", Fit::Contain).is_err());
    }
}
