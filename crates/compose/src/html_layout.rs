//! The layout of a received message's HTML ([`crate::html_view`]) for one width, as a list of
//! what to paint ([`Laid`]): boxes (backgrounds and borders), pieces of text, pictures, and the
//! areas of the links drawn as boxes.
//!
//! - Blocks are stacked with their margins (the margins of two blocks one above the other
//!   collapse into the larger one); a block of a fixed width is placed by its `auto` margins or
//!   old HTML's alignment (`<center>`, `align=center`).
//! - Tables follow browsers' automatic layout: each column between its narrowest content (its
//!   longest word) and its widest; percentages first, then fixed widths, then the other columns
//!   by what they lack; what is left goes to the columns without a width. `colspan` and `rowspan`
//!   spread what their cell needs over its columns and rows; cells are aligned to the top, the
//!   middle (HTML's default) or the bottom of their rows.
//! - Text and pictures flow in rows, aligned as their paragraph says; a link drawn as a button
//!   (`inline-block`, or a painted and padded `<a>`) is a box in the row, as wide as its content.
//! - A pane narrower than the message: a fixed width larger than the space is brought down to it
//!   (as `max-width: 100%`), and pictures are scaled down; what still does not fit (a table's
//!   narrowest columns, as wide as their longest word) makes the layout wider than the pane, and
//!   the widget then scrolls sideways. Outside a table, a word wider than the pane is broken.
//!
//! Pure: text is measured through [`Measure`] (egui's fonts in the widget, a stand-in in the
//! tests).

use std::collections::HashMap;

use egui::{Pos2, Rect, Vec2, pos2, vec2};

use crate::css::{BoxStyle, HAlign, Len, Rgba, VAlign};
use crate::html_view::{Atom, Block, Doc, Inline, Node, Para, Picture, Table};

/// The narrowest width laid out.
const MIN_WIDTH: f32 = 40.0;
/// The width of a list item's marker, left of its text.
pub(crate) const MARKER_WIDTH: f32 = 32.0;
/// The space between a marker and its text.
const MARKER_GAP: f32 = 6.0;
/// The height of an empty line between two line breaks.
const BREAK_HEIGHT: f32 = 17.0;
/// The narrowest a picture becomes when the space is short (it is scaled down to fit).
const PICTURE_MIN: f32 = 48.0;
/// The largest side of a picture, in points.
const MAX_PICTURE_SIDE: f32 = 8192.0;

/// What measures text: egui's fonts in the widget, a stand-in in the tests.
pub(crate) trait Measure {
    /// The size of piece `piece` laid out at most `wrap` points wide (`f32::INFINITY`: on one row
    /// per line; 0: a word per row, its width the longest word's).
    fn text(&mut self, piece: usize, wrap: f32) -> Vec2;
    /// The size of `text` on one row, `size` points high (a picture's alternative text).
    fn label(&mut self, text: &str, size: f32) -> Vec2;
}

/// A box to paint: its background and its borders.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PaintBox {
    pub rect: Rect,
    pub fill: Option<Rgba>,
    /// Width and colour of each side: top, right, bottom, left.
    pub border: [(f32, Rgba); 4],
    pub radius: f32,
}

/// A piece of text placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlacedText {
    pub piece: usize,
    /// The top left of the space it is laid out in.
    pub pos: Pos2,
    /// The width it is wrapped at (`f32::INFINITY`: on one row, left-aligned at `pos`); its
    /// alignment is its piece's within that width.
    pub wrap: f32,
    /// Its size, as measured.
    pub size: Vec2,
}

/// A picture placed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct PlacedPicture {
    pub picture: usize,
    pub rect: Rect,
}

/// A link's area that is not text: a button's box, a picture.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LinkArea {
    pub rect: Rect,
    pub link: u32,
    pub text: String,
}

/// What a layout paints, in document order within each list.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Laid {
    pub size: Vec2,
    pub boxes: Vec<PaintBox>,
    pub texts: Vec<PlacedText>,
    pub pictures: Vec<PlacedPicture>,
    pub links: Vec<LinkArea>,
    /// The rightmost edge of what is placed.
    pub right: f32,
}

impl Laid {
    /// `other` moved by `d` and added after what is here.
    fn append(&mut self, other: Laid, d: Vec2) {
        self.boxes.extend(other.boxes.into_iter().map(|mut b| {
            b.rect = b.rect.translate(d);
            b
        }));
        self.texts.extend(other.texts.into_iter().map(|mut t| {
            t.pos += d;
            t
        }));
        self.pictures.extend(other.pictures.into_iter().map(|mut p| {
            p.rect = p.rect.translate(d);
            p
        }));
        self.links.extend(other.links.into_iter().map(|mut l| {
            l.rect = l.rect.translate(d);
            l
        }));
        self.right = self.right.max(other.right + d.x);
    }
}

/// The document laid out `width` points wide.
pub(crate) fn layout(doc: &Doc, width: f32, m: &mut dyn Measure) -> Laid {
    let width = if width.is_finite() { width.max(MIN_WIDTH) } else { MIN_WIDTH };
    let mut l = Layouter { pictures: &doc.pictures, m, intrinsic: HashMap::new() };
    let mut out = Laid::default();
    let w = l.block_width(&doc.root.style, width);
    let x = offset(&doc.root.style, width, w);
    let height = doc.root.style.margin[0] + l.block(&doc.root, x, doc.root.style.margin[0], w, &mut out) + doc.root.style.margin[2];
    out.size = vec2(out.right.max(width), height);
    out
}

/// The space for a box in `avail`, without its side margins.
fn room(s: &BoxStyle, avail: f32) -> f32 {
    (avail - s.margin[1] - s.margin[3]).max(0.0)
}

/// Border and padding, left and right.
fn inset_h(s: &BoxStyle) -> f32 {
    let i = s.inset();
    i[1] + i[3]
}

/// Where a box `w` wide goes in `avail` (from its left, its margin included).
fn offset(s: &BoxStyle, avail: f32, w: f32) -> f32 {
    let free = (room(s, avail) - w).max(0.0);
    let x = if s.auto[0] && s.auto[1] {
        free / 2.0
    } else if s.auto[0] {
        free
    } else {
        match s.align {
            Some(HAlign::Center) => free / 2.0,
            Some(HAlign::Right) => free,
            _ => 0.0,
        }
    };
    s.margin[3] + x
}

/// The box painted for `s` at `rect`, if it paints anything.
fn paint_of(s: &BoxStyle, rect: Rect) -> Option<PaintBox> {
    if !s.painted() {
        return None;
    }
    let border = [0, 1, 2, 3].map(|i| (s.border[i].drawn(), s.border[i].color.unwrap_or(Rgba::BLACK)));
    Some(PaintBox { rect, fill: s.background, border, radius: s.radius })
}

/// A table's columns, as their cells need them.
struct Columns {
    min: Vec<f32>,
    max: Vec<f32>,
    /// A percentage of the table (0: none).
    pct: Vec<f32>,
    /// A fixed width (the column's widest is then that width).
    fixed: Vec<Option<f32>>,
}

/// An item of a row being flowed.
enum Item {
    Text(usize, f32),
    Picture(usize, Option<(u32, String)>),
    Laid(Laid),
}

/// The rows of a paragraph being flowed.
struct Flow {
    x: f32,
    w: f32,
    align: HAlign,
    y: f32,
    row: Vec<(Item, Vec2)>,
    row_w: f32,
    /// The last thing was a line break (or nothing yet): another one makes an empty line.
    broke: bool,
}

impl Flow {
    fn room(&self) -> f32 {
        self.w - self.row_w
    }

    fn push(&mut self, item: Item, size: Vec2) {
        self.row_w += size.x;
        self.row.push((item, size));
        self.broke = false;
    }

    /// The row placed: aligned, its parts on its bottom line.
    fn flush(&mut self, out: &mut Laid) {
        if self.row.is_empty() {
            return;
        }
        let h = self.row.iter().map(|(_, s)| s.y).fold(0.0f32, f32::max);
        let free = (self.w - self.row_w).max(0.0);
        let mut x = self.x
            + match self.align {
                HAlign::Left => 0.0,
                HAlign::Center => free / 2.0,
                HAlign::Right => free,
            };
        for (item, size) in self.row.drain(..) {
            let top = self.y + h - size.y;
            match item {
                Item::Text(piece, wrap) => out.texts.push(PlacedText { piece, pos: pos2(x, top), wrap, size }),
                Item::Picture(picture, link) => {
                    let rect = Rect::from_min_size(pos2(x, top), size);
                    out.pictures.push(PlacedPicture { picture, rect });
                    if let Some((link, text)) = link {
                        out.links.push(LinkArea { rect, link, text });
                    }
                }
                Item::Laid(sub) => out.append(sub, vec2(x, top)),
            }
            out.right = out.right.max(x + size.x);
            x += size.x;
        }
        self.y += h;
        self.row_w = 0.0;
    }
}

struct Layouter<'a> {
    pictures: &'a [Picture],
    m: &'a mut dyn Measure,
    /// The narrowest and widest of each box, by its number.
    intrinsic: HashMap<usize, (f32, f32)>,
}

impl Layouter<'_> {
    /// A block's width (border box) in `avail`: its own, at most the space there is.
    fn block_width(&mut self, s: &BoxStyle, avail: f32) -> f32 {
        let room = room(s, avail);
        let ins = inset_h(s);
        let mut w = match s.width {
            Some(len) => len.resolve(avail) + ins,
            None => room,
        };
        if let Some(max) = s.max_width {
            w = w.min(max.resolve(avail) + ins);
        }
        if let Some(min) = s.min_width {
            w = w.max(min.resolve(avail) + ins);
        }
        w.min(room).max(ins)
    }

    /// What a list of blocks and paragraphs takes, stacked from `y` in `w` at `x`: its height.
    fn children(&mut self, nodes: &[Node], x: f32, y: f32, w: f32, out: &mut Laid) -> f32 {
        let mut cy = y;
        let mut margin = 0.0f32;
        for node in nodes {
            match node {
                Node::Para(p) => {
                    cy += margin;
                    margin = 0.0;
                    cy += self.para(p, x, cy, w, out);
                }
                Node::Block(b) => {
                    cy += margin.max(b.style.margin[0]);
                    let bw = self.block_width(&b.style, w);
                    let bx = x + offset(&b.style, w, bw);
                    cy += self.block(b, bx, cy, bw, out);
                    margin = b.style.margin[2];
                }
                Node::Table(t) => {
                    cy += margin.max(t.style.margin[0]);
                    let columns = self.columns(t);
                    let tw = self.table_width(t, w, &columns);
                    let tx = x + offset(&t.style, w, tw);
                    cy += self.table(t, tx, cy, tw, &columns, out);
                    margin = t.style.margin[2];
                }
            }
        }
        cy + margin - y
    }

    /// A block `w` wide (border box) at `x`, `y`: its height.
    fn block(&mut self, b: &Block, x: f32, y: f32, w: f32, out: &mut Laid) -> f32 {
        let s = &b.style;
        let slot = s.painted().then(|| {
            out.boxes.push(PaintBox { rect: Rect::NOTHING, fill: None, border: [(0.0, Rgba::BLACK); 4], radius: 0.0 });
            out.boxes.len() - 1
        });
        let [top, right, bottom, left] = s.inset();
        let cx = x + left;
        let cw = (w - left - right).max(0.0);
        if let Some(marker) = b.marker {
            let size = self.m.text(marker, MARKER_WIDTH);
            out.texts.push(PlacedText { piece: marker, pos: pos2(cx - MARKER_WIDTH - MARKER_GAP, y + top), wrap: MARKER_WIDTH, size });
        }
        let content = self.children(&b.children, cx, y + top, cw, out);
        let h = (top + content + bottom).max(s.height.unwrap_or(0.0));
        if let (Some(i), Some(paint)) = (slot, paint_of(s, Rect::from_min_size(pos2(x, y), vec2(w, h))))
            && let Some(placed) = out.boxes.get_mut(i)
        {
            *placed = paint;
        }
        out.right = out.right.max(x + w);
        h
    }

    /// A paragraph's rows in `w` at `x`, `y`: their height.
    fn para(&mut self, p: &Para, x: f32, y: f32, w: f32, out: &mut Laid) -> f32 {
        if let [Inline::Text(piece)] = p.items.as_slice() {
            let size = self.m.text(*piece, w);
            out.texts.push(PlacedText { piece: *piece, pos: pos2(x, y), wrap: w, size });
            out.right = out.right.max(x + size.x);
            return size.y;
        }
        let mut flow = Flow { x, w, align: p.align, y, row: Vec::new(), row_w: 0.0, broke: true };
        for item in &p.items {
            match item {
                Inline::Text(piece) => {
                    let line = self.m.text(*piece, f32::INFINITY);
                    if line.x <= flow.room() + 0.5 {
                        flow.push(Item::Text(*piece, f32::INFINITY), line);
                        continue;
                    }
                    flow.flush(out);
                    if line.x <= w + 0.5 {
                        flow.push(Item::Text(*piece, f32::INFINITY), line);
                    } else {
                        // Wrapped: its rows across the whole width, aligned by themselves.
                        let size = self.m.text(*piece, w);
                        flow.push(Item::Text(*piece, w), vec2(w, size.y));
                        flow.flush(out);
                    }
                }
                Inline::Picture(k) => {
                    let size = self.picture_size(*k, w);
                    if size.x > flow.room() + 0.5 {
                        flow.flush(out);
                    }
                    let link = self.pictures.get(*k).and_then(|p| p.link.map(|l| (l, p.alt.clone())));
                    flow.push(Item::Picture(*k, link), size);
                }
                Inline::Atom(a) => {
                    let (sub, size) = self.atom(a, w);
                    if size.x > flow.room() + 0.5 {
                        flow.flush(out);
                    }
                    flow.push(Item::Laid(sub), size);
                }
                Inline::Break => {
                    if !flow.row.is_empty() {
                        flow.flush(out);
                    } else if flow.broke {
                        flow.y += BREAK_HEIGHT;
                    }
                    flow.broke = true;
                }
            }
        }
        flow.flush(out);
        flow.y - y
    }

    /// An inline box laid out apart (at 0, 0, its margins included), and its outer size.
    fn atom(&mut self, a: &Atom, avail: f32) -> (Laid, Vec2) {
        let s = &a.block.style;
        let room = room(s, avail);
        let w = if a.full || s.width.is_some() {
            self.block_width(s, avail)
        } else {
            // As wide as its content, within the space.
            let (min, max) = self.block_intrinsic(&a.block);
            let mut w = max.min(room).max(min);
            if let Some(m) = s.max_width {
                w = w.min(m.resolve(avail) + inset_h(s));
            }
            if let Some(m) = s.min_width {
                w = w.max(m.resolve(avail) + inset_h(s));
            }
            w
        };
        let mut sub = Laid::default();
        let h = self.block(&a.block, s.margin[3], s.margin[0], w, &mut sub);
        let inner = Rect::from_min_size(pos2(s.margin[3], s.margin[0]), vec2(w, h));
        if let Some(link) = a.link {
            sub.links.push(LinkArea { rect: inner, link, text: a.text.clone() });
        }
        (sub, vec2(w + s.margin[1] + s.margin[3], h + s.margin[0] + s.margin[2]))
    }

    /// A picture's size in a row `w` wide (`f32::INFINITY`: its own): as the message declares it,
    /// else its own, else a box for its alternative text; scaled down to fit.
    fn picture_size(&mut self, k: usize, w: f32) -> Vec2 {
        let pictures = self.pictures;
        let Some(p) = pictures.get(k) else { return Vec2::ZERO };
        let declared_w = match p.width {
            Some(Len::Px(v)) => Some(v),
            Some(Len::Pct(pct)) if w.is_finite() => Some(w * pct / 100.0),
            _ => None,
        };
        let declared_h = p.height;
        let label = || if p.alt.is_empty() { Vec2::splat(20.0) } else { Vec2::ZERO };
        let (mut pw, mut ph) = match (declared_w, declared_h, p.natural) {
            (Some(a), Some(b), _) => (a, b),
            (Some(a), None, Some((nw, nh))) => (a, a * nh / nw.max(1.0)),
            (None, Some(b), Some((nw, nh))) => (b * nw / nh.max(1.0), b),
            (None, None, Some((nw, nh))) => (nw, nh),
            (Some(a), None, None) => {
                let l = self.alt_size(p).max(label());
                (a, l.y)
            }
            (None, Some(b), None) => {
                let l = self.alt_size(p).max(label());
                (l.x, b)
            }
            (None, None, None) => {
                let l = self.alt_size(p).max(label());
                (l.x, l.y)
            }
        };
        if w.is_finite() && pw > w {
            ph *= w / pw.max(1.0);
            pw = w;
        }
        vec2(pw.clamp(0.0, MAX_PICTURE_SIDE), ph.clamp(0.0, MAX_PICTURE_SIDE))
    }

    /// The box a picture's alternative text needs (with a margin around it).
    fn alt_size(&mut self, p: &Picture) -> Vec2 {
        if p.alt.is_empty() {
            return Vec2::ZERO;
        }
        self.m.label(&p.alt, 12.0) + vec2(12.0, 8.0)
    }

    /// The narrowest and widest a node takes, its side margins included.
    fn node_intrinsic(&mut self, node: &Node) -> (f32, f32) {
        match node {
            Node::Para(p) => self.para_intrinsic(p),
            Node::Block(b) => {
                let (lo, hi) = self.block_intrinsic(b);
                let m = b.style.margin[1] + b.style.margin[3];
                (lo + m, hi + m)
            }
            Node::Table(t) => {
                let (lo, hi) = self.table_intrinsic(t);
                let m = t.style.margin[1] + t.style.margin[3];
                (lo + m, hi + m)
            }
        }
    }

    /// The narrowest and widest a block's border box takes: its content's (with a fixed width,
    /// that width at the widest; it may still narrow down to its content).
    fn block_intrinsic(&mut self, b: &Block) -> (f32, f32) {
        if let Some(known) = self.intrinsic.get(&b.id) {
            return *known;
        }
        let s = &b.style;
        let ins = inset_h(s);
        let (mut lo, mut hi) = (0.0f32, 0.0f32);
        for c in &b.children {
            let (a, z) = self.node_intrinsic(c);
            lo = lo.max(a);
            hi = hi.max(z);
        }
        lo += ins;
        hi += ins;
        if let Some(Len::Px(v)) = s.width {
            hi = (v + ins).max(lo);
        }
        if let Some(Len::Px(v)) = s.max_width {
            hi = hi.min(v + ins).max(lo);
        }
        if let Some(Len::Px(v)) = s.min_width {
            lo = lo.max(v + ins);
        }
        let sizes = (lo, hi.max(lo));
        self.intrinsic.insert(b.id, sizes);
        sizes
    }

    fn para_intrinsic(&mut self, p: &Para) -> (f32, f32) {
        if let Some(known) = self.intrinsic.get(&p.id) {
            return *known;
        }
        let (mut lo, mut hi, mut line) = (0.0f32, 0.0f32, 0.0f32);
        for item in &p.items {
            match item {
                Inline::Text(i) => {
                    lo = lo.max(self.m.text(*i, 0.0).x);
                    line += self.m.text(*i, f32::INFINITY).x;
                }
                Inline::Picture(k) => {
                    // A picture can be scaled down: it holds its column only a little.
                    let size = self.picture_size(*k, f32::INFINITY);
                    lo = lo.max(size.x.min(PICTURE_MIN));
                    line += size.x;
                }
                Inline::Atom(a) => {
                    let s = &a.block.style;
                    let (x, z) = self.block_intrinsic(&a.block);
                    let m = s.margin[1] + s.margin[3];
                    lo = lo.max(x + m);
                    line += z + m;
                }
                Inline::Break => {
                    hi = hi.max(line);
                    line = 0.0;
                }
            }
        }
        let sizes = (lo, hi.max(line).max(lo));
        self.intrinsic.insert(p.id, sizes);
        sizes
    }

    /// The columns of a table: the narrowest and widest each needs, and their widths.
    fn columns(&mut self, t: &Table) -> Columns {
        let n = t.columns;
        let mut c = Columns { min: vec![0.0; n], max: vec![0.0; n], pct: vec![0.0; n], fixed: vec![None; n] };
        let mut spanning = Vec::new();
        for cell in &t.cells {
            let (lo, hi) = self.block_intrinsic(&cell.block);
            if cell.colspan == 1 {
                let k = cell.col;
                if let (Some(a), Some(z)) = (c.min.get_mut(k), c.max.get_mut(k)) {
                    *a = a.max(lo);
                    *z = z.max(hi);
                }
                match cell.block.style.width {
                    Some(Len::Px(v)) => {
                        let v = v + inset_h(&cell.block.style);
                        if let Some(f) = c.fixed.get_mut(k) {
                            *f = Some(f.unwrap_or(0.0).max(v));
                        }
                    }
                    Some(Len::Pct(p)) => {
                        if let Some(x) = c.pct.get_mut(k) {
                            *x = x.max(p);
                        }
                    }
                    None => {}
                }
            } else {
                spanning.push((cell.col, cell.colspan, lo, hi));
            }
        }
        // A cell over several columns: what they lack for it, spread evenly.
        spanning.sort_by_key(|s| s.1);
        for (col, span, lo, hi) in spanning {
            let end = (col + span).min(n);
            if end <= col {
                continue;
            }
            let count = (end - col) as f32;
            let gaps = t.spacing * (count - 1.0);
            for (sizes, need) in [(&mut c.min, lo), (&mut c.max, hi)] {
                let have: f32 = sizes.get(col..end).map_or(0.0, |s| s.iter().sum()) + gaps;
                if need > have {
                    let add = (need - have) / count;
                    for v in sizes.iter_mut().skip(col).take(end - col) {
                        *v += add;
                    }
                }
            }
        }
        for k in 0..n {
            let lo = c.min.get(k).copied().unwrap_or(0.0);
            if let Some(z) = c.max.get_mut(k) {
                *z = match c.fixed.get(k).copied().flatten() {
                    Some(f) => f.max(lo),
                    None => z.max(lo),
                };
            }
        }
        c
    }

    /// The spacing a table's columns take in all (around each).
    fn gaps(t: &Table) -> f32 {
        if t.columns == 0 { 0.0 } else { t.spacing * (t.columns as f32 + 1.0) }
    }

    /// The narrowest and widest a table's border box takes.
    fn table_intrinsic(&mut self, t: &Table) -> (f32, f32) {
        if let Some(known) = self.intrinsic.get(&t.id) {
            return *known;
        }
        let c = self.columns(t);
        let extra = Self::gaps(t) + inset_h(&t.style);
        let lo = c.min.iter().sum::<f32>() + extra;
        let mut hi = c.max.iter().sum::<f32>() + extra;
        if let Some(Len::Px(v)) = t.style.width {
            hi = v;
        }
        let sizes = (lo, hi.max(lo));
        self.intrinsic.insert(t.id, sizes);
        sizes
    }

    /// A table's width in `avail`: its own (or its content's widest), at most the space there
    /// is, at least its narrowest content.
    fn table_width(&mut self, t: &Table, avail: f32, c: &Columns) -> f32 {
        let s = &t.style;
        let extra = Self::gaps(t) + inset_h(s);
        let lo = c.min.iter().sum::<f32>() + extra;
        let hi = c.max.iter().sum::<f32>() + extra;
        let room = room(s, avail);
        let mut w = match s.width {
            Some(len) => len.resolve(avail),
            None => hi.min(room),
        };
        if let Some(m) = s.max_width {
            w = w.min(m.resolve(avail));
        }
        if let Some(m) = s.min_width {
            w = w.max(m.resolve(avail));
        }
        w.min(room).max(lo)
    }

    /// A table `w` wide at `x`, `y`: its height.
    fn table(&mut self, t: &Table, x: f32, y: f32, w: f32, c: &Columns, out: &mut Laid) -> f32 {
        let s = &t.style;
        let sp = t.spacing;
        let n = t.columns;
        let [top, right, bottom, left] = s.inset();
        let content = (w - left - right - Self::gaps(t)).max(0.0);
        let widths = distribute(c, content);
        let mut col_x = Vec::with_capacity(n);
        let mut cx = x + left + sp;
        for cw in &widths {
            col_x.push(cx);
            cx += cw + sp;
        }
        let span_width = |col: usize, span: usize| widths.iter().skip(col).take(span).sum::<f32>() + sp * (span.max(1) - 1) as f32;
        let slot = s.painted().then(|| {
            out.boxes.push(PaintBox { rect: Rect::NOTHING, fill: None, border: [(0.0, Rgba::BLACK); 4], radius: 0.0 });
            out.boxes.len() - 1
        });
        // Each cell laid out apart; then the rows' heights.
        let nrows = t.rows.len();
        let mut row_h: Vec<f32> = t.rows.iter().map(|r| r.height).collect();
        let mut subs = Vec::with_capacity(t.cells.len());
        for cell in &t.cells {
            let cw = span_width(cell.col, cell.colspan);
            let cs = &cell.block.style;
            let [it, ir, ib, il] = cs.inset();
            let mut sub = Laid::default();
            let h = self.children(&cell.block.children, il, it, (cw - il - ir).max(0.0), &mut sub);
            let content_h = it + h + ib;
            let total = content_h.max(cs.height.unwrap_or(0.0));
            if cell.rowspan <= 1
                && let Some(rh) = row_h.get_mut(cell.row)
            {
                *rh = rh.max(total);
            }
            subs.push((sub, content_h, total));
        }
        // A cell over several rows makes its last row taller if it needs to.
        for (cell, (_, _, total)) in t.cells.iter().zip(&subs) {
            if cell.rowspan > 1 && nrows > 0 {
                let last = (cell.row + cell.rowspan - 1).min(nrows - 1);
                let have = row_h.get(cell.row..=last).map_or(0.0, |r| r.iter().sum::<f32>()) + sp * (last - cell.row) as f32;
                if *total > have
                    && let Some(rh) = row_h.get_mut(last)
                {
                    *rh += total - have;
                }
            }
        }
        let mut row_y = Vec::with_capacity(nrows);
        let mut ry = y + top + sp;
        for h in &row_h {
            row_y.push(ry);
            ry += h + sp;
        }
        let height = (ry + bottom - y).max(s.height.unwrap_or(0.0));
        if let (Some(i), Some(paint)) = (slot, paint_of(s, Rect::from_min_size(pos2(x, y), vec2(w, height))))
            && let Some(placed) = out.boxes.get_mut(i)
        {
            *placed = paint;
        }
        // The rows' backgrounds, under their cells.
        if let (Some(first), Some(last_x), Some(last_w)) = (col_x.first(), col_x.last(), widths.last()) {
            for ((row, ry), rh) in t.rows.iter().zip(&row_y).zip(&row_h) {
                if let Some(fill) = row.background {
                    let rect = Rect::from_min_max(pos2(*first, *ry), pos2(last_x + last_w, ry + rh));
                    out.boxes.push(PaintBox { rect, fill: Some(fill), border: [(0.0, fill); 4], radius: 0.0 });
                }
            }
        }
        for (cell, (sub, content_h, _)) in t.cells.iter().zip(subs) {
            let (Some(cx), Some(cy)) = (col_x.get(cell.col), row_y.get(cell.row)) else { continue };
            let last = (cell.row + cell.rowspan.max(1) - 1).min(nrows.saturating_sub(1));
            let bottom_y = row_y.get(last).zip(row_h.get(last)).map_or(*cy, |(y, h)| y + h);
            let rect = Rect::from_min_max(pos2(*cx, *cy), pos2(cx + span_width(cell.col, cell.colspan), bottom_y));
            if let Some(paint) = paint_of(&cell.block.style, rect) {
                out.boxes.push(paint);
            }
            let free = (rect.height() - content_h).max(0.0);
            let dy = match cell.block.style.valign.unwrap_or_default() {
                VAlign::Top => 0.0,
                VAlign::Middle => free / 2.0,
                VAlign::Bottom => free,
            };
            out.append(sub, vec2(*cx, cy + dy));
        }
        out.right = out.right.max(x + w);
        height
    }
}

/// The columns' widths in `content` points: each from its narrowest; then the percentages,
/// the fixed widths, the others toward their widest; what is left to the columns without a
/// width (to all when every one has one).
fn distribute(c: &Columns, content: f32) -> Vec<f32> {
    let n = c.min.len();
    let mut w = c.min.clone();
    let mut left = (content - w.iter().sum::<f32>()).max(0.0);
    let pct = |k: usize| c.pct.get(k).copied().unwrap_or(0.0);
    let fixed = |k: usize| c.fixed.get(k).copied().flatten();
    let max = |k: usize| c.max.get(k).copied().unwrap_or(0.0);
    let auto = |k: &usize| pct(*k) <= 0.0 && fixed(*k).is_none();
    let give = |w: &mut Vec<f32>, k: usize, want: f32, left: &mut f32| {
        if let Some(v) = w.get_mut(k) {
            let g = (want - *v).max(0.0).min(*left);
            *v += g;
            *left -= g;
        }
    };
    for k in 0..n {
        if pct(k) > 0.0 {
            give(&mut w, k, content * pct(k) / 100.0, &mut left);
        }
    }
    for k in 0..n {
        if pct(k) <= 0.0 && fixed(k).is_some() {
            give(&mut w, k, max(k), &mut left);
        }
    }
    let lack: f32 = (0..n).filter(auto).map(|k| (max(k) - w.get(k).copied().unwrap_or(0.0)).max(0.0)).sum();
    if lack > 0.0 && left > 0.0 {
        let f = (left / lack).min(1.0);
        for k in (0..n).filter(auto) {
            if let Some(v) = w.get_mut(k) {
                let g = (max(k) - *v).max(0.0) * f;
                *v += g;
                left -= g;
            }
        }
    }
    if left > 0.01 && n > 0 {
        let mut targets: Vec<usize> = (0..n).filter(auto).collect();
        if targets.is_empty() {
            targets = (0..n).collect();
        }
        let total: f32 = targets.iter().map(|&k| w.get(k).copied().unwrap_or(0.0)).sum();
        let count = targets.len() as f32;
        for &k in &targets {
            if let Some(v) = w.get_mut(k) {
                *v += if total > 0.0 { left * *v / total } else { left / count };
            }
        }
    }
    w
}
