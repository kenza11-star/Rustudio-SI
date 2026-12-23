//! The effect catalog: AbsentMotion's own effect definitions (id, name, category,
//! parameters with types, defaults, ranges and options), embedded at build time
//! from `assets/motion/effects.json` (made by tools/motion/build_catalog.py).
//! It is data only: what each effect looks like on screen is up to the rendering
//! engine, which this workspace does not contain yet.

use std::sync::OnceLock;

use serde_json::{json, Value as J};

static RAW: &str = include_str!("../../assets/motion/effects.json");

#[derive(Debug, Clone)]
pub struct Param {
    pub id: String,
    pub label: String,
    /// float, angle, point, wheel, color, switch, choice or text.
    pub kind: String,
    pub default: J,
    pub min: Option<f64>,
    pub max: Option<f64>,
    pub step: Option<f64>,
    pub options: Vec<String>,
    pub hidden: bool,
}

#[derive(Debug, Clone)]
pub struct Effect {
    pub id: String,
    pub name: String,
    pub category: String,
    pub description: String,
    pub aliases: Vec<String>,
    pub params: Vec<Param>,
}

pub struct Catalog {
    pub effects: Vec<Effect>,
}

fn load() -> Catalog {
    let v: J = serde_json::from_str(RAW).expect("assets/motion/effects.json is valid");
    let effects = v["effects"]
        .as_array()
        .expect("effects is a list")
        .iter()
        .map(|e| Effect {
            id: e["id"].as_str().unwrap_or_default().to_string(),
            name: e["name"].as_str().unwrap_or_default().to_string(),
            category: e["category"].as_str().unwrap_or("other").to_string(),
            description: e["description"].as_str().unwrap_or_default().to_string(),
            aliases: e["aliases"].as_array().map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default(),
            params: e["params"]
                .as_array()
                .map(|a| {
                    a.iter()
                        .map(|p| Param {
                            id: p["id"].as_str().unwrap_or_default().to_string(),
                            label: p["label"].as_str().unwrap_or_default().to_string(),
                            kind: p["type"].as_str().unwrap_or("float").to_string(),
                            default: p["default"].clone(),
                            min: p["min"].as_f64(),
                            max: p["max"].as_f64(),
                            step: p["step"].as_f64(),
                            options: p["options"].as_array().map(|o| o.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default(),
                            hidden: p["hidden"].as_bool().unwrap_or(false),
                        })
                        .collect()
                })
                .unwrap_or_default(),
        })
        .collect();
    Catalog { effects }
}

pub fn catalog() -> &'static Catalog {
    static C: OnceLock<Catalog> = OnceLock::new();
    C.get_or_init(load)
}

fn norm(s: &str) -> String {
    s.to_lowercase().chars().filter(|c| c.is_alphanumeric()).collect()
}

impl Catalog {
    /// By id, an alias, or the exact name (ignoring case and punctuation).
    pub fn find(&self, key: &str) -> Option<&Effect> {
        let k = norm(key);
        if k.is_empty() {
            return None;
        }
        self.effects
            .iter()
            .find(|e| norm(&e.id) == k)
            .or_else(|| self.effects.iter().find(|e| e.aliases.iter().any(|a| norm(a) == k)))
            .or_else(|| self.effects.iter().find(|e| norm(&e.name) == k))
    }

    pub fn categories(&self) -> Vec<(String, usize)> {
        let mut v: Vec<(String, usize)> = Vec::new();
        for e in &self.effects {
            match v.iter_mut().find(|(c, _)| *c == e.category) {
                Some(x) => x.1 += 1,
                None => v.push((e.category.clone(), 1)),
            }
        }
        v
    }

    /// Effects matching every word of `query` (id, name, aliases, category, description),
    /// best first. An empty query lists the category.
    pub fn search(&self, query: &str, category: Option<&str>, limit: usize) -> Vec<&Effect> {
        let words: Vec<String> = query.split_whitespace().map(norm).filter(|w| !w.is_empty()).collect();
        let cat = category.map(norm);
        let mut scored: Vec<(i32, usize, &Effect)> = Vec::new();
        for (i, e) in self.effects.iter().enumerate() {
            if cat.as_ref().is_some_and(|c| norm(&e.category) != *c) {
                continue;
            }
            let (id, name, desc, ccat) = (norm(&e.id), norm(&e.name), norm(&e.description), norm(&e.category));
            let aliases: Vec<String> = e.aliases.iter().map(|a| norm(a)).collect();
            let mut total = 0;
            let mut all = true;
            for w in &words {
                let s = if id == *w || name == *w {
                    100
                } else if id.starts_with(w.as_str()) || name.starts_with(w.as_str()) {
                    60
                } else if id.contains(w.as_str()) || name.contains(w.as_str()) {
                    40
                } else if aliases.iter().any(|a| a.contains(w.as_str())) {
                    35
                } else if ccat.contains(w.as_str()) {
                    20
                } else if desc.contains(w.as_str()) {
                    10
                } else {
                    0
                };
                if s == 0 {
                    all = false;
                    break;
                }
                total += s;
            }
            if all {
                scored.push((total, i, e));
            }
        }
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        scored.into_iter().take(limit).map(|(_, _, e)| e).collect()
    }
}

impl Param {
    /// The `type` attribute of a `<property>` element.
    pub fn xml_type(&self) -> &'static str {
        match self.kind.as_str() {
            "point" => "vec2",
            "wheel" => "vec3",
            "color" => "color",
            "switch" => "bool",
            "text" => "string",
            _ => "float",
        }
    }

    /// The value in the form scene files use. Numbers are written with six decimals,
    /// points as `x,y`, colors as `#aarrggbb`, switches as `true`/`false`, choices as
    /// the option's index (a name from `options` is accepted).
    pub fn format(&self, v: &J) -> Result<String, String> {
        let bad = |what: &str| format!("{}: {what} (got {v})", self.id);
        let num = |x: &J| x.as_f64().filter(|f| f.is_finite()).ok_or_else(|| bad("a finite number was expected"));
        match self.kind.as_str() {
            "point" => {
                let a = v.as_array().filter(|a| a.len() == 2).ok_or_else(|| bad("a point is [x, y]"))?;
                Ok(format!("{:.6},{:.6}", num(&a[0])?, num(&a[1])?))
            }
            "wheel" => {
                let a = v.as_array().filter(|a| a.len() == 3).ok_or_else(|| bad("a wheel is [hue, saturation, value]"))?;
                Ok(format!("{:.6},{:.6},{:.6}", num(&a[0])?.rem_euclid(360.0), num(&a[1])?.clamp(0.0, 1.0), num(&a[2])?.clamp(-1.0, 1.0)))
            }
            "color" => {
                let s = v.as_str().ok_or_else(|| bad("a color is \"#rrggbb\" or \"#aarrggbb\""))?.to_lowercase();
                let hex = s.strip_prefix('#').unwrap_or(&s);
                if !hex.chars().all(|c| c.is_ascii_hexdigit()) || !(hex.len() == 6 || hex.len() == 8) {
                    return Err(bad("a color is \"#rrggbb\" or \"#aarrggbb\""));
                }
                Ok(if hex.len() == 6 { format!("#ff{hex}") } else { format!("#{hex}") })
            }
            "switch" => match v {
                J::Bool(b) => Ok(b.to_string()),
                J::Number(n) if n.as_i64().is_some_and(|i| i == 0 || i == 1) => Ok((n.as_i64() == Some(1)).to_string()),
                _ => Err(bad("true or false was expected")),
            },
            "text" => v.as_str().map(String::from).ok_or_else(|| bad("text was expected")),
            "choice" => {
                if let Some(name) = v.as_str() {
                    let k = norm(name);
                    return self.options.iter().position(|o| norm(o) == k).map(|i| i.to_string()).ok_or_else(|| bad(&format!("choose one of {:?}", self.options)));
                }
                let i = num(v)?;
                if i.fract() != 0.0 || i < 0.0 || i as usize >= self.options.len().max(1) {
                    return Err(bad(&format!("choose an index 0..{} or one of {:?}", self.options.len().saturating_sub(1), self.options)));
                }
                Ok((i as i64).to_string())
            }
            _ => Ok(format!("{:.6}", num(v)?)),
        }
    }

    pub fn default_value(&self) -> String {
        self.format(&self.default).unwrap_or_default()
    }

    /// A number outside the effect's own range, as a warning text (not an error).
    pub fn range_warning(&self, v: &J) -> Option<String> {
        let x = v.as_f64()?;
        match (self.min, self.max) {
            (Some(lo), _) if x < lo => Some(format!("{} = {x} is below the effect's minimum {lo}", self.id)),
            (_, Some(hi)) if x > hi => Some(format!("{} = {x} is above the effect's maximum {hi}", self.id)),
            _ => None,
        }
    }

    pub fn to_json(&self) -> J {
        let mut v = json!({"id": self.id, "label": self.label, "type": self.kind, "default": self.default});
        if let Some(x) = self.min {
            v["min"] = json!(x);
        }
        if let Some(x) = self.max {
            v["max"] = json!(x);
        }
        if let Some(x) = self.step {
            v["step"] = json!(x);
        }
        if !self.options.is_empty() {
            v["options"] = json!(self.options);
        }
        if self.hidden {
            v["hidden"] = json!(true);
        }
        v
    }
}

impl Effect {
    pub fn to_json(&self, with_params: bool) -> J {
        let mut v = json!({"id": self.id, "name": self.name, "category": self.category, "description": self.description});
        if !self.aliases.is_empty() {
            v["aliases"] = json!(self.aliases);
        }
        if with_params {
            v["params"] = J::Array(self.params.iter().filter(|p| !p.hidden).map(Param::to_json).collect());
        } else {
            v["params"] = json!(self.params.iter().filter(|p| !p.hidden).map(|p| p.id.as_str()).collect::<Vec<_>>());
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_upstream_catalog_loads_and_every_default_formats() {
        let c = catalog();
        assert_eq!(c.effects.len(), 253);
        let mut params = 0;
        for e in &c.effects {
            assert!(!e.id.is_empty() && !e.name.is_empty(), "{e:?}");
            for p in &e.params {
                params += 1;
                p.format(&p.default).unwrap_or_else(|err| panic!("{} / {}: {err}", e.id, p.id));
            }
        }
        assert_eq!(params, 2430);
        assert!(c.categories().iter().any(|(n, k)| n == "blur" && *k == 24));
    }

    #[test]
    fn search_ranks_exact_names_first_and_requires_every_word() {
        let c = catalog();
        let r = c.search("gaussian blur", None, 5);
        assert_eq!(r[0].id, "gaussianblur", "{:?}", r.iter().map(|e| &e.id).collect::<Vec<_>>());
        let blurs = c.search("", Some("blur"), 100);
        assert_eq!(blurs.len(), 24);
        assert!(c.search("zzzznotaneffect", None, 5).is_empty());
        assert!(c.search("glow", Some("blur"), 50).iter().all(|e| e.category == "blur"));
        assert!(c.search("blur", None, 3).len() <= 3);
    }

    #[test]
    fn find_accepts_id_alias_and_name() {
        let c = catalog();
        assert_eq!(c.find("GaussianBlur").unwrap().id, "gaussianblur");
        assert_eq!(c.find("Gaussian Blur").unwrap().id, "gaussianblur");
        let aliased = c.effects.iter().find(|e| !e.aliases.is_empty()).unwrap();
        assert_eq!(c.find(&aliased.aliases[0]).unwrap().id, aliased.id);
        assert!(c.find("nothing").is_none() && c.find("").is_none());
    }

    #[test]
    fn values_are_written_the_way_scene_files_write_them() {
        let c = catalog();
        let blur = c.find("gaussianblur").unwrap();
        let strength = &blur.params[0];
        assert_eq!(strength.format(&json!(0.5)).unwrap(), "0.500000");
        assert!(strength.format(&json!("x")).is_err());
        assert!(strength.range_warning(&json!(5)).unwrap().contains("maximum"));
        assert!(strength.range_warning(&json!(0.5)).is_none());
        let color = Param { id: "c".into(), label: "c".into(), kind: "color".into(), default: J::Null, min: None, max: None, step: None, options: vec![], hidden: false };
        assert_eq!(color.format(&json!("#FF8800")).unwrap(), "#ffff8800");
        assert_eq!(color.format(&json!("#80ff8800")).unwrap(), "#80ff8800");
        assert!(color.format(&json!("red")).is_err());
        let choice = Param { kind: "choice".into(), options: vec!["Linear".into(), "Radial".into()], ..color.clone() };
        assert_eq!(choice.format(&json!("radial")).unwrap(), "1");
        assert_eq!(choice.format(&json!(0)).unwrap(), "0");
        assert!(choice.format(&json!(2)).is_err() && choice.format(&json!("zigzag")).is_err());
        let point = Param { kind: "point".into(), ..color.clone() };
        assert_eq!(point.format(&json!([1, 2.5])).unwrap(), "1.000000,2.500000");
        assert_eq!(point.xml_type(), "vec2");
        let sw = Param { kind: "switch".into(), ..color };
        assert_eq!(sw.format(&json!(true)).unwrap(), "true");
        assert_eq!(sw.format(&json!(0)).unwrap(), "false");
    }
}
