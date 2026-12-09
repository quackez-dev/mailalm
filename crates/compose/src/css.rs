//! The presentation a received message's HTML gives itself, as the reading pane's layout reads it
//! ([`crate::html_view`]): from inline `style` attributes and the classic HTML attributes
//! (`bgcolor`, `align`, `width`, `<font size>`…) only. No style sheet, no `@import`, no `url()`:
//! nothing here names anything to fetch, and what is not understood is ignored.
//!
//! - Colours: names, `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb()`, `rgba()`, `hsl()`,
//!   `hsla()`, `transparent`.
//! - Lengths: `px` (and bare numbers, as old HTML writes them), `pt`, `em`, `rem`, `%`, `in`,
//!   `cm`, `mm`; at most [`MAX_LENGTH`].
//! - Font sizes: lengths, percentages and keywords, kept between [`MIN_FONT`] and [`MAX_FONT`]
//!   points; a size under 3 pixels hides the text (the mails' spacer cells write `font-size:0`).
//! - The dark theme ([`dark_background`], [`dark_text`]): the lightness of the message's colours
//!   is inverted, hue and saturation kept, and text is made to keep a contrast of 4.5 to 1 with
//!   what is painted under it.

/// The text size a message gives no size, in points (the reading pane's plain text is as big).
pub(crate) const BASE_SIZE: f32 = 14.0;
/// The smallest text shown, in points.
pub(crate) const MIN_FONT: f32 = 8.0;
/// The largest text shown, in points.
pub(crate) const MAX_FONT: f32 = 48.0;
/// The longest length taken, in points.
pub(crate) const MAX_LENGTH: f32 = 10_000.0;
/// The widest padding, margin or border taken, in points.
const MAX_SPACING: f32 = 400.0;
/// The most declarations read in one `style` attribute.
const MAX_DECLARATIONS: usize = 64;
/// The contrast text keeps with its background in the dark theme (WCAG AA).
pub(crate) const MIN_CONTRAST: f32 = 4.5;
/// The lightness a white page takes in the dark theme (about the reading pane's own colour).
const DARK_FLOOR: f32 = 0.11;

/// A colour: red, green, blue and opacity (not premultiplied).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Rgba(pub [u8; 4]);

impl Rgba {
    pub(crate) const BLACK: Rgba = Rgba([0, 0, 0, 255]);
    pub(crate) const WHITE: Rgba = Rgba([255, 255, 255, 255]);

    pub(crate) const fn rgb(r: u8, g: u8, b: u8) -> Rgba {
        Rgba([r, g, b, 255])
    }

    fn channels(self) -> [u8; 3] {
        [self.0[0], self.0[1], self.0[2]]
    }
}

/// A horizontal alignment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum HAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// A cell's vertical alignment (HTML's default is the middle).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum VAlign {
    Top,
    #[default]
    Middle,
    Bottom,
}

/// A length: in points, or a percentage of the width it is in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Len {
    Px(f32),
    Pct(f32),
}

impl Len {
    /// In points, in a width of `of` (a percentage of an unknown width is 0).
    pub(crate) fn resolve(self, of: f32) -> f32 {
        match self {
            Len::Px(v) => v,
            Len::Pct(p) if of.is_finite() => of * p / 100.0,
            Len::Pct(_) => 0.0,
        }
    }
}

/// How an element is laid out, as its `display` says.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Display {
    /// As the element is by itself.
    #[default]
    Normal,
    Block,
    Inline,
    /// A box in the line of text (`inline-block`, `inline-table`, `table-cell`).
    InlineBlock,
}

/// A line height: a factor of the text size, or points.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum LineHeight {
    Factor(f32),
    Px(f32),
}

impl LineHeight {
    /// In points, for text of `size` points (kept between the size and 4 times it).
    pub(crate) fn px(self, size: f32) -> f32 {
        let v = match self {
            LineHeight::Factor(f) => f * size,
            LineHeight::Px(v) => v,
        };
        if v.is_finite() { v.clamp(size, size * 4.0) } else { size }
    }
}

/// One side of a border.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct Side {
    pub width: f32,
    pub color: Option<Rgba>,
    /// It has a style that draws it (`solid`, `dashed`… all drawn solid; not `none`).
    pub shown: bool,
}

impl Side {
    /// A solid side.
    pub(crate) fn solid(width: f32, color: Rgba) -> Side {
        Side { width, color: Some(color), shown: true }
    }

    /// Its width as drawn (0 when it is not).
    pub(crate) fn drawn(&self) -> f32 {
        if self.shown { self.width.clamp(0.0, MAX_SPACING) } else { 0.0 }
    }
}

/// What an element's text inherits: its look, and how its lines are aligned.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextStyle {
    pub color: Rgba,
    /// In points; 0 hides the text.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub mono: bool,
    /// Painted behind the text (an inline element's background).
    pub background: Option<Rgba>,
    pub line_height: Option<LineHeight>,
    /// The link it is part of (an index in the document's links).
    pub link: Option<u32>,
    /// The colour of links (`<body link>`); the browsers' blue without one.
    pub link_color: Option<Rgba>,
    pub align: HAlign,
    /// Old HTML's `align` (and `<center>`): it places blocks and tables too, not only text.
    pub legacy_align: Option<HAlign>,
    /// White space kept (`pre`).
    pub pre: bool,
    /// Not shown at all (`display:none`, `visibility:hidden`…).
    pub hidden: bool,
    /// List items have markers (`list-style:none` takes them away).
    pub markers: bool,
}

impl Default for TextStyle {
    fn default() -> Self {
        TextStyle {
            color: Rgba::BLACK,
            size: BASE_SIZE,
            bold: false,
            italic: false,
            underline: false,
            strike: false,
            mono: false,
            background: None,
            line_height: None,
            link: None,
            link_color: None,
            align: HAlign::Left,
            legacy_align: None,
            pre: false,
            hidden: false,
            markers: true,
        }
    }
}

/// An element's own box: what is painted around and behind it, and where it goes.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct BoxStyle {
    pub background: Option<Rgba>,
    /// Top, right, bottom, left.
    pub border: [Side; 4],
    pub radius: f32,
    /// Top, right, bottom, left, in points.
    pub padding: [f32; 4],
    /// The padding was given (a cell's then wins over its table's `cellpadding`).
    pub padding_set: bool,
    /// Top, right, bottom, left, in points.
    pub margin: [f32; 4],
    /// `margin-left` and `margin-right` are `auto`.
    pub auto: [bool; 2],
    pub width: Option<Len>,
    pub min_width: Option<Len>,
    pub max_width: Option<Len>,
    /// The least height, in points.
    pub height: Option<f32>,
    /// Where the box goes in a wider space (a table's `align`, old HTML's alignment).
    pub align: Option<HAlign>,
    pub valign: Option<VAlign>,
    pub display: Display,
    pub hidden: bool,
    /// `border-collapse: collapse` (a table's cells then touch).
    pub collapse: bool,
    /// `border-spacing`, in points.
    pub spacing: Option<f32>,
}

impl BoxStyle {
    /// The border and padding on each side (top, right, bottom, left).
    pub(crate) fn inset(&self) -> [f32; 4] {
        [0, 1, 2, 3].map(|i| self.border[i].drawn() + self.padding[i])
    }

    /// Whether it paints anything (a background or a border).
    pub(crate) fn painted(&self) -> bool {
        self.background.is_some() || self.border.iter().any(|s| s.drawn() > 0.0)
    }
}

/// A finite number.
fn number(s: &str) -> Option<f32> {
    s.trim().parse::<f32>().ok().filter(|n| n.is_finite())
}

/// The number old HTML writes at the start of an attribute (`"600"`, `"600px"`, `" 2 "`).
pub(crate) fn html_number(value: &str) -> Option<f32> {
    let v = value.trim();
    let end = v.find(|c: char| !(c.is_ascii_digit() || c == '.')).unwrap_or(v.len());
    v.get(..end).and_then(number).map(|n| n.min(MAX_LENGTH))
}

/// An HTML `width` or `height` attribute: points, or a percentage.
pub(crate) fn html_len(value: &str) -> Option<Len> {
    let v = value.trim();
    if let Some(p) = v.strip_suffix('%') {
        return html_number(p).map(|p| Len::Pct(p.min(100.0)));
    }
    html_number(v).map(Len::Px)
}

/// A CSS length (`em` of `em` points); `auto` and the rest: `None`.
pub(crate) fn parse_len(value: &str, em: f32) -> Option<Len> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(p) = v.strip_suffix('%') {
        return number(p).map(|p| Len::Pct(p.clamp(0.0, 1000.0)));
    }
    let units: [(&str, f32); 8] = [("px", 1.0), ("pt", 4.0 / 3.0), ("rem", BASE_SIZE), ("em", em), ("ex", em * 0.5), ("in", 96.0), ("cm", 37.8), ("mm", 3.78)];
    let (n, factor) = units.iter().find_map(|(unit, f)| v.strip_suffix(unit).map(|n| (n, *f))).unwrap_or((v.as_str(), 1.0));
    number(n).map(|n| Len::Px((n * factor).clamp(-MAX_LENGTH, MAX_LENGTH)))
}

/// A padding, margin or border width in points (a percentage counts as 0); between 0 and 400.
fn spacing(value: &str, em: f32) -> Option<f32> {
    match parse_len(value, em)? {
        Len::Px(v) => Some(v.clamp(0.0, MAX_SPACING)),
        Len::Pct(_) => Some(0.0),
    }
}

/// A font size kept between [`MIN_FONT`] and [`MAX_FONT`]; under 3 points, 0 (hidden text).
pub(crate) fn clamp_font(size: f32) -> f32 {
    if size >= 3.0 { size.clamp(MIN_FONT, MAX_FONT) } else { 0.0 }
}

/// A CSS `font-size` in an element whose parent's text is `parent` points.
pub(crate) fn font_size(value: &str, parent: f32) -> Option<f32> {
    let v = value.trim().to_ascii_lowercase();
    let size = match v.as_str() {
        "xx-small" => BASE_SIZE * 0.6,
        "x-small" => BASE_SIZE * 0.75,
        "small" => BASE_SIZE * 0.89,
        "medium" => BASE_SIZE,
        "large" => BASE_SIZE * 1.2,
        "x-large" => BASE_SIZE * 1.5,
        "xx-large" => BASE_SIZE * 2.0,
        "xxx-large" => BASE_SIZE * 3.0,
        "smaller" => parent / 1.2,
        "larger" => parent * 1.2,
        _ => match parse_len(&v, parent)? {
            Len::Px(px) => px,
            Len::Pct(p) => parent * p / 100.0,
        },
    };
    Some(clamp_font(size))
}

/// `<font size="…">`: 1 to 7, or relative to 3 (`+1`, `-2`).
pub(crate) fn font_element_size(value: &str) -> Option<f32> {
    let v = value.trim();
    let (sign, digits) = match v.strip_prefix('+') {
        Some(d) => (1, d),
        None => match v.strip_prefix('-') {
            Some(d) => (-1, d),
            None => (0, v),
        },
    };
    let n: i32 = digits.trim().parse().ok()?;
    // The step bounded first: `--2147483648` would overflow.
    let n = if sign == 0 { n } else { 3 + sign * n.clamp(-10, 10) };
    let factor = match n.clamp(1, 7) {
        1 => 10.0 / 16.0,
        2 => 13.0 / 16.0,
        3 => 1.0,
        4 => 18.0 / 16.0,
        5 => 1.5,
        6 => 2.0,
        _ => 3.0,
    };
    Some(clamp_font(BASE_SIZE * factor))
}

/// A `line-height`: `Some(None)` for `normal`.
fn line_height(value: &str, em: f32) -> Option<Option<LineHeight>> {
    let v = value.trim().to_ascii_lowercase();
    if v == "normal" {
        return Some(None);
    }
    if let Some(f) = number(&v) {
        return Some(Some(LineHeight::Factor(f.clamp(0.0, 10.0))));
    }
    Some(Some(match parse_len(&v, em)? {
        Len::Px(px) => LineHeight::Px(px),
        Len::Pct(p) => LineHeight::Factor((p / 100.0).clamp(0.0, 10.0)),
    }))
}

/// The words of a value, split on white space and commas outside parentheses
/// (`1px solid rgb(0, 0, 0)` is three).
fn tokens(value: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut depth = 0usize;
    let mut start: Option<usize> = None;
    for (i, c) in value.char_indices() {
        match c {
            '(' => {
                depth += 1;
                start.get_or_insert(i);
            }
            ')' => depth = depth.saturating_sub(1),
            c if depth == 0 && (c.is_whitespace() || c == ',') => {
                if let Some(s) = start.take() {
                    out.push(&value[s..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
        if out.len() >= 16 {
            return out;
        }
    }
    if let Some(s) = start {
        out.push(&value[s..]);
    }
    out
}

/// Four sides from one to four values (top, right, bottom, left), as CSS writes them.
fn four<T: Copy>(values: &[T]) -> Option<[T; 4]> {
    Some(match *values {
        [a] => [a, a, a, a],
        [a, b] => [a, b, a, b],
        [a, b, c] => [a, b, c, b],
        [a, b, c, d, ..] => [a, b, c, d],
        [] => return None,
    })
}

/// A colour as CSS or HTML writes it.
pub(crate) fn parse_color(value: &str) -> Option<Rgba> {
    let v = value.trim().to_ascii_lowercase();
    if let Some(hex) = v.strip_prefix('#') {
        return hex_color(hex);
    }
    let function = |prefix: &str| v.strip_prefix(prefix).and_then(|r| r.trim_start().strip_prefix('(')).and_then(|r| r.strip_suffix(')')).map(str::to_owned);
    if let Some(inner) = function("rgba").or_else(|| function("rgb")) {
        let parts: Vec<&str> = inner.split([',', ' ', '/']).filter(|p| !p.is_empty()).take(4).collect();
        let channel = |p: &str| match p.strip_suffix('%') {
            Some(pct) => number(pct).map(|n| (n * 2.55).clamp(0.0, 255.0).round() as u8),
            None => number(p).map(|n| n.clamp(0.0, 255.0).round() as u8),
        };
        let (r, g, b) = (channel(parts.first().copied()?)?, channel(parts.get(1).copied()?)?, channel(parts.get(2).copied()?)?);
        let a = parts.get(3).map_or(Some(255), |p| alpha(p))?;
        return Some(Rgba([r, g, b, a]));
    }
    if let Some(inner) = function("hsla").or_else(|| function("hsl")) {
        let parts: Vec<&str> = inner.split([',', ' ', '/']).filter(|p| !p.is_empty()).take(4).collect();
        let h = number(parts.first()?.trim_end_matches("deg"))?;
        let s = number(parts.get(1)?.trim_end_matches('%'))? / 100.0;
        let l = number(parts.get(2)?.trim_end_matches('%'))? / 100.0;
        let a = parts.get(3).map_or(Some(255), |p| alpha(p))?;
        let [r, g, b] = from_hsl((h / 360.0).rem_euclid(1.0), s.clamp(0.0, 1.0), l.clamp(0.0, 1.0));
        return Some(Rgba([r, g, b, a]));
    }
    named(&v)
}

/// An opacity: a number from 0 to 1 or a percentage, as 0 to 255.
fn alpha(p: &str) -> Option<u8> {
    let f = match p.strip_suffix('%') {
        Some(pct) => number(pct)? / 100.0,
        None => number(p)?,
    };
    Some((f.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// `#rgb`, `#rgba`, `#rrggbb` or `#rrggbbaa` without its `#`.
fn hex_color(hex: &str) -> Option<Rgba> {
    let digits: Vec<u8> = hex.chars().map(|c| c.to_digit(16).and_then(|d| u8::try_from(d).ok())).collect::<Option<Vec<u8>>>()?;
    Some(match digits.as_slice() {
        [r, g, b] => Rgba([r * 17, g * 17, b * 17, 255]),
        [r, g, b, a] => Rgba([r * 17, g * 17, b * 17, a * 17]),
        [r1, r2, g1, g2, b1, b2] => Rgba([r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2, 255]),
        [r1, r2, g1, g2, b1, b2, a1, a2] => Rgba([r1 * 16 + r2, g1 * 16 + g2, b1 * 16 + b2, a1 * 16 + a2]),
        _ => return None,
    })
}

/// An HTML colour attribute (`bgcolor`, `color`): as CSS, or six hex digits without their `#`
/// (as old mail writes them).
pub(crate) fn html_color(value: &str) -> Option<Rgba> {
    parse_color(value).or_else(|| {
        let v = value.trim();
        if v.len() == 6 { hex_color(v) } else { None }
    })
}

/// The colour names mail uses.
fn named(name: &str) -> Option<Rgba> {
    let rgb = match name {
        "transparent" => return Some(Rgba([0, 0, 0, 0])),
        "black" => [0, 0, 0],
        "white" => [255, 255, 255],
        "silver" => [192, 192, 192],
        "gray" | "grey" => [128, 128, 128],
        "darkgray" | "darkgrey" => [169, 169, 169],
        "dimgray" | "dimgrey" => [105, 105, 105],
        "lightgray" | "lightgrey" => [211, 211, 211],
        "gainsboro" => [220, 220, 220],
        "whitesmoke" => [245, 245, 245],
        "slategray" | "slategrey" => [112, 128, 144],
        "lightslategray" | "lightslategrey" => [119, 136, 153],
        "darkslategray" | "darkslategrey" => [47, 79, 79],
        "maroon" => [128, 0, 0],
        "darkred" => [139, 0, 0],
        "red" => [255, 0, 0],
        "crimson" => [220, 20, 60],
        "firebrick" => [178, 34, 34],
        "tomato" => [255, 99, 71],
        "coral" => [255, 127, 80],
        "salmon" => [250, 128, 114],
        "orangered" => [255, 69, 0],
        "orange" => [255, 165, 0],
        "darkorange" => [255, 140, 0],
        "gold" => [255, 215, 0],
        "yellow" => [255, 255, 0],
        "lightyellow" => [255, 255, 224],
        "khaki" => [240, 230, 140],
        "olive" => [128, 128, 0],
        "green" => [0, 128, 0],
        "darkgreen" => [0, 100, 0],
        "forestgreen" => [34, 139, 34],
        "seagreen" => [46, 139, 87],
        "lime" => [0, 255, 0],
        "lightgreen" => [144, 238, 144],
        "teal" => [0, 128, 128],
        "aqua" | "cyan" => [0, 255, 255],
        "turquoise" => [64, 224, 208],
        "navy" => [0, 0, 128],
        "darkblue" => [0, 0, 139],
        "midnightblue" => [25, 25, 112],
        "blue" => [0, 0, 255],
        "royalblue" => [65, 105, 225],
        "steelblue" => [70, 130, 180],
        "dodgerblue" => [30, 144, 255],
        "cornflowerblue" => [100, 149, 237],
        "skyblue" => [135, 206, 235],
        "lightblue" => [173, 216, 230],
        "aliceblue" => [240, 248, 255],
        "purple" => [128, 0, 128],
        "indigo" => [75, 0, 130],
        "violet" => [238, 130, 238],
        "orchid" => [218, 112, 214],
        "fuchsia" | "magenta" => [255, 0, 255],
        "pink" => [255, 192, 203],
        "brown" => [165, 42, 42],
        "chocolate" => [210, 105, 30],
        "tan" => [210, 180, 140],
        "wheat" => [245, 222, 179],
        "beige" => [245, 245, 220],
        "ivory" => [255, 255, 240],
        "linen" => [250, 240, 230],
        "snow" => [255, 250, 250],
        "lavender" => [230, 230, 250],
        "honeydew" => [240, 255, 240],
        "mintcream" => [245, 255, 250],
        "azure" => [240, 255, 255],
        "ghostwhite" => [248, 248, 255],
        "seashell" => [255, 245, 238],
        "oldlace" => [253, 245, 230],
        "floralwhite" => [255, 250, 240],
        _ => return None,
    };
    Some(Rgba([rgb[0], rgb[1], rgb[2], 255]))
}

/// The declarations of a `style` attribute (at most 64): property in lower case, value trimmed,
/// without `!important`.
pub(crate) fn declarations(style: &str) -> impl Iterator<Item = (String, String)> + '_ {
    style.split(';').take(MAX_DECLARATIONS).filter_map(|decl| {
        let (key, value) = decl.split_once(':')?;
        let mut value = value.trim();
        if let Some(i) = value.to_ascii_lowercase().find("!important") {
            value = value.get(..i).unwrap_or(value).trim();
        }
        Some((key.trim().to_ascii_lowercase(), value.to_owned()))
    })
}

/// A border side from a `border` shorthand (`1px solid #ccc`): CSS draws none without a style.
fn border_side(value: &str, em: f32) -> Side {
    let mut side = Side::default();
    for t in tokens(value) {
        let t = t.to_ascii_lowercase();
        match t.as_str() {
            "none" | "hidden" => side.shown = false,
            "solid" | "dashed" | "dotted" | "double" | "groove" | "ridge" | "inset" | "outset" => side.shown = true,
            "thin" => side.width = 1.0,
            "medium" => side.width = 3.0,
            "thick" => side.width = 5.0,
            _ => {
                if let Some(w) = spacing(&t, em) {
                    side.width = w;
                } else if let Some(c) = parse_color(&t) {
                    side.color = Some(c);
                }
            }
        }
    }
    if side.shown && side.width == 0.0 && !value.split_whitespace().any(|t| spacing(t, em).is_some()) {
        // A style without a width: CSS's `medium`.
        side.width = 3.0;
    }
    side
}

/// The sides a `border-…` property names: `top`, `right`, `bottom`, `left`, or all.
fn sides_of(key: &str) -> &'static [usize] {
    if key.contains("top") {
        &[0]
    } else if key.contains("right") {
        &[1]
    } else if key.contains("bottom") {
        &[2]
    } else if key.contains("left") {
        &[3]
    } else {
        &[0, 1, 2, 3]
    }
}

/// What a `font-family` list says: whether it is a monospace font.
fn is_mono(family: &str) -> bool {
    let f = family.to_ascii_lowercase();
    ["monospace", "courier", "consolas", "menlo", "monaco", "lucida console"].iter().any(|m| f.contains(m))
}

/// A `text-align` value: the alignment, and whether it also places blocks (`-webkit-center`).
fn text_align(value: &str) -> Option<(HAlign, bool)> {
    Some(match value.trim().to_ascii_lowercase().as_str() {
        "left" | "start" | "justify" => (HAlign::Left, false),
        "center" => (HAlign::Center, false),
        "right" | "end" => (HAlign::Right, false),
        "-webkit-center" | "-moz-center" => (HAlign::Center, true),
        "-webkit-right" | "-moz-right" => (HAlign::Right, true),
        "-webkit-left" | "-moz-left" => (HAlign::Left, true),
        _ => return None,
    })
}

/// An HTML `align` attribute.
pub(crate) fn html_align(value: &str) -> Option<HAlign> {
    match value.trim().to_ascii_lowercase().as_str() {
        "left" | "justify" => Some(HAlign::Left),
        "center" | "middle" => Some(HAlign::Center),
        "right" => Some(HAlign::Right),
        _ => None,
    }
}

/// An HTML `valign` attribute or a CSS `vertical-align`.
pub(crate) fn valign(value: &str) -> Option<VAlign> {
    match value.trim().to_ascii_lowercase().as_str() {
        "top" | "baseline" | "text-top" => Some(VAlign::Top),
        "middle" | "center" => Some(VAlign::Middle),
        "bottom" | "text-bottom" => Some(VAlign::Bottom),
        _ => None,
    }
}

/// The `font` shorthand: style, weight, size (and line height), family.
fn font_shorthand(value: &str, text: &mut TextStyle, parent: f32) {
    let mut bold = false;
    let mut italic = false;
    let mut sized = false;
    for t in tokens(value) {
        let t = t.to_ascii_lowercase();
        if sized {
            if is_mono(&t) {
                text.mono = true;
            }
            continue;
        }
        match t.as_str() {
            "italic" | "oblique" => italic = true,
            "bold" | "bolder" | "600" | "700" | "800" | "900" => bold = true,
            "normal" | "lighter" | "100" | "200" | "300" | "400" | "500" | "small-caps" => {}
            _ => {
                let (size, lh) = match t.split_once('/') {
                    Some((s, l)) => (s, Some(l)),
                    None => (t.as_str(), None),
                };
                if let Some(s) = font_size(size, parent) {
                    text.size = s;
                    sized = true;
                    if let Some(l) = lh.and_then(|l| line_height(l, s.max(1.0))) {
                        text.line_height = l;
                    }
                }
            }
        }
    }
    if sized {
        text.bold = bold;
        text.italic = italic;
    }
}

/// An inline `style` attribute applied over what the element inherits (`text`, whose size is
/// its parent's, `parent` points) and its own box. Unknown properties and values are ignored;
/// `url()` is never read.
pub(crate) fn apply_style(style: &str, text: &mut TextStyle, bx: &mut BoxStyle, parent: f32) {
    let decls: Vec<(String, String)> = declarations(style).collect();
    // The font size first: lengths in `em` are the element's own.
    for (key, value) in &decls {
        match key.as_str() {
            "font-size" => {
                if let Some(s) = font_size(value, parent) {
                    text.size = s;
                }
            }
            "font" => font_shorthand(value, text, parent),
            _ => {}
        }
    }
    let em = if text.size > 0.0 { text.size } else { parent.max(1.0) };
    let mut max_height_zero = false;
    let mut overflow_hidden = false;
    for (key, value) in &decls {
        let lower = value.to_ascii_lowercase();
        let v = lower.as_str();
        match key.as_str() {
            "color" => {
                if let Some(c) = parse_color(v) {
                    text.color = c;
                }
            }
            "background-color" | "background" => {
                // The first colour of the value; pictures (`url(…)`) are never fetched.
                if let Some(c) = tokens(v).into_iter().filter(|t| !t.starts_with("url(")).find_map(parse_color) {
                    bx.background = (c.0[3] > 0).then_some(c);
                }
            }
            "font-weight" => text.bold = matches!(v, "bold" | "bolder") || number(v).is_some_and(|w| w >= 600.0),
            "font-style" => text.italic = matches!(v, "italic" | "oblique"),
            "font-family" => text.mono = is_mono(v),
            "text-decoration" | "text-decoration-line" => {
                if v.contains("none") {
                    text.underline = false;
                    text.strike = false;
                }
                if v.contains("underline") {
                    text.underline = true;
                }
                if v.contains("line-through") {
                    text.strike = true;
                }
            }
            "line-height" => {
                if let Some(l) = line_height(v, em) {
                    text.line_height = l;
                }
            }
            "text-align" => {
                if let Some((a, blocks)) = text_align(v) {
                    text.align = a;
                    text.legacy_align = if blocks { Some(a) } else { None };
                }
            }
            "vertical-align" => {
                if let Some(a) = valign(v) {
                    bx.valign = Some(a);
                }
            }
            "white-space" => text.pre = v.starts_with("pre"),
            "display" => match v {
                "none" => bx.hidden = true,
                "block" | "flex" | "grid" | "list-item" | "table" | "table-row" | "table-row-group" => bx.display = Display::Block,
                "inline" => bx.display = Display::Inline,
                "inline-block" | "inline-table" | "inline-flex" | "table-cell" => bx.display = Display::InlineBlock,
                _ => {}
            },
            "visibility" => {
                if matches!(v, "hidden" | "collapse") {
                    bx.hidden = true;
                }
            }
            "max-height" => max_height_zero = matches!(parse_len(v, em), Some(Len::Px(h)) if h <= 0.0),
            "overflow" | "overflow-y" => overflow_hidden = v == "hidden",
            "width" => bx.width = parse_len(v, em).map(non_negative),
            "min-width" => bx.min_width = parse_len(v, em).map(non_negative),
            "max-width" => bx.max_width = parse_len(v, em).map(non_negative),
            "height" | "min-height" => {
                if let Some(Len::Px(h)) = parse_len(v, em) {
                    bx.height = Some(h.clamp(0.0, MAX_LENGTH));
                }
            }
            "padding" => {
                let values: Vec<f32> = tokens(v).into_iter().map_while(|t| spacing(t, em)).collect();
                if let Some(p) = four(&values) {
                    bx.padding = p;
                    bx.padding_set = true;
                }
            }
            "padding-top" | "padding-right" | "padding-bottom" | "padding-left" => {
                if let (Some(p), [i]) = (spacing(v, em), sides_of(key)) {
                    bx.padding[*i] = p;
                    bx.padding_set = true;
                }
            }
            "margin" => {
                let values: Vec<Option<f32>> = tokens(v).into_iter().map(|t| if t == "auto" { Some(None) } else { spacing(t, em).map(Some) }).map_while(|m| m).collect();
                if let Some(m) = four(&values) {
                    bx.margin = m.map(|s| s.unwrap_or(0.0));
                    bx.auto = [m[3].is_none(), m[1].is_none()];
                }
            }
            "margin-top" | "margin-right" | "margin-bottom" | "margin-left" => {
                if let [i] = sides_of(key) {
                    let auto = v == "auto";
                    if let Some(m) = if auto { Some(0.0) } else { spacing(v, em) } {
                        bx.margin[*i] = m;
                        match *i {
                            3 => bx.auto[0] = auto,
                            1 => bx.auto[1] = auto,
                            _ => {}
                        }
                    }
                }
            }
            "border" | "border-top" | "border-right" | "border-bottom" | "border-left" => {
                let side = border_side(v, em);
                for &i in sides_of(key) {
                    bx.border[i] = side;
                }
            }
            "border-width" | "border-top-width" | "border-right-width" | "border-bottom-width" | "border-left-width" => {
                let values: Vec<f32> = tokens(v)
                    .into_iter()
                    .map_while(|t| match t {
                        "thin" => Some(1.0),
                        "medium" => Some(3.0),
                        "thick" => Some(5.0),
                        t => spacing(t, em),
                    })
                    .collect();
                set_sides(key, &values, &mut bx.border, |s, w| s.width = w);
            }
            "border-color" | "border-top-color" | "border-right-color" | "border-bottom-color" | "border-left-color" => {
                let values: Vec<Rgba> = tokens(v).into_iter().map_while(parse_color).collect();
                set_sides(key, &values, &mut bx.border, |s, c| s.color = Some(c));
            }
            "border-style" | "border-top-style" | "border-right-style" | "border-bottom-style" | "border-left-style" => {
                let values: Vec<bool> = tokens(v).into_iter().map(|t| !matches!(t, "none" | "hidden")).collect();
                set_sides(key, &values, &mut bx.border, |s, shown| {
                    s.shown = shown;
                    if shown && s.width == 0.0 {
                        s.width = 3.0;
                    }
                });
            }
            "border-radius" => {
                if let Some(r) = tokens(v).first().and_then(|t| spacing(t, em)) {
                    bx.radius = r.min(100.0);
                }
            }
            "border-collapse" => bx.collapse = v == "collapse",
            "border-spacing" => bx.spacing = tokens(v).first().and_then(|t| spacing(t, em)),
            "list-style" | "list-style-type" => {
                if v.split_whitespace().any(|t| t == "none") {
                    text.markers = false;
                }
            }
            _ => {}
        }
    }
    if max_height_zero && overflow_hidden {
        bx.hidden = true;
    }
    // A border without a colour takes the text's.
    for side in &mut bx.border {
        if side.color.is_none() {
            side.color = Some(text.color);
        }
    }
}

/// A width that is not negative.
fn non_negative(len: Len) -> Len {
    match len {
        Len::Px(v) => Len::Px(v.max(0.0)),
        Len::Pct(p) => Len::Pct(p.max(0.0)),
    }
}

/// `values` set on the sides a `border-…-width/color/style` property names (one to four values
/// for all of them).
fn set_sides<T: Copy>(key: &str, values: &[T], border: &mut [Side; 4], mut set: impl FnMut(&mut Side, T)) {
    match sides_of(key) {
        [i] => {
            if let (Some(side), Some(v)) = (border.get_mut(*i), values.first()) {
                set(side, *v);
            }
        }
        _ => {
            if let Some(all) = four(values) {
                for (side, v) in border.iter_mut().zip(all) {
                    set(side, v);
                }
            }
        }
    }
}

/// Hue (0 to 1), saturation and lightness of a colour.
pub(crate) fn to_hsl([r, g, b]: [u8; 3]) -> (f32, f32, f32) {
    let (r, g, b) = (f32::from(r) / 255.0, f32::from(g) / 255.0, f32::from(b) / 255.0);
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d < 1e-6 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        (g - b) / d + if g < b { 6.0 } else { 0.0 }
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    (h / 6.0, s, l)
}

/// A colour from its hue (0 to 1), saturation and lightness.
pub(crate) fn from_hsl(h: f32, s: f32, l: f32) -> [u8; 3] {
    let byte = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    if s <= 0.0 {
        let v = byte(l);
        return [v, v, v];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [byte(channel(h + 1.0 / 3.0)), byte(channel(h)), byte(channel(h - 1.0 / 3.0))]
}

/// The relative luminance of a colour (WCAG 2).
fn luminance(rgb: [u8; 3]) -> f32 {
    let lin = |c: u8| {
        let c = f32::from(c) / 255.0;
        if c <= 0.039_28 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(rgb[0]) + 0.7152 * lin(rgb[1]) + 0.0722 * lin(rgb[2])
}

/// The contrast of two colours (WCAG 2: from 1 to 21).
pub(crate) fn contrast(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a.channels()), luminance(b.channels()));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// A background (or a border) in the dark theme: its lightness inverted, from the pane's dark
/// (for white) to white (for black); hue, saturation and opacity kept.
pub(crate) fn dark_background(c: Rgba) -> Rgba {
    let (h, s, l) = to_hsl(c.channels());
    let [r, g, b] = from_hsl(h, s, DARK_FLOOR + (1.0 - l) * (1.0 - DARK_FLOOR));
    Rgba([r, g, b, c.0[3]])
}

/// Text in the dark theme, on `under` (as painted): its lightness inverted, hue and saturation
/// kept, then made lighter or darker until it has a contrast of at least 4.5 to 1 with `under`.
pub(crate) fn dark_text(c: Rgba, under: Rgba) -> Rgba {
    let (h, s, l) = to_hsl(c.channels());
    let mut l = 1.0 - l;
    let bg = Rgba([under.0[0], under.0[1], under.0[2], 255]);
    let up = contrast(Rgba::WHITE, bg) >= contrast(Rgba::BLACK, bg);
    let shade = |l: f32| {
        let [r, g, b] = from_hsl(h, s, l);
        Rgba([r, g, b, c.0[3]])
    };
    let mut shown = shade(l);
    // 40 steps cover the whole lightness: at its end, white or black, the contrast is reached.
    for _ in 0..40 {
        if contrast(shown, bg) >= MIN_CONTRAST {
            break;
        }
        l = if up { (l + 0.025).min(1.0) } else { (l - 0.025).max(0.0) };
        shown = shade(l);
    }
    shown
}
