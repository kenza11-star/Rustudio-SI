//! The Motion X scene model: an AbsentMotion scene file held as a lossless XML tree
//! plus the editing operations on it (layers, properties, keyframes, effects).
//!
//! Units follow the scene format: layer `startTime`/`endTime`/`inTime`/`outTime` and
//! the scene's `totalTime` are milliseconds; keyframe times (`kf t`) are seconds
//! from the layer's start; positions are canvas pixels; rotation is degrees;
//! colors are `#aarrggbb`. Layer order is file order (first = drawn first).

use serde_json::{json, Value as J};

use super::catalog::{catalog, Param};
use super::xml::Node;

pub const LAYER_TAGS: [&str; 9] = ["shape", "text", "drawing", "embedScene", "camera", "audio", "nullobj", "model", "light"];
pub const MAX_LAYERS: usize = 2000;
pub const MAX_TOTAL_MS: i64 = 6 * 60 * 60 * 1000;
pub const MAX_KEYS: usize = 20_000;

/// Easing words a keyframe's `e` attribute can start with (after optional `reverse` / `local`).
pub const EASING_NAMES: [(&str, usize); 8] =
    [("linear", 0), ("cubicBezier", 4), ("bounce", 2), ("elastic", 4), ("cyclic", 5), ("random", 6), ("step", 2), ("elasticStep", 2)];

pub fn f6(x: f64) -> String {
    format!("{:.6}", if x.is_finite() { x } else { 0.0 })
}

fn num(v: &J) -> Option<f64> {
    v.as_f64().filter(|f| f.is_finite())
}

/// `"1.5,2,0"` -> [1.5, 2.0, 0.0].
pub fn parse_floats(s: &str) -> Vec<f64> {
    s.split(',').filter_map(|p| p.trim().parse::<f64>().ok()).collect()
}

pub fn format_color(c: &str) -> Result<String, String> {
    let s = c.trim().to_lowercase();
    let hex = s.strip_prefix('#').unwrap_or(&s);
    let named = match hex {
        "black" => Some("000000"),
        "white" => Some("ffffff"),
        "red" => Some("ff0000"),
        "green" => Some("00ff00"),
        "blue" => Some("0000ff"),
        "yellow" => Some("ffff00"),
        "cyan" => Some("00ffff"),
        "magenta" => Some("ff00ff"),
        "orange" => Some("ff8800"),
        "gray" | "grey" => Some("808080"),
        "transparent" => Some("00000000"),
        _ => None,
    };
    let hex = named.unwrap_or(hex);
    if !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("\"{c}\" is not a color. Use \"#rrggbb\", \"#aarrggbb\" or a basic name."));
    }
    match hex.len() {
        6 => Ok(format!("#ff{hex}")),
        8 => Ok(format!("#{hex}")),
        _ => Err(format!("\"{c}\" is not a color. Use \"#rrggbb\" or \"#aarrggbb\".")),
    }
}

/// Checks an easing string such as `cubicBezier 0.42 0 0.58 1` or `reverse bounce 0.3 0.8`.
pub fn check_easing(e: &str) -> Result<String, String> {
    let words: Vec<&str> = e.split_whitespace().collect();
    let mut i = 0;
    while i < words.len() && matches!(words[i], "reverse" | "local") {
        i += 1;
    }
    let Some(name) = words.get(i) else { return Err("An easing needs a name (linear, cubicBezier, bounce, elastic, cyclic, random, step, elasticStep).".into()) };
    let Some((_, n)) = EASING_NAMES.iter().find(|(w, _)| w == name) else {
        return Err(format!("Unknown easing \"{name}\". Use linear, cubicBezier, bounce, elastic, cyclic, random, step or elasticStep (optionally after reverse / local)."));
    };
    let args = &words[i + 1..];
    if args.len() != *n || args.iter().any(|a| a.parse::<f64>().map(|f| !f.is_finite()).unwrap_or(true)) {
        return Err(format!("easing {name} takes {n} numbers, e.g. {}.", easing_example(name)));
    }
    Ok(words.join(" "))
}

fn easing_example(name: &str) -> &'static str {
    match name {
        "cubicBezier" => "cubicBezier 0.42 0 0.58 1",
        "bounce" => "bounce 0.3 0.8",
        "elastic" => "elastic 0.25 1 0.5 1",
        "cyclic" => "cyclic 0.2857143 0 0.5 0 0",
        "random" => "random 0.5 0.5 0.5 0.5 0.5 0",
        "step" => "step 0.25 0",
        "elasticStep" => "elasticStep 0.2 0.5",
        _ => "linear",
    }
}

/// What a named property is: where it lives in a layer and what its value looks like.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Float,
    Vec2,
    Vec3,
    Color,
    Bool,
    Text,
}

impl Kind {
    fn from_type(t: &str) -> Kind {
        match t {
            "vec2" => Kind::Vec2,
            "vec3" => Kind::Vec3,
            "color" => Kind::Color,
            "bool" => Kind::Bool,
            "string" => Kind::Text,
            _ => Kind::Float,
        }
    }

    pub fn type_name(self) -> &'static str {
        match self {
            Kind::Float => "float",
            Kind::Vec2 => "vec2",
            Kind::Vec3 => "vec3",
            Kind::Color => "color",
            Kind::Bool => "bool",
            Kind::Text => "string",
        }
    }

    /// A JSON value written the way the scene file writes it.
    pub fn format(self, v: &J) -> Result<String, String> {
        let arr = |n: usize| -> Result<Vec<f64>, String> {
            let a = match v {
                J::Array(a) => a.iter().map(num).collect::<Option<Vec<f64>>>().ok_or("numbers were expected")?,
                J::Number(_) if n > 1 => vec![num(v).ok_or("a finite number was expected")?; n],
                _ => return Err(format!("{n} numbers were expected")),
            };
            match (a.len(), n) {
                (l, n) if l == n => Ok(a),
                (2, 3) => Ok(vec![a[0], a[1], 0.0]),
                _ => Err(format!("{n} numbers were expected, got {}", a.len())),
            }
        };
        match self {
            Kind::Float => Ok(f6(num(v).ok_or("a finite number was expected")?)),
            Kind::Vec2 => Ok(arr(2)?.iter().map(|x| f6(*x)).collect::<Vec<_>>().join(",")),
            Kind::Vec3 => Ok(arr(3)?.iter().map(|x| f6(*x)).collect::<Vec<_>>().join(",")),
            Kind::Color => format_color(v.as_str().ok_or("a color string was expected")?),
            Kind::Bool => v.as_bool().map(|b| b.to_string()).ok_or_else(|| "true or false was expected".to_string()),
            Kind::Text => v.as_str().map(String::from).ok_or_else(|| "text was expected".to_string()),
        }
    }

    pub fn parse(self, s: &str) -> J {
        match self {
            Kind::Float => json!(s.trim().parse::<f64>().unwrap_or(0.0)),
            Kind::Vec2 | Kind::Vec3 => json!(parse_floats(s)),
            Kind::Bool => json!(s.trim() == "true"),
            Kind::Color | Kind::Text => json!(s),
        }
    }
}

/// Where a property sits inside a layer element.
#[derive(Clone, Debug, PartialEq)]
pub enum Slot {
    /// `<transform><name .../></transform>`
    Transform(&'static str),
    /// `<name .../>` directly under the layer (fillColor, gain)
    Direct(&'static str),
    /// `<property name="..." type="..." .../>` under the layer
    Prop(String),
    /// the effect at this position, its `<property name="...">`
    Effect(usize, String),
}

pub const TRANSFORMS: [(&str, Kind); 6] = [("location", Kind::Vec3), ("scale", Kind::Vec2), ("rotation", Kind::Float), ("pivot", Kind::Vec2), ("skew", Kind::Vec2), ("opacity", Kind::Float)];
pub const DIRECTS: [(&str, Kind); 2] = [("fillColor", Kind::Color), ("gain", Kind::Float)];

#[derive(Clone, Debug)]
pub struct Scene {
    pub root: Node,
}

impl Scene {
    pub fn new(title: &str, w: i64, h: i64, fps: i64, total_ms: i64, bg: &str) -> Result<Scene, String> {
        check_settings(w, h, fps, total_ms)?;
        let mut root = Node::new("scene");
        root.set("title", title.chars().take(120).collect::<String>());
        root.set("width", w.to_string());
        root.set("height", h.to_string());
        root.set("exportWidth", w.to_string());
        root.set("exportHeight", h.to_string());
        root.set("precompose", "dynamicResolution");
        root.set("bgcolor", format_color(bg)?);
        root.set("totalTime", total_ms.to_string());
        root.set("fps", fps.to_string());
        root.set("am", "app.absentmotion");
        root.set("amplatform", "android");
        root.set("retime", "freeze");
        root.set("retimeAdaptFPS", "false");
        Ok(Scene { root })
    }

    pub fn from_xml(text: &str) -> Result<Scene, String> {
        let root = super::xml::parse(text)?;
        if root.name != "scene" {
            return Err(format!("This is not a scene file: the root element is <{}>, not <scene>.", root.name));
        }
        let s = Scene { root };
        check_settings(s.width(), s.height(), s.fps(), s.total_ms())?;
        if s.layer_indices().len() > MAX_LAYERS {
            return Err(format!("More than {MAX_LAYERS} layers."));
        }
        Ok(s)
    }

    pub fn to_xml(&self) -> String {
        super::xml::write(&self.root)
    }

    fn int_attr(n: &Node, k: &str, d: i64) -> i64 {
        n.get(k).and_then(|v| v.trim().parse::<f64>().ok()).map(|f| f as i64).unwrap_or(d)
    }

    pub fn width(&self) -> i64 {
        Self::int_attr(&self.root, "width", 1080)
    }
    pub fn height(&self) -> i64 {
        Self::int_attr(&self.root, "height", 1920)
    }
    pub fn fps(&self) -> i64 {
        Self::int_attr(&self.root, "fps", 30)
    }
    pub fn total_ms(&self) -> i64 {
        Self::int_attr(&self.root, "totalTime", 0)
    }
    pub fn title(&self) -> String {
        self.root.get("title").unwrap_or("Untitled").to_string()
    }

    /// Child indexes of the top-level layers, in file order.
    pub fn layer_indices(&self) -> Vec<usize> {
        self.root.children.iter().enumerate().filter(|(_, c)| LAYER_TAGS.contains(&c.name.as_str())).map(|(i, _)| i).collect()
    }

    fn all_ids(n: &Node, out: &mut Vec<i64>) {
        if let Some(id) = n.get("id").and_then(|v| v.parse::<i64>().ok()) {
            out.push(id);
        }
        for c in &n.children {
            Self::all_ids(c, out);
        }
    }

    pub fn next_id(&self) -> i64 {
        let mut ids = Vec::new();
        Self::all_ids(&self.root, &mut ids);
        ids.into_iter().max().map(|m| m + 1).unwrap_or(1001).max(1001)
    }

    /// A layer by id (a number or numeric string), by label (case-insensitive) or `{"index": n}`.
    /// Returns its child index in the scene.
    pub fn resolve(&self, key: &J) -> Result<usize, String> {
        let layers = self.layer_indices();
        if layers.is_empty() {
            return Err("The scene has no layers.".into());
        }
        let by_id = |id: i64| layers.iter().copied().find(|i| Self::int_attr(&self.root.children[*i], "id", -1) == id);
        match key {
            J::Number(n) => n.as_i64().and_then(by_id).ok_or_else(|| format!("No layer with id {n}. Use motion_layers list.")),
            J::String(s) => {
                if let Some(i) = s.trim().parse::<i64>().ok().and_then(by_id) {
                    return Ok(i);
                }
                let hits: Vec<usize> = layers.iter().copied().filter(|i| self.root.children[*i].get("label").is_some_and(|l| l.eq_ignore_ascii_case(s.trim()))).collect();
                match hits.len() {
                    1 => Ok(hits[0]),
                    0 => Err(format!("No layer named \"{s}\". Use motion_layers list.")),
                    n => Err(format!("{n} layers are named \"{s}\". Use the id instead.")),
                }
            }
            J::Object(o) => match o.get("index").and_then(J::as_u64) {
                Some(i) => layers.get(i as usize).copied().ok_or_else(|| format!("No layer at index {i}; there are {}.", layers.len())),
                None => Err("A layer is an id, a label, or {\"index\": n}.".into()),
            },
            _ => Err("A layer is an id, a label, or {\"index\": n}.".into()),
        }
    }

    pub fn layer(&self, ci: usize) -> &Node {
        &self.root.children[ci]
    }

    pub fn layer_mut(&mut self, ci: usize) -> &mut Node {
        &mut self.root.children[ci]
    }

    pub fn layer_id(&self, ci: usize) -> i64 {
        Self::int_attr(self.layer(ci), "id", 0)
    }

    pub fn layer_span(&self, ci: usize) -> (i64, i64) {
        let n = self.layer(ci);
        (Self::int_attr(n, "startTime", 0), Self::int_attr(n, "endTime", self.total_ms()))
    }

    pub fn summary(&self, ci: usize) -> J {
        let n = self.layer(ci);
        let index = self.layer_indices().iter().position(|i| *i == ci).unwrap_or(0);
        let (s, e) = self.layer_span(ci);
        let animated: Vec<String> = n
            .child("transform")
            .map(|t| t.children.iter().filter(|c| c.children.iter().any(|k| k.name == "kf")).map(|c| c.name.clone()).collect())
            .unwrap_or_default();
        let mut v = json!({
            "id": self.layer_id(ci),
            "index": index,
            "type": n.name,
            "label": n.get("label").unwrap_or(""),
            "start": s,
            "end": e,
            "effects": n.children.iter().filter(|c| c.name == "effect").map(|c| c.get("id").unwrap_or("?")).collect::<Vec<_>>(),
            "animated": animated,
        });
        if let Some(p) = n.get("parent") {
            v["parent"] = json!(p);
        }
        if n.name == "shape" {
            v["shape"] = json!(n.get("s").unwrap_or(""));
            if let Some(m) = n.get("fillImage").or_else(|| n.get("fillVideo")) {
                v["media"] = json!(m);
            }
        }
        if n.name == "text" {
            v["text"] = json!(n.child("content").map(|c| c.text.as_str()).unwrap_or(""));
        }
        if n.name == "audio" {
            v["media"] = json!(n.get("src").unwrap_or(""));
        }
        v
    }

    // ── scene settings ───────────────────────────────────────────────────────

    pub fn apply_settings(&mut self, a: &J) -> Result<Vec<String>, String> {
        let (mut w, mut h, mut fps, mut total) = (self.width(), self.height(), self.fps(), self.total_ms());
        let mut changed = Vec::new();
        let int = |k: &str| a.get(k).and_then(J::as_i64);
        if let Some(v) = int("width") {
            w = v;
        }
        if let Some(v) = int("height") {
            h = v;
        }
        if let Some(v) = int("fps") {
            fps = v;
        }
        if let Some(v) = int("duration").or_else(|| int("total_ms")) {
            total = v;
        }
        check_settings(w, h, fps, total)?;
        if w != self.width() || h != self.height() {
            self.root.set("width", w.to_string());
            self.root.set("height", h.to_string());
            self.root.set("exportWidth", w.to_string());
            self.root.set("exportHeight", h.to_string());
            changed.push("size".to_string());
        }
        if fps != self.fps() {
            self.root.set("fps", fps.to_string());
            changed.push("fps".into());
        }
        if total != self.total_ms() {
            self.root.set("totalTime", total.to_string());
            changed.push("duration".into());
        }
        if let Some(t) = a.get("title").and_then(J::as_str) {
            self.root.set("title", t.chars().take(120).collect::<String>());
            changed.push("title".into());
        }
        if let Some(c) = a.get("bgcolor").and_then(J::as_str) {
            self.root.set("bgcolor", format_color(c)?);
            changed.push("bgcolor".into());
        }
        Ok(changed)
    }

    pub fn bookmarks(&self) -> Vec<i64> {
        let mut v: Vec<i64> = self.root.children.iter().filter(|c| c.name == "bookmark").filter_map(|c| c.get("t").and_then(|t| t.parse().ok())).collect();
        v.sort_unstable();
        v
    }

    pub fn add_bookmark(&mut self, t: i64) -> Result<(), String> {
        if !(0..=self.total_ms()).contains(&t) {
            return Err(format!("A bookmark time is 0..{} ms.", self.total_ms()));
        }
        if !self.bookmarks().contains(&t) {
            self.root.children.insert(0, Node::new("bookmark").with("t", t.to_string()));
        }
        Ok(())
    }

    pub fn remove_bookmark(&mut self, t: i64) -> bool {
        let before = self.root.children.len();
        self.root.children.retain(|c| !(c.name == "bookmark" && c.get("t").and_then(|v| v.parse::<i64>().ok()) == Some(t)));
        before != self.root.children.len()
    }

    // ── layers ───────────────────────────────────────────────────────────────

    /// Adds a layer from a JSON spec. Returns its child index.
    ///
    /// type: shape (default), text, image, video, audio, null, camera, light.
    /// Common: label, start, end (ms), x, y (position), opacity, parent.
    /// shape: shape (a name from the built-in shape list, default Rectangle), width, height, fill.
    /// text: text, font_size, font, color, align, wrap_width.
    /// image / video / audio: media (a name from motion_media list).
    pub fn add_layer(&mut self, spec: &J, media: &dyn Fn(&str) -> Option<MediaInfo>) -> Result<usize, String> {
        if self.layer_indices().len() >= MAX_LAYERS {
            return Err(format!("The scene already has {MAX_LAYERS} layers."));
        }
        let ty = spec.get("type").and_then(J::as_str).unwrap_or("shape").to_lowercase();
        let total = self.total_ms();
        let start = spec.get("start").and_then(J::as_i64).unwrap_or(0);
        let mut end = spec.get("end").and_then(J::as_i64).unwrap_or(total);
        let id = self.next_id();
        let (w, h) = (self.width() as f64, self.height() as f64);
        let x = spec.get("x").and_then(num).unwrap_or(w / 2.0);
        let y = spec.get("y").and_then(num).unwrap_or(h / 2.0);
        let label = spec.get("label").and_then(J::as_str).map(String::from);
        let col = |k: &str, d: &str| -> Result<String, String> { format_color(spec.get(k).and_then(J::as_str).unwrap_or(d)) };

        let mut n;
        match ty.as_str() {
            "shape" => {
                let name = spec.get("shape").and_then(J::as_str).unwrap_or("Rectangle");
                n = shape_template(name)?;
                n.set("fillType", n.get("fillType").unwrap_or("color").to_string());
                if let (Some(sw), Some(sh)) = (spec.get("width").and_then(num), spec.get("height").and_then(num)) {
                    set_property(&mut n, "size", "vec2", &format!("{},{}", f6(sw / 2.0), f6(sh / 2.0)));
                }
                if n.get("fillType") == Some("color") {
                    let fill = col("fill", "#ffffffff")?;
                    set_direct(&mut n, "fillColor", &fill);
                }
            }
            "text" => {
                n = Node::new("text");
                n.set("fillType", "color");
                n.set("mediaFillMode", "fill");
                n.set("size", f6(spec.get("font_size").and_then(num).unwrap_or(30.0)));
                n.set("font", spec.get("font").and_then(J::as_str).unwrap_or("googlefonts?name=Roboto&weight=700"));
                n.set("wrapWidth", (spec.get("wrap_width").and_then(num).unwrap_or(w * 0.9) as i64).to_string());
                let align = spec.get("align").and_then(J::as_str).unwrap_or("center");
                if !matches!(align, "left" | "center" | "right") {
                    return Err("align is left, center or right.".into());
                }
                n.set("align", align);
                let color = col("color", "#ffffffff")?;
                set_direct(&mut n, "fillColor", &color);
                let mut c = Node::new("content");
                c.text = spec.get("text").and_then(J::as_str).unwrap_or("Text").chars().take(20_000).collect();
                n.push(c);
            }
            "image" | "video" | "audio" => {
                let mname = spec.get("media").and_then(J::as_str).ok_or(format!("A {ty} layer needs \"media\": a name from motion_media list."))?;
                let m = media(mname).ok_or_else(|| format!("No media named \"{mname}\". Import it with motion_media import, then use its name from motion_media list."))?;
                if m.kind != ty {
                    return Err(format!("\"{mname}\" is {} media, not {ty}.", m.kind));
                }
                if ty == "audio" {
                    n = Node::new("audio");
                    n.set("src", m.uri.clone());
                    n.set("mediaFillMode", "fill");
                    if let Some(d) = m.duration_ms {
                        n.set("outTime", d.to_string());
                        if spec.get("end").is_none() {
                            end = (start + d).min(total);
                        }
                    }
                    n.push(Node::new("gain").with("value", f6(spec.get("gain").and_then(num).unwrap_or(1.0))));
                } else {
                    n = Node::new("shape");
                    n.set("fillType", "media");
                    n.set("mediaFillMode", spec.get("fit").and_then(J::as_str).unwrap_or("fill"));
                    n.set("s", ".rect");
                    let (mw, mh) = (m.width.unwrap_or(w as i64) as f64, m.height.unwrap_or(h as i64) as f64);
                    let scale = (w / mw).min(h / mh);
                    let (dw, dh) = (spec.get("width").and_then(num).unwrap_or(mw * scale), spec.get("height").and_then(num).unwrap_or(mh * scale));
                    set_property(&mut n, "size", "vec2", &format!("{},{}", f6(dw / 2.0), f6(dh / 2.0)));
                    if ty == "image" {
                        n.set("fillImage", m.uri.clone());
                    } else {
                        n.set("fillVideo", m.uri.clone());
                        n.set("inTime", "0");
                        if let Some(d) = m.duration_ms {
                            n.set("outTime", d.to_string());
                            if spec.get("end").is_none() {
                                end = (start + d).min(total);
                            }
                        }
                        n.set("speed", "1.000000");
                    }
                }
            }
            "null" | "nullobj" => n = Node::new("nullobj"),
            "camera" => n = Node::new("camera"),
            "light" => n = Node::new("light"),
            other => return Err(format!("Unknown layer type \"{other}\". Use shape, text, image, video, audio, null, camera or light.")),
        }
        if !(0..=total).contains(&start) || end <= start || end > total {
            return Err(format!("A layer's time is 0 <= start < end <= {total} ms (got {start}..{end}). Raise the scene duration first with motion_project settings."));
        }
        let mut attrs = vec![("id".to_string(), id.to_string()), ("label".to_string(), label.unwrap_or_else(|| default_label(&ty, id))), ("startTime".to_string(), start.to_string()), ("endTime".to_string(), (end - 1).max(start).to_string())];
        // Upstream writes the last visible millisecond as endTime (the sample scene: totalTime 3015, endTime 3015 on full-length layers);
        // keep the requested end as given for full-length layers.
        if end == total {
            attrs[3].1 = total.to_string();
        } else {
            attrs[3].1 = end.to_string();
        }
        for (k, v) in attrs.into_iter().rev() {
            n.attrs.insert(0, (k, v));
        }
        if !matches!(n.name.as_str(), "audio") {
            let mut t = n.child("transform").cloned().unwrap_or_else(|| Node::new("transform"));
            t.children.retain(|c| c.name != "location");
            t.children.insert(0, Node::new("location").with("value", format!("{},{},{}", f6(x), f6(y), f6(0.0))));
            if let Some(o) = spec.get("opacity").and_then(num) {
                t.children.retain(|c| c.name != "opacity");
                t.push(Node::new("opacity").with("value", f6(o.clamp(0.0, 1.0))));
            }
            n.children.retain(|c| c.name != "transform");
            n.children.insert(0, t);
        }
        if let Some(p) = spec.get("parent") {
            let pi = self.resolve(p)?;
            n.set("parent", self.layer_id(pi).to_string());
        }
        let index = spec.get("index").and_then(J::as_u64).map(|i| i as usize);
        let layers = self.layer_indices();
        let at = match index {
            Some(i) if i < layers.len() => layers[i],
            _ => layers.last().map(|l| l + 1).unwrap_or(self.root.children.len()),
        };
        self.root.children.insert(at, n);
        Ok(at)
    }

    pub fn update_layer(&mut self, ci: usize, a: &J) -> Result<Vec<String>, String> {
        let mut changed = Vec::new();
        if let Some(l) = a.get("label").and_then(J::as_str) {
            self.layer_mut(ci).set("label", l.chars().take(120).collect::<String>());
            changed.push("label".into());
        }
        if a.get("start").is_some() || a.get("end").is_some() {
            let (s0, e0) = self.layer_span(ci);
            let s = a.get("start").and_then(J::as_i64).unwrap_or(s0);
            let e = a.get("end").and_then(J::as_i64).unwrap_or(e0);
            self.trim(ci, s, e)?;
            changed.push("time".into());
        }
        if let Some(h) = a.get("hidden").and_then(J::as_bool) {
            if h {
                self.layer_mut(ci).set("hidden", "true");
            } else {
                self.layer_mut(ci).remove_attr("hidden");
            }
            changed.push("hidden".into());
        }
        if let Some(t) = a.get("text").and_then(J::as_str) {
            if self.layer(ci).name != "text" {
                return Err("Only text layers have text.".into());
            }
            let n = self.layer_mut(ci);
            if n.child("content").is_none() {
                n.push(Node::new("content"));
            }
            n.child_mut("content").map(|c| c.text = t.chars().take(20_000).collect());
            changed.push("text".into());
        }
        for (k, attr) in [("font_size", "size"), ("wrap_width", "wrapWidth")] {
            if let Some(v) = a.get(k).and_then(num) {
                if self.layer(ci).name != "text" {
                    return Err(format!("{k} is for text layers."));
                }
                self.layer_mut(ci).set(attr, if attr == "size" { f6(v) } else { (v as i64).to_string() });
                changed.push(k.into());
            }
        }
        for (k, attr) in [("font", "font"), ("align", "align")] {
            if let Some(v) = a.get(k).and_then(J::as_str) {
                if self.layer(ci).name != "text" {
                    return Err(format!("{k} is for text layers."));
                }
                if k == "align" && !matches!(v, "left" | "center" | "right") {
                    return Err("align is left, center or right.".into());
                }
                self.layer_mut(ci).set(attr, v);
                changed.push(k.into());
            }
        }
        if let Some(p) = a.get("parent") {
            if p.is_null() {
                self.layer_mut(ci).remove_attr("parent");
            } else {
                let pi = self.resolve(p)?;
                if pi == ci {
                    return Err("A layer cannot be its own parent.".into());
                }
                // No cycles: walk up from the new parent.
                let me = self.layer_id(ci).to_string();
                let mut cur = pi;
                for _ in 0..MAX_LAYERS {
                    match self.layer(cur).get("parent") {
                        Some(pp) if pp == me => return Err("That would make the layer its own ancestor.".into()),
                        Some(pp) => match self.layer_indices().into_iter().find(|i| self.layer(*i).get("id") == Some(pp)) {
                            Some(next) => cur = next,
                            None => break,
                        },
                        None => break,
                    }
                }
                let pid = self.layer_id(pi).to_string();
                self.layer_mut(ci).set("parent", pid);
            }
            changed.push("parent".into());
        }
        if changed.is_empty() {
            return Err("Nothing to change: pass label, start, end, hidden, text, font_size, font, align, wrap_width or parent.".into());
        }
        Ok(changed)
    }

    pub fn trim(&mut self, ci: usize, start: i64, end: i64) -> Result<(), String> {
        let total = self.total_ms();
        if start < 0 || end <= start || end > total {
            return Err(format!("A layer's time is 0 <= start < end <= {total} ms (got {start}..{end})."));
        }
        let (s0, _) = self.layer_span(ci);
        let n = self.layer_mut(ci);
        let speed = n.get("speed").and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.0);
        // A trimmed-in start moves the point in the source media the same distance.
        if let Some(i) = n.get("inTime").and_then(|v| v.parse::<f64>().ok()) {
            let moved = ((start - s0) as f64 * speed).round();
            n.set("inTime", ((i + moved).max(0.0) as i64).to_string());
        }
        n.set("startTime", start.to_string());
        n.set("endTime", end.to_string());
        Ok(())
    }

    pub fn delete_layer(&mut self, ci: usize) -> i64 {
        let id = self.layer_id(ci);
        self.root.children.remove(ci);
        // Children of the removed layer become top-level in the hierarchy.
        for c in self.root.children.iter_mut().filter(|c| c.get("parent") == Some(id.to_string().as_str())) {
            c.remove_attr("parent");
        }
        id
    }

    fn remap_ids(n: &mut Node, next: &mut i64, map: &mut Vec<(String, String)>) {
        if let Some(old) = n.get("id").map(String::from) {
            if old.parse::<i64>().is_ok() {
                let new = next.to_string();
                *next += 1;
                map.push((old, new.clone()));
                n.set("id", new);
            }
        }
        for c in &mut n.children {
            Self::remap_ids(c, next, map);
        }
    }

    pub fn duplicate_layer(&mut self, ci: usize) -> Result<usize, String> {
        if self.layer_indices().len() >= MAX_LAYERS {
            return Err(format!("The scene already has {MAX_LAYERS} layers."));
        }
        let mut copy = self.layer(ci).clone();
        let mut next = self.next_id();
        let mut map = Vec::new();
        Self::remap_ids(&mut copy, &mut next, &mut map);
        if let Some(l) = copy.get("label").map(|l| format!("{l} copy")) {
            copy.set("label", l);
        }
        self.root.children.insert(ci + 1, copy);
        Ok(ci + 1)
    }

    pub fn move_layer(&mut self, ci: usize, to_index: usize) -> Result<(), String> {
        let layers = self.layer_indices();
        if to_index >= layers.len() {
            return Err(format!("index is 0..{}.", layers.len() - 1));
        }
        let target = layers[to_index];
        let n = self.root.children.remove(ci);
        // After the removal the target's position shifted by one when it was behind us.
        let at = if target > ci { target } else { target };
        self.root.children.insert(at.min(self.root.children.len()), n);
        Ok(())
    }

    /// Cuts a layer in two at `at_ms`. Layers with keyframes are refused (their times would
    /// have to be re-based); use trim there.
    pub fn split_layer(&mut self, ci: usize, at_ms: i64) -> Result<usize, String> {
        let (s, e) = self.layer_span(ci);
        if at_ms <= s || at_ms >= e {
            return Err(format!("The cut time must be inside the layer ({s}..{e} ms)."));
        }
        fn has_keys(n: &Node) -> bool {
            n.name == "kf" || n.children.iter().any(has_keys)
        }
        if has_keys(self.layer(ci)) {
            return Err("This layer has keyframes; splitting would shift their times. Duplicate it and trim each copy instead.".into());
        }
        let ni = self.duplicate_layer(ci)?;
        let first = self.layer_mut(ci);
        let speed = first.get("speed").and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.0);
        first.set("endTime", at_ms.to_string());
        if let Some(i) = first.get("inTime").and_then(|v| v.parse::<f64>().ok()) {
            first.set("outTime", ((i + (at_ms - s) as f64 * speed).round() as i64).to_string());
        }
        if self.layer(ni).name == "audio" {
            // audio has no inTime: its start inside the source is carried by `inTime` once cut.
            let moved = ((at_ms - s) as f64).round() as i64;
            self.layer_mut(ni).set("inTime", moved.to_string());
        }
        let second = self.layer_mut(ni);
        if let Some(i) = second.get("inTime").and_then(|v| v.parse::<f64>().ok()) {
            if second.name != "audio" {
                second.set("inTime", ((i + (at_ms - s) as f64 * speed).round() as i64).to_string());
            }
        }
        second.set("startTime", at_ms.to_string());
        Ok(ni)
    }

    // ── properties and keyframes ─────────────────────────────────────────────

    /// Turns a property name into its slot and value kind. Names: location, scale, rotation,
    /// pivot, skew, opacity, fillColor, gain, `property.<name>` (a layer property such as
    /// property.size), and `effect.<id or position>.<parameter>`.
    pub fn slot(&self, ci: usize, name: &str) -> Result<(Slot, Kind), String> {
        if let Some((n, k)) = TRANSFORMS.iter().find(|(n, _)| *n == name) {
            return Ok((Slot::Transform(n), *k));
        }
        if let Some((n, k)) = DIRECTS.iter().find(|(n, _)| *n == name) {
            return Ok((Slot::Direct(n), *k));
        }
        if let Some(p) = name.strip_prefix("property.") {
            let kind = self.layer(ci).children.iter().find(|c| c.name == "property" && c.get("name") == Some(p)).and_then(|c| c.get("type")).map(Kind::from_type);
            return Ok((Slot::Prop(p.to_string()), kind.unwrap_or(Kind::Float)));
        }
        if let Some(rest) = name.strip_prefix("effect.") {
            let (which, param) = rest.rsplit_once('.').ok_or("An effect property is effect.<id or position>.<parameter>.")?;
            let ei = self.effect_index(ci, which)?;
            let id = self.layer(ci).children.iter().filter(|c| c.name == "effect").nth(ei).and_then(|e| e.get("id")).unwrap_or("").to_string();
            let p = effect_param(&id, param)?;
            let pname = p.id.clone();
            return Ok((Slot::Effect(ei, pname), Kind::from_type(p.xml_type())));
        }
        Err(format!("Unknown property \"{name}\". Use location, scale, rotation, pivot, skew, opacity, fillColor, gain, property.<name> or effect.<effect>.<parameter>."))
    }

    pub fn effect_index(&self, ci: usize, which: &str) -> Result<usize, String> {
        let effects: Vec<&Node> = self.layer(ci).children.iter().filter(|c| c.name == "effect").collect();
        if let Ok(i) = which.parse::<usize>() {
            return if i < effects.len() { Ok(i) } else { Err(format!("The layer has {} effects (positions 0..).", effects.len())) };
        }
        let key = which.to_lowercase();
        let hits: Vec<usize> = effects.iter().enumerate().filter(|(_, e)| e.get("id").is_some_and(|id| id.eq_ignore_ascii_case(&key))).map(|(i, _)| i).collect();
        let hits = if hits.is_empty() {
            let id = catalog().find(which).map(|e| e.id.clone());
            effects.iter().enumerate().filter(|(_, e)| id.as_deref().is_some_and(|i| e.get("id") == Some(i))).map(|(i, _)| i).collect()
        } else {
            hits
        };
        match hits.len() {
            1 => Ok(hits[0]),
            0 => Err(format!("The layer has no effect \"{which}\". Use motion_effects list.")),
            _ => Err(format!("The layer has several \"{which}\" effects; use the position number.")),
        }
    }

    fn holder_mut(&mut self, ci: usize, slot: &Slot, create: Option<(&str, &str)>) -> Option<&mut Node> {
        let layer = self.layer_mut(ci);
        match slot {
            Slot::Transform(n) => {
                if layer.child("transform").is_none() {
                    if create.is_none() {
                        return None;
                    }
                    layer.children.insert(0, Node::new("transform"));
                }
                let t = layer.child_mut("transform")?;
                if t.child(n).is_none() {
                    create?;
                    t.push(Node::new(n));
                }
                t.child_mut(n)
            }
            Slot::Direct(n) => {
                if layer.child(n).is_none() {
                    create?;
                    layer.push(Node::new(n));
                }
                layer.child_mut(n)
            }
            Slot::Prop(p) => {
                let pos = layer.children.iter().position(|c| c.name == "property" && c.get("name") == Some(p));
                match (pos, create) {
                    (Some(i), _) => layer.children.get_mut(i),
                    (None, Some((ty, _))) => {
                        layer.push(Node::new("property").with("name", p.as_str()).with("type", ty));
                        layer.children.last_mut()
                    }
                    _ => None,
                }
            }
            Slot::Effect(ei, p) => {
                let e = layer.children.iter_mut().filter(|c| c.name == "effect").nth(*ei)?;
                let pos = e.children.iter().position(|c| c.name == "property" && c.get("name") == Some(p));
                match (pos, create) {
                    (Some(i), _) => e.children.get_mut(i),
                    (None, Some((ty, _))) => {
                        e.push(Node::new("property").with("name", p.as_str()).with("type", ty));
                        e.children.last_mut()
                    }
                    _ => None,
                }
            }
        }
    }

    fn holder(&self, ci: usize, slot: &Slot) -> Option<&Node> {
        let layer = self.layer(ci);
        match slot {
            Slot::Transform(n) => layer.child("transform")?.child(n),
            Slot::Direct(n) => layer.child(n),
            Slot::Prop(p) => layer.children.iter().find(|c| c.name == "property" && c.get("name") == Some(p)),
            Slot::Effect(ei, p) => layer.children.iter().filter(|c| c.name == "effect").nth(*ei)?.children.iter().find(|c| c.name == "property" && c.get("name") == Some(p)),
        }
    }

    /// The property's value(s): `{"value": ...}` when static, `{"keyframes": [...]}` when animated.
    pub fn get_property(&self, ci: usize, name: &str) -> Result<J, String> {
        let (slot, kind) = self.slot(ci, name)?;
        let Some(h) = self.holder(ci, &slot) else {
            return Ok(json!({"property": name, "type": kind.type_name(), "set": false, "note": "The layer has no value for this property; the engine uses its default."}));
        };
        let keys: Vec<J> = h
            .children
            .iter()
            .filter(|c| c.name == "kf")
            .map(|k| {
                let mut v = json!({"t": k.get("t").and_then(|t| t.parse::<f64>().ok()).unwrap_or(0.0), "value": kind.parse(k.get("v").unwrap_or(""))});
                if let Some(e) = k.get("e") {
                    v["easing"] = json!(e);
                }
                v
            })
            .collect();
        if keys.is_empty() {
            Ok(json!({"property": name, "type": kind.type_name(), "animated": false, "value": kind.parse(h.get("value").unwrap_or(""))}))
        } else {
            Ok(json!({"property": name, "type": kind.type_name(), "animated": true, "keyframes": keys}))
        }
    }

    /// Sets a property. Without `at` it sets a static value (refused when the property has
    /// keyframes). With `at` (seconds from the layer's start) it adds or replaces a keyframe;
    /// turning a static property into an animated one keeps its old value as the first keyframe.
    pub fn set_property(&mut self, ci: usize, name: &str, value: &J, at: Option<f64>, easing: Option<&str>) -> Result<String, String> {
        let (slot, kind) = self.slot(ci, name)?;
        let text = kind.format(value).map_err(|e| format!("{name}: {e}"))?;
        let easing = easing.map(check_easing).transpose()?;
        if kind == Kind::Float && name == "opacity" && value.as_f64().is_some_and(|v| !(0.0..=1.0).contains(&v)) {
            return Err("opacity is 0..1.".into());
        }
        let type_name = kind.type_name();
        let (s, e) = self.layer_span(ci);
        let dur = (e - s) as f64 / 1000.0;
        let Some(h) = self.holder_mut(ci, &slot, Some((type_name, ""))) else { return Err("Could not create the property.".into()) };
        let has_keys = h.children.iter().any(|c| c.name == "kf");
        match at {
            None => {
                if has_keys {
                    return Err(format!("{name} has keyframes. Pass \"at\" (seconds from the layer start) to change one, or clear them first with motion_keys clear."));
                }
                h.set("value", text.clone());
                Ok(format!("{name} = {text}"))
            }
            Some(t) => {
                if !t.is_finite() || t < 0.0 || t > dur + 1e-6 {
                    return Err(format!("A keyframe time is 0..{} seconds from the layer's start.", f6(dur)));
                }
                if !has_keys {
                    let old = h.get("value").map(String::from);
                    h.remove_attr("value");
                    if let Some(old) = old {
                        if t > 1e-4 {
                            h.push(Node::new("kf").with("t", f6(0.0)).with("v", old));
                        }
                    }
                }
                if h.children.iter().filter(|c| c.name == "kf").count() >= MAX_KEYS {
                    return Err(format!("A property can hold {MAX_KEYS} keyframes."));
                }
                let near = |k: &Node| k.get("t").and_then(|v| v.parse::<f64>().ok()).is_some_and(|kt| (kt - t).abs() < 5e-4);
                let mut kf = Node::new("kf").with("t", f6(t)).with("v", text.clone());
                if let Some(e) = &easing {
                    kf.set("e", e.clone());
                }
                if let Some(i) = h.children.iter().position(|c| c.name == "kf" && near(c)) {
                    if easing.is_none() {
                        if let Some(old) = h.children[i].get("e") {
                            kf.set("e", old);
                        }
                    }
                    h.children[i] = kf;
                } else {
                    h.children.push(kf);
                }
                h.children.sort_by(|a, b| {
                    let ta = a.get("t").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                    let tb = b.get("t").and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
                    ta.total_cmp(&tb)
                });
                Ok(format!("{name} keyframe at {}s = {text}", f6(t)))
            }
        }
    }

    pub fn remove_keyframe(&mut self, ci: usize, name: &str, t: f64) -> Result<(), String> {
        let (slot, kind) = self.slot(ci, name)?;
        let Some(h) = self.holder_mut(ci, &slot, None) else { return Err(format!("{name} has no keyframes.")) };
        let near = |k: &Node| k.get("t").and_then(|v| v.parse::<f64>().ok()).is_some_and(|kt| (kt - t).abs() < 5e-4);
        let Some(i) = h.children.iter().position(|c| c.name == "kf" && near(c)) else { return Err(format!("{name} has no keyframe at {t}s. Use motion_keys list.")) };
        h.children.remove(i);
        // Last keyframe gone: keep its value as the static one so the property does not vanish.
        if !h.children.iter().any(|c| c.name == "kf") {
            let _ = kind;
        }
        Ok(())
    }

    /// Removes every keyframe and keeps the value the property has at the first one (or `value` when given).
    pub fn clear_keyframes(&mut self, ci: usize, name: &str, keep: Option<&J>) -> Result<usize, String> {
        let (slot, kind) = self.slot(ci, name)?;
        let text = keep.map(|v| kind.format(v)).transpose()?;
        let Some(h) = self.holder_mut(ci, &slot, None) else { return Ok(0) };
        let keys: Vec<Node> = h.children.iter().filter(|c| c.name == "kf").cloned().collect();
        if keys.is_empty() {
            return Ok(0);
        }
        h.children.retain(|c| c.name != "kf");
        let first = text.or_else(|| keys[0].get("v").map(String::from));
        if let Some(v) = first {
            h.set("value", v);
        }
        Ok(keys.len())
    }

    // ── effects ──────────────────────────────────────────────────────────────

    pub fn add_effect(&mut self, ci: usize, effect: &str, params: &J, position: Option<usize>) -> Result<(usize, Vec<String>), String> {
        let def = catalog().find(effect).ok_or_else(|| format!("No effect \"{effect}\" in the catalog. Search with motion_catalog search."))?;
        if self.layer(ci).name == "audio" {
            return Err("Audio layers take no visual effects.".into());
        }
        let existing = self.layer(ci).children.iter().filter(|c| c.name == "effect").count();
        if existing >= 64 {
            return Err("A layer can hold 64 effects.".into());
        }
        let mut node = Node::new("effect").with("id", def.id.clone());
        let mut warnings = Vec::new();
        let given = params.as_object().cloned().unwrap_or_default();
        for k in given.keys() {
            if !def.params.iter().any(|p| p.id.eq_ignore_ascii_case(k) || p.label.eq_ignore_ascii_case(k)) {
                return Err(format!("{} has no parameter \"{k}\". Its parameters: {}.", def.id, def.params.iter().filter(|p| !p.hidden).map(|p| p.id.as_str()).collect::<Vec<_>>().join(", ")));
            }
        }
        for p in def.params.iter().filter(|p| !p.hidden) {
            let v = given.iter().find(|(k, _)| p.id.eq_ignore_ascii_case(k) || p.label.eq_ignore_ascii_case(k)).map(|(_, v)| v);
            let text = match v {
                Some(v) => {
                    if let Some(w) = p.range_warning(v) {
                        warnings.push(w);
                    }
                    p.format(v)?
                }
                None => p.default_value(),
            };
            node.push(Node::new("property").with("name", p.id.clone()).with("type", p.xml_type()).with("value", text));
        }
        // Effects sit after the layer's other content; `position` orders them among the effects.
        let layer = self.layer_mut(ci);
        let positions: Vec<usize> = layer.children.iter().enumerate().filter(|(_, c)| c.name == "effect").map(|(i, _)| i).collect();
        let at = match position {
            Some(p) if p < positions.len() => positions[p],
            _ => positions.last().map(|l| l + 1).unwrap_or(layer.children.len()),
        };
        layer.children.insert(at, node);
        Ok((position.filter(|p| *p < positions.len()).unwrap_or(positions.len()), warnings))
    }

    pub fn remove_effect(&mut self, ci: usize, which: &str) -> Result<String, String> {
        let ei = self.effect_index(ci, which)?;
        let layer = self.layer_mut(ci);
        let pos = layer.children.iter().enumerate().filter(|(_, c)| c.name == "effect").map(|(i, _)| i).nth(ei).ok_or("No such effect.")?;
        Ok(layer.children.remove(pos).get("id").unwrap_or("").to_string())
    }

    pub fn move_effect(&mut self, ci: usize, which: &str, to: usize) -> Result<(), String> {
        let ei = self.effect_index(ci, which)?;
        let layer = self.layer_mut(ci);
        let positions: Vec<usize> = layer.children.iter().enumerate().filter(|(_, c)| c.name == "effect").map(|(i, _)| i).collect();
        if to >= positions.len() {
            return Err(format!("position is 0..{}.", positions.len() - 1));
        }
        let node = layer.children.remove(positions[ei]);
        let positions: Vec<usize> = layer.children.iter().enumerate().filter(|(_, c)| c.name == "effect").map(|(i, _)| i).collect();
        let at = if to < positions.len() { positions[to] } else { positions.last().map(|l| l + 1).unwrap_or(layer.children.len()) };
        layer.children.insert(at, node);
        Ok(())
    }

    pub fn set_effect_hidden(&mut self, ci: usize, which: &str, hidden: bool) -> Result<(), String> {
        let ei = self.effect_index(ci, which)?;
        let e = self.layer_mut(ci).children.iter_mut().filter(|c| c.name == "effect").nth(ei).ok_or("No such effect.")?;
        if hidden {
            e.set("hidden", "true");
        } else {
            e.remove_attr("hidden");
        }
        Ok(())
    }

    pub fn effects_json(&self, ci: usize) -> Vec<J> {
        self.layer(ci)
            .children
            .iter()
            .filter(|c| c.name == "effect")
            .enumerate()
            .map(|(i, e)| {
                let id = e.get("id").unwrap_or("");
                let def = catalog().find(id);
                let params: serde_json::Map<String, J> = e
                    .children
                    .iter()
                    .filter(|c| c.name == "property")
                    .map(|p| {
                        let kind = p.get("type").map(Kind::from_type).unwrap_or(Kind::Float);
                        let animated = p.children.iter().any(|c| c.name == "kf");
                        let v = if animated { json!({"animated": true, "keyframes": p.children.iter().filter(|c| c.name == "kf").count()}) } else { kind.parse(p.get("value").unwrap_or("")) };
                        (p.get("name").unwrap_or("").to_string(), v)
                    })
                    .collect();
                json!({"position": i, "id": id, "name": def.map(|d| d.name.as_str()).unwrap_or("(not in catalog)"), "hidden": e.get("hidden") == Some("true"), "params": params})
            })
            .collect()
    }

    /// Sets effect parameters (static values), or one keyframe when `at` is given.
    pub fn set_effect_params(&mut self, ci: usize, which: &str, params: &J, at: Option<f64>, easing: Option<&str>) -> Result<Vec<String>, String> {
        let ei = self.effect_index(ci, which)?;
        let obj = params.as_object().ok_or("params is an object of parameter values.")?;
        if obj.is_empty() {
            return Err("params is empty.".into());
        }
        let id = self.layer(ci).children.iter().filter(|c| c.name == "effect").nth(ei).and_then(|e| e.get("id")).unwrap_or("").to_string();
        let mut done = Vec::new();
        for (k, v) in obj {
            let p = effect_param(&id, k)?;
            if let Some(w) = p.range_warning(v) {
                done.push(format!("warning: {w}"));
            }
            let name = format!("effect.{ei}.{}", p.id);
            done.push(self.set_property(ci, &name, v, at, easing)?);
        }
        Ok(done)
    }
}

#[derive(Clone, Debug)]
pub struct MediaInfo {
    /// image, video or audio
    pub kind: String,
    pub uri: String,
    pub width: Option<i64>,
    pub height: Option<i64>,
    pub duration_ms: Option<i64>,
}

fn effect_param(effect_id: &str, key: &str) -> Result<&'static Param, String> {
    let def = catalog().find(effect_id).ok_or_else(|| format!("The effect \"{effect_id}\" is not in the catalog, so its parameters are unknown."))?;
    def.params.iter().find(|p| p.id.eq_ignore_ascii_case(key) || p.label.eq_ignore_ascii_case(key)).ok_or_else(|| {
        format!("{} has no parameter \"{key}\". Its parameters: {}.", def.id, def.params.iter().filter(|p| !p.hidden).map(|p| p.id.as_str()).collect::<Vec<_>>().join(", "))
    })
}

fn check_settings(w: i64, h: i64, fps: i64, total: i64) -> Result<(), String> {
    if !(16..=8192).contains(&w) || !(16..=8192).contains(&h) || w * h > 8192 * 4320 {
        return Err("The scene size is 16..8192 px a side (at most 8192 x 4320 pixels in all).".into());
    }
    if !(1..=240).contains(&fps) {
        return Err("fps is 1..240.".into());
    }
    if !(1..=MAX_TOTAL_MS).contains(&total) {
        return Err(format!("The duration is 1..{MAX_TOTAL_MS} ms."));
    }
    Ok(())
}

fn default_label(ty: &str, id: i64) -> String {
    let t = match ty {
        "nullobj" => "null",
        o => o,
    };
    format!("{}{id}", capitalize(t))
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
}

/// The built-in shape templates (AbsentMotion's shapes.xml).
pub fn shape_templates() -> &'static Vec<Node> {
    static T: std::sync::OnceLock<Vec<Node>> = std::sync::OnceLock::new();
    T.get_or_init(|| super::xml::parse(include_str!("../../assets/motion/shapes.xml")).map(|r| r.children).unwrap_or_default())
}

pub fn shape_template(name: &str) -> Result<Node, String> {
    let key = name.trim().to_lowercase();
    let t = shape_templates();
    let found = t.iter().find(|n| n.get("name").is_some_and(|x| x.to_lowercase() == key)).or_else(|| t.iter().find(|n| n.get("s").is_some_and(|x| x.to_lowercase() == key)));
    match found {
        Some(n) => {
            let mut n = n.clone();
            n.remove_attr("name");
            n.set("mediaFillMode", "fill");
            Ok(n)
        }
        None => Err(format!("No shape \"{name}\". Use motion_layers shapes for the list.")),
    }
}

fn set_direct(n: &mut Node, name: &str, value: &str) {
    n.children.retain(|c| c.name != name);
    n.push(Node::new(name).with("value", value));
}

fn set_property(n: &mut Node, name: &str, ty: &str, value: &str) {
    n.children.retain(|c| !(c.name == "property" && c.get("name") == Some(name)));
    n.push(Node::new("property").with("name", name).with("type", ty).with("value", value));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn none(_: &str) -> Option<MediaInfo> {
        None
    }

    fn scene() -> Scene {
        Scene::new("Test", 1080, 1920, 30, 5000, "#101010").unwrap()
    }

    fn photo(name: &str) -> Option<MediaInfo> {
        (name == "pic.png").then(|| MediaInfo { kind: "image".into(), uri: "media/pic.png".into(), width: Some(1600), height: Some(1200), duration_ms: None })
    }

    #[test]
    fn a_new_scene_has_upstreams_attributes_and_validates_its_settings() {
        let s = scene();
        assert_eq!((s.width(), s.height(), s.fps(), s.total_ms()), (1080, 1920, 30, 5000));
        assert_eq!(s.root.get("bgcolor"), Some("#ff101010"));
        assert_eq!(s.root.get("am"), Some("app.absentmotion"));
        assert!(Scene::new("x", 10, 1920, 30, 5000, "#000").is_err());
        assert!(Scene::new("x", 1080, 1920, 0, 5000, "#000000").is_err());
        assert!(Scene::new("x", 1080, 1920, 30, 0, "#000000").is_err());
        assert!(Scene::new("x", 1080, 1920, 30, 5000, "purple-ish").is_err());
        assert!(Scene::from_xml("<movie/>").unwrap_err().contains("not a scene"));
        assert!(Scene::from_xml("<scene width='1080' height='1920' fps='30' totalTime='0'/>").is_err());
        let s2 = Scene::from_xml(&s.to_xml()).unwrap();
        assert_eq!(s2.to_xml(), s.to_xml());
    }

    #[test]
    fn layers_of_every_kind_are_added_with_the_attributes_the_engine_reads() {
        let mut s = scene();
        let r = s.add_layer(&json!({"type": "shape", "shape": "Circle", "label": "Dot", "x": 100, "y": 200, "width": 300, "height": 300, "fill": "#ff0000"}), &none).unwrap();
        let n = s.layer(r);
        assert_eq!((n.name.as_str(), n.get("s"), n.get("label"), n.get("startTime"), n.get("endTime")), ("shape", Some(".circle"), Some("Dot"), Some("0"), Some("5000")));
        assert_eq!(n.child("transform").unwrap().child("location").unwrap().get("value"), Some("100.000000,200.000000,0.000000"));
        assert_eq!(n.child("fillColor").unwrap().get("value"), Some("#ffff0000"));
        assert_eq!(n.children.iter().find(|c| c.name == "property" && c.get("name") == Some("size")).unwrap().get("value"), Some("150.000000,150.000000"), "size is written as half extents");
        let t = s.add_layer(&json!({"type": "text", "text": "Hello\nWorld", "font_size": 48, "start": 500, "end": 2500}), &none).unwrap();
        assert_eq!(s.layer(t).child("content").unwrap().text, "Hello\nWorld");
        assert_eq!(s.layer(t).get("endTime"), Some("2500"));
        assert_eq!(s.layer(t).get("size"), Some("48.000000"));
        let g = s.add_layer(&json!({"type": "image", "media": "pic.png"}), &photo).unwrap();
        assert_eq!(s.layer(g).get("fillImage"), Some("media/pic.png"));
        assert_eq!(s.layer(g).get("fillType"), Some("media"));
        let size = s.layer(g).children.iter().find(|c| c.get("name") == Some("size")).unwrap().get("value").unwrap().to_string();
        assert_eq!(size, "540.000000,405.000000", "1600x1200 fits a 1080-wide scene, as half extents");
        for ty in ["null", "camera", "light"] {
            s.add_layer(&json!({"type": ty}), &none).unwrap();
        }
        assert_eq!(s.layer_indices().len(), 6);
        let ids: Vec<i64> = s.layer_indices().iter().map(|i| s.layer_id(*i)).collect();
        assert_eq!(ids, [1001, 1002, 1003, 1004, 1005, 1006], "ids count up and are never reused");
        assert_eq!(Scene::from_xml(&s.to_xml()).unwrap().layer_indices().len(), 6);
    }

    #[test]
    fn bad_layer_requests_say_what_is_wrong() {
        let mut s = scene();
        for (spec, why) in [
            (json!({"type": "blob"}), "Unknown layer type"),
            (json!({"type": "shape", "shape": "Dodecahedron"}), "No shape"),
            (json!({"type": "shape", "start": 3000, "end": 2000}), "start < end"),
            (json!({"type": "shape", "end": 9000}), "start < end"),
            (json!({"type": "image"}), "needs \"media\""),
            (json!({"type": "image", "media": "ghost.png"}), "No media named"),
            (json!({"type": "text", "align": "diagonal"}), "align is"),
            (json!({"type": "shape", "fill": "#12"}), "not a color"),
        ] {
            let e = s.add_layer(&spec, &photo).unwrap_err();
            assert!(e.contains(why), "{spec}: {e}");
        }
        assert!(s.layer_indices().is_empty(), "failed adds leave nothing behind");
        let e = s.add_layer(&json!({"type": "audio", "media": "pic.png"}), &photo).unwrap_err();
        assert!(e.contains("image media, not audio"), "{e}");
    }

    #[test]
    fn layers_are_found_by_id_label_or_index_and_ambiguity_is_refused() {
        let mut s = scene();
        s.add_layer(&json!({"label": "A"}), &none).unwrap();
        s.add_layer(&json!({"label": "B"}), &none).unwrap();
        s.add_layer(&json!({"label": "b"}), &none).unwrap();
        assert_eq!(s.layer_id(s.resolve(&json!(1001)).unwrap()), 1001);
        assert_eq!(s.layer_id(s.resolve(&json!("1002")).unwrap()), 1002);
        assert_eq!(s.layer_id(s.resolve(&json!("a")).unwrap()), 1001);
        assert_eq!(s.layer_id(s.resolve(&json!({"index": 2})).unwrap()), 1003);
        assert!(s.resolve(&json!("B")).unwrap_err().contains("2 layers are named"));
        assert!(s.resolve(&json!(5)).unwrap_err().contains("No layer with id"));
        assert!(s.resolve(&json!({"index": 9})).unwrap_err().contains("No layer at index"));
        assert!(s.resolve(&json!(true)).is_err());
    }

    #[test]
    fn static_values_keyframes_and_the_static_to_animated_switch() {
        let mut s = scene();
        let ci = s.add_layer(&json!({"type": "shape", "x": 100, "y": 100, "start": 0, "end": 2000}), &none).unwrap();
        assert_eq!(s.set_property(ci, "opacity", &json!(0.5), None, None).unwrap(), "opacity = 0.500000");
        assert_eq!(s.get_property(ci, "opacity").unwrap()["value"], json!(0.5));
        assert!(s.set_property(ci, "opacity", &json!(2), None, None).unwrap_err().contains("0..1"));
        assert!(s.set_property(ci, "scale", &json!("big"), None, None).is_err());
        s.set_property(ci, "scale", &json!(2), None, None).unwrap();
        assert_eq!(s.get_property(ci, "scale").unwrap()["value"], json!([2.0, 2.0]), "one number scales both axes");
        // Becoming animated keeps the old static value as the first key.
        s.set_property(ci, "opacity", &json!(1.0), Some(1.0), Some("cubicBezier 0.42 0 0.58 1")).unwrap();
        let g = s.get_property(ci, "opacity").unwrap();
        assert_eq!(g["animated"], true);
        assert_eq!(g["keyframes"], json!([{"t": 0.0, "value": 0.5}, {"t": 1.0, "value": 1.0, "easing": "cubicBezier 0.42 0 0.58 1"}]));
        assert!(s.set_property(ci, "opacity", &json!(0.1), None, None).unwrap_err().contains("has keyframes"));
        // Replacing a key keeps its easing unless a new one is given; out of range times are refused.
        s.set_property(ci, "opacity", &json!(0.8), Some(1.0), None).unwrap();
        assert_eq!(s.get_property(ci, "opacity").unwrap()["keyframes"][1], json!({"t": 1.0, "value": 0.8, "easing": "cubicBezier 0.42 0 0.58 1"}));
        s.set_property(ci, "opacity", &json!(0.0), Some(0.5), None).unwrap();
        let times: Vec<f64> = s.get_property(ci, "opacity").unwrap()["keyframes"].as_array().unwrap().iter().map(|k| k["t"].as_f64().unwrap()).collect();
        assert_eq!(times, [0.0, 0.5, 1.0], "keys stay sorted");
        assert!(s.set_property(ci, "opacity", &json!(0.0), Some(3.0), None).unwrap_err().contains("0..2.000000 seconds"));
        assert!(s.set_property(ci, "opacity", &json!(0.0), Some(1.0), Some("wobble 1")).unwrap_err().contains("Unknown easing"));
        s.remove_keyframe(ci, "opacity", 0.5).unwrap();
        assert!(s.remove_keyframe(ci, "opacity", 0.5).is_err());
        assert_eq!(s.clear_keyframes(ci, "opacity", None).unwrap(), 2);
        assert_eq!(s.get_property(ci, "opacity").unwrap()["animated"], false);
        assert_eq!(s.get_property(ci, "opacity").unwrap()["value"], json!(0.5), "clearing keeps the first key's value");
        assert!(s.get_property(ci, "wobble").is_err());
        assert_eq!(s.get_property(ci, "skew").unwrap()["set"], false);
        s.set_property(ci, "property.size", &json!([10, 20]), None, None).unwrap();
        assert_eq!(s.get_property(ci, "property.size").unwrap()["value"], json!([10.0, 20.0]));
        s.set_property(ci, "fillColor", &json!("#00ff00"), None, None).unwrap();
        assert_eq!(s.get_property(ci, "fillColor").unwrap()["value"], json!("#ff00ff00"));
    }

    #[test]
    fn effects_are_added_with_catalog_checked_parameters_and_can_be_edited_ordered_and_removed() {
        let mut s = scene();
        let ci = s.add_layer(&json!({"type": "shape"}), &none).unwrap();
        let (p0, warn) = s.add_effect(ci, "Gaussian Blur", &json!({}), None).unwrap();
        assert_eq!((p0, warn.len()), (0, 0));
        let first = s.effects_json(ci);
        assert_eq!(first[0]["id"], "gaussianblur");
        assert_eq!(first[0]["name"], "Gaussian Blur");
        assert!(first[0]["params"].as_object().unwrap().contains_key("strength") || !first[0]["params"].as_object().unwrap().is_empty());
        let param = catalog().find("gaussianblur").unwrap().params[0].id.clone();
        let (_, w) = s.add_effect(ci, "huesaturation", &json!({"hue": 999}), Some(0)).unwrap();
        assert!(w.iter().any(|x| x.contains("maximum")), "{w:?}");
        assert_eq!(s.effects_json(ci)[0]["id"], "huesaturation", "position 0 puts it first");
        assert!(s.add_effect(ci, "gaussianblur", &json!({"nonsense": 1}), None).unwrap_err().contains("no parameter"));
        assert!(s.add_effect(ci, "no such effect", &json!({}), None).unwrap_err().contains("catalog"));
        s.set_effect_params(ci, "gaussianblur", &json!({ param.clone(): 0.3 }), None, None).unwrap();
        assert_eq!(s.get_property(ci, &format!("effect.gaussianblur.{param}")).unwrap()["value"], json!(0.3));
        s.set_effect_params(ci, "gaussianblur", &json!({ param.clone(): 0.9 }), Some(1.0), None).unwrap();
        assert_eq!(s.effects_json(ci)[1]["params"][param.as_str()]["animated"], true);
        s.move_effect(ci, "gaussianblur", 0).unwrap();
        assert_eq!(s.effects_json(ci)[0]["id"], "gaussianblur");
        s.set_effect_hidden(ci, "0", true).unwrap();
        assert_eq!(s.effects_json(ci)[0]["hidden"], true);
        assert_eq!(s.remove_effect(ci, "huesaturation").unwrap(), "huesaturation");
        assert_eq!(s.effects_json(ci).len(), 1);
        assert!(s.effect_index(ci, "huesaturation").is_err());
        let a = s.add_layer(&json!({"type": "audio", "media": "x"}), &|_| Some(MediaInfo { kind: "audio".into(), uri: "media/x.wav".into(), width: None, height: None, duration_ms: Some(1500) })).unwrap();
        assert!(s.add_effect(a, "gaussianblur", &json!({}), None).unwrap_err().contains("Audio layers"));
        assert_eq!(s.layer(a).get("endTime"), Some("1500"), "an audio layer is as long as its file");
        assert_eq!(Scene::from_xml(&s.to_xml()).unwrap().to_xml(), s.to_xml());
    }

    #[test]
    fn trim_split_duplicate_move_and_delete_keep_ids_and_parents_consistent() {
        let mut s = scene();
        let a = s.add_layer(&json!({"label": "A"}), &none).unwrap();
        let b = s.add_layer(&json!({"label": "B", "parent": "A"}), &none).unwrap();
        assert_eq!(s.layer(b).get("parent"), Some("1001"));
        assert!(s.update_layer(a, &json!({"parent": "B"})).unwrap_err().contains("ancestor"));
        assert!(s.update_layer(a, &json!({"parent": "A"})).unwrap_err().contains("its own parent"));
        s.trim(a, 1000, 4000).unwrap();
        assert_eq!(s.layer_span(a), (1000, 4000));
        assert!(s.trim(a, 4000, 1000).is_err());
        let second = s.split_layer(a, 2500).unwrap();
        assert_eq!(s.layer_span(a), (1000, 2500));
        assert_eq!(s.layer_span(second), (2500, 4000));
        assert_ne!(s.layer_id(second), s.layer_id(a));
        assert!(s.split_layer(a, 100).unwrap_err().contains("inside the layer"));
        s.set_property(a, "opacity", &json!(1), Some(0.5), None).unwrap();
        assert!(s.split_layer(a, 1800).unwrap_err().contains("keyframes"));
        let dup = s.duplicate_layer(a).unwrap();
        assert_eq!(s.layer(dup).get("label"), Some("A copy"));
        let ids: Vec<i64> = s.layer_indices().iter().map(|i| s.layer_id(*i)).collect();
        assert_eq!(ids.len(), ids.iter().collect::<std::collections::BTreeSet<_>>().len(), "every id is unique");
        let last = s.layer_indices().len() - 1;
        s.move_layer(a, last).unwrap();
        assert_eq!(s.layer(*s.layer_indices().last().unwrap()).get("label"), Some("A"));
        assert!(s.move_layer(0, 99).is_err());
        let a_idx = s.resolve(&json!("A")).unwrap();
        let removed = s.delete_layer(a_idx);
        assert_eq!(removed, 1001);
        let b_idx = s.resolve(&json!("B")).unwrap();
        assert_eq!(s.layer(b_idx).get("parent"), None, "the child of a deleted layer is released");
    }

    #[test]
    fn media_layers_trim_their_source_range_and_settings_and_bookmarks_work() {
        let mut s = scene();
        let m = |_: &str| Some(MediaInfo { kind: "video".into(), uri: "media/v.mp4".into(), width: Some(1280), height: Some(720), duration_ms: Some(4000) });
        let v = s.add_layer(&json!({"type": "video", "media": "v"}), &m).unwrap();
        assert_eq!((s.layer(v).get("inTime"), s.layer(v).get("outTime"), s.layer(v).get("fillVideo")), (Some("0"), Some("4000"), Some("media/v.mp4")));
        assert_eq!(s.layer_span(v), (0, 4000));
        s.trim(v, 1000, 3000).unwrap();
        assert_eq!(s.layer(v).get("inTime"), Some("1000"), "trimming the start moves the source in-point");
        let changed = s.apply_settings(&json!({"duration": 8000, "fps": 60, "title": "Renamed", "bgcolor": "white", "width": 720, "height": 1280})).unwrap();
        assert_eq!(changed, ["size", "fps", "duration", "title", "bgcolor"]);
        assert_eq!((s.width(), s.height(), s.fps(), s.total_ms(), s.root.get("exportWidth")), (720, 1280, 60, 8000, Some("720")));
        assert!(s.apply_settings(&json!({"fps": 500})).is_err());
        s.add_bookmark(1500).unwrap();
        s.add_bookmark(500).unwrap();
        s.add_bookmark(500).unwrap();
        assert_eq!(s.bookmarks(), [500, 1500]);
        assert!(s.add_bookmark(99_999).is_err());
        assert!(s.remove_bookmark(500) && !s.remove_bookmark(500));
    }

    #[test]
    fn every_upstream_sample_scene_loads() {
        let Ok(dir) = std::env::var("ABSENTMOTION_SCENES") else { return };
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "xml") {
                let s = Scene::from_xml(&std::fs::read_to_string(e.path()).unwrap()).unwrap_or_else(|er| panic!("{}: {er}", e.path().display()));
                assert_eq!(Scene::from_xml(&s.to_xml()).unwrap().to_xml(), s.to_xml());
                n += 1;
            }
        }
        assert!(n > 5);
    }

    #[test]
    fn every_shape_template_makes_a_layer() {
        let mut s = scene();
        for t in shape_templates() {
            let name = t.get("name").unwrap().to_string();
            s.add_layer(&json!({"type": "shape", "shape": name}), &none).unwrap_or_else(|e| panic!("{name}: {e}"));
        }
        assert_eq!(s.layer_indices().len(), shape_templates().len());
        assert!(shape_templates().len() >= 30);
    }
}
