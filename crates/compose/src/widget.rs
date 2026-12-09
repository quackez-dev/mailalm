//! The egui side: [`RichEditor`], the widget that shows an [`Editor`] and turns the mouse, the
//! keyboard and the input method into its edits, and [`toolbar`]. Read-only, it shows a received
//! message: text can be selected and copied, and the links say when they are pointed at or
//! clicked ([`Editor::hovered_link`], [`Editor::take_clicked_link`]); nothing is opened here.
//!
//! Each paragraph is laid out on its own with egui's text layout (one section per run), so the
//! caret, the selection and the clicks map to (paragraph, character) through the galleys. The
//! event handling follows egui's `TextEdit` (focus lock for Tab and the arrows, IME output), with
//! the document's own model underneath.

use std::collections::HashMap;
use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use egui::output::{IMEOutput, IMESurroundingText};
use egui::text::{CCursor, CCursorRange, Galley, LayoutJob, TextFormat};
use egui::text_selection::visuals::{paint_text_cursor, paint_text_selection};
use egui::{
    Align2, Button, Color32, ColorImage, CursorIcon, Event, EventFilter, FontFamily, FontId, IMEPurpose, Id, ImeChangeCause, ImeEvent, Key,
    Modifiers, Pos2, Rect, Response, RichText, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};

use crate::editor::{Editor, ListKind};
use crate::model::{Color, Document, Format, Kind, Link, Mark, Paragraph, Pos, Selection};
use crate::tr;

/// A link of a read-only document the pointer is on, or that was clicked: its target and the
/// text that shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LinkHit {
    pub link: Link,
    pub text: String,
}
use crate::picture;
use crate::picture::MIN_PICTURE_WIDTH;

/// How far a quote level moves the text right.
const QUOTE_INDENT: f32 = 14.0;
/// How far a list level moves the text right.
const LIST_INDENT: f32 = 24.0;
/// The space between paragraphs.
const PARA_GAP: f32 = 2.0;
/// The space above a heading.
const HEADING_GAP: f32 = 6.0;
/// The tallest a picture is shown.
const MAX_IMAGE_HEIGHT: f32 = 480.0;
/// The largest texture made for a picture.
const MAX_TEXTURE_SIDE: u32 = 2048;
/// How far the faux bold copy is drawn to the right (when no bold font is given).
const FAUX_BOLD_OFFSET: f32 = 0.55;
/// The side of a selected picture's corner handle (the mockup's 9 points).
const HANDLE: f32 = 9.0;
/// The side of the square around a handle the pointer takes it in: a little larger than it.
const HANDLE_GRIP: f32 = 15.0;
/// The size bar's text size.
const BAR_TEXT: f32 = 12.0;
/// The space between the size bar and the picture.
const BAR_GAP: f32 = 6.0;

/// A corner of a picture, by which it is resized.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    fn of(self, r: Rect) -> Pos2 {
        match self {
            Corner::TopLeft => r.left_top(),
            Corner::TopRight => r.right_top(),
            Corner::BottomLeft => r.left_bottom(),
            Corner::BottomRight => r.right_bottom(),
        }
    }

    fn right(self) -> bool {
        matches!(self, Corner::TopRight | Corner::BottomRight)
    }

    fn bottom(self) -> bool {
        matches!(self, Corner::BottomLeft | Corner::BottomRight)
    }

    fn cursor(self) -> CursorIcon {
        match self {
            Corner::TopLeft | Corner::BottomRight => CursorIcon::ResizeNwSe,
            Corner::TopRight | Corner::BottomLeft => CursorIcon::ResizeNeSw,
        }
    }
}

/// A picture being resized by a corner, until the pointer is released: then its width goes in
/// the document, as one undo step.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Resize {
    para: usize,
    corner: Corner,
    /// The picture's rectangle when the drag started, from the widget's top left.
    start: Rect,
    /// The width it is shown at now, in pixels (the document keeps its own until the end).
    width: u32,
    /// The widest it can be made: its own width, and the text's.
    max: f32,
    /// The pointer moved it: a click on a corner changes nothing.
    moved: bool,
}

/// What a press of the pointer on a picture is doing, until it is released.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PicturePress {
    /// Nothing pressed.
    #[default]
    Idle,
    /// The picture of this paragraph was pressed: it is selected, and stays so while the
    /// pointer is on it.
    Picture(usize),
    /// A corner is being dragged.
    Resize(Resize),
    /// A button of the size bar was pressed (or a resize given up with Escape): nothing else
    /// until the pointer is released.
    Done,
}

/// What the widget keeps between frames (inside the [`Editor`]).
#[derive(Clone, Default)]
pub(crate) struct ViewState {
    /// The widget's id, for the toolbar to give it the focus back.
    id: Option<Id>,
    /// The pictures' textures, by content id (`None`: it could not be decoded).
    textures: HashMap<String, Option<TextureHandle>>,
    /// The input method's text being composed, shown at the caret.
    preedit: String,
    /// When the caret last moved, for its blinking.
    last_interaction: f64,
    /// The x the caret keeps when it goes up and down.
    h_pos: Option<f32>,
    ime_generation: u64,
    was_focused: bool,
    /// Read-only: the link under the pointer in the last frame.
    hovered_link: Option<LinkHit>,
    /// Read-only: the link clicked, until the window takes it.
    clicked_link: Option<LinkHit>,
    /// What the pointer pressed on a picture is doing.
    press: PicturePress,
}

impl fmt::Debug for ViewState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ViewState").field("id", &self.id).field("textures", &self.textures.len()).finish_non_exhaustive()
    }
}

/// The picture shown at a width the document doesn't have yet (its paragraph, the width): the
/// one a corner of which is being dragged.
fn preview(view: &ViewState) -> Option<(usize, u32)> {
    match view.press {
        PicturePress::Resize(r) => Some((r.para, r.width)),
        _ => None,
    }
}

/// A new IME context generation for this widget (a range of its own, apart from egui's).
fn next_ime_generation() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1 << 40);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// The look of the text.
struct Look {
    size: f32,
    family: FontFamily,
    bold_family: Option<FontFamily>,
    text: Color32,
    strong: Color32,
    weak: Color32,
    link: Color32,
    dark: bool,
}

/// A palette colour as the editor shows it: lighter on a dark background, as is on a light one.
fn shown_color(c: Color, dark: bool) -> Color32 {
    let [r, g, b] = c.rgb();
    if dark {
        let up = |v: u8| v + ((255 - v) as f32 * 0.4) as u8;
        Color32::from_rgb(up(r), up(g), up(b))
    } else {
        Color32::from_rgb(r, g, b)
    }
}

impl Look {
    fn palette(&self, c: Color) -> Color32 {
        shown_color(c, self.dark)
    }

    fn size_of(&self, kind: &Kind) -> f32 {
        match kind {
            Kind::Heading(1) => self.size * 1.6,
            Kind::Heading(2) => self.size * 1.35,
            Kind::Heading(_) => self.size * 1.15,
            _ => self.size,
        }
    }

    /// The format of a run; `overlay`: the faux bold copy (only bold text, nothing else drawn).
    fn format(&self, f: &Format, kind: &Kind, overlay: bool) -> TextFormat {
        let bold = f.bold || matches!(kind, Kind::Heading(_));
        let family = match (&self.bold_family, bold) {
            (Some(b), true) => b.clone(),
            _ => self.family.clone(),
        };
        let mut color = match f.color {
            Some(c) => self.palette(c),
            None if bold => self.strong,
            None => self.text,
        };
        if f.link.is_some() {
            color = self.link;
        }
        let underline = if f.underline || f.link.is_some() { Stroke::new(1.0, color) } else { Stroke::NONE };
        let strike = if f.strike { Stroke::new(1.0, color) } else { Stroke::NONE };
        let mut format = TextFormat {
            font_id: FontId::new(self.size_of(kind), family),
            color,
            italics: f.italic,
            underline,
            strikethrough: strike,
            ..TextFormat::default()
        };
        if overlay {
            format.underline = Stroke::NONE;
            format.strikethrough = Stroke::NONE;
            if !bold {
                format.color = Color32::TRANSPARENT;
            }
        }
        format
    }
}

/// One paragraph laid out.
struct Block {
    /// From the widget's top.
    top: f32,
    height: f32,
    /// Where its text starts, from the widget's left.
    left: f32,
    galley: Option<Arc<Galley>>,
    /// The faux bold copy, if it has bold text and no bold font is given.
    bold_overlay: Option<Arc<Galley>>,
    /// A picture's size on screen.
    image: Option<Vec2>,
    /// The width its text (or picture) can take: a picture is never made wider.
    avail: f32,
    row_height: f32,
    /// Its length in characters.
    len: usize,
}

struct Layout {
    blocks: Vec<Block>,
    height: f32,
}

/// The number of characters of a galley.
pub(crate) fn galley_len(g: &Galley) -> usize {
    g.rows.iter().map(|r| r.char_count_including_newline().0).sum()
}

/// A picture's size on screen: at the width chosen (`None`: its own, and never taller than
/// [`MAX_IMAGE_HEIGHT`]), its height following, never wider than `avail`.
fn picture_size(image: Option<&picture::InlineImage>, chosen: Option<u32>, avail: f32) -> Vec2 {
    let (w, h) = image.map_or((64.0, 64.0), |im| (im.width as f32, im.height as f32));
    let fit = (avail / w.max(1.0)).min(1.0);
    let scale = match chosen {
        Some(c) => (c as f32 / w.max(1.0)).min(fit),
        None => fit.min(MAX_IMAGE_HEIGHT / h.max(1.0)),
    };
    vec2((w * scale).max(8.0), (h * scale).max(8.0))
}

/// The document laid out `width` wide; `preview`: a picture (its paragraph) shown at a width
/// the document doesn't have yet (a corner being dragged).
fn layout(ui: &Ui, doc: &Document, width: f32, look: &Look, preview: Option<(usize, u32)>) -> Layout {
    let mut blocks = Vec::with_capacity(doc.paragraphs.len());
    let mut y = 0.0f32;
    for (i, p) in doc.paragraphs.iter().enumerate() {
        if i > 0 {
            y += if matches!(p.kind, Kind::Heading(_)) { HEADING_GAP } else { PARA_GAP };
        }
        let mut left = f32::from(p.quote) * QUOTE_INDENT;
        if p.kind.is_list() || p.continued {
            // A later block of an item is under the item's text.
            left += f32::from(p.level + 1) * LIST_INDENT;
        }
        let avail = (width - left).max(40.0);
        let font = FontId::new(look.size_of(&p.kind), look.family.clone());
        let row_height = ui.fonts_mut(|f| f.row_height(&font));
        let block = match &p.kind {
            Kind::Image(id) => {
                let chosen = match preview {
                    Some((para, w)) if para == i => Some(w),
                    _ => p.width,
                };
                let size = picture_size(doc.image(id), chosen, avail);
                Block { top: y, height: size.y, left, galley: None, bold_overlay: None, image: Some(size), avail, row_height, len: 1 }
            }
            _ => {
                let (galley, overlay) = layout_paragraph(ui, p, avail, look);
                let height = galley.size().y.max(row_height);
                Block { top: y, height, left, galley: Some(galley), bold_overlay: overlay, image: None, avail, row_height, len: p.len() }
            }
        };
        y += block.height;
        blocks.push(block);
    }
    Layout { blocks, height: y }
}

fn layout_paragraph(ui: &Ui, p: &Paragraph, width: f32, look: &Look) -> (Arc<Galley>, Option<Arc<Galley>>) {
    let job = |overlay: bool| {
        let mut job = LayoutJob::default();
        job.wrap.max_width = width;
        job.keep_trailing_whitespace = true;
        if p.runs.is_empty() {
            job.append("", 0.0, look.format(&Format::default(), &p.kind, overlay));
        }
        for run in &p.runs {
            job.append(&run.text, 0.0, look.format(&run.format, &p.kind, overlay));
        }
        job
    };
    let galley = ui.fonts_mut(|f| f.layout_job(job(false)));
    let any_bold = matches!(p.kind, Kind::Heading(_)) || p.runs.iter().any(|r| r.format.bold);
    let overlay = (look.bold_family.is_none() && any_bold).then(|| ui.fonts_mut(|f| f.layout_job(job(true))));
    (galley, overlay)
}

impl Layout {
    /// The picture under `point` (relative to the widget's top left), if it is on one: its
    /// paragraph.
    fn picture_at(&self, point: Vec2) -> Option<usize> {
        self.blocks.iter().position(|b| b.image.is_some_and(|size| Rect::from_min_size(pos2(b.left, b.top), size).contains(point.to_pos2())))
    }

    /// The character under `point` (relative to the widget's top left), if it is on one: its
    /// paragraph and its offset.
    fn char_at(&self, point: Vec2) -> Option<Pos> {
        let index = self.blocks.iter().position(|b| point.y >= b.top && point.y < b.top + b.height)?;
        let block = self.blocks.get(index)?;
        if block.image.is_some() {
            return None;
        }
        let g = block.galley.as_ref()?;
        let local = pos2(point.x - block.left, point.y - block.top);
        let near = g.cursor_from_pos(local.to_vec2()).index.0;
        for i in [near.saturating_sub(1), near] {
            if i >= block.len {
                continue;
            }
            let a = g.pos_from_cursor(CCursor::new(i));
            let b = g.pos_from_cursor(CCursor::new(i + 1));
            // The character's box, when it starts and ends on the same row.
            if (a.min.y - b.min.y).abs() < 0.5 && Rect::from_min_max(a.min, pos2(b.min.x, a.max.y)).contains(local) {
                return Some(Pos::new(index, i));
            }
        }
        None
    }

    /// The position at `point` (relative to the widget's top left).
    fn pos_at(&self, point: Vec2) -> Pos {
        let index = self
            .blocks
            .iter()
            .position(|b| point.y < b.top + b.height + PARA_GAP * 0.5)
            .unwrap_or(self.blocks.len().saturating_sub(1));
        let Some(block) = self.blocks.get(index) else { return Pos::default() };
        if let Some(size) = block.image {
            return Pos::new(index, usize::from(point.x >= block.left + size.x * 0.5));
        }
        let Some(g) = &block.galley else { return Pos::new(index, 0) };
        let c = g.cursor_from_pos(vec2(point.x - block.left, point.y - block.top));
        Pos::new(index, c.index.0.min(block.len))
    }

    /// The caret's rectangle at `pos` (relative to the widget's top left).
    fn caret_rect(&self, pos: Pos) -> Rect {
        let Some(block) = self.blocks.get(pos.para) else { return Rect::from_min_size(Pos2::ZERO, vec2(0.0, 16.0)) };
        if let Some(size) = block.image {
            let x = block.left + if pos.offset == 0 { 0.0 } else { size.x };
            return Rect::from_min_max(pos2(x, block.top), pos2(x, block.top + size.y));
        }
        let Some(g) = &block.galley else { return Rect::from_min_size(pos2(block.left, block.top), vec2(0.0, block.row_height)) };
        let offset = pos.offset.min(galley_len(g));
        let r = g.pos_from_cursor(CCursor::new(offset));
        let r = if r.height() < 1.0 { Rect::from_min_size(r.min, vec2(0.0, block.row_height)) } else { r };
        r.translate(vec2(block.left, block.top))
    }

    /// The position a row up or down from `pos`, keeping `x`.
    fn vertical(&self, pos: Pos, x: f32, down: bool) -> Pos {
        let Some(block) = self.blocks.get(pos.para) else { return pos };
        if let Some(g) = &block.galley {
            let offset = pos.offset.min(galley_len(g));
            let row = g.layout_from_cursor(CCursor::new(offset)).row;
            let within = if down { row + 1 < g.rows.len() } else { row > 0 };
            if within {
                let (c, _) = if down { g.cursor_down_one_row(&CCursor::new(offset), Some(x - block.left)) } else { g.cursor_up_one_row(&CCursor::new(offset), Some(x - block.left)) };
                return Pos::new(pos.para, c.index.0.min(block.len));
            }
        }
        let target = if down { pos.para + 1 } else { pos.para.wrapping_sub(1) };
        let Some(next) = self.blocks.get(target) else {
            return if down { Pos::new(pos.para, block.len) } else { Pos::new(pos.para, 0) };
        };
        if let Some(size) = next.image {
            return Pos::new(target, usize::from(x >= next.left + size.x * 0.5));
        }
        let Some(g) = &next.galley else { return Pos::new(target, 0) };
        let row = if down { g.rows.first() } else { g.rows.last() };
        let y = row.map_or(0.0, |r| r.rect().center().y);
        let c = g.cursor_from_pos(vec2(x - next.left, y));
        Pos::new(target, c.index.0.min(next.len))
    }

    /// The start or end of the row `pos` is on.
    fn row_edge(&self, pos: Pos, end: bool) -> Pos {
        let Some(block) = self.blocks.get(pos.para) else { return pos };
        if block.image.is_some() {
            return Pos::new(pos.para, usize::from(end));
        }
        let Some(g) = &block.galley else { return pos };
        let offset = pos.offset.min(galley_len(g));
        let row = g.layout_from_cursor(CCursor::new(offset)).row;
        let start: usize = g.rows.iter().take(row).map(|r| r.char_count_including_newline().0).sum();
        let at = if end { start + g.rows.get(row).map_or(0, |r| r.char_count_excluding_newline().0) } else { start };
        Pos::new(pos.para, at.min(block.len))
    }
}

impl Resize {
    /// The width the drag gives with the pointer at `point` (from the widget's top left),
    /// keeping the proportions: from the way the pointer went furthest, the picture's top left
    /// staying where it is, between [`MIN_PICTURE_WIDTH`] and its `max`.
    fn width_at(&self, point: Vec2) -> u32 {
        let start = self.start;
        let ratio = (start.height() / start.width().max(1.0)).max(0.001);
        let from_x = if self.corner.right() { point.x - start.left() } else { start.right() - point.x };
        let tall = if self.corner.bottom() { point.y - start.top() } else { start.bottom() - point.y };
        let from_y = tall / ratio;
        let w = if (from_x - start.width()).abs() >= (from_y - start.width()).abs() { from_x } else { from_y };
        let lo = MIN_PICTURE_WIDTH as f32;
        w.max(lo).min(self.max.max(lo)).round() as u32
    }
}

/// What the pointer is on in a selected picture's overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OverlayHit {
    Corner(Corner),
    /// A button of the size bar: the width it gives (`None`: the picture's own).
    Size(Option<u32>),
    /// The size bar between its buttons.
    Bar,
}

/// A button of the size bar.
struct SizeButton {
    width: Option<u32>,
    rect: Rect,
    label: Arc<Galley>,
    /// The picture has that width.
    current: bool,
}

/// What a selected picture shows over it, from the widget's top left: an accent frame, a
/// handle at each corner, and a size bar above it (25 %, 50 %, 75 %, its own size).
struct Overlay {
    para: usize,
    image: Rect,
    /// The widest it can be made: its own width, and the text's.
    max: f32,
    bar: Rect,
    buttons: Vec<SizeButton>,
}

impl Overlay {
    fn hit(&self, point: Vec2) -> Option<OverlayHit> {
        let p = point.to_pos2();
        if let Some(c) = Corner::ALL.into_iter().find(|c| Rect::from_center_size(c.of(self.image), Vec2::splat(HANDLE_GRIP)).contains(p)) {
            return Some(OverlayHit::Corner(c));
        }
        if let Some(b) = self.buttons.iter().find(|b| b.rect.contains(p)) {
            return Some(OverlayHit::Size(b.width));
        }
        self.bar.contains(p).then_some(OverlayHit::Bar)
    }
}

/// The width the size bar's `percent` button gives `image`, at most `max` (the text's width):
/// `None` when that is its own.
fn preset_width(image: &picture::InlineImage, percent: u32, max: f32) -> Option<u32> {
    let wanted = u64::from(image.width) * u64::from(percent) / 100;
    let wanted = u32::try_from(wanted).unwrap_or(u32::MAX).min(max.max(1.0) as u32);
    image.fit_width(wanted)
}

/// The overlay of the picture of paragraph `para`, as laid out in `lay`; the size bar goes above
/// it when it can be seen there (below `top_seen`, from the widget's top), else inside it.
fn picture_overlay(ui: &Ui, doc: &Document, lay: &Layout, para: usize, look: &Look, top_seen: f32) -> Option<Overlay> {
    let block = lay.blocks.get(para)?;
    let size = block.image?;
    let p = doc.paragraph(para)?;
    let Kind::Image(id) = &p.kind else { return None };
    let image = doc.image(id)?;
    let rect = Rect::from_min_size(pos2(block.left, block.top), size);
    let mut choices: Vec<(Option<u32>, String)> = [25u32, 50, 75].into_iter().map(|k| (preset_width(image, k, block.avail), format!("{k}\u{a0}%"))).collect();
    choices.push((None, tr("Original").to_owned()));
    // The button of the width it has (the first, when two give the same).
    let current = match p.width {
        None => Some(choices.len() - 1),
        Some(w) => choices.iter().position(|(c, _)| *c == Some(w)),
    };
    let font = FontId::new(BAR_TEXT, look.family.clone());
    let labels: Vec<Arc<Galley>> = choices.iter().map(|(_, text)| ui.painter().layout_no_wrap(text.clone(), font.clone(), Color32::PLACEHOLDER)).collect();
    let button_h = labels.iter().map(|g| g.size().y).fold(0.0f32, f32::max) + 6.0;
    let bar_w = labels.iter().map(|g| g.size().x + 18.0).sum::<f32>() + 2.0 * labels.len().saturating_sub(1) as f32 + 6.0;
    let bar_h = button_h + 6.0;
    let above = rect.top() - BAR_GAP - bar_h;
    let bar_min = if above >= top_seen { pos2(rect.left(), above) } else { rect.left_top() + vec2(BAR_GAP, BAR_GAP) };
    let bar = Rect::from_min_size(bar_min, vec2(bar_w, bar_h));
    let mut x = bar.left() + 3.0;
    let mut buttons = Vec::with_capacity(labels.len());
    for (i, ((width, _), label)) in choices.into_iter().zip(labels).enumerate() {
        let w = label.size().x + 18.0;
        buttons.push(SizeButton { width, rect: Rect::from_min_size(pos2(x, bar.top() + 3.0), vec2(w, button_h)), label, current: current == Some(i) });
        x += w + 2.0;
    }
    Some(Overlay { para, image: rect, max: block.avail.min(image.width as f32), bar, buttons })
}

/// What a picture being resized says on it: `W × H px · N %` (its size as it will be sent, and
/// the part of its own width).
fn resize_label(doc: &Document, r: Resize) -> Option<String> {
    let Kind::Image(id) = &doc.paragraph(r.para)?.kind else { return None };
    let image = doc.image(id)?;
    let height = image.height_at(r.width);
    let own = u64::from(image.width.max(1));
    let percent = (u64::from(r.width) * 100 + own / 2) / own;
    Some(format!("{}\u{a0}×\u{a0}{height}\u{a0}px · {percent}\u{a0}%", r.width))
}

/// A selected picture's accent frame, corner handles and size bar; `label`: its size while a
/// corner is dragged; `hover`: where the pointer is (from the widget's top left).
fn paint_overlay(ui: &Ui, o: &Overlay, origin: Pos2, look: &Look, label: Option<&str>, hover: Option<Vec2>) {
    let painter = ui.painter();
    let visuals = ui.visuals();
    let accent = visuals.selection.stroke.color;
    let offset = origin.to_vec2();
    let image = o.image.translate(offset);
    painter.rect_stroke(image.expand(1.0), 3.0, Stroke::new(2.0, accent), StrokeKind::Outside);
    for c in Corner::ALL {
        let r = Rect::from_center_size(c.of(image), Vec2::splat(HANDLE));
        painter.rect_filled(r, 2.0, visuals.panel_fill);
        painter.rect_stroke(r, 2.0, Stroke::new(1.5, accent), StrokeKind::Inside);
    }
    let bar = o.bar.translate(offset);
    painter.rect_filled(bar, 8.0, visuals.window_fill);
    painter.rect_stroke(bar, 8.0, visuals.widgets.noninteractive.bg_stroke, StrokeKind::Inside);
    for b in &o.buttons {
        let r = b.rect.translate(offset);
        let pointed = hover.is_some_and(|h| b.rect.contains(h.to_pos2()));
        let (fill, text) = if b.current {
            (visuals.selection.bg_fill, visuals.selection.stroke.color)
        } else if pointed {
            (visuals.widgets.hovered.weak_bg_fill, visuals.text_color())
        } else {
            (Color32::TRANSPARENT, visuals.weak_text_color())
        };
        painter.rect_filled(r, 5.0, fill);
        painter.galley(r.center() - b.label.size() / 2.0, Arc::clone(&b.label), text);
    }
    if let Some(label) = label {
        let galley = painter.layout_no_wrap(label.to_owned(), FontId::new(11.5, look.family.clone()), Color32::WHITE);
        let size = galley.size() + vec2(14.0, 4.0);
        let r = Rect::from_min_size(image.right_bottom() - vec2(8.0, 8.0) - size, size);
        painter.rect_filled(r, 5.0, Color32::from_black_alpha(184));
        painter.galley(r.min + vec2(7.0, 2.0), galley, Color32::WHITE);
    }
}

/// The rich-text editor widget. The [`Editor`] holds the document and the selection; put the
/// widget in a `ScrollArea` for a long message (the caret is kept in view).
pub struct RichEditor<'a> {
    editor: &'a mut Editor,
    id: Option<Id>,
    min_height: f32,
    font_size: Option<f32>,
    bold_family: Option<FontFamily>,
    hint: Option<String>,
    read_only: bool,
}

impl<'a> RichEditor<'a> {
    pub fn new(editor: &'a mut Editor) -> Self {
        RichEditor { editor, id: None, min_height: 120.0, font_size: None, bold_family: None, hint: None, read_only: false }
    }

    /// Shows the document without changing it (a received message): text can be selected and
    /// copied (Ctrl+C, Ctrl+A), nothing typed, pasted or dropped changes it, and the links say
    /// when they are pointed at or clicked.
    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// The widget's id (one per compose window).
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    pub fn min_height(mut self, height: f32) -> Self {
        self.min_height = height;
        self
    }

    /// The text size (the body style's by default).
    pub fn font_size(mut self, size: f32) -> Self {
        self.font_size = Some(size);
        self
    }

    /// A bold font family the application registered; without one, bold is drawn twice, a little
    /// apart.
    pub fn bold_family(mut self, family: FontFamily) -> Self {
        self.bold_family = Some(family);
        self
    }

    /// Shown, faint, while the message is empty.
    pub fn hint_text(mut self, text: impl Into<String>) -> Self {
        self.hint = Some(text.into());
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let RichEditor { editor, id, min_height, font_size, bold_family, hint, read_only } = self;
        let id = id.unwrap_or_else(|| ui.make_persistent_id("mailalm-rich-editor"));
        editor.view.id = Some(id);
        let visuals = ui.visuals().clone();
        let body = egui::TextStyle::Body.resolve(ui.style());
        let look = Look {
            size: font_size.unwrap_or(body.size),
            family: body.family.clone(),
            bold_family,
            text: visuals.text_color(),
            strong: visuals.strong_text_color(),
            weak: visuals.weak_text_color(),
            link: visuals.hyperlink_color,
            dark: visuals.dark_mode,
        };
        let width = ui.available_width().max(80.0);
        let mut lay = layout(ui, editor.document(), width, &look, preview(&editor.view));
        let size = vec2(width, lay.height.max(min_height));
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let mut response = ui.interact(rect, id, Sense::click_and_drag());
        let origin = rect.min;
        let now = ui.input(|i| i.time);
        let revision = editor.revision();
        let selection = editor.selection();
        let previewed = preview(&editor.view);
        // How far up the size bar of a picture can go and be seen: never above the widget, whose
        // own clicks it takes.
        let top_seen = (ui.clip_rect().top() - origin.y).max(0.0);

        // A picture clicked (selected) shows its corners and its size bar while the editor has
        // the focus: their clicks and drags are the widget's own, taken before the text's.
        let overlay = if read_only || !ui.memory(|m| m.has_focus(id)) {
            None
        } else {
            editor.selected_picture().and_then(|para| picture_overlay(ui, editor.document(), &lay, para, &look, top_seen))
        };

        // The mouse; a read-only document's links.
        let hovered_link = if read_only {
            response.hover_pos().and_then(|p| lay.char_at(p - origin)).and_then(|pos| editor.link_at(pos)).map(|(link, text)| LinkHit { link, text })
        } else {
            None
        };
        if response.hovered() {
            let at = response.hover_pos().map(|p| p - origin);
            let icon = if hovered_link.is_some() {
                CursorIcon::PointingHand
            } else if let PicturePress::Resize(r) = editor.view.press {
                r.corner.cursor()
            } else {
                match at.and_then(|p| overlay.as_ref().and_then(|o| o.hit(p))) {
                    Some(OverlayHit::Corner(c)) => c.cursor(),
                    Some(OverlayHit::Size(_)) => CursorIcon::PointingHand,
                    Some(OverlayHit::Bar) => CursorIcon::Default,
                    None if !read_only && at.is_some_and(|p| lay.picture_at(p).is_some()) => CursorIcon::Default,
                    None => CursorIcon::Text,
                }
            };
            ui.set_cursor_icon(icon);
        }
        if read_only && response.clicked() && hovered_link.is_some() {
            editor.view.clicked_link = hovered_link.clone();
        }
        editor.view.hovered_link = hovered_link;
        if let Some(pointer) = response.interact_pointer_pos() {
            let point = pointer - origin;
            let pos = lay.pos_at(point);
            let shift = ui.input(|i| i.modifiers.shift);
            let pressed = response.hovered() && ui.input(|i| i.pointer.any_pressed());
            let hit = if pressed { overlay.as_ref().and_then(|o| o.hit(point).map(|h| (o, h))) } else { None };
            if let Some((o, hit)) = hit {
                editor.view.press = match hit {
                    OverlayHit::Corner(corner) => {
                        PicturePress::Resize(Resize { para: o.para, corner, start: o.image, width: o.image.width().round() as u32, max: o.max, moved: false })
                    }
                    OverlayHit::Size(w) => {
                        editor.set_picture_width(o.para, w);
                        PicturePress::Done
                    }
                    OverlayHit::Bar => PicturePress::Done,
                };
            } else if let PicturePress::Resize(mut r) = editor.view.press {
                let w = r.width_at(point);
                if w != r.width {
                    r.width = w;
                    r.moved = true;
                }
                editor.view.press = PicturePress::Resize(r);
            } else if editor.view.press == PicturePress::Done {
                // Nothing more until the pointer is released.
            } else if response.double_clicked() && !shift {
                editor.select_word_at(pos);
            } else if response.triple_clicked() && !shift {
                editor.select_paragraph(pos);
            } else if pressed {
                // A click on a picture selects it (Delete, typing or a cut then take it).
                match lay.picture_at(point).filter(|_| !shift && !read_only) {
                    Some(para) => {
                        editor.set_selection(Selection::new(Pos::new(para, 0), Pos::new(para, 1)));
                        editor.view.press = PicturePress::Picture(para);
                    }
                    None => editor.move_to(pos, shift),
                }
                ui.memory_mut(|m| {
                    m.request_focus(id);
                    m.interrupt_ime();
                });
                editor.view.preedit.clear();
            } else if ui.is_being_dragged(id) {
                // A picture pressed stays selected while the pointer is on it.
                let on_it = matches!(editor.view.press, PicturePress::Picture(para) if lay.picture_at(point) == Some(para));
                if !on_it {
                    editor.move_to(pos, true);
                }
            }
            editor.view.h_pos = None;
            editor.view.last_interaction = now;
        }
        // Escape gives a resize up; the pointer released ends the press, a resize then going in
        // the document as one undo step.
        if matches!(editor.view.press, PicturePress::Resize(_)) && ui.input(|i| i.key_pressed(Key::Escape)) {
            editor.view.press = PicturePress::Done;
        }
        if !ui.input(|i| i.pointer.any_down()) {
            if let PicturePress::Resize(r) = editor.view.press
                && r.moved
            {
                editor.set_picture_width(r.para, Some(r.width));
            }
            editor.view.press = PicturePress::Idle;
        }
        if editor.revision() != revision || preview(&editor.view) != previewed {
            lay = layout(ui, editor.document(), width, &look, preview(&editor.view));
        }

        // The keyboard and the input method.
        let focused = ui.memory(|m| m.has_focus(id));
        if focused && read_only {
            // Only copying.
            let events = ui.input(|i| i.filtered_events(&EventFilter::default()));
            for event in events {
                match event {
                    Event::Copy => {
                        if let Some(text) = editor.copy() {
                            ui.ctx().copy_text(text);
                        }
                    }
                    Event::Key { key: Key::A, pressed: true, modifiers, .. } if modifiers.command && !modifiers.alt => editor.select_all(),
                    _ => {}
                }
            }
        } else if focused {
            let filter = EventFilter { tab: true, horizontal_arrows: true, vertical_arrows: true, escape: false };
            ui.memory_mut(|m| m.set_focus_lock_filter(id, filter));
            let events = ui.input(|i| i.filtered_events(&filter));
            let mut stale = false;
            for event in events {
                if stale {
                    lay = layout(ui, editor.document(), width, &look, preview(&editor.view));
                    stale = false;
                }
                let before = editor.revision();
                handle_event(ui, editor, &lay, event);
                if editor.revision() != before {
                    stale = true;
                }
            }
            if stale {
                lay = layout(ui, editor.document(), width, &look, preview(&editor.view));
            }
        }

        let changed = editor.revision() != revision;
        if changed {
            response.mark_changed();
        }
        let moved = editor.selection() != selection;
        if changed || moved {
            editor.view.last_interaction = now;
        }
        let caret = lay.caret_rect(editor.selection().head).translate(origin.to_vec2());
        if focused && !read_only && (changed || moved) {
            ui.scroll_to_rect(caret.expand(4.0), None);
        }
        if (changed || moved) && lay.height.max(min_height) != size.y {
            ui.ctx().request_repaint();
        }

        // The selected picture's frame, corners and size bar, as the document is now; its size
        // written on it while a corner is dragged.
        let overlay = if read_only || !focused {
            None
        } else {
            editor.selected_picture().and_then(|para| picture_overlay(ui, editor.document(), &lay, para, &look, top_seen))
        };
        let size_label = match editor.view.press {
            PicturePress::Resize(r) => resize_label(editor.document(), r),
            _ => None,
        };
        let now_selection = editor.selection();
        let (doc, view) = editor.parts();
        paint(ui, doc, now_selection, &mut view.textures, &lay, &look, rect, hint.as_deref(), overlay.as_ref().map(|o| o.para));
        if let Some(o) = &overlay {
            paint_overlay(ui, o, origin, &look, size_label.as_deref(), response.hover_pos().map(|p| p - origin));
        }
        if focused && !read_only {
            // No caret beside a picture selected: its frame says where the typing goes.
            if ui.input(|i| i.focused) && overlay.is_none() {
                paint_text_cursor(ui, ui.painter(), caret, now - editor.view.last_interaction);
            }
            paint_preedit(ui, &editor.view.preedit, caret, &look);
            if !editor.view.was_focused || editor.view.ime_generation == 0 {
                editor.view.ime_generation = next_ime_generation();
            }
            let to_global = ui.ctx().layer_transform_to_global(ui.layer_id()).unwrap_or_default();
            let generation = editor.view.ime_generation;
            ui.output_mut(|o| {
                o.ime = Some(IMEOutput {
                    owner: id,
                    context_generation: generation,
                    purpose: IMEPurpose::Normal,
                    rect: to_global * rect,
                    cursor_rect: to_global * caret,
                    should_interrupt_composition: false,
                    reset_request: None,
                    change_cause: ImeChangeCause::Other,
                    surrounding_text: IMESurroundingText::Unavailable,
                });
            });
        } else {
            editor.view.preedit.clear();
        }
        editor.view.was_focused = focused;
        response
    }
}

/// One input event.
fn handle_event(ui: &Ui, editor: &mut Editor, lay: &Layout, event: Event) {
    let vertical = matches!(event, Event::Key { key: Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown, pressed: true, .. });
    if !vertical && matches!(event, Event::Key { pressed: true, .. } | Event::Text(_) | Event::Paste(_) | Event::PasteImage(_)) {
        editor.view.h_pos = None;
    }
    match event {
        Event::Text(text) => {
            if !text.is_empty() && text != "\n" && text != "\r" {
                editor.insert_text(&text);
            }
        }
        Event::Paste(text) => editor.paste_text(&text),
        // A picture alone on the clipboard (a screenshot, "Copy image"): egui gives its pixels.
        Event::PasteImage(image) => {
            let rgba: Vec<u8> = image.pixels.iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
            let [w, h] = image.size;
            editor.paste_image(u32::try_from(w).unwrap_or(u32::MAX), u32::try_from(h).unwrap_or(u32::MAX), &rgba);
        }
        Event::Copy => {
            if let Some(text) = editor.copy() {
                ui.ctx().copy_text(text);
            }
        }
        Event::Cut => {
            if let Some(text) = editor.cut() {
                ui.ctx().copy_text(text);
            }
        }
        Event::Ime(ime) => match ime {
            ImeEvent::Preedit { text, .. } => editor.view.preedit = text,
            ImeEvent::Commit(text) => {
                editor.view.preedit.clear();
                if !text.is_empty() && text != "\n" && text != "\r" {
                    editor.insert_text(&text);
                }
            }
            _ => {}
        },
        Event::Key { key, physical_key, pressed: true, modifiers, .. } => key_pressed(editor, lay, key, physical_key, modifiers),
        _ => {}
    }
}

fn key_pressed(editor: &mut Editor, lay: &Layout, key: Key, physical_key: Option<Key>, modifiers: Modifiers) {
    // Ctrl, but not AltGr (Ctrl+Alt on Windows), which types characters.
    let command = modifiers.command && !modifiers.alt;
    let shift = modifiers.shift;
    match key {
        Key::Enter => editor.enter(),
        Key::Backspace if command => editor.delete_word_backward(),
        Key::Backspace => editor.backspace(),
        Key::Delete if command => editor.delete_word_forward(),
        Key::Delete => editor.delete(),
        Key::ArrowLeft if command => editor.move_word_left(shift),
        Key::ArrowLeft => editor.move_left(shift),
        Key::ArrowRight if command => editor.move_word_right(shift),
        Key::ArrowRight => editor.move_right(shift),
        Key::ArrowUp | Key::ArrowDown | Key::PageUp | Key::PageDown => {
            let down = matches!(key, Key::ArrowDown | Key::PageDown);
            let steps = if matches!(key, Key::PageUp | Key::PageDown) { 15 } else { 1 };
            let mut pos = editor.selection().head;
            let x = editor.view.h_pos.unwrap_or_else(|| lay.caret_rect(pos).center().x);
            for _ in 0..steps {
                pos = lay.vertical(pos, x, down);
            }
            editor.move_to(pos, shift);
            editor.view.h_pos = Some(x);
        }
        Key::Home if command => editor.move_to_start(shift),
        Key::Home => {
            let pos = lay.row_edge(editor.selection().head, false);
            editor.move_to(pos, shift);
        }
        Key::End if command => editor.move_to_end(shift),
        Key::End => {
            let pos = lay.row_edge(editor.selection().head, true);
            editor.move_to(pos, shift);
        }
        Key::Tab => {
            if shift {
                editor.outdent();
            } else if !editor.indent() {
                editor.insert_text("\t");
            }
        }
        Key::A if command => editor.select_all(),
        Key::B if command => editor.toggle_mark(Mark::Bold),
        Key::I if command => editor.toggle_mark(Mark::Italic),
        Key::U if command => editor.toggle_mark(Mark::Underline),
        Key::K if command => editor.request_link(),
        Key::Z if command && shift => {
            editor.redo();
        }
        Key::Z if command => {
            editor.undo();
        }
        Key::Y if command => {
            editor.redo();
        }
        _ => {
            // Ctrl+Shift+7 and 8 by the key's place (on a French keyboard, Shift gives the digit).
            match physical_key.unwrap_or(key) {
                Key::Num7 if command && shift => editor.toggle_list(ListKind::Numbers),
                Key::Num8 if command && shift => editor.toggle_list(ListKind::Bullets),
                _ => {}
            }
        }
    }
}

/// The bullet of a list level.
fn bullet(level: u8) -> &'static str {
    match level % 3 {
        0 => "•",
        1 => "◦",
        _ => "▪",
    }
}

#[allow(clippy::too_many_arguments)]
fn paint(
    ui: &Ui,
    doc: &Document,
    selection: Selection,
    textures: &mut HashMap<String, Option<TextureHandle>>,
    lay: &Layout,
    look: &Look,
    rect: Rect,
    hint: Option<&str>,
    framed: Option<usize>,
) {
    let painter = ui.painter();
    let visuals = ui.visuals();
    let origin = rect.min;
    let clip = ui.clip_rect();
    let numbers = doc.list_numbers();
    let (sel_start, sel_end) = selection.range();
    let has_selection = sel_start != sel_end;
    let quote_color = visuals.weak_text_color().gamma_multiply(0.6);
    if doc.is_empty()
        && let Some(hint) = hint
    {
        painter.text(origin, Align2::LEFT_TOP, hint, FontId::new(look.size, look.family.clone()), look.weak);
    }
    for (i, (p, block)) in doc.paragraphs.iter().zip(&lay.blocks).enumerate() {
        let top = origin.y + block.top;
        if top > clip.max.y || top + block.height < clip.min.y {
            continue;
        }
        for d in 0..p.quote {
            let x = origin.x + f32::from(d) * QUOTE_INDENT + 3.0;
            painter.line_segment([pos2(x, top - PARA_GAP), pos2(x, top + block.height + PARA_GAP)], Stroke::new(2.0, quote_color));
        }
        let selected = (has_selection && sel_start.para <= i && i <= sel_end.para).then(|| {
            let from = if i == sel_start.para { sel_start.offset } else { 0 };
            let to = if i == sel_end.para { sel_end.offset } else { block.len };
            (from, to)
        });
        if p.kind.is_list() {
            let marker = match numbers.get(i).copied().flatten() {
                Some(n) => format!("{n}."),
                None => bullet(p.level).to_owned(),
            };
            painter.text(pos2(origin.x + block.left - 6.0, top), Align2::RIGHT_TOP, marker, FontId::new(look.size, look.family.clone()), look.text);
        }
        let at = pos2(origin.x + block.left, top);
        if let (Some(size), Kind::Image(id)) = (block.image, &p.kind) {
            let image_rect = Rect::from_min_size(at, size);
            match doc.image(id).and_then(|image| texture(ui, textures, image)) {
                Some(texture) => {
                    painter.image(texture.id(), image_rect, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
                }
                None => {
                    painter.rect_filled(image_rect, 2.0, visuals.extreme_bg_color);
                    painter.text(image_rect.center(), Align2::CENTER_CENTER, tr("Picture"), FontId::new(look.size, look.family.clone()), look.weak);
                }
            }
            // A picture selected alone has its frame instead (`framed`).
            if selected.is_some_and(|(a, b)| a < b) && framed != Some(i) {
                painter.rect_filled(image_rect, 0.0, visuals.selection.bg_fill.gamma_multiply(0.5));
            }
            continue;
        }
        let Some(galley) = &block.galley else { continue };
        let mut galley = Arc::clone(galley);
        if let Some((a, b)) = selected {
            let len = galley_len(&galley);
            let (a, b) = (a.min(len), b.min(len));
            if a < b {
                paint_text_selection(&mut galley, visuals, &CCursorRange::two(CCursor::new(a), CCursor::new(b)), None);
            }
            if i < sel_end.para {
                // The paragraph's end is selected too.
                let end = lay.caret_rect(Pos::new(i, block.len)).translate(origin.to_vec2());
                painter.rect_filled(Rect::from_min_size(end.min, vec2(5.0, end.height())), 0.0, visuals.selection.bg_fill);
            }
        }
        if let Some(overlay) = &block.bold_overlay {
            painter.galley(at + vec2(FAUX_BOLD_OFFSET, 0.0), Arc::clone(overlay), look.strong);
        }
        painter.galley(at, galley, look.text);
    }
}

/// The texture of a picture, decoded once.
pub(crate) fn texture(ui: &Ui, textures: &mut HashMap<String, Option<TextureHandle>>, image: &picture::InlineImage) -> Option<TextureHandle> {
    if let Some(cached) = textures.get(&image.content_id) {
        return cached.clone();
    }
    let handle = picture::decode(image, MAX_TEXTURE_SIDE).map(|(size, rgba)| {
        ui.ctx().load_texture(format!("mailalm-compose-{}", image.content_id), ColorImage::from_rgba_unmultiplied(size, &rgba), TextureOptions::LINEAR)
    });
    textures.insert(image.content_id.clone(), handle.clone());
    handle
}

/// The input method's composition, drawn at the caret, underlined.
fn paint_preedit(ui: &Ui, preedit: &str, caret: Rect, look: &Look) {
    if preedit.is_empty() {
        return;
    }
    let painter = ui.painter();
    let galley = painter.layout_no_wrap(preedit.to_owned(), FontId::new(look.size, look.family.clone()), look.text);
    let r = Rect::from_min_size(caret.min, galley.size());
    painter.rect_filled(r.expand(1.0), 2.0, ui.visuals().extreme_bg_color);
    painter.galley(r.min, galley, look.text);
    painter.line_segment([r.left_bottom(), r.right_bottom()], Stroke::new(1.0, look.text));
}

impl Editor {
    /// Read-only: the link under the pointer in the last frame, to say where it goes.
    pub fn hovered_link(&self) -> Option<&LinkHit> {
        self.view.hovered_link.as_ref()
    }

    /// Read-only: the link clicked since the last call, if any. The widget opens nothing: the
    /// window decides (and asks).
    pub fn take_clicked_link(&mut self) -> Option<LinkHit> {
        self.view.clicked_link.take()
    }
}

/// What [`toolbar`] keeps between frames.
#[derive(Clone, Debug, Default)]
pub struct ToolbarState {
    /// The link being typed, when the link prompt is open.
    link: Option<String>,
    error: Option<String>,
}

/// What the toolbar asks the window to do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarRequest {
    /// Pick a picture file and give it to [`Editor::insert_image`].
    InsertImage,
}

/// A heading level's name in the toolbar's menu.
fn heading_label(level: u8) -> &'static str {
    match level {
        1 => tr("Heading 1"),
        2 => tr("Heading 2"),
        _ => tr("Heading 3"),
    }
}

/// A palette colour's name in the toolbar's menu, in the interface's language.
fn color_label(c: Color) -> &'static str {
    match c {
        Color::Red => tr("Red"),
        Color::Orange => tr("Orange"),
        Color::Green => tr("Green"),
        Color::Blue => tr("Blue"),
        Color::Purple => tr("Purple"),
        Color::Gray => tr("Gray"),
    }
}

/// An icon of the formatting toolbar. The crate has no icon set of its own: the application draws
/// them ([`set_toolbar_look`]); without it, these buttons show short texts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ToolbarIcon {
    BulletList,
    NumberedList,
    Quote,
    Heading,
    Link,
    Colour,
    Picture,
    ClearFormatting,
    Undo,
    Redo,
}

/// How the application draws a toolbar icon: centred in the square `rect`, in `color`.
pub type IconPainter = fn(&egui::Painter, Rect, ToolbarIcon, Color32);

/// The application's look for the toolbar: its icons, and the font of the "B" button.
pub struct ToolbarLook {
    pub icons: IconPainter,
    /// The family of the "B" button (the application's bold font); the body's when `None`.
    pub bold: Option<FontFamily>,
}

static LOOK: std::sync::OnceLock<ToolbarLook> = std::sync::OnceLock::new();

/// Gives the toolbar the application's icons and bold font. Set once, as the app starts; later
/// calls are ignored.
pub fn set_toolbar_look(look: ToolbarLook) {
    let _ = LOOK.set(look);
}

/// The side of a toolbar button (the mockups' 30 points).
const TOOL: f32 = 30.0;
/// The side of a toolbar icon.
const TOOL_ICON: f32 = 16.0;

/// A flat toolbar button `width` wide, its face drawn by `face` (in the rect and the text colour);
/// filled when `selected` or pointed at.
fn tool_button(ui: &mut Ui, selected: bool, tip: &str, width: f32, face: impl FnOnce(&egui::Painter, Rect, Color32)) -> Response {
    let (rect, response) = ui.allocate_exact_size(vec2(width, TOOL), Sense::click());
    if ui.is_rect_visible(rect) {
        let visuals = ui.visuals();
        let fill = if selected {
            visuals.selection.bg_fill
        } else if response.hovered() && ui.is_enabled() {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            Color32::TRANSPARENT
        };
        let color = if ui.is_enabled() { visuals.text_color() } else { visuals.weak_text_color() };
        ui.painter().rect_filled(rect, 6.0, fill);
        face(ui.painter(), rect, color);
    }
    response.on_hover_text(tip)
}

/// A toolbar button with an icon (the application's), or `fallback` as its text without one.
fn icon_button(ui: &mut Ui, icon: ToolbarIcon, fallback: &str, selected: bool, tip: &str) -> Response {
    match LOOK.get().map(|l| l.icons) {
        Some(paint_icon) => tool_button(ui, selected, tip, TOOL, |p, r, c| paint_icon(p, Rect::from_center_size(r.center(), Vec2::splat(TOOL_ICON)), icon, c)),
        None => {
            let font = egui::TextStyle::Button.resolve(ui.style());
            let galley = ui.painter().layout_no_wrap(fallback.to_owned(), font, Color32::PLACEHOLDER);
            let width = (galley.size().x + 14.0).max(TOOL);
            tool_button(ui, selected, tip, width, move |p, r, c| {
                let at = r.center() - galley.size() / 2.0;
                p.galley(at, galley, c);
            })
        }
    }
}

/// A mark's button: its letter in its own style (B bold, I italic, U underlined, S struck).
fn mark_button(ui: &mut Ui, mark: Mark, selected: bool, tip: &str) -> Response {
    let body = egui::TextStyle::Body.resolve(ui.style());
    let family = match (mark, LOOK.get().and_then(|l| l.bold.clone())) {
        (Mark::Bold, Some(bold)) => bold,
        _ => body.family,
    };
    let letter = match mark {
        Mark::Bold => "B",
        Mark::Italic => "I",
        Mark::Underline => "U",
        Mark::Strike => "S",
    };
    tool_button(ui, selected, tip, TOOL, |p, r, c| {
        let line = Stroke::new(1.0, c);
        let format = TextFormat {
            font_id: FontId::new(14.0, family),
            color: c,
            italics: mark == Mark::Italic,
            underline: if mark == Mark::Underline { line } else { Stroke::NONE },
            strikethrough: if mark == Mark::Strike { line } else { Stroke::NONE },
            ..TextFormat::default()
        };
        let galley = p.layout_job(LayoutJob::single_section(letter.to_owned(), format));
        // Without a bold font, bold is drawn twice, a little apart (as in the editor).
        if mark == Mark::Bold && LOOK.get().is_none_or(|l| l.bold.is_none()) {
            p.galley(r.center() - galley.size() / 2.0 + vec2(FAUX_BOLD_OFFSET, 0.0), Arc::clone(&galley), c);
        }
        p.galley(r.center() - galley.size() / 2.0, galley, c);
    })
}

/// The thin line between groups of buttons.
fn divider(ui: &mut Ui) {
    let (rect, _) = ui.allocate_exact_size(vec2(13.0, TOOL), Sense::hover());
    let color = ui.visuals().widgets.noninteractive.bg_stroke.color;
    ui.painter().vline(rect.center().x, rect.center().y - 10.0..=rect.center().y + 10.0, Stroke::new(1.0, color));
}

/// The formatting toolbar: bold, italic, underline, strike, lists, quote, headings, link, colour,
/// picture, clear formatting, undo and redo. Ctrl+K in the editor opens its link prompt.
pub fn toolbar(ui: &mut Ui, editor: &mut Editor, state: &mut ToolbarState) -> Option<ToolbarRequest> {
    toolbar_with(ui, editor, state, |_| {})
}

/// [`toolbar`], with `trailing` drawn at the right end of its row (right to left).
pub fn toolbar_with(ui: &mut Ui, editor: &mut Editor, state: &mut ToolbarState, trailing: impl FnOnce(&mut Ui)) -> Option<ToolbarRequest> {
    let mut request = None;
    let mut acted = false;
    if editor.take_link_request() {
        state.link = Some(editor.link_at_caret().map(|l| l.as_str().to_owned()).unwrap_or_default());
        state.error = None;
    }
    let format = editor.current_format();
    let kind = editor.current_kind();
    let quoted = editor.document().paragraph(editor.selection().head.para).is_some_and(|p| p.quote > 0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        let marks = [
            (Mark::Bold, tr("Bold (Ctrl+B)")),
            (Mark::Italic, tr("Italic (Ctrl+I)")),
            (Mark::Underline, tr("Underline (Ctrl+U)")),
            (Mark::Strike, tr("Strikethrough")),
        ];
        for (mark, tip) in marks {
            if mark_button(ui, mark, format.has(mark), tip).clicked() {
                editor.toggle_mark(mark);
                acted = true;
            }
        }
        divider(ui);
        if icon_button(ui, ToolbarIcon::BulletList, tr("• List"), kind == Kind::Bullet, tr("Bulleted list (Ctrl+Shift+8)")).clicked() {
            editor.toggle_list(ListKind::Bullets);
            acted = true;
        }
        if icon_button(ui, ToolbarIcon::NumberedList, tr("1. List"), kind == Kind::Numbered, tr("Numbered list (Ctrl+Shift+7)")).clicked() {
            editor.toggle_list(ListKind::Numbers);
            acted = true;
        }
        if icon_button(ui, ToolbarIcon::Quote, tr("Quote"), quoted, tr("Quote")).clicked() {
            editor.toggle_quote();
            acted = true;
        }
        let heading = icon_button(ui, ToolbarIcon::Heading, tr("Heading"), matches!(kind, Kind::Heading(_)), tr("Heading"));
        let _ = egui::Popup::menu(&heading).show(|ui| {
            for level in 1..=3u8 {
                if ui.add(Button::selectable(kind == Kind::Heading(level), heading_label(level))).clicked() {
                    editor.toggle_heading(level);
                    acted = true;
                    ui.close();
                }
            }
            if ui.button(tr("Normal text")).clicked() {
                editor.set_normal();
                acted = true;
                ui.close();
            }
        });
        divider(ui);
        if icon_button(ui, ToolbarIcon::Link, tr("Link…"), format.link.is_some(), tr("Link (Ctrl+K)")).clicked() {
            state.link = Some(editor.link_at_caret().map(|l| l.as_str().to_owned()).unwrap_or_default());
            state.error = None;
        }
        if icon_button(ui, ToolbarIcon::Picture, tr("Picture…"), false, tr("Insert a picture")).clicked() {
            request = Some(ToolbarRequest::InsertImage);
        }
        let colour = icon_button(ui, ToolbarIcon::Colour, tr("Colour"), format.color.is_some(), tr("Colour"));
        let _ = egui::Popup::menu(&colour).show(|ui| {
            if ui.button(tr("Automatic")).clicked() {
                editor.set_color(None);
                acted = true;
                ui.close();
            }
            // Each colour as the text will show it in the theme shown (lighter on a dark one).
            let dark = ui.visuals().dark_mode;
            for c in Color::ALL {
                if ui.button(RichText::new(format!("■ {}", color_label(c))).color(shown_color(c, dark))).clicked() {
                    editor.set_color(Some(c));
                    acted = true;
                    ui.close();
                }
            }
        });
        if icon_button(ui, ToolbarIcon::ClearFormatting, tr("Clear formatting"), false, tr("Clear formatting")).clicked() {
            editor.clear_formatting();
            acted = true;
        }
        divider(ui);
        let undo = ui.add_enabled_ui(editor.can_undo(), |ui| icon_button(ui, ToolbarIcon::Undo, tr("Undo"), false, tr("Undo (Ctrl+Z)"))).inner;
        if undo.clicked() {
            editor.undo();
            acted = true;
        }
        let redo = ui.add_enabled_ui(editor.can_redo(), |ui| icon_button(ui, ToolbarIcon::Redo, tr("Redo"), false, tr("Redo (Ctrl+Y)"))).inner;
        if redo.clicked() {
            editor.redo();
            acted = true;
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), trailing);
    });

    let (mut apply, mut remove, mut close) = (false, false, false);
    if let Some(url) = state.link.as_mut() {
        ui.horizontal(|ui| {
            ui.label(tr("Link:"));
            let field = ui.add(TextEdit::singleline(url).hint_text("https://…").desired_width(300.0));
            if field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                apply = true;
            }
            if ui.button(tr("Apply")).clicked() {
                apply = true;
            }
            if editor.link_at_caret().is_some() && ui.button(tr("Remove")).clicked() {
                remove = true;
            }
            if ui.button(tr("Cancel")).clicked() {
                close = true;
            }
        });
        if let Some(error) = &state.error {
            ui.label(RichText::new(error).color(ui.visuals().error_fg_color));
        }
    }
    if apply {
        let typed = state.link.clone().unwrap_or_default();
        match Link::parse(&typed) {
            Some(link) => {
                if editor.selection().is_empty() && editor.link_at_caret().is_none() {
                    editor.insert_link(typed.trim(), link);
                } else {
                    editor.set_link(link);
                }
                close = true;
                acted = true;
            }
            None => state.error = Some(tr("Only https, http and mailto links can be put in a message.").to_owned()),
        }
    }
    if remove {
        editor.remove_link();
        close = true;
        acted = true;
    }
    if close {
        state.link = None;
        state.error = None;
    }
    if acted && let Some(id) = editor.view.id {
        ui.memory_mut(|m| m.request_focus(id));
    }
    request
}
