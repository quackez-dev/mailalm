//! A small XML reader, enough for an SVG logo: elements with their attributes, and the text of a
//! `<style>`; comments, processing instructions, `<!DOCTYPE …>` (its internal subset included)
//! and other text are skipped. Nothing is expanded but XML's five entities and character
//! references, so an entity can't grow the document. Capped: the elements, their depth, the
//! attributes of one element and the text kept.

/// The most elements read.
const MAX_ELEMENTS: usize = 4_000;
/// The deepest nesting read.
const MAX_DEPTH: usize = 32;
/// The most attributes of one element.
const MAX_ATTRIBUTES: usize = 64;
/// The most text kept (the style sheets'), in bytes.
const MAX_TEXT: usize = 16 << 10;

/// An element: its name (`svg:`'s prefix dropped; another prefix kept, so the element is
/// unknown), its attributes (`xlink:href` as `href`; other prefixed ones keep their prefix, and
/// namespace declarations are dropped), its children, and the text of a `<style>`.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Element {
    pub(crate) name: String,
    pub(crate) attrs: Vec<(String, String)>,
    pub(crate) children: Vec<Element>,
    pub(crate) text: String,
}

impl Element {
    /// An attribute's value, as written (entities read).
    pub(crate) fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

/// An element being read: its name as written (to match its end tag) and the element.
struct Open {
    raw: String,
    element: Element,
}

struct Reader<'a> {
    s: &'a str,
    i: usize,
}

impl<'a> Reader<'a> {
    fn rest(&self) -> &'a str {
        self.s.get(self.i..).unwrap_or("")
    }

    fn starts(&self, p: &str) -> bool {
        self.rest().starts_with(p)
    }

    fn peek(&self) -> Option<char> {
        self.rest().chars().next()
    }

    fn bump(&mut self, n: usize) {
        self.i = (self.i + n).min(self.s.len());
    }

    /// Past the next `end`, or an error when there is none.
    fn skip_past(&mut self, end: &str) -> Result<(), &'static str> {
        match self.rest().find(end) {
            Some(at) => {
                self.bump(at + end.len());
                Ok(())
            }
            None => Err("the SVG is cut short"),
        }
    }

    fn skip_spaces(&mut self) {
        let rest = self.rest();
        let n = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_whitespace()).len();
        self.bump(n);
    }

    /// A name: up to a space, `/`, `>`, `=` or a quote.
    fn name(&mut self) -> Result<&'a str, &'static str> {
        let rest = self.rest();
        let n = rest.find(|c: char| c.is_ascii_whitespace() || matches!(c, '/' | '>' | '=' | '"' | '\'' | '<')).unwrap_or(rest.len());
        if n == 0 {
            return Err("the SVG is malformed");
        }
        self.bump(n);
        Ok(rest.get(..n).unwrap_or(""))
    }

    /// `<!…>` that is not a comment or CDATA: to its `>`, quoted strings and an internal subset
    /// (`[…]`) skipped whole.
    fn skip_declaration(&mut self) -> Result<(), &'static str> {
        let mut depth = 0usize;
        let mut quote: Option<char> = None;
        for (at, c) in self.rest().char_indices() {
            match (quote, c) {
                (Some(q), c) if c == q => quote = None,
                (Some(_), _) => {}
                (None, '"' | '\'') => quote = Some(c),
                (None, '[') => depth += 1,
                (None, ']') => depth = depth.saturating_sub(1),
                (None, '>') if depth == 0 => {
                    self.bump(at + 1);
                    return Ok(());
                }
                _ => {}
            }
        }
        Err("the SVG is cut short")
    }
}

/// Reads a document: its root element.
pub(crate) fn parse(s: &str) -> Result<Element, &'static str> {
    let mut r = Reader { s, i: 0 };
    let mut stack: Vec<Open> = Vec::new();
    let mut count = 0usize;
    let mut text_kept = 0usize;
    while r.i < s.len() {
        if !r.starts("<") {
            // Text, up to the next tag: kept only inside a `<style>`.
            let rest = r.rest();
            let n = rest.find('<').unwrap_or(rest.len());
            if let Some(top) = stack.last_mut()
                && top.element.name == "style"
                && text_kept + n <= MAX_TEXT
            {
                top.element.text.push_str(&decode(rest.get(..n).unwrap_or("")));
                text_kept += n;
            }
            r.bump(n);
            continue;
        }
        if r.starts("<!--") {
            r.skip_past("-->")?;
        } else if r.starts("<![CDATA[") {
            r.bump("<![CDATA[".len());
            let rest = r.rest();
            let n = rest.find("]]>").ok_or("the SVG is cut short")?;
            if let Some(top) = stack.last_mut()
                && top.element.name == "style"
                && text_kept + n <= MAX_TEXT
            {
                top.element.text.push_str(rest.get(..n).unwrap_or(""));
                text_kept += n;
            }
            r.bump(n + 3);
        } else if r.starts("<?") {
            r.skip_past("?>")?;
        } else if r.starts("<!") {
            r.skip_declaration()?;
        } else if r.starts("</") {
            r.bump(2);
            let name = r.name()?;
            r.skip_spaces();
            if r.peek() != Some('>') {
                return Err("the SVG is malformed");
            }
            r.bump(1);
            let open = stack.pop().ok_or("the SVG is malformed")?;
            if open.raw != name {
                return Err("the SVG is malformed");
            }
            if let Some(done) = close(&mut stack, open.element) {
                return Ok(done);
            }
        } else {
            r.bump(1);
            let raw = r.name()?.to_owned();
            count += 1;
            if count > MAX_ELEMENTS {
                return Err("the SVG has too many elements");
            }
            if stack.len() >= MAX_DEPTH {
                return Err("the SVG is nested too deep");
            }
            let mut element = Element { name: element_name(&raw), ..Element::default() };
            let self_closing = loop {
                r.skip_spaces();
                if r.starts("/>") {
                    r.bump(2);
                    break true;
                }
                if r.starts(">") {
                    r.bump(1);
                    break false;
                }
                if r.i >= s.len() {
                    return Err("the SVG is cut short");
                }
                let key = r.name()?.to_owned();
                r.skip_spaces();
                if r.peek() != Some('=') {
                    return Err("the SVG is malformed");
                }
                r.bump(1);
                r.skip_spaces();
                let quote = match r.peek() {
                    Some(q @ ('"' | '\'')) => q,
                    _ => return Err("the SVG is malformed"),
                };
                r.bump(1);
                let rest = r.rest();
                let n = rest.find(quote).ok_or("the SVG is cut short")?;
                let value = decode(rest.get(..n).unwrap_or(""));
                r.bump(n + 1);
                if element.attrs.len() >= MAX_ATTRIBUTES {
                    return Err("an element of the SVG has too many attributes");
                }
                if let Some(key) = attribute_name(&key)
                    && !element.attrs.iter().any(|(k, _)| *k == key)
                {
                    element.attrs.push((key, value));
                }
            };
            if self_closing {
                if let Some(done) = close(&mut stack, element) {
                    return Ok(done);
                }
            } else {
                stack.push(Open { raw, element });
            }
        }
    }
    Err("the SVG is cut short")
}

/// An element finished: into its parent, or the root when it has none.
fn close(stack: &mut [Open], element: Element) -> Option<Element> {
    match stack.last_mut() {
        Some(parent) => {
            parent.element.children.push(element);
            None
        }
        None => Some(element),
    }
}

/// An element's name as the reader knows it: `svg:`'s prefix dropped.
fn element_name(raw: &str) -> String {
    raw.strip_prefix("svg:").unwrap_or(raw).to_owned()
}

/// An attribute's name as the reader knows it: `xlink:href` as `href`; `None` for a namespace
/// declaration.
fn attribute_name(raw: &str) -> Option<String> {
    if raw == "xmlns" || raw.starts_with("xmlns:") {
        return None;
    }
    Some(if raw == "xlink:href" { "href".to_owned() } else { raw.to_owned() })
}

/// Text with XML's five entities and character references read; any other `&…;` left as it is.
fn decode(s: &str) -> String {
    if !s.contains('&') {
        return s.to_owned();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(at) = rest.find('&') {
        out.push_str(rest.get(..at).unwrap_or(""));
        let after = rest.get(at + 1..).unwrap_or("");
        let entity = after.find(';').filter(|n| *n <= 10).and_then(|n| after.get(..n).map(|name| (name, n)));
        let read = entity.and_then(|(name, n)| {
            let c = match name {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                _ => {
                    let code = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                        u32::from_str_radix(hex, 16).ok()
                    } else {
                        name.strip_prefix('#').and_then(|d| d.parse::<u32>().ok())
                    };
                    code.and_then(char::from_u32)
                }
            };
            c.map(|c| (c, n))
        });
        match read {
            Some((c, n)) => {
                out.push(c);
                rest = after.get(n + 1..).unwrap_or("");
            }
            None => {
                out.push('&');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}
