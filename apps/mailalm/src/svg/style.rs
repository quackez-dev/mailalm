//! An SVG logo's values: numbers and lengths, colours and paints, transforms, and the style of
//! each element from its presentation attributes, a `<style>` sheet's class and element rules,
//! and its `style` attribute (in that order: the later wins), inherited as SVG inherits them.

use super::xml::Element;
use super::{Cap, FillRule};

/// The most rules read from the style sheets, and declarations from one rule or attribute.
const MAX_RULES: usize = 512;
const MAX_DECLARATIONS: usize = 64;
/// The most declarations the style sheets give one element (its element and class rules
/// together): the first rules' count, the others are left out.
const MAX_SHEET_DECLARATIONS: usize = 128;
/// The most numbers read from one list (a `viewBox`, `points`, a transform's arguments).
const MAX_NUMBERS: usize = 20_000;

/// An affine transform: `x' = a x + c y + e`, `y' = b x + d y + f`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Matrix {
    pub(crate) a: f64,
    pub(crate) b: f64,
    pub(crate) c: f64,
    pub(crate) d: f64,
    pub(crate) e: f64,
    pub(crate) f: f64,
}

impl Matrix {
    pub(crate) const IDENTITY: Matrix = Matrix { a: 1.0, b: 0.0, c: 0.0, d: 1.0, e: 0.0, f: 0.0 };

    pub(crate) fn translate(x: f64, y: f64) -> Matrix {
        Matrix { e: x, f: y, ..Matrix::IDENTITY }
    }

    pub(crate) fn scale(x: f64, y: f64) -> Matrix {
        Matrix { a: x, d: y, ..Matrix::IDENTITY }
    }

    /// `self × other`: `other` applied first, then `self`.
    pub(crate) fn mul(&self, o: &Matrix) -> Matrix {
        Matrix {
            a: self.a * o.a + self.c * o.b,
            b: self.b * o.a + self.d * o.b,
            c: self.a * o.c + self.c * o.d,
            d: self.b * o.c + self.d * o.d,
            e: self.a * o.e + self.c * o.f + self.e,
            f: self.b * o.e + self.d * o.f + self.f,
        }
    }

    pub(crate) fn apply(&self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    pub(crate) fn det(&self) -> f64 {
        self.a * self.d - self.b * self.c
    }

    /// The inverse, `None` when there is none (or it isn't finite).
    pub(crate) fn inverse(&self) -> Option<Matrix> {
        let det = self.det();
        if !det.is_finite() || det.abs() < 1e-12 {
            return None;
        }
        let m = Matrix {
            a: self.d / det,
            b: -self.b / det,
            c: -self.c / det,
            d: self.a / det,
            e: (self.c * self.f - self.d * self.e) / det,
            f: (self.b * self.e - self.a * self.f) / det,
        };
        [m.a, m.b, m.c, m.d, m.e, m.f].iter().all(|v| v.is_finite()).then_some(m)
    }
}

/// A colour, each part from 0 to 1, with straight alpha.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rgba {
    pub(crate) r: f64,
    pub(crate) g: f64,
    pub(crate) b: f64,
    pub(crate) a: f64,
}

impl Rgba {
    pub(crate) const BLACK: Rgba = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 1.0 };

    fn rgb8(r: u8, g: u8, b: u8) -> Rgba {
        Rgba { r: f64::from(r) / 255.0, g: f64::from(g) / 255.0, b: f64::from(b) / 255.0, a: 1.0 }
    }
}

/// A fill or stroke paint.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Paint {
    None,
    Color(Rgba),
    CurrentColor,
    /// `url(#id)`: a gradient, by its id.
    Url(String),
}

/// What an element is drawn with, inherited by what it holds.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Style {
    pub(crate) fill: Paint,
    pub(crate) fill_opacity: f64,
    pub(crate) fill_rule: FillRule,
    pub(crate) stroke: Paint,
    pub(crate) stroke_opacity: f64,
    pub(crate) stroke_width: f64,
    pub(crate) cap: Cap,
    /// `color`, which `currentColor` paints with.
    pub(crate) color: Rgba,
    /// The opacities of the element and its groups, multiplied.
    pub(crate) opacity: f64,
    pub(crate) visible: bool,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            fill: Paint::Color(Rgba::BLACK),
            fill_opacity: 1.0,
            fill_rule: FillRule::NonZero,
            stroke: Paint::None,
            stroke_opacity: 1.0,
            stroke_width: 1.0,
            cap: Cap::Butt,
            color: Rgba::BLACK,
            opacity: 1.0,
            visible: true,
        }
    }
}

/// The style an element gets from its parent's and its declarations (in order, the later
/// winning); `None` when it is not displayed (`display: none`).
pub(crate) fn computed(parent: &Style, declarations: &[(String, String)]) -> Option<Style> {
    let mut s = parent.clone();
    let mut own_opacity = 1.0;
    let mut shown = true;
    for (name, value) in declarations {
        let value = value.trim();
        let value = value.strip_suffix("!important").map_or(value, str::trim_end);
        if value == "inherit" {
            continue;
        }
        match name.as_str() {
            "fill" => {
                if let Some(p) = paint(value) {
                    s.fill = p;
                }
            }
            "stroke" => {
                if let Some(p) = paint(value) {
                    s.stroke = p;
                }
            }
            "fill-opacity" => s.fill_opacity = fraction(value).map_or(s.fill_opacity, |v| v.clamp(0.0, 1.0)),
            "stroke-opacity" => s.stroke_opacity = fraction(value).map_or(s.stroke_opacity, |v| v.clamp(0.0, 1.0)),
            "opacity" => own_opacity = fraction(value).map_or(own_opacity, |v| v.clamp(0.0, 1.0)),
            "fill-rule" => match value {
                "evenodd" => s.fill_rule = FillRule::EvenOdd,
                "nonzero" => s.fill_rule = FillRule::NonZero,
                _ => {}
            },
            "stroke-width" => {
                if let Some(w) = length(value, 100.0).filter(|w| w.is_finite() && *w >= 0.0) {
                    s.stroke_width = w;
                }
            }
            "stroke-linecap" => match value {
                "butt" => s.cap = Cap::Butt,
                "round" => s.cap = Cap::Round,
                "square" => s.cap = Cap::Square,
                _ => {}
            },
            "color" => {
                if let Some(c) = color(value) {
                    s.color = c;
                }
            }
            "display" => shown = value != "none",
            "visibility" => s.visible = value == "visible",
            _ => {}
        }
    }
    s.opacity *= own_opacity;
    shown.then_some(s)
}

/// A gradient stop's colour: `stop-color` (black by default) with `stop-opacity` in its alpha.
pub(crate) fn stop_color(declarations: &[(String, String)]) -> Rgba {
    let mut c = Rgba::BLACK;
    let mut opacity = 1.0;
    for (name, value) in declarations {
        let value = value.trim();
        match name.as_str() {
            "stop-color" => {
                if let Some(v) = color(value) {
                    c = v;
                }
            }
            "stop-opacity" => opacity = fraction(value).map_or(opacity, |v| v.clamp(0.0, 1.0)),
            _ => {}
        }
    }
    Rgba { a: c.a * opacity, ..c }
}

/// The properties read from presentation attributes.
const PROPERTIES: [&str; 14] = [
    "fill",
    "fill-opacity",
    "fill-rule",
    "stroke",
    "stroke-opacity",
    "stroke-width",
    "stroke-linecap",
    "opacity",
    "color",
    "display",
    "visibility",
    "stop-color",
    "stop-opacity",
    "offset",
];

/// The class and element rules of the `<style>` sheets.
#[derive(Debug, Default)]
pub(crate) struct Sheet {
    /// (selector, declarations), in order: `.class` or an element's name.
    rules: Vec<(String, Vec<(String, String)>)>,
}

impl Sheet {
    /// Reads the rules `selector, selector { name: value; … }` whose selectors are a class
    /// (`.name`) or an element's name; anything else (at-rules, other selectors) is skipped.
    pub(crate) fn parse(text: &str) -> Sheet {
        let text = without_comments(text);
        let mut rules = Vec::new();
        let mut rest = text.as_str();
        while let Some(open) = rest.find('{') {
            if rules.len() >= MAX_RULES {
                break;
            }
            let selectors = rest.get(..open).unwrap_or("");
            let after = rest.get(open + 1..).unwrap_or("");
            let Some(close) = after.find('}') else { break };
            let body = after.get(..close).unwrap_or("");
            rest = after.get(close + 1..).unwrap_or("");
            // An at-rule's block (`@media … { … { … } }`) is skipped with what it holds.
            if selectors.trim_start().starts_with('@') {
                if body.contains('{') {
                    // Past the inner rules' ends, to the at-rule's own.
                    let inner = body.matches('{').count();
                    for _ in 0..inner {
                        match rest.find('}') {
                            Some(n) => rest = rest.get(n + 1..).unwrap_or(""),
                            None => rest = "",
                        }
                    }
                }
                continue;
            }
            let decls = declarations(body);
            for sel in selectors.split(',').map(str::trim) {
                let simple = sel.strip_prefix('.').unwrap_or(sel);
                if !simple.is_empty() && simple.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') && rules.len() < MAX_RULES {
                    rules.push((sel.to_owned(), decls.clone()));
                }
            }
        }
        Sheet { rules }
    }

    /// An element's declarations, in the order they count: its presentation attributes, the
    /// sheet's element rules, its class rules (at most [`MAX_SHEET_DECLARATIONS`] from the sheet,
    /// the first rules'), its `style` attribute.
    pub(crate) fn declarations(&self, e: &Element) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = e.attrs.iter().filter(|(k, _)| PROPERTIES.contains(&k.as_str())).cloned().collect();
        let classes: Vec<&str> = e.attr("class").map(|c| c.split_ascii_whitespace().take(16).collect()).unwrap_or_default();
        let element_rules = self.rules.iter().filter(|(sel, _)| *sel == e.name);
        let class_rules = self.rules.iter().filter(|(sel, _)| sel.strip_prefix('.').is_some_and(|c| classes.contains(&c)));
        out.extend(element_rules.chain(class_rules).flat_map(|(_, decls)| decls.iter()).take(MAX_SHEET_DECLARATIONS).cloned());
        if let Some(style) = e.attr("style") {
            out.extend(declarations(style));
        }
        out
    }
}

/// `name: value; …`, names in lower case.
fn declarations(text: &str) -> Vec<(String, String)> {
    text.split(';')
        .filter_map(|d| d.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_owned()))
        .filter(|(k, v)| !k.is_empty() && !v.is_empty())
        .take(MAX_DECLARATIONS)
        .collect()
}

/// CSS without its `/* … */` comments.
fn without_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("/*") {
        out.push_str(rest.get(..at).unwrap_or(""));
        match rest.get(at + 2..).and_then(|r| r.find("*/").map(|n| (r, n))) {
            Some((r, n)) => rest = r.get(n + 2..).unwrap_or(""),
            None => return out,
        }
    }
    out.push_str(rest);
    out
}

/// A paint: `none`, `currentColor`, `url(#id)` (whatever follows it), or a colour; `None` when
/// it is none of them (the declaration is then left out). A reference outside the logo
/// (`url(https://…)`) is never followed: it paints nothing.
pub(crate) fn paint(v: &str) -> Option<Paint> {
    let v = v.trim();
    if v == "none" {
        return Some(Paint::None);
    }
    if v.eq_ignore_ascii_case("currentColor") {
        return Some(Paint::CurrentColor);
    }
    if let Some(inner) = v.strip_prefix("url(") {
        let end = inner.find(')')?;
        let target = inner.get(..end)?.trim().trim_matches(|c| c == '"' || c == '\'');
        return Some(match target.strip_prefix('#') {
            Some(id) => Paint::Url(id.to_owned()),
            None => Paint::None,
        });
    }
    color(v).map(Paint::Color)
}

/// A colour: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(…)`, `rgba(…)` (numbers or
/// percentages), `transparent`, or a common named colour.
pub(crate) fn color(v: &str) -> Option<Rgba> {
    let v = v.trim();
    if let Some(hex) = v.strip_prefix('#') {
        let digit = |i: usize| hex.get(i..=i).and_then(|d| u8::from_str_radix(d, 16).ok());
        let pair = |i: usize| hex.get(i..i + 2).and_then(|d| u8::from_str_radix(d, 16).ok());
        if !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        return match hex.len() {
            3 | 4 => {
                let [r, g, b] = [digit(0)?, digit(1)?, digit(2)?].map(|d| d * 17);
                let a = if hex.len() == 4 { f64::from(digit(3)? * 17) / 255.0 } else { 1.0 };
                Some(Rgba { a, ..Rgba::rgb8(r, g, b) })
            }
            6 | 8 => {
                let (r, g, b) = (pair(0)?, pair(2)?, pair(4)?);
                let a = if hex.len() == 8 { f64::from(pair(6)?) / 255.0 } else { 1.0 };
                Some(Rgba { a, ..Rgba::rgb8(r, g, b) })
            }
            _ => None,
        };
    }
    let lower = v.to_ascii_lowercase();
    if let Some(args) = lower.strip_prefix("rgba(").or_else(|| lower.strip_prefix("rgb(")) {
        let args = args.strip_suffix(')')?;
        let parts: Vec<&str> = args.split([',', ' ', '/']).map(str::trim).filter(|p| !p.is_empty()).collect();
        if !(3..=4).contains(&parts.len()) {
            return None;
        }
        let channel = |p: &str| -> Option<f64> {
            let n = match p.strip_suffix('%') {
                Some(pc) => pc.parse::<f64>().ok()? / 100.0,
                None => p.parse::<f64>().ok()? / 255.0,
            };
            n.is_finite().then_some(n.clamp(0.0, 1.0))
        };
        let a = match parts.get(3).copied() {
            Some(p) => fraction(p)?.clamp(0.0, 1.0),
            None => 1.0,
        };
        let [r, g, b] = [0usize, 1, 2].map(|i| parts.get(i).copied().and_then(channel));
        return Some(Rgba { r: r?, g: g?, b: b?, a });
    }
    if lower == "transparent" {
        return Some(Rgba { a: 0.0, ..Rgba::BLACK });
    }
    let (r, g, b) = match lower.as_str() {
        "black" => (0, 0, 0),
        "white" => (255, 255, 255),
        "red" => (255, 0, 0),
        "green" => (0, 128, 0),
        "lime" => (0, 255, 0),
        "blue" => (0, 0, 255),
        "yellow" => (255, 255, 0),
        "cyan" | "aqua" => (0, 255, 255),
        "magenta" | "fuchsia" => (255, 0, 255),
        "gray" | "grey" => (128, 128, 128),
        "silver" => (192, 192, 192),
        "maroon" => (128, 0, 0),
        "olive" => (128, 128, 0),
        "purple" => (128, 0, 128),
        "teal" => (0, 128, 128),
        "navy" => (0, 0, 128),
        "orange" => (255, 165, 0),
        "darkgray" | "darkgrey" => (169, 169, 169),
        "lightgray" | "lightgrey" => (211, 211, 211),
        "darkblue" => (0, 0, 139),
        "darkgreen" => (0, 100, 0),
        "darkred" => (139, 0, 0),
        "gold" => (255, 215, 0),
        "pink" => (255, 192, 203),
        "brown" => (165, 42, 42),
        "whitesmoke" => (245, 245, 245),
        _ => return None,
    };
    Some(Rgba::rgb8(r, g, b))
}

/// A number, or a percentage as a fraction (`50%` is 0.5).
pub(crate) fn fraction(v: &str) -> Option<f64> {
    let v = v.trim();
    let n = match v.strip_suffix('%') {
        Some(p) => p.trim().parse::<f64>().ok()? / 100.0,
        None => v.parse::<f64>().ok()?,
    };
    n.is_finite().then_some(n)
}

/// A length in user units: a number, with a unit (`px`, `pt`, `pc`, `mm`, `cm`, `in`, `em`,
/// `ex`), or a percentage of `reference`.
pub(crate) fn length(v: &str, reference: f64) -> Option<f64> {
    let v = v.trim();
    let (number, factor) = if let Some(p) = v.strip_suffix('%') {
        (p, reference / 100.0)
    } else {
        let units: [(&str, f64); 8] = [("px", 1.0), ("pt", 4.0 / 3.0), ("pc", 16.0), ("mm", 96.0 / 25.4), ("cm", 96.0 / 2.54), ("in", 96.0), ("em", 16.0), ("ex", 8.0)];
        units.iter().find_map(|(u, f)| v.strip_suffix(u).map(|n| (n, *f))).unwrap_or((v, 1.0))
    };
    let n = number.trim().parse::<f64>().ok()? * factor;
    n.is_finite().then_some(n)
}

/// The numbers of a list (separated by spaces or commas; `1-2` is two numbers, `.5.5` too), up
/// to the first thing that isn't one.
pub(crate) fn numbers(v: &str) -> Vec<f64> {
    let mut s = Numbers::new(v);
    let mut out = Vec::new();
    while out.len() < MAX_NUMBERS {
        match s.number() {
            Some(n) => out.push(n),
            None => break,
        }
    }
    out
}

/// A reader of SVG numbers, as path data and lists write them.
pub(crate) struct Numbers<'a> {
    b: &'a [u8],
    pub(crate) i: usize,
}

impl<'a> Numbers<'a> {
    pub(crate) fn new(s: &'a str) -> Numbers<'a> {
        Numbers { b: s.as_bytes(), i: 0 }
    }

    pub(crate) fn peek(&self) -> Option<u8> {
        self.b.get(self.i).copied()
    }

    pub(crate) fn bump(&mut self) {
        self.i += 1;
    }

    /// Past spaces and at most one comma (with spaces around it).
    pub(crate) fn separator(&mut self) {
        while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
            self.i += 1;
        }
        if self.peek() == Some(b',') {
            self.i += 1;
            while self.peek().is_some_and(|c| c.is_ascii_whitespace()) {
                self.i += 1;
            }
        }
    }

    pub(crate) fn at_end(&mut self) -> bool {
        self.separator();
        self.i >= self.b.len()
    }

    /// The next number, `None` (and nothing read) when there is none.
    pub(crate) fn number(&mut self) -> Option<f64> {
        self.separator();
        let start = self.i;
        let mut j = self.i;
        if matches!(self.b.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        let mut digits = 0;
        while self.b.get(j).is_some_and(u8::is_ascii_digit) {
            j += 1;
            digits += 1;
        }
        if self.b.get(j) == Some(&b'.') {
            j += 1;
            while self.b.get(j).is_some_and(u8::is_ascii_digit) {
                j += 1;
                digits += 1;
            }
        }
        if digits == 0 {
            return None;
        }
        if matches!(self.b.get(j), Some(b'e' | b'E')) {
            let mut k = j + 1;
            if matches!(self.b.get(k), Some(b'+' | b'-')) {
                k += 1;
            }
            if self.b.get(k).is_some_and(u8::is_ascii_digit) {
                while self.b.get(k).is_some_and(u8::is_ascii_digit) {
                    k += 1;
                }
                j = k;
            }
        }
        let text = std::str::from_utf8(self.b.get(start..j)?).ok()?;
        let n = text.parse::<f64>().ok()?;
        self.i = j;
        Some(n)
    }

    /// An arc's flag: `0` or `1`, alone (`a1 1 0 00 1 1` has two flags in `00`).
    pub(crate) fn flag(&mut self) -> Option<bool> {
        self.separator();
        let f = match self.peek()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.i += 1;
        Some(f)
    }
}

/// A `transform` list; `None` when it can't be read.
pub(crate) fn transform(v: &str) -> Option<Matrix> {
    let mut m = Matrix::IDENTITY;
    let mut rest = v.trim();
    let mut count = 0;
    while !rest.is_empty() {
        count += 1;
        if count > 64 {
            return None;
        }
        let open = rest.find('(')?;
        let name = rest.get(..open)?.trim().trim_start_matches(',').trim();
        let close = rest.find(')')?;
        let args = numbers(rest.get(open + 1..close)?);
        rest = rest.get(close + 1..)?.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == ',');
        let t = match (name, args.as_slice()) {
            ("matrix", [a, b, c, d, e, f]) => Matrix { a: *a, b: *b, c: *c, d: *d, e: *e, f: *f },
            ("translate", [x]) => Matrix::translate(*x, 0.0),
            ("translate", [x, y]) => Matrix::translate(*x, *y),
            ("scale", [s]) => Matrix::scale(*s, *s),
            ("scale", [x, y]) => Matrix::scale(*x, *y),
            ("rotate", [a]) => rotation(*a),
            ("rotate", [a, cx, cy]) => Matrix::translate(*cx, *cy).mul(&rotation(*a)).mul(&Matrix::translate(-cx, -cy)),
            ("skewX", [a]) => Matrix { c: a.to_radians().tan(), ..Matrix::IDENTITY },
            ("skewY", [a]) => Matrix { b: a.to_radians().tan(), ..Matrix::IDENTITY },
            _ => return None,
        };
        m = m.mul(&t);
    }
    [m.a, m.b, m.c, m.d, m.e, m.f].iter().all(|v| v.is_finite()).then_some(m)
}

fn rotation(degrees: f64) -> Matrix {
    let (sin, cos) = degrees.to_radians().sin_cos();
    Matrix { a: cos, b: sin, c: -sin, d: cos, e: 0.0, f: 0.0 }
}
