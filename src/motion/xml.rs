//! A small lossless XML tree for AbsentMotion scene files.
//!
//! Scenes are plain XML: elements, attributes (kept in file order), and text only
//! inside leaf elements such as `<content>`. The tree keeps everything it reads,
//! so a scene that has parts this program does not know about (3D models, nested
//! scenes, tracking data) is written back unchanged. No DTD or entity
//! declarations are accepted (only the five predefined entities and character
//! references), and depth, size and node counts are capped.

pub const MAX_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_DEPTH: usize = 64;
pub const MAX_NODES: usize = 400_000;

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Node {
    pub name: String,
    pub attrs: Vec<(String, String)>,
    pub children: Vec<Node>,
    pub text: String,
}

impl Node {
    pub fn new(name: &str) -> Node {
        Node { name: name.to_string(), ..Default::default() }
    }

    /// Builder: sets (or replaces) an attribute.
    pub fn with(mut self, key: &str, value: impl Into<String>) -> Node {
        self.set(key, value);
        self
    }

    pub fn get(&self, key: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
    }

    pub fn set(&mut self, key: &str, value: impl Into<String>) {
        let value = value.into();
        match self.attrs.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.attrs.push((key.to_string(), value)),
        }
    }

    pub fn remove_attr(&mut self, key: &str) -> bool {
        let before = self.attrs.len();
        self.attrs.retain(|(k, _)| k != key);
        self.attrs.len() != before
    }

    pub fn child(&self, name: &str) -> Option<&Node> {
        self.children.iter().find(|c| c.name == name)
    }

    pub fn child_mut(&mut self, name: &str) -> Option<&mut Node> {
        self.children.iter_mut().find(|c| c.name == name)
    }

    pub fn push(&mut self, child: Node) {
        self.children.push(child);
    }

    pub fn count(&self) -> usize {
        1 + self.children.iter().map(Node::count).sum::<usize>()
    }
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.' | ':')
}

struct Parser<'a> {
    s: &'a [u8],
    i: usize,
    nodes: usize,
}

impl<'a> Parser<'a> {
    fn err<T>(&self, msg: &str) -> Result<T, String> {
        let line = self.s[..self.i.min(self.s.len())].iter().filter(|b| **b == b'\n').count() + 1;
        Err(format!("XML error on line {line}: {msg}"))
    }

    fn rest(&self) -> &'a [u8] {
        &self.s[self.i.min(self.s.len())..]
    }

    fn starts(&self, p: &str) -> bool {
        self.rest().starts_with(p.as_bytes())
    }

    fn skip_ws(&mut self) {
        while self.i < self.s.len() && self.s[self.i].is_ascii_whitespace() {
            self.i += 1;
        }
    }

    fn skip_until(&mut self, end: &str) -> Result<(), String> {
        match find(self.rest(), end.as_bytes()) {
            Some(n) => {
                self.i += n + end.len();
                Ok(())
            }
            None => self.err(&format!("missing {end}")),
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let start = self.i;
        while self.i < self.s.len() && is_name_char(self.s[self.i] as char) {
            self.i += 1;
        }
        if start == self.i {
            return self.err("a name was expected");
        }
        Ok(String::from_utf8_lossy(&self.s[start..self.i]).into_owned())
    }

    fn misc(&mut self) -> Result<(), String> {
        loop {
            self.skip_ws();
            if self.starts("<?") {
                self.skip_until("?>")?;
            } else if self.starts("<!--") {
                self.skip_until("-->")?;
            } else if self.starts("<!DOCTYPE") || self.starts("<!ENTITY") {
                return self.err("DOCTYPE and entity declarations are not allowed");
            } else {
                return Ok(());
            }
        }
    }

    fn element(&mut self, depth: usize) -> Result<Node, String> {
        if depth > MAX_DEPTH {
            return self.err("elements are nested too deeply");
        }
        self.nodes += 1;
        if self.nodes > MAX_NODES {
            return self.err("too many elements");
        }
        if !self.starts("<") {
            return self.err("an element was expected");
        }
        self.i += 1;
        let mut node = Node::new(&self.name()?);
        loop {
            self.skip_ws();
            if self.starts("/>") {
                self.i += 2;
                return Ok(node);
            }
            if self.starts(">") {
                self.i += 1;
                break;
            }
            let key = self.name()?;
            self.skip_ws();
            if !self.starts("=") {
                return self.err("= was expected after an attribute name");
            }
            self.i += 1;
            self.skip_ws();
            let quote = match self.s.get(self.i) {
                Some(q @ (b'"' | b'\'')) => *q,
                _ => return self.err("an attribute value must be quoted"),
            };
            self.i += 1;
            let start = self.i;
            while self.i < self.s.len() && self.s[self.i] != quote {
                self.i += 1;
            }
            if self.i >= self.s.len() {
                return self.err("an attribute value is not closed");
            }
            let value = decode(&self.s[start..self.i]).or_else(|m| self.err(&m))?;
            self.i += 1;
            if node.get(&key).is_some() {
                return self.err(&format!("duplicate attribute {key}"));
            }
            node.attrs.push((key, value));
        }
        let mut text = String::new();
        loop {
            if self.i >= self.s.len() {
                return self.err(&format!("<{}> is not closed", node.name));
            }
            if self.starts("</") {
                self.i += 2;
                let close = self.name()?;
                self.skip_ws();
                if close != node.name || !self.starts(">") {
                    return self.err(&format!("</{close}> does not close <{}>", node.name));
                }
                self.i += 1;
                break;
            } else if self.starts("<!--") {
                self.skip_until("-->")?;
            } else if self.starts("<![CDATA[") {
                let start = self.i + 9;
                self.skip_until("]]>")?;
                text.push_str(&String::from_utf8_lossy(&self.s[start..self.i - 3]));
            } else if self.starts("<?") {
                self.skip_until("?>")?;
            } else if self.starts("<") {
                let child = self.element(depth + 1)?;
                node.children.push(child);
            } else {
                let start = self.i;
                while self.i < self.s.len() && self.s[self.i] != b'<' {
                    self.i += 1;
                }
                text.push_str(&decode(&self.s[start..self.i]).or_else(|m| self.err(&m))?);
            }
        }
        // Whitespace between child elements is layout, not content.
        node.text = if node.children.is_empty() { text } else if text.trim().is_empty() { String::new() } else { text.trim().to_string() };
        Ok(node)
    }
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn decode(raw: &[u8]) -> Result<String, String> {
    let s = std::str::from_utf8(raw).map_err(|_| "the file is not valid UTF-8".to_string())?;
    if !s.contains('&') {
        return Ok(s.to_string());
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(p) = rest.find('&') {
        out.push_str(&rest[..p]);
        rest = &rest[p + 1..];
        let Some(end) = rest.find(';') else { return Err("a & is not followed by ;".into()) };
        let ent = &rest[..end];
        match ent {
            "amp" => out.push('&'),
            "lt" => out.push('<'),
            "gt" => out.push('>'),
            "quot" => out.push('"'),
            "apos" => out.push('\''),
            _ => {
                let code = ent
                    .strip_prefix("#x")
                    .or_else(|| ent.strip_prefix("#X"))
                    .map(|h| u32::from_str_radix(h, 16))
                    .or_else(|| ent.strip_prefix('#').map(|d| d.parse::<u32>()))
                    .and_then(Result::ok)
                    .and_then(char::from_u32)
                    .ok_or_else(|| format!("unknown entity &{ent};"))?;
                out.push(code);
            }
        }
        rest = &rest[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

/// Reads a document and returns its root element.
pub fn parse(text: &str) -> Result<Node, String> {
    if text.len() > MAX_BYTES {
        return Err(format!("The file is larger than {} MB.", MAX_BYTES / (1024 * 1024)));
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut p = Parser { s: text.as_bytes(), i: 0, nodes: 0 };
    p.misc()?;
    let root = p.element(0)?;
    p.misc()?;
    if p.i < p.s.len() {
        return p.err("unexpected content after the root element");
    }
    Ok(root)
}

fn escape(s: &str, attr: bool) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if attr => out.push_str("&quot;"),
            '\n' => out.push_str("&#10;"),
            '\r' => out.push_str("&#13;"),
            '\t' if attr => out.push_str("&#9;"),
            c if (c as u32) < 0x20 && c != '\t' => {}
            c => out.push(c),
        }
    }
    out
}

fn write_node(n: &Node, depth: usize, out: &mut String) {
    let pad = "  ".repeat(depth);
    out.push_str(&pad);
    out.push('<');
    out.push_str(&n.name);
    for (k, v) in &n.attrs {
        out.push_str(&format!(" {k}=\"{}\"", escape(v, true)));
    }
    if n.children.is_empty() && n.text.is_empty() {
        out.push_str(" />\n");
    } else if n.children.is_empty() {
        out.push_str(&format!(">{}</{}>\n", escape(&n.text, false), n.name));
    } else {
        out.push_str(">\n");
        if !n.text.is_empty() {
            out.push_str(&format!("{pad}  {}\n", escape(&n.text, false)));
        }
        for c in &n.children {
            write_node(c, depth + 1, out);
        }
        out.push_str(&format!("{pad}</{}>\n", n.name));
    }
}

/// The document as text, in AbsentMotion's own layout (two-space indent, `<?xml ... ?>` header).
pub fn write(root: &Node) -> String {
    let mut out = String::from("<?xml version='1.0' encoding='UTF-8' ?>\n");
    write_node(root, 0, &mut out);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_real_scene_round_trips_unchanged() {
        let src = "<?xml version='1.0' encoding='UTF-8' ?>\n<scene title=\"A &amp; B\" width=\"1080\">\n  <bookmark t=\"500\" />\n  <shape id=\"1\" s=\".rect\">\n    <transform>\n      <location>\n        <kf t=\"0.000000\" v=\"1.000000,2.000000,0.000000\" />\n        <kf t=\"0.500000\" v=\"9.000000,2.000000,0.000000\" e=\"cubicBezier 0.42 0 0.58 1\" />\n      </location>\n    </transform>\n  </shape>\n  <text id=\"2\">\n    <content>line one&#10;line two &lt;b&gt; \"q\"</content>\n  </text>\n</scene>\n";
        let n = parse(src).unwrap();
        assert_eq!(n.get("title"), Some("A & B"));
        assert_eq!(n.child("text").unwrap().child("content").unwrap().text, "line one\nline two <b> \"q\"");
        assert_eq!(write(&n), src, "writing what was read gives the same file");
    }

    #[test]
    fn the_upstream_sample_scenes_round_trip() {
        // Run against the real AbsentMotion samples when they are around (not shipped).
        let Ok(dir) = std::env::var("ABSENTMOTION_SCENES") else { return };
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "xml") {
                let text = std::fs::read_to_string(e.path()).unwrap();
                let tree = parse(&text).unwrap_or_else(|er| panic!("{}: {er}", e.path().display()));
                assert_eq!(parse(&write(&tree)).unwrap(), tree, "{}", e.path().display());
                n += 1;
            }
        }
        assert!(n > 0);
    }

    #[test]
    fn character_references_cdata_and_comments_are_read() {
        let n = parse("<!-- c --><a x='&#65;&#x42;'><![CDATA[<raw & text>]]><!-- inner --></a>").unwrap();
        assert_eq!(n.get("x"), Some("AB"));
        assert_eq!(n.text, "<raw & text>");
    }

    #[test]
    fn broken_and_dangerous_input_is_refused_with_a_line_number() {
        for (bad, why) in [
            ("<a><b></a>", "does not close"),
            ("<a", "name was expected"),
            ("<a x=1/>", "quoted"),
            ("<a x='1' x='2'/>", "duplicate"),
            ("<a>&bogus;</a>", "unknown entity"),
            ("<!DOCTYPE a [<!ENTITY x 'y'>]><a/>", "not allowed"),
            ("<a/><b/>", "after the root"),
            ("<a>", "not closed"),
        ] {
            let e = parse(bad).unwrap_err();
            assert!(e.contains(why) && e.contains("line"), "{bad}: {e}");
        }
        let deep = "<a>".repeat(MAX_DEPTH + 5) + &"</a>".repeat(MAX_DEPTH + 5);
        assert!(parse(&deep).unwrap_err().contains("nested too deeply"));
    }

    #[test]
    fn attribute_helpers_keep_order_and_replace() {
        let mut n = Node::new("shape").with("id", "1").with("label", "A");
        n.set("id", "2");
        n.set("z", "9");
        assert_eq!(n.attrs.iter().map(|(k, _)| k.as_str()).collect::<Vec<_>>(), ["id", "label", "z"]);
        assert_eq!(n.get("id"), Some("2"));
        assert!(n.remove_attr("label") && !n.remove_attr("label"));
        assert_eq!(n.count(), 1);
    }
}
