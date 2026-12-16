//! The egui side of a received message's HTML ([`MessageHtml`]): [`HtmlReader`] lays it out for
//! the width shown (again only when that width, the theme or the screen's scale changes), paints
//! its boxes, pictures and text, and lets the user select and copy its text. Its links say when
//! they are pointed at or clicked ([`MessageHtml::hovered_link`],
//! [`MessageHtml::take_clicked_link`]), as the editor's read-only view does: nothing is opened
//! here, the window checks the link and asks.
//!
//! - Colours: as the message gives them in the light theme. In the dark theme, the lightness of
//!   backgrounds, borders and text is inverted (a white page becomes dark, black text light), hue
//!   and saturation kept, and text keeps a contrast of 4.5 to 1 with what is painted under it
//!   ([`crate::css::dark_text`]). Pictures are never altered.
//! - A picture not shown (from the internet and not loaded, or missing): a framed box of the size
//!   the message declares, with its alternative text.
//! - Text: selected with the mouse (a double click takes a word, a triple click a paragraph),
//!   copied with Ctrl+C or the context menu; Ctrl+A selects all of it.
//! - Pictures shown: a click selects one (a frame around it), Ctrl+C then copies it at its own
//!   size; a right-click offers Copy picture and Save picture as…, also on one that is a link (a
//!   click on that one follows the link). Saving is the window's
//!   ([`MessageHtml::take_picture_to_save`]): nothing is written here.
//! - Wider than the pane (a table's narrowest columns): it scrolls sideways.

use std::collections::HashMap;
use std::sync::Arc;

use egui::text::{CCursor, CCursorRange, Galley, LayoutJob, TextFormat};
use egui::text_selection::visuals::paint_text_selection;
use egui::{
    Align, Align2, Button, Color32, CursorIcon, Event, EventFilter, FontFamily, FontId, Id, Key, Pos2, Rect, Response, ScrollArea, Sense, Stroke,
    StrokeKind, TextureHandle, Ui, Vec2, pos2, vec2,
};

use crate::css::{self, HAlign, Rgba};
use crate::html_layout::{self, Laid, Measure};
use crate::html_view::{Doc, MessageHtml, RunStyle, TextPiece};
use crate::picture::InlineImage;
use crate::tr;
use crate::widget::{LinkHit, galley_len, texture};

/// The narrowest width laid out.
const MIN_WIDTH: f32 = 80.0;

/// The step the message's text sizes are drawn at, in points. egui's font atlas keeps the glyphs
/// of every size it has drawn (one texture, as wide as the GPU allows, 8192 pixels here, and as
/// high as it needs) until it is 80 % full: up to 8192 × 8192 pixels, 256 MB in memory and as
/// much on the GPU, uploaded again whole each time it doubles. A message's sizes may be any
/// number (`11pt` is 14.666…, `1.17em`, `90%`…): each new one drew its glyphs again, and the
/// atlas grew as the user read mail for hours. Drawn rounded to half a point, there are at most
/// 81 sizes between [`css::MIN_FONT`] and [`css::MAX_FONT`], and the difference is not seen.
const SIZE_STEP: f32 = 0.5;

/// A message's text size as drawn: rounded to [`SIZE_STEP`].
pub(crate) fn drawn_size(size: f32) -> f32 {
    (size / SIZE_STEP).round() * SIZE_STEP
}

/// A place in the text: a placed piece (its index in the layout) and a character in it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Spot {
    text: usize,
    ch: usize,
}

/// A layout kept for the frames that show the same width, theme and scale.
struct Cached {
    key: (u32, bool, [u8; 4], u32, bool),
    laid: Laid,
    /// One per placed piece of text.
    galleys: Vec<Arc<Galley>>,
    /// Where each galley is painted from (its alignment's anchor), from the layout's top left.
    anchors: Vec<Pos2>,
    /// What each galley covers, from the layout's top left.
    rects: Vec<Rect>,
}

/// What [`HtmlReader`] keeps between frames (inside the [`MessageHtml`]).
#[derive(Default)]
pub(crate) struct ReaderState {
    cache: Option<Cached>,
    /// The pictures' textures, by content id (`None`: it could not be decoded).
    pub(crate) textures: HashMap<String, Option<TextureHandle>>,
    anchor: Spot,
    head: Spot,
    /// The link under the pointer in the last frame.
    hovered: Option<LinkHit>,
    /// The link clicked, until the window takes it.
    clicked: Option<LinkHit>,
    /// The picture selected, by its index in the document's pictures (never with text selected).
    pub(crate) picture: Option<usize>,
    /// The picture the context menu was opened on.
    pub(crate) menu: Option<usize>,
    /// The picture to save, until the window takes it.
    to_save: Option<InlineImage>,
}

impl MessageHtml {
    /// The link under the pointer in the last frame, to say where it goes.
    pub fn hovered_link(&self) -> Option<&LinkHit> {
        self.state.hovered.as_ref()
    }

    /// The link clicked since the last call, if any. Nothing is opened here: the window decides
    /// (and asks).
    pub fn take_clicked_link(&mut self) -> Option<LinkHit> {
        self.state.clicked.take()
    }

    /// The picture the user asked to save since the last call, if any. Nothing is written here:
    /// the window asks where.
    pub fn take_picture_to_save(&mut self) -> Option<InlineImage> {
        self.state.to_save.take()
    }

    /// Takes over the pictures `old` (the same message, laid out before more of its web pictures
    /// came) has already decoded, by content id: the window builds the message again each time
    /// some arrive, and each picture was decoded and uploaded to the GPU again then (a message of
    /// 30 pictures arriving one by one: hundreds of textures made and freed). Those `old` had and
    /// this one no longer shows are freed with it. The picture selected stays selected.
    pub fn keep_pictures_of(&mut self, old: MessageHtml) {
        // The same HTML names the same pictures, in the same order, loaded or not.
        if self.doc.pictures.len() == old.doc.pictures.len() {
            self.state.picture = old.state.picture;
            self.state.menu = old.state.menu;
        }
        let shown: std::collections::HashSet<&str> = self.doc.images.iter().map(|i| i.content_id.as_str()).collect();
        let mut textures = old.state.textures;
        textures.retain(|id, _| shown.contains(id.as_str()));
        self.state.textures = textures;
    }
}

/// How the message's colours and fonts are shown.
struct Look {
    dark: bool,
    /// The pane's colour, under what the message does not paint.
    pane: Rgba,
    bold: Option<FontFamily>,
}

fn color32(c: Rgba) -> Color32 {
    let [r, g, b, a] = c.0;
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

impl Look {
    /// A background or a border as shown.
    fn background(&self, c: Rgba) -> Rgba {
        if self.dark { css::dark_background(c) } else { c }
    }

    /// What is painted under text: its own background, its block's, or the pane.
    fn under(&self, under: Option<Rgba>) -> Rgba {
        match under.filter(|c| c.0[3] > 0) {
            Some(c) => self.background(c),
            None => self.pane,
        }
    }

    fn format(&self, run: &RunStyle, under: Option<Rgba>) -> TextFormat {
        let family = if run.mono {
            FontFamily::Monospace
        } else {
            match (&self.bold, run.bold) {
                (Some(bold), true) => bold.clone(),
                _ => FontFamily::Proportional,
            }
        };
        let painted = self.under(run.background.or(under));
        let color = color32(if self.dark { css::dark_text(run.color, painted) } else { run.color });
        let line = Stroke::new((run.size / 14.0).clamp(1.0, 2.0), color);
        TextFormat {
            font_id: FontId::new(drawn_size(run.size), family),
            color,
            background: run.background.map_or(Color32::TRANSPARENT, |c| color32(self.background(c))),
            italics: run.italic,
            underline: if run.underline { line } else { Stroke::NONE },
            strikethrough: if run.strike { line } else { Stroke::NONE },
            line_height: run.line_height,
            ..TextFormat::default()
        }
    }

    /// A piece's text laid out `wrap` wide: aligned as its paragraph when it wraps, from the
    /// left on one row.
    fn job(&self, p: &TextPiece, wrap: f32) -> LayoutJob {
        let mut job = LayoutJob::default();
        job.wrap.max_width = wrap;
        job.halign = if wrap.is_finite() { align(p.align) } else { Align::LEFT };
        for run in &p.runs {
            job.append(&run.text, 0.0, self.format(&run.style, p.under));
        }
        if p.runs.is_empty() {
            let format = TextFormat { font_id: FontId::proportional(drawn_size(p.size.max(css::MIN_FONT))), ..TextFormat::default() };
            job.append("", 0.0, format);
        }
        job
    }
}

fn align(a: HAlign) -> Align {
    match a {
        HAlign::Left => Align::LEFT,
        HAlign::Center => Align::Center,
        HAlign::Right => Align::RIGHT,
    }
}

/// egui's fonts as the layout's measure; the galleys are kept for painting.
struct Fonts<'a> {
    ui: &'a Ui,
    pieces: &'a [TextPiece],
    look: &'a Look,
    galleys: HashMap<(usize, u32), Arc<Galley>>,
}

impl Fonts<'_> {
    fn galley(&mut self, piece: usize, wrap: f32) -> Option<Arc<Galley>> {
        let key = (piece, wrap.to_bits());
        if let Some(g) = self.galleys.get(&key) {
            return Some(Arc::clone(g));
        }
        let job = self.look.job(self.pieces.get(piece)?, wrap);
        let galley = self.ui.fonts_mut(|f| f.layout_job(job));
        self.galleys.insert(key, Arc::clone(&galley));
        Some(galley)
    }
}

impl Measure for Fonts<'_> {
    fn text(&mut self, piece: usize, wrap: f32) -> Vec2 {
        if wrap <= 0.0 {
            // egui breaks a word wider than the space between its characters: the narrowest a
            // piece takes is measured as its longest word on one row instead.
            return self.galley(piece, f32::INFINITY).map_or(Vec2::ZERO, |g| vec2(widest_word(&g), g.size().y));
        }
        self.galley(piece, wrap).map_or(Vec2::ZERO, |g| g.size())
    }

    fn label(&mut self, text: &str, size: f32) -> Vec2 {
        self.ui.fonts_mut(|f| f.layout_no_wrap(text.to_owned(), FontId::proportional(size), Color32::PLACEHOLDER)).size()
    }
}

/// The width of the widest word (characters between white space) of a galley.
fn widest_word(g: &Galley) -> f32 {
    let mut widest = 0.0f32;
    for row in &g.rows {
        let mut word: Option<(f32, f32)> = None;
        for glyph in &row.glyphs {
            if glyph.chr.is_whitespace() {
                word = None;
                continue;
            }
            let (left, right) = (glyph.pos.x, glyph.pos.x + glyph.advance_width);
            let (lo, hi) = word.map_or((left, right), |(lo, hi)| (lo.min(left), hi.max(right)));
            word = Some((lo, hi));
            widest = widest.max(hi - lo);
        }
    }
    widest
}

/// The message's layout for `key`, made if the one kept is for another.
fn ensure_layout(ui: &Ui, doc: &Doc, cache: &mut Option<Cached>, key: (u32, bool, [u8; 4], u32, bool), width: f32, look: &Look) {
    if cache.as_ref().is_some_and(|c| c.key == key) {
        return;
    }
    let mut fonts = Fonts { ui, pieces: &doc.pieces, look, galleys: HashMap::new() };
    let laid = html_layout::layout(doc, width, &mut fonts);
    let mut galleys = Vec::with_capacity(laid.texts.len());
    let mut anchors = Vec::with_capacity(laid.texts.len());
    let mut rects = Vec::with_capacity(laid.texts.len());
    for t in &laid.texts {
        let galley = fonts.galley(t.piece, t.wrap).unwrap_or_else(|| ui.fonts_mut(|f| f.layout_job(LayoutJob::default())));
        let piece_align = doc.pieces.get(t.piece).map_or(HAlign::Left, |p| p.align);
        let dx = if t.wrap.is_finite() {
            match piece_align {
                HAlign::Left => 0.0,
                HAlign::Center => t.wrap / 2.0,
                HAlign::Right => t.wrap,
            }
        } else {
            0.0
        };
        let anchor = t.pos + vec2(dx, 0.0);
        rects.push(galley.rect.translate(anchor.to_vec2()));
        anchors.push(anchor);
        galleys.push(galley);
    }
    *cache = Some(Cached { key, laid, galleys, anchors, rects });
}

/// The received message's HTML shown in the reading pane: put it in a vertical `ScrollArea`.
pub struct HtmlReader<'a> {
    html: &'a mut MessageHtml,
    id: Option<Id>,
    bold_family: Option<FontFamily>,
    background: Option<Color32>,
}

impl<'a> HtmlReader<'a> {
    pub fn new(html: &'a mut MessageHtml) -> Self {
        HtmlReader { html, id: None, bold_family: None, background: None }
    }

    /// The widget's id (one per message shown).
    pub fn id(mut self, id: Id) -> Self {
        self.id = Some(id);
        self
    }

    /// A bold font family the application registered; without one, bold text is drawn in the
    /// regular font.
    pub fn bold_family(mut self, family: FontFamily) -> Self {
        self.bold_family = Some(family);
        self
    }

    /// The colour the message is shown on (the pane's), which the dark theme's text keeps its
    /// contrast with; egui's panel colour by default.
    pub fn background(mut self, color: Color32) -> Self {
        self.background = Some(color);
        self
    }

    pub fn show(self, ui: &mut Ui) -> Response {
        let HtmlReader { html, id, bold_family, background } = self;
        let id = id.unwrap_or_else(|| ui.make_persistent_id("mailalm-html-reader"));
        let visuals = ui.visuals();
        let pane = background.unwrap_or(visuals.panel_fill);
        let look = Look { dark: visuals.dark_mode, pane: Rgba(pane.to_srgba_unmultiplied()), bold: bold_family };
        let width = ui.available_width().max(MIN_WIDTH);
        let key = (width.to_bits(), look.dark, look.pane.0, ui.ctx().pixels_per_point().to_bits(), look.bold.is_some());
        let MessageHtml { doc, state } = html;
        ensure_layout(ui, doc, &mut state.cache, key, width, &look);
        let wide = state.cache.as_ref().is_some_and(|c| c.laid.size.x > width + 0.5);
        if wide {
            ScrollArea::horizontal().id_salt("mailalm-html-reader-sideways").auto_shrink([false, true]).show(ui, |ui| interact(ui, doc, state, id, &look)).inner
        } else {
            interact(ui, doc, state, id, &look)
        }
    }
}

/// The selection in order.
fn ordered(state: &ReaderState) -> (Spot, Spot) {
    if state.anchor <= state.head { (state.anchor, state.head) } else { (state.head, state.anchor) }
}

/// The selected text: the pieces of a row apart by tabs, the rows by line breaks.
fn selected_text(doc: &Doc, c: &Cached, from: Spot, to: Spot) -> String {
    let mut out = String::new();
    let mut previous: Option<f32> = None;
    for i in from.text..=to.text {
        let (Some(t), Some(rect)) = (c.laid.texts.get(i), c.rects.get(i)) else { break };
        let Some(piece) = doc.pieces.get(t.piece) else { continue };
        let a = if i == from.text { from.ch } else { 0 };
        let b = if i == to.text { to.ch } else { piece.chars };
        if let Some(y) = previous {
            out.push(if (rect.min.y - y).abs() < 2.0 { '\t' } else { '\n' });
        }
        previous = Some(rect.min.y);
        out.extend(piece.text().chars().skip(a).take(b.saturating_sub(a)));
    }
    out
}

/// The place in the text at `p` (from the layout's top left): in the piece under it, or the
/// nearest one.
fn spot_at(c: &Cached, p: Pos2) -> Option<Spot> {
    let mut best: Option<(usize, f32)> = None;
    for (i, r) in c.rects.iter().enumerate() {
        let d = r.distance_sq_to_pos(p);
        if d <= 0.0 {
            best = Some((i, 0.0));
            break;
        }
        if best.is_none_or(|(_, b)| d < b) {
            best = Some((i, d));
        }
    }
    let (i, _) = best?;
    let (g, anchor) = (c.galleys.get(i)?, c.anchors.get(i)?);
    let ch = g.cursor_from_pos(p - *anchor).index.0.min(galley_len(g));
    Some(Spot { text: i, ch })
}

/// The character under `p` in placed piece `i`, if `p` is on one.
fn char_at(c: &Cached, i: usize, p: Pos2) -> Option<usize> {
    let (g, anchor) = (c.galleys.get(i)?, c.anchors.get(i)?);
    let local = pos2(p.x - anchor.x, p.y - anchor.y);
    let len = galley_len(g);
    let near = g.cursor_from_pos(local.to_vec2()).index.0;
    for k in [near.saturating_sub(1), near] {
        if k >= len {
            continue;
        }
        let a = g.pos_from_cursor(CCursor::new(k));
        let b = g.pos_from_cursor(CCursor::new(k + 1));
        // The character's box, when it starts and ends on the same row.
        if (a.min.y - b.min.y).abs() < 0.5 && Rect::from_min_max(a.min, pos2(b.min.x, a.max.y)).contains(local) {
            return Some(k);
        }
    }
    None
}

/// The link at `p` (from the layout's top left): a linked character, or a button's box or a
/// linked picture. Its text is the whole link's seen text ([`Doc::link_text`]), not only the part
/// pointed at.
fn link_at(doc: &Doc, c: &Cached, p: Pos2) -> Option<LinkHit> {
    let in_text = c.rects.iter().enumerate().filter(|(_, r)| r.contains(p)).find_map(|(i, _)| {
        let ch = char_at(c, i, p)?;
        let piece_index = c.laid.texts.get(i)?.piece;
        let piece = doc.pieces.get(piece_index)?;
        let mut start = 0;
        for run in &piece.runs {
            let len = run.text.chars().count();
            if ch < start + len {
                let index = run.style.link?;
                let link = doc.links.get(index as usize)?;
                return Some(LinkHit { link: link.clone(), text: doc.link_text(index) });
            }
            start += len;
        }
        None
    });
    if in_text.is_some() {
        return in_text;
    }
    c.laid.links.iter().rev().find(|a| a.rect.contains(p)).and_then(|a| {
        let link = doc.links.get(a.link as usize)?;
        Some(LinkHit { link: link.clone(), text: doc.link_text(a.link) })
    })
}

/// The picture placed at `p` (from the layout's top left), by its index in the document's
/// pictures: one that is shown, not the box of a picture blocked or missing.
pub(crate) fn picture_at(doc: &Doc, laid: &Laid, p: Pos2) -> Option<usize> {
    let shown = |picture: usize| doc.pictures.get(picture).is_some_and(|pic| pic.shown.is_some());
    laid.pictures.iter().rev().find(|placed| placed.rect.contains(p) && shown(placed.picture)).map(|placed| placed.picture)
}

/// The image of picture `picture`, once it is drawn (one that could not be decoded is a box).
fn drawn<'d>(doc: &'d Doc, textures: &HashMap<String, Option<TextureHandle>>, picture: usize) -> Option<&'d InlineImage> {
    let image = doc.images.get(doc.pictures.get(picture)?.shown?)?;
    textures.get(&image.content_id)?.is_some().then_some(image)
}

/// The word around character `ch` of `text`: its start and end, in characters.
pub(crate) fn word_bounds(text: &str, ch: usize) -> (usize, usize) {
    let chars: Vec<char> = text.chars().collect();
    let is_word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '’';
    let at = ch.min(chars.len());
    if !chars.get(at).copied().is_some_and(is_word) && !at.checked_sub(1).and_then(|i| chars.get(i)).copied().is_some_and(is_word) {
        return (at, (at + 1).min(chars.len()));
    }
    let mut start = at;
    while start > 0 && chars.get(start - 1).copied().is_some_and(is_word) {
        start -= 1;
    }
    let mut end = at;
    while chars.get(end).copied().is_some_and(is_word) {
        end += 1;
    }
    (start, end)
}

/// The widget's mouse, keyboard and painting, in the space it takes.
fn interact(ui: &mut Ui, doc: &Doc, state: &mut ReaderState, id: Id, look: &Look) -> Response {
    let size = state.cache.as_ref().map_or(Vec2::ZERO, |c| c.laid.size);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    let response = ui.interact(rect, id, Sense::click_and_drag());
    let Some(cache) = state.cache.as_ref() else { return response };
    let origin = rect.min;
    let last = cache.laid.texts.len().checked_sub(1).map(|i| Spot { text: i, ch: cache.laid.texts.get(i).and_then(|t| doc.pieces.get(t.piece)).map_or(0, |p| p.chars) });

    // The pointer: links and pictures, then the selection.
    let local = |p: Pos2| pos2(p.x - origin.x, p.y - origin.y);
    let hovered = response.hover_pos().and_then(|p| link_at(doc, cache, local(p)));
    if response.hovered() {
        let on_picture = || !response.dragged() && response.hover_pos().is_some_and(|p| picture_at(doc, &cache.laid, local(p)).is_some());
        ui.set_cursor_icon(if hovered.is_some() {
            CursorIcon::PointingHand
        } else if on_picture() {
            CursorIcon::Default
        } else {
            CursorIcon::Text
        });
    }
    if response.clicked() && hovered.is_some() {
        state.clicked = hovered.clone();
    }
    let on_link = hovered.is_some();
    state.hovered = hovered;
    let pointer = response.interact_pointer_pos().map(local);
    // The picture under the pointer, when it presses, clicks or drags.
    let pointed = pointer.and_then(|p| picture_at(doc, &cache.laid, p)).filter(|i| drawn(doc, &state.textures, *i).is_some());
    let shift = ui.input(|i| i.modifiers.shift);
    let pressed = response.hovered() && ui.input(|i| i.pointer.primary_pressed());
    if pressed && pointer.is_some() {
        // A picture that is a link is not selected by a click, which follows the link.
        state.picture = pointed.filter(|_| !shift && !on_link);
        ui.memory_mut(|m| m.request_focus(id));
    }
    if response.secondary_clicked() {
        state.menu = pointed;
        // Selected too, unless text is: the menu then offers to copy either.
        if pointed.is_some() && state.anchor == state.head {
            state.picture = pointed;
            ui.memory_mut(|m| m.request_focus(id));
        }
    }
    // A drag that stays within the picture selected selects no text.
    let within = pointed.is_some() && pointed == state.picture;
    if let Some(spot) = pointer.and_then(|p| spot_at(cache, p)) {
        let piece = cache.laid.texts.get(spot.text).and_then(|t| doc.pieces.get(t.piece));
        if pointed.is_some() && (response.double_clicked() || response.triple_clicked()) {
            // No word nor paragraph to take on a picture.
        } else if response.triple_clicked() && !shift {
            state.anchor = Spot { text: spot.text, ch: 0 };
            state.head = Spot { text: spot.text, ch: piece.map_or(0, |p| p.chars) };
        } else if response.double_clicked() && !shift {
            let (a, b) = word_bounds(&piece.map(TextPiece::text).unwrap_or_default(), spot.ch);
            state.anchor = Spot { text: spot.text, ch: a };
            state.head = Spot { text: spot.text, ch: b };
        } else if pressed {
            state.head = spot;
            if !shift {
                state.anchor = spot;
            }
        } else if ui.is_being_dragged(id) && !within {
            state.head = spot;
        }
    }

    // The keyboard: copying and selecting all.
    let (from, to) = ordered(state);
    let selected = from != to;
    if selected {
        state.picture = None;
    }
    let picture = state.picture.filter(|i| drawn(doc, &state.textures, *i).is_some());
    let menu = state.menu.filter(|i| drawn(doc, &state.textures, *i).is_some());
    let mut copy = false;
    let mut copy_picture = None;
    let mut save_picture = None;
    let mut select_all = false;
    if ui.memory(|m| m.has_focus(id)) {
        for event in ui.input(|i| i.filtered_events(&EventFilter::default())) {
            match event {
                Event::Copy => copy = true,
                Event::Key { key: Key::A, pressed: true, modifiers, .. } if modifiers.command && !modifiers.alt => select_all = true,
                _ => {}
            }
        }
    }
    let _ = response.context_menu(|ui| {
        if menu.is_some() {
            if ui.button(tr("Copy picture")).clicked() {
                copy_picture = menu;
                ui.close();
            }
            if ui.button(tr("Save picture as…")).clicked() {
                save_picture = menu;
                ui.close();
            }
            ui.separator();
        }
        // What Ctrl+C does; on a picture, only for the text selected.
        if (selected || menu.is_none()) && ui.add_enabled(selected || picture.is_some(), Button::new(tr("Copy"))).clicked() {
            copy = true;
            ui.close();
        }
        if ui.button(tr("Select all")).clicked() {
            select_all = true;
            ui.close();
        }
    });
    if copy && selected {
        ui.ctx().copy_text(selected_text(doc, cache, from, to));
    } else if copy {
        copy_picture = picture;
    }
    // At its own size, whatever the size it is shown at.
    if let Some(pixels) = copy_picture.and_then(|i| drawn(doc, &state.textures, i)).and_then(InlineImage::pixels) {
        ui.ctx().copy_image(pixels);
    }
    if let Some(image) = save_picture.and_then(|i| drawn(doc, &state.textures, i)) {
        state.to_save = Some(image.clone());
    }
    if select_all && let Some(end) = last {
        state.anchor = Spot::default();
        state.head = end;
        state.picture = None;
        ui.memory_mut(|m| m.request_focus(id));
    }

    let (from, to) = ordered(state);
    paint(ui, doc, cache, &mut state.textures, look, origin, (from != to).then_some((from, to)));
    if let Some(placed) = state.picture.and_then(|i| cache.laid.pictures.iter().find(|p| p.picture == i)) {
        // Selected: framed as the editor frames one.
        let frame = placed.rect.translate(origin.to_vec2()).expand(1.0);
        ui.painter().rect_stroke(frame, 3.0, Stroke::new(2.0, ui.visuals().selection.stroke.color), StrokeKind::Outside);
    }
    response
}

/// Paints the boxes, the pictures and the text (the selection over it).
fn paint(ui: &Ui, doc: &Doc, c: &Cached, textures: &mut HashMap<String, Option<TextureHandle>>, look: &Look, origin: Pos2, selection: Option<(Spot, Spot)>) {
    let painter = ui.painter();
    let clip = ui.clip_rect();
    let o = origin.to_vec2();
    for b in &c.laid.boxes {
        let r = b.rect.translate(o);
        if !r.intersects(clip) {
            continue;
        }
        if let Some(fill) = b.fill {
            painter.rect_filled(r, b.radius, color32(look.background(fill)));
        }
        let [top, right, bottom, left] = b.border;
        if b.border.iter().all(|s| s.0 <= 0.0) {
            continue;
        }
        if b.radius > 0.0 && b.border.iter().all(|s| *s == top) {
            painter.rect_stroke(r, b.radius, Stroke::new(top.0, color32(look.background(top.1))), StrokeKind::Inside);
            continue;
        }
        let sides = [
            (top, Rect::from_min_max(r.min, pos2(r.max.x, r.min.y + top.0))),
            (right, Rect::from_min_max(pos2(r.max.x - right.0, r.min.y), r.max)),
            (bottom, Rect::from_min_max(pos2(r.min.x, r.max.y - bottom.0), r.max)),
            (left, Rect::from_min_max(r.min, pos2(r.min.x + left.0, r.max.y))),
        ];
        for ((width, color), strip) in sides {
            if width > 0.0 {
                painter.rect_filled(strip, 0.0, color32(look.background(color)));
            }
        }
    }
    let visuals = ui.visuals();
    for p in &c.laid.pictures {
        let r = p.rect.translate(o);
        if !r.intersects(clip) || r.width() < 1.0 || r.height() < 1.0 {
            continue;
        }
        let Some(picture) = doc.pictures.get(p.picture) else { continue };
        match picture.shown.and_then(|i| doc.images.get(i)).and_then(|image| texture(ui, textures, image)) {
            Some(texture) => {
                painter.image(texture.id(), r, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
            }
            None if r.width() >= 8.0 && r.height() >= 8.0 => {
                // As eM Client's: a framed box with the picture's alternative text.
                painter.rect_filled(r, 2.0, visuals.extreme_bg_color);
                painter.rect_stroke(r, 2.0, Stroke::new(1.0, visuals.weak_text_color().gamma_multiply(0.5)), StrokeKind::Inside);
                if !picture.alt.is_empty() {
                    painter.with_clip_rect(r.intersect(clip)).text(r.min + vec2(6.0, 4.0), Align2::LEFT_TOP, &picture.alt, FontId::proportional(12.0), visuals.weak_text_color());
                }
            }
            None => {}
        }
    }
    for (i, (galley, (anchor, rect))) in c.galleys.iter().zip(c.anchors.iter().zip(&c.rects)).enumerate() {
        if !rect.translate(o).intersects(clip) {
            continue;
        }
        let mut galley = Arc::clone(galley);
        if let Some((from, to)) = selection
            && from.text <= i
            && i <= to.text
        {
            let len = galley_len(&galley);
            let a = if i == from.text { from.ch.min(len) } else { 0 };
            let b = if i == to.text { to.ch.min(len) } else { len };
            if a < b {
                paint_text_selection(&mut galley, visuals, &CCursorRange::two(CCursor::new(a), CCursor::new(b)), None);
            }
        }
        painter.galley(*anchor + o, galley, color32(look.pane));
    }
}
