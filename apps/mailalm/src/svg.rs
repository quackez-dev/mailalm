//! A small, safe SVG reader and rasterizer, for the logos sender domains publish with BIMI (SVG
//! Tiny PS): MailALM has no SVG library, and adds none.
//!
//! What is read: the root `svg` with its `viewBox` and `preserveAspectRatio`; `g` (and `a`,
//! nested `svg`, `switch` as groups); `path` with every command (arcs included); `rect`,
//! `circle`, `ellipse`, `line`, `polyline`, `polygon`; `transform` (`matrix`, `translate`,
//! `scale`, `rotate`, `skewX`, `skewY`); fill and stroke as colours, `currentColor`, or linear and
//! radial gradients (`url(#id)`, their stops, units, transform, spread); `fill-rule`, the
//! opacities, `stroke-width` and `stroke-linecap`; presentation attributes, the `style` attribute
//! and the class and element rules of a `<style>` sheet.
//!
//! What is not: text, pictures, `use`, clipping paths, masks, patterns, markers, filters, dashes,
//! scripts, animations, links, external references, entities beyond XML's five and character
//! references (nothing is expanded, no DTD is read); a radial gradient's focal point (the centre
//! is used); joins are drawn round whatever `stroke-linejoin` says; a group's opacity is applied
//! to each shape in it. An unknown element is skipped with all it holds. Nothing is ever fetched:
//! the reader has no network and no file access.
//!
//! Caps hold against hostile input: the size of the text, the elements, their depth, the
//! attributes, the path commands of the whole logo, the shapes drawn, the declarations a style
//! sheet gives one element, and the work of drawing the whole logo (the points its outlines and
//! strokes are made of, the edges filled and their crossings with the sub-scanlines, a stroke at
//! most twice the picture's side wide: `raster.rs`); the picture drawn is at most [`MAX_SIDE`]
//! pixels on a side. Past a cap, the logo is refused (or, for path commands, the rest of the path
//! is not read, as SVG does on an error in a path), never drawn slowly.

mod path;
mod raster;
mod style;
mod xml;

#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use path::Seg;
use style::{Matrix, Paint, Rgba, Style};
use xml::Element;

/// The largest SVG read (BIMI caps a logo at 32 KB).
pub const MAX_INPUT: usize = 64 << 10;
/// The largest picture drawn, in pixels on a side.
pub const MAX_SIDE: u32 = 256;
/// The most path commands read in the whole logo (shapes count as theirs).
const MAX_PATH_COMMANDS: usize = 10_000;
/// The most shapes drawn.
const MAX_ITEMS: usize = 2_000;
/// The longest `href` chain followed from one gradient to another.
const MAX_HREF: usize = 8;

/// How a shape's inside is found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FillRule {
    NonZero,
    EvenOdd,
}

/// How the ends of an open stroke are drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Cap {
    Butt,
    Round,
    Square,
}

/// How a gradient goes on past its ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Spread {
    Pad,
    Reflect,
    Repeat,
}

/// A gradient's geometry, in its own units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Shape {
    Linear { x1: f64, y1: f64, x2: f64, y2: f64 },
    Radial { cx: f64, cy: f64, r: f64 },
}

/// A gradient, resolved (its `href` chain followed).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Gradient {
    pub(crate) shape: Shape,
    /// `gradientUnits="objectBoundingBox"` (the default): the geometry is in fractions of the
    /// shape's box.
    pub(crate) bbox_units: bool,
    pub(crate) transform: Matrix,
    pub(crate) spread: Spread,
    /// Offsets from 0 to 1, in order, each with its colour (its `stop-opacity` in the alpha).
    pub(crate) stops: Vec<(f64, Rgba)>,
}

/// What paints a shape's inside or its stroke.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Fill {
    Solid(Rgba),
    /// A gradient, and the opacity it is painted with.
    Gradient(Arc<Gradient>, f64),
}

/// A stroke: its paint, width (in the shape's units) and ends.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Stroke {
    pub(crate) fill: Fill,
    pub(crate) width: f64,
    pub(crate) cap: Cap,
}

/// One shape to draw: its outline in its own units, the matrix to the logo's units, its box in
/// its own units (for gradients in box units), and how it is painted.
#[derive(Clone, Debug)]
pub(crate) struct Item {
    pub(crate) path: Vec<Seg>,
    pub(crate) ctm: Matrix,
    pub(crate) bbox: Option<[f64; 4]>,
    pub(crate) fill: Option<Fill>,
    pub(crate) fill_rule: FillRule,
    pub(crate) stroke: Option<Stroke>,
}

/// Where the `viewBox` goes in the picture (`preserveAspectRatio`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Align {
    /// `none`: stretched to the picture.
    pub(crate) stretch: bool,
    /// 0, 0.5 or 1: min, mid or max, on each axis.
    pub(crate) x: f64,
    pub(crate) y: f64,
    /// `slice` rather than `meet`.
    pub(crate) slice: bool,
}

/// A logo read: what it draws, and where.
#[derive(Clone, Debug)]
pub struct Logo {
    /// `viewBox`: min x, min y, width, height (both above 0).
    pub(crate) view_box: [f64; 4],
    pub(crate) align: Align,
    pub(crate) items: Vec<Item>,
}

/// What the walk through the document shares.
struct Walk<'a> {
    sheet: style::Sheet,
    /// Elements by `id` (gradients are looked up there).
    ids: HashMap<&'a str, &'a Element>,
    gradients: HashMap<String, Option<Arc<Gradient>>>,
    view_box: [f64; 4],
    budget: usize,
    items: Vec<Item>,
}

/// Reads a logo. Refused: not UTF-8, larger than [`MAX_INPUT`], not an `svg` document, beyond a
/// cap, malformed, without a size, or drawing nothing.
pub fn parse(bytes: &[u8]) -> Result<Logo, &'static str> {
    if bytes.len() > MAX_INPUT {
        return Err("the SVG is too large");
    }
    let text = std::str::from_utf8(bytes).map_err(|_| "the SVG is not UTF-8")?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let root = xml::parse(text)?;
    if root.name != "svg" {
        return Err("not an SVG document");
    }
    let view_box = view_box_of(&root).ok_or("the SVG has no size")?;
    let align = align_of(root.attr("preserveAspectRatio").unwrap_or(""));
    let mut ids: HashMap<&str, &Element> = HashMap::new();
    let mut sheet_text = String::new();
    collect(&root, &mut ids, &mut sheet_text);
    let mut walk = Walk { sheet: style::Sheet::parse(&sheet_text), ids, gradients: HashMap::new(), view_box, budget: MAX_PATH_COMMANDS, items: Vec::new() };
    let root_style = walk.style_of(&root, &Style::default()).unwrap_or_default();
    walk.children(&root, &Matrix::IDENTITY, &root_style);
    if walk.items.is_empty() {
        return Err("the SVG draws nothing MailALM can show");
    }
    Ok(Logo { view_box, align, items: walk.items })
}

/// Draws a logo on a square of `side` pixels (at most [`MAX_SIDE`]): its pixels, RGBA with
/// straight alpha, row by row; transparent where it draws nothing. `None`: drawing it would take
/// more work than a logo may, and it is refused.
pub fn render(logo: &Logo, side: u32) -> Option<Vec<u8>> {
    raster::render(logo, side.clamp(1, MAX_SIDE))
}

/// The `viewBox`, else `0 0 width height`; `None` without a usable one.
fn view_box_of(root: &Element) -> Option<[f64; 4]> {
    if let Some(v) = root.attr("viewBox") {
        let n = style::numbers(v);
        if let [x, y, w, h] = n[..]
            && [x, y, w, h].iter().all(|v| v.is_finite())
            && w > 0.0
            && h > 0.0
        {
            return Some([x, y, w, h]);
        }
        return None;
    }
    let w = root.attr("width").and_then(|v| style::length(v, 0.0))?;
    let h = root.attr("height").and_then(|v| style::length(v, 0.0))?;
    (w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0).then_some([0.0, 0.0, w, h])
}

/// `preserveAspectRatio`: `none`, or `x(Min|Mid|Max)Y(Min|Mid|Max)` and `meet` or `slice`;
/// `xMidYMid meet` by default.
fn align_of(v: &str) -> Align {
    let mut words = v.split_whitespace();
    let first = words.next().unwrap_or("xMidYMid");
    let first = if first == "defer" { words.next().unwrap_or("xMidYMid") } else { first };
    let slice = words.next() == Some("slice");
    if first == "none" {
        return Align { stretch: true, x: 0.5, y: 0.5, slice: false };
    }
    let at = |s: &str| match s {
        "Min" => Some(0.0),
        "Mid" => Some(0.5),
        "Max" => Some(1.0),
        _ => None,
    };
    let (x, y) = match (first.get(1..4).and_then(at), first.get(5..8).and_then(at)) {
        (Some(x), Some(y)) if first.len() == 8 && first.starts_with('x') && first.get(4..5) == Some("Y") => (x, y),
        _ => (0.5, 0.5),
    };
    Align { stretch: false, x, y, slice }
}

/// Every element with an `id` (the first of each id), and the text of every `<style>`.
fn collect<'a>(e: &'a Element, ids: &mut HashMap<&'a str, &'a Element>, sheet: &mut String) {
    if let Some(id) = e.attr("id") {
        ids.entry(id).or_insert(e);
    }
    if e.name == "style" {
        sheet.push_str(&e.text);
        sheet.push('\n');
    }
    for c in &e.children {
        collect(c, ids, sheet);
    }
}

impl<'a> Walk<'a> {
    /// An element's style, from its parent's; `None` when it is not displayed (`display:none`).
    fn style_of(&self, e: &Element, parent: &Style) -> Option<Style> {
        let declarations = self.sheet.declarations(e);
        style::computed(parent, &declarations)
    }

    /// Draws the children of a group.
    fn children(&mut self, e: &'a Element, ctm: &Matrix, parent: &Style) {
        if e.name == "switch" {
            // The first child that can be drawn, alone.
            if let Some(c) = e.children.iter().find(|c| is_drawn(&c.name)) {
                self.element(c, ctm, parent);
            }
            return;
        }
        for c in &e.children {
            if self.items.len() >= MAX_ITEMS {
                return;
            }
            self.element(c, ctm, parent);
        }
    }

    fn element(&mut self, e: &'a Element, ctm: &Matrix, parent: &Style) {
        if !is_drawn(&e.name) {
            return;
        }
        let Some(style) = self.style_of(e, parent) else { return };
        let mut ctm = *ctm;
        if let Some(t) = e.attr("transform") {
            ctm = ctm.mul(&style::transform(t).unwrap_or(Matrix::IDENTITY));
        }
        match e.name.as_str() {
            "g" | "a" | "switch" => self.children(e, &ctm, &style),
            "svg" => {
                // A nested `svg`: its children at its `x` and `y` (its own viewBox is not used).
                let x = e.attr("x").and_then(|v| style::length(v, self.view_box[2])).unwrap_or(0.0);
                let y = e.attr("y").and_then(|v| style::length(v, self.view_box[3])).unwrap_or(0.0);
                let ctm = ctm.mul(&Matrix::translate(x, y));
                self.children(e, &ctm, &style);
            }
            _ => self.shape(e, ctm, &style),
        }
    }

    /// A shape element: its outline, painted as its style says.
    fn shape(&mut self, e: &Element, ctm: Matrix, style: &Style) {
        if !style.visible {
            return;
        }
        let path = path::of_element(e, self.view_box, &mut self.budget);
        if path.is_empty() {
            return;
        }
        let bbox = path::bbox(&path);
        let fill = self.fill_of(&style.fill, style.fill_opacity * style.opacity, style);
        let stroke = if style.stroke_width > 0.0 {
            self.fill_of(&style.stroke, style.stroke_opacity * style.opacity, style).map(|fill| Stroke { fill, width: style.stroke_width, cap: style.cap })
        } else {
            None
        };
        if fill.is_none() && stroke.is_none() {
            return;
        }
        self.items.push(Item { path, ctm, bbox, fill, fill_rule: style.fill_rule, stroke });
    }

    /// What a paint is, with this opacity: `None` for `none`, a missing gradient, or nothing
    /// visible.
    fn fill_of(&mut self, paint: &Paint, opacity: f64, style: &Style) -> Option<Fill> {
        let opacity = opacity.clamp(0.0, 1.0);
        if opacity <= 0.0 {
            return None;
        }
        match paint {
            Paint::None => None,
            Paint::Color(c) => Some(Fill::Solid(Rgba { a: c.a * opacity, ..*c })),
            Paint::CurrentColor => Some(Fill::Solid(Rgba { a: style.color.a * opacity, ..style.color })),
            Paint::Url(id) => {
                let g = self.gradient(id)?;
                match g.stops.as_slice() {
                    [] => return None,
                    [(_, only)] => return Some(Fill::Solid(Rgba { a: only.a * opacity, ..*only })),
                    _ => {}
                }
                Some(Fill::Gradient(g, opacity))
            }
        }
    }

    /// The gradient with this id, resolved once.
    fn gradient(&mut self, id: &str) -> Option<Arc<Gradient>> {
        if let Some(g) = self.gradients.get(id) {
            return g.clone();
        }
        let g = self.resolve_gradient(id).map(Arc::new);
        self.gradients.insert(id.to_owned(), g.clone());
        g
    }

    /// A gradient: its attributes and stops from itself, else from the gradients its `href`
    /// names, in turn (at most [`MAX_HREF`]).
    fn resolve_gradient(&self, id: &str) -> Option<Gradient> {
        let first = *self.ids.get(id)?;
        let linear = match first.name.as_str() {
            "linearGradient" => true,
            "radialGradient" => false,
            _ => return None,
        };
        let mut chain: Vec<&Element> = vec![first];
        let mut next = first.attr("href");
        while let Some(h) = next {
            if chain.len() > MAX_HREF {
                break;
            }
            let Some(e) = h.strip_prefix('#').and_then(|i| self.ids.get(i)).copied() else { break };
            if !matches!(e.name.as_str(), "linearGradient" | "radialGradient") || chain.iter().any(|c| std::ptr::eq(*c, e)) {
                break;
            }
            chain.push(e);
            next = e.attr("href");
        }
        let attr = |name: &str| chain.iter().find_map(|e| e.attr(name));
        let bbox_units = attr("gradientUnits") != Some("userSpaceOnUse");
        let [_, _, vw, vh] = self.view_box;
        let diagonal = (vw * vw + vh * vh).sqrt() / std::f64::consts::SQRT_2;
        // A coordinate: a fraction (box units) or a length (user units), or its default.
        let coord = |name: &str, reference: f64, default: f64| -> f64 {
            match attr(name) {
                Some(v) if bbox_units => style::fraction(v).unwrap_or(default),
                Some(v) => style::length(v, reference).unwrap_or(default * reference),
                None if bbox_units => default,
                None => default * reference,
            }
        };
        let shape = if linear {
            Shape::Linear { x1: coord("x1", vw, 0.0), y1: coord("y1", vh, 0.0), x2: coord("x2", vw, 1.0), y2: coord("y2", vh, 0.0) }
        } else {
            Shape::Radial { cx: coord("cx", vw, 0.5), cy: coord("cy", vh, 0.5), r: coord("r", diagonal, 0.5) }
        };
        let transform = attr("gradientTransform").and_then(style::transform).unwrap_or(Matrix::IDENTITY);
        let spread = match attr("spreadMethod") {
            Some("reflect") => Spread::Reflect,
            Some("repeat") => Spread::Repeat,
            _ => Spread::Pad,
        };
        let stops_of = chain.iter().find(|e| e.children.iter().any(|c| c.name == "stop"))?;
        let mut stops: Vec<(f64, Rgba)> = Vec::new();
        for s in stops_of.children.iter().filter(|c| c.name == "stop").take(64) {
            let offset = s.attr("offset").and_then(style::fraction).unwrap_or(0.0).clamp(0.0, 1.0);
            let offset = stops.last().map_or(offset, |(last, _)| offset.max(*last));
            stops.push((offset, style::stop_color(&self.sheet.declarations(s))));
        }
        Some(Gradient { shape, bbox_units, transform, spread, stops })
    }
}

/// Whether an element is drawn (with what it holds): groups and shapes. Everything else is
/// skipped with all it holds: definitions, gradients (read where they are used), style sheets,
/// text, pictures, `use`, clipping paths, masks, patterns, markers, symbols, filters, scripts,
/// foreign objects, metadata, and any unknown element.
fn is_drawn(name: &str) -> bool {
    matches!(name, "g" | "a" | "svg" | "switch" | "path" | "rect" | "circle" | "ellipse" | "line" | "polyline" | "polygon")
}
