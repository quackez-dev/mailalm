//! A received message's HTML as the reading pane shows it ([`MessageHtml`]): a tree of boxes
//! (blocks, tables with their cells, paragraphs of text runs, pictures and inline boxes such as
//! a link drawn as a button) with the presentation the message gives itself ([`crate::css`]),
//! laid out by [`crate::html_layout`] and painted by [`crate::HtmlReader`]. No web engine
//! (PLAN.md section 10.2, decision Q7): nothing is run, nothing is fetched.
//!
//! The editor's own import ([`crate::import_html`]) stays what replies, forwards, drafts and
//! signatures use: this tree is only for reading.
//!
//! - The markup is read by the same tokenizer as that import, with the same caps (2 MiB of HTML,
//!   400,000 tokens, attributes cut to 4096 characters, 64 levels of nesting, 1 MiB of text),
//!   and the same elements dropped with what they hold (scripts, styles, frames, forms' controls,
//!   embedded objects, `svg`…). Style sheets are never read: only inline `style` attributes and
//!   the classic HTML attributes.
//! - Pictures: a `cid:` one the caller provides, or a web one the caller fetched itself after the
//!   user asked; the web pictures named and not given are listed ([`MessageHtml::remote`], as
//!   [`crate::import_message_html`] lists them, a hidden one with a size of 0) and shown as a
//!   box of their declared size with their alternative text.
//! - Links: only `http`, `https` and `mailto` addresses ([`Link::parse`]); the widget reports them
//!   ([`crate::LinkHit`]) and opens nothing.

use crate::css::{self, BoxStyle, Display, HAlign, Len, Rgba, Side, TextStyle, VAlign};
use crate::html_in::{self, RemoteImage, Tok};
use crate::html_reader::ReaderState;
use crate::model::{Link, OBJECT, is_hidden};
use crate::picture::{InlineImage, MAX_IMAGES};

/// The most text kept, in bytes.
const MAX_TEXT: usize = 1 << 20;
/// The most pieces of text kept.
pub(crate) const MAX_PIECES: usize = 20_000;
/// The most boxes (blocks, tables, paragraphs) made; beyond, blocks only break lines.
pub(crate) const MAX_BOXES: usize = 50_000;
/// The deepest nesting of elements followed; deeper ones only add their text.
pub(crate) const MAX_DEPTH: usize = 64;
/// The most columns of a table.
pub(crate) const MAX_COLUMNS: usize = 100;
/// The most rows of a table.
pub(crate) const MAX_ROWS: usize = 5_000;
/// The most grid slots a table's cells may cover with their spans (beyond, spans are 1).
const MAX_SLOTS: usize = 1_000_000;
/// The most links kept.
const MAX_LINKS: usize = 5_000;
/// The most pictures placed.
const MAX_PICTURES: usize = 2_000;
/// The longest alternative text kept, in characters.
const MAX_ALT: usize = 200;
/// The colour of links that say none (the browsers' blue).
pub(crate) const LINK_BLUE: Rgba = Rgba::rgb(0, 0, 238);
/// The colour of the borders old HTML's `border` attribute draws.
const HTML_BORDER: Rgba = Rgba::rgb(128, 128, 128);

/// The attributes read.
const KEPT_ATTRS: &[&str] = &[
    "href", "src", "style", "color", "alt", "width", "height", "bgcolor", "align", "valign", "colspan", "rowspan", "cellpadding", "cellspacing",
    "border", "bordercolor", "size", "face", "hidden", "text", "link",
];

/// A block box: its own box, and what it holds.
#[derive(Clone, Debug, Default)]
pub(crate) struct Block {
    /// Its number, for the layout's memory of sizes.
    pub id: usize,
    pub style: BoxStyle,
    pub children: Vec<Node>,
    /// A list item's marker (a piece of text), drawn left of its content.
    pub marker: Option<usize>,
}

/// What a block holds.
#[derive(Clone, Debug)]
pub(crate) enum Node {
    Block(Block),
    Table(Table),
    Para(Para),
}

/// A table: its rows and its cells, placed on a grid.
#[derive(Clone, Debug, Default)]
pub(crate) struct Table {
    pub id: usize,
    pub style: BoxStyle,
    /// The space around each cell, in points.
    pub spacing: f32,
    pub rows: Vec<Row>,
    pub cells: Vec<Cell>,
    pub columns: usize,
}

/// A row's own presentation.
#[derive(Clone, Debug, Default)]
pub(crate) struct Row {
    pub background: Option<Rgba>,
    /// The least height, in points.
    pub height: f32,
}

/// A cell on its table's grid.
#[derive(Clone, Debug)]
pub(crate) struct Cell {
    pub block: Block,
    pub row: usize,
    pub col: usize,
    pub colspan: usize,
    pub rowspan: usize,
}

/// A paragraph: inline content flowed in rows.
#[derive(Clone, Debug, Default)]
pub(crate) struct Para {
    pub id: usize,
    pub items: Vec<Inline>,
    pub align: HAlign,
}

/// A part of a paragraph.
#[derive(Clone, Debug)]
pub(crate) enum Inline {
    /// A piece of text (an index in the document's pieces).
    Text(usize),
    /// A picture (an index in the document's pictures).
    Picture(usize),
    /// A box in the line (`inline-block`, a link drawn as a button).
    Atom(Box<Atom>),
    /// A line break between two parts.
    Break,
}

/// A box in a line of text.
#[derive(Clone, Debug)]
pub(crate) struct Atom {
    pub block: Block,
    /// The link it is (its whole box can be clicked).
    pub link: Option<u32>,
    /// As wide as the line (an `<a style="display:block">`), not as its content.
    pub full: bool,
}

/// A picture of the message.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Picture {
    /// The picture shown (an index in the document's images); `None`: a box with its
    /// alternative text (a web picture not loaded, or a part not given).
    pub shown: Option<usize>,
    /// Its own size, in pixels.
    pub natural: Option<(f32, f32)>,
    pub width: Option<Len>,
    /// In points.
    pub height: Option<f32>,
    pub alt: String,
    pub link: Option<u32>,
}

/// A piece of text: runs laid out together (they wrap as one).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextPiece {
    pub runs: Vec<TextRun>,
    pub align: HAlign,
    /// The background painted under it (a block's, a cell's or a row's).
    pub under: Option<Rgba>,
    /// Its length in characters.
    pub chars: usize,
    /// The text size where it starts (the height of an empty line).
    pub size: f32,
}

impl TextPiece {
    /// Its text.
    pub(crate) fn text(&self) -> String {
        self.runs.iter().map(|r| r.text.as_str()).collect()
    }

    fn last_char(&self) -> Option<char> {
        self.runs.last().and_then(|r| r.text.chars().next_back())
    }

    fn push(&mut self, c: char, style: &RunStyle) {
        match self.runs.last_mut() {
            Some(last) if &last.style == style => last.text.push(c),
            _ => self.runs.push(TextRun { text: c.to_string(), style: style.clone() }),
        }
        self.chars += 1;
    }

    /// Takes away one line break at its end; true if there was one.
    fn strip_newline(&mut self) -> bool {
        let Some(last) = self.runs.last_mut() else { return false };
        if !last.text.ends_with('\n') {
            return false;
        }
        last.text.pop();
        if last.text.is_empty() {
            self.runs.pop();
        }
        self.chars = self.chars.saturating_sub(1);
        true
    }
}

/// Text in one look.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextRun {
    pub text: String,
    pub style: RunStyle,
}

/// The look of a run of text.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RunStyle {
    pub color: Rgba,
    /// In points (at least [`css::MIN_FONT`]).
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub mono: bool,
    pub background: Option<Rgba>,
    /// In points.
    pub line_height: Option<f32>,
    pub link: Option<u32>,
}

impl RunStyle {
    fn of(t: &TextStyle) -> RunStyle {
        let size = t.size.max(css::MIN_FONT);
        RunStyle {
            color: t.color,
            size,
            bold: t.bold,
            italic: t.italic,
            underline: t.underline,
            strike: t.strike,
            mono: t.mono,
            background: t.background,
            line_height: t.line_height.map(|l| l.px(size)),
            link: t.link,
        }
    }
}

/// The message's boxes, text, pictures and links.
#[derive(Clone, Debug, Default)]
pub(crate) struct Doc {
    pub root: Block,
    pub pieces: Vec<TextPiece>,
    pub pictures: Vec<Picture>,
    pub images: Vec<InlineImage>,
    pub links: Vec<Link>,
    pub remote: Vec<RemoteImage>,
}

/// The most bytes of a link's text gathered (its text is checked against where it goes).
const MAX_LINK_TEXT: usize = 1000;

/// The least opacity of text that is seen: fainter text is not a link's text.
const MIN_SEEN_ALPHA: u8 = 32;

impl Doc {
    /// The text the link `link` shows, all of it (PLAN.md section 10.2: its text is checked
    /// against where it goes): every run, button and picture of that link in the document, in
    /// order, not only the part pointed at. What is not seen is left out: text drawn transparent
    /// and the alternative text of a picture that is shown. Parts of one line are joined as they
    /// are drawn, with nothing between them (a picture of no width cannot split a name in two);
    /// lines and blocks are separated by a space. Spaces are collapsed; about [`MAX_LINK_TEXT`]
    /// bytes at most are gathered.
    pub(crate) fn link_text(&self, link: u32) -> String {
        let mut out = String::new();
        self.gather_link_text(&self.root, link, false, &mut out);
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// The seen text of `link` in `block`; `inside`: the block is a box of that link (a button),
    /// all its text is the link's.
    fn gather_link_text(&self, block: &Block, link: u32, inside: bool, out: &mut String) {
        for node in &block.children {
            if out.len() >= MAX_LINK_TEXT {
                return;
            }
            match node {
                Node::Block(b) => self.gather_link_text(b, link, inside, out),
                Node::Table(t) => {
                    for c in &t.cells {
                        self.gather_link_text(&c.block, link, inside, out);
                    }
                }
                Node::Para(p) => {
                    for item in &p.items {
                        match item {
                            Inline::Text(i) => {
                                let seen = self.pieces.get(*i).into_iter().flat_map(|piece| &piece.runs).filter(|r| (inside || r.style.link == Some(link)) && r.style.color.0[3] >= MIN_SEEN_ALPHA);
                                for r in seen {
                                    let room = MAX_LINK_TEXT.saturating_sub(out.len());
                                    out.extend(r.text.chars().take(room));
                                }
                            }
                            Inline::Picture(i) => {
                                // A picture not shown is a box with its alternative text.
                                if let Some(pic) = self.pictures.get(*i).filter(|pic| (inside || pic.link == Some(link)) && pic.shown.is_none() && !pic.alt.is_empty()) {
                                    space(out);
                                    out.push_str(&pic.alt);
                                    out.push(' ');
                                }
                            }
                            Inline::Atom(a) => {
                                // A box in the line: its text joins the line's, as drawn.
                                let mut boxed = String::new();
                                self.gather_link_text(&a.block, link, inside || a.link == Some(link), &mut boxed);
                                let room = MAX_LINK_TEXT.saturating_sub(out.len());
                                out.extend(boxed.trim().chars().take(room));
                            }
                            Inline::Break => space(out),
                        }
                    }
                    space(out);
                }
            }
        }
    }
}

/// A space at the end of `out`, unless it is empty or ends with one (a link's text gathered).
fn space(out: &mut String) {
    if !out.is_empty() && !out.ends_with(' ') {
        out.push(' ');
    }
}

/// A received message's HTML laid out by MailALM for the reading pane, with what the widget
/// keeps between frames (its layout for the width shown, the selection, the links pointed at
/// and clicked). Show it with [`crate::HtmlReader`].
pub struct MessageHtml {
    pub(crate) doc: Doc,
    pub(crate) state: ReaderState,
}

impl MessageHtml {
    /// A received message's `html` (untrusted). `provided` are the pictures its `cid:`
    /// addresses may name (the related parts of the message); `loaded` the web pictures the caller
    /// fetched itself (after the user asked), by their address. Nothing is fetched here.
    pub fn new(html: &str, provided: &[InlineImage], loaded: &[(String, InlineImage)]) -> MessageHtml {
        MessageHtml { doc: build(html, provided, loaded), state: ReaderState::default() }
    }

    /// The web pictures the message names and that were not given (at most 200), with the size
    /// it declares for them (0 for one it hides): for the "pictures are blocked" banner.
    pub fn remote(&self) -> &[RemoteImage] {
        &self.doc.remote
    }

    /// The message's text, a line per paragraph (what Select all and Copy give, without the
    /// layout's tabs between the cells of a row).
    pub fn plain_text(&self) -> String {
        self.doc.pieces.iter().map(TextPiece::text).collect::<Vec<_>>().join("\n")
    }
}

/// Where a builder's inline content goes.
#[derive(Default)]
struct ParaBuild {
    items: Vec<Inline>,
    piece: Option<TextPiece>,
    /// A space is due before the next character (collapsed white space), in this look.
    space: Option<RunStyle>,
    align: HAlign,
}

impl ParaBuild {
    fn is_empty(&self) -> bool {
        self.items.is_empty() && self.piece.is_none()
    }

    /// It ends with something a space may follow (not a line break).
    fn has_content(&self) -> bool {
        match &self.piece {
            Some(p) => p.last_char().is_some_and(|c| c != '\n'),
            None => self.items.last().is_some_and(|i| !matches!(i, Inline::Break)),
        }
    }
}

/// What a block being built is.
enum Role {
    Plain,
    /// A list: numbered or not, the next number.
    List { ordered: bool, next: u32 },
    Cell { colspan: usize, rowspan: usize },
    Atom { link: Option<u32>, full: bool },
}

/// A table being built.
struct TableBuild {
    id: usize,
    style: BoxStyle,
    spacing: f32,
    /// `cellpadding`: the cells' padding when they give none.
    padding: f32,
    /// `border` > 0: the cells have a thin border.
    cell_border: bool,
    rows: Vec<RowBuild>,
}

/// A row being built: its presentation and its cells (with their spans).
#[derive(Default)]
struct RowBuild {
    row: Row,
    valign: Option<VAlign>,
    cells: Vec<(Block, usize, usize)>,
}

impl TableBuild {
    /// The table, its cells placed on the grid (spans kept within 100 columns and the rows).
    fn place(self) -> Table {
        let nrows = self.rows.len();
        let mut taken: Vec<Vec<bool>> = vec![Vec::new(); nrows];
        let mut budget = MAX_SLOTS;
        let mut cells = Vec::new();
        let mut columns = 0usize;
        let mut rows = Vec::with_capacity(nrows);
        for (r, rb) in self.rows.into_iter().enumerate() {
            let mut col = 0usize;
            for (block, colspan, rowspan) in rb.cells {
                while col < MAX_COLUMNS && taken.get(r).and_then(|t| t.get(col)).copied().unwrap_or(false) {
                    col += 1;
                }
                let at = col.min(MAX_COLUMNS - 1);
                // 0: to the last column (a caption), resolved below.
                let mut span = if colspan == 0 { 0 } else { colspan.clamp(1, MAX_COLUMNS - at) };
                let mut down = if rowspan == 0 { nrows - r } else { rowspan.clamp(1, nrows - r) };
                let slots = span.max(1) * down;
                if slots > budget {
                    span = span.min(1);
                    down = 1;
                }
                budget = budget.saturating_sub(span.max(1) * down);
                for row in taken.iter_mut().skip(r).take(down) {
                    if row.len() < at + span.max(1) {
                        row.resize(at + span.max(1), false);
                    }
                    for slot in row.iter_mut().skip(at).take(span.max(1)) {
                        *slot = true;
                    }
                }
                columns = columns.max(at + span.max(1));
                cells.push(Cell { block, row: r, col: at, colspan: span, rowspan: down });
                col = at + span.max(1);
            }
            rows.push(rb.row);
        }
        for cell in &mut cells {
            if cell.colspan == 0 {
                cell.colspan = columns.saturating_sub(cell.col).max(1);
            }
        }
        Table { id: self.id, style: self.style, spacing: self.spacing, rows, cells, columns }
    }
}

/// A box being built.
enum Container {
    Block { block: Block, para: ParaBuild, role: Role },
    Table(TableBuild),
}

/// An open element.
struct Frame {
    name: String,
    /// What its content inherits.
    text: TextStyle,
    /// The background painted under its content.
    under: Option<Rgba>,
    /// It opened a box (a container).
    container: bool,
}

/// How an element is laid out by itself.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Inline,
    Block,
    Table,
    Row,
    Cell,
    Caption,
    /// `tbody`, `thead`, `tfoot`, `colgroup`: no box of their own.
    Group,
}

fn kind_of(name: &str) -> Kind {
    match name {
        "table" => Kind::Table,
        "tr" => Kind::Row,
        "td" | "th" => Kind::Cell,
        "caption" => Kind::Caption,
        "tbody" | "thead" | "tfoot" | "colgroup" => Kind::Group,
        "p" | "div" | "center" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "ul" | "ol" | "dir" | "menu" | "li" | "blockquote" | "pre" | "xmp"
        | "listing" | "address" | "article" | "aside" | "section" | "header" | "footer" | "main" | "nav" | "figure" | "figcaption" | "dl" | "dt"
        | "dd" | "details" | "summary" | "form" | "fieldset" | "legend" | "body" | "html" | "hgroup" | "dialog" | "search" => Kind::Block,
        _ => Kind::Inline,
    }
}

/// Elements whose start closes an open paragraph.
fn closes_p(name: &str) -> bool {
    matches!(
        name,
        "address" | "article" | "aside" | "blockquote" | "center" | "details" | "dialog" | "dir" | "div" | "dl" | "fieldset" | "figcaption" | "figure"
            | "footer" | "form" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6" | "header" | "hgroup" | "hr" | "main" | "menu" | "nav" | "ol" | "p"
            | "pre" | "section" | "summary" | "table" | "ul" | "li" | "dd" | "dt" | "xmp" | "listing"
    )
}

/// Builds the tree from the tokens.
struct Builder<'a> {
    frames: Vec<Frame>,
    /// The boxes open; the first is the root, never closed.
    containers: Vec<Container>,
    /// Names of the skipped elements open (their content is dropped while it is not empty).
    skipping: Vec<String>,
    doc: Doc,
    provided: &'a [InlineImage],
    loaded: &'a [(String, InlineImage)],
    text_size: usize,
    boxes: usize,
    base: TextStyle,
    full: bool,
}

/// The tree of `html` (see [`MessageHtml::new`]).
pub(crate) fn build(html: &str, provided: &[InlineImage], loaded: &[(String, InlineImage)]) -> Doc {
    let tokens = html_in::tokenize(html, KEPT_ATTRS);
    let mut b = Builder {
        frames: Vec::new(),
        containers: vec![Container::Block { block: Block::default(), para: ParaBuild::default(), role: Role::Plain }],
        skipping: Vec::new(),
        doc: Doc::default(),
        provided,
        loaded,
        text_size: 0,
        boxes: 1,
        base: TextStyle::default(),
        full: false,
    };
    for token in tokens {
        if b.full {
            break;
        }
        match token {
            Tok::Start { name, attrs, self_closing } => b.start(name, &attrs, self_closing),
            Tok::End(name) => b.end(&name),
            Tok::Text(text) => b.text(&text),
        }
    }
    b.pop_to(0);
    b.flush_para();
    if let Some(Container::Block { block, .. }) = b.containers.drain(..).next() {
        b.doc.root = block;
    }
    b.doc
}

impl Builder<'_> {
    /// What the content of the innermost element inherits.
    fn style(&self) -> &TextStyle {
        self.frames.last().map_or(&self.base, |f| &f.text)
    }

    /// The background painted under the innermost element's content.
    fn under(&self) -> Option<Rgba> {
        self.frames.last().and_then(|f| f.under)
    }

    fn next_id(&mut self) -> usize {
        self.boxes += 1;
        self.boxes
    }

    fn top_is_table(&self) -> bool {
        matches!(self.containers.last(), Some(Container::Table(_)))
    }

    /// Content inside a table but in no cell: put in a cell of its own (an implied `td`).
    fn ensure_cell(&mut self) {
        let Some(Container::Table(t)) = self.containers.last_mut() else { return };
        if t.rows.is_empty() {
            t.rows.push(RowBuild::default());
        }
        let style = cell_box(t, BoxStyle::default());
        let mut text = self.style().clone();
        text.background = None;
        let under = self.under();
        let id = self.next_id();
        self.frames.push(Frame { name: "td".to_owned(), text, under, container: true });
        self.containers.push(Container::Block { block: Block { id, style, ..Block::default() }, para: ParaBuild::default(), role: Role::Cell { colspan: 1, rowspan: 1 } });
    }

    fn start(&mut self, name: String, attrs: &[(String, String)], self_closing: bool) {
        if !self.skipping.is_empty() {
            if !html_in::is_void(&name) && !self_closing && self.skipping.len() < MAX_DEPTH {
                self.skipping.push(name);
            }
            return;
        }
        if html_in::is_skipped(&name) {
            if !html_in::is_void(&name) && !self_closing {
                self.skipping.push(name);
            }
            return;
        }
        let attr = |key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        // Implied ends.
        match name.as_str() {
            "td" | "th" => self.close_open(&["td", "th"], &["tr", "table"]),
            "tr" => self.close_open(&["tr"], &["table"]),
            "tbody" | "thead" | "tfoot" => self.close_open(&["tr", "tbody", "thead", "tfoot"], &["table"]),
            "li" => self.close_open(&["li"], &["ul", "ol", "dir", "menu"]),
            "dt" | "dd" => self.close_open(&["dt", "dd"], &["dl"]),
            _ => {}
        }
        if closes_p(&name) {
            self.close_open(&["p"], &["td", "th", "table", "caption", "button", "html"]);
        }
        match name.as_str() {
            "br" => return self.line_break(),
            "img" => return self.picture(attrs),
            "hr" => return self.rule(attrs),
            _ => {}
        }
        if html_in::is_void(&name) || self_closing || self.frames.len() >= MAX_DEPTH {
            return;
        }
        let parent = self.style().clone();
        let parent_under = self.under();
        let mut text = parent.clone();
        let mut bx = BoxStyle::default();
        let mut kind = kind_of(&name);
        element_defaults(&name, &mut text, &mut bx, &self.containers);
        // `<a href>`: a link (only https, http and mailto ones), blue and underlined unless it
        // says otherwise.
        if name == "a"
            && let Some(link) = attr("href").and_then(Link::parse)
            && self.doc.links.len() < MAX_LINKS
        {
            text.link = u32::try_from(self.doc.links.len()).ok();
            self.doc.links.push(link);
            text.color = text.link_color.unwrap_or(LINK_BLUE);
            text.underline = true;
        }
        html_attributes(&name, &attr, &mut text, &mut bx);
        if let Some(style) = attr("style") {
            css::apply_style(style, &mut text, &mut bx, parent.size);
        }
        if bx.hidden || attr("hidden").is_some() {
            text.hidden = true;
        }
        if text.hidden {
            self.frames.push(Frame { name, text, under: parent_under, container: false });
            return;
        }
        // What `display` and the box make of it.
        kind = match (kind, bx.display) {
            (Kind::Inline | Kind::Block, Display::InlineBlock) => Kind::Inline,
            (Kind::Inline, Display::Block) => Kind::Block,
            (Kind::Block, Display::Inline) => Kind::Inline,
            (k, _) => k,
        };
        let atom = match kind_of(&name) {
            Kind::Inline | Kind::Block => {
                bx.display == Display::InlineBlock
                    || (kind == Kind::Inline && bx.painted() && bx.padding.iter().any(|p| *p > 0.0))
                    || (name == "a" && text.link.is_some() && bx.display == Display::Block)
            }
            _ => false,
        };
        let full = atom && bx.display == Display::Block;
        if matches!(kind, Kind::Block | Kind::Table | Kind::Cell | Kind::Caption) && self.boxes >= MAX_BOXES {
            // Too many boxes: the block only breaks the line.
            self.flush_para();
            kind = Kind::Inline;
        }
        let under = bx.background.or(parent_under);
        if atom && self.boxes < MAX_BOXES {
            if self.top_is_table() {
                self.ensure_cell();
            }
            text.background = None;
            if bx.align.is_none() {
                bx.align = parent.legacy_align;
            }
            let link = text.link;
            let id = self.next_id();
            self.frames.push(Frame { name, text, under, container: true });
            self.containers.push(Container::Block { block: Block { id, style: bx, ..Block::default() }, para: ParaBuild::default(), role: Role::Atom { link, full } });
            return;
        }
        match kind {
            Kind::Inline => {
                if bx.background.is_some() {
                    text.background = bx.background;
                }
                self.frames.push(Frame { name, text, under: parent_under, container: false });
            }
            Kind::Group => self.frames.push(Frame { name, text, under: parent_under, container: false }),
            Kind::Row if self.top_is_table() => {
                let under = bx.background.or(parent_under);
                if let Some(Container::Table(t)) = self.containers.last_mut()
                    && t.rows.len() < MAX_ROWS
                {
                    t.rows.push(RowBuild { row: Row { background: bx.background, height: bx.height.unwrap_or(0.0) }, valign: bx.valign, cells: Vec::new() });
                }
                self.frames.push(Frame { name, text, under, container: false });
            }
            Kind::Cell | Kind::Caption if self.top_is_table() => {
                let Some(Container::Table(t)) = self.containers.last_mut() else { return };
                let caption = kind == Kind::Caption;
                if caption || t.rows.is_empty() {
                    t.rows.push(RowBuild::default());
                }
                let row_valign = t.rows.last().and_then(|r| r.valign);
                if bx.valign.is_none() {
                    bx.valign = row_valign;
                }
                let style = cell_box(t, bx);
                let colspan = if caption { 0 } else { attr("colspan").and_then(css::html_number).map_or(1, |n| (n as usize).max(1)) };
                let rowspan = if caption { 1 } else { attr("rowspan").and_then(css::html_number).map_or(1, |n| n as usize) };
                text.background = None;
                let under = style.background.or(parent_under);
                let id = self.next_id();
                self.frames.push(Frame { name, text, under, container: true });
                self.containers.push(Container::Block {
                    block: Block { id, style, ..Block::default() },
                    para: ParaBuild::default(),
                    role: Role::Cell { colspan: colspan.min(MAX_COLUMNS), rowspan: rowspan.min(MAX_ROWS) },
                });
            }
            Kind::Table => {
                self.flush_para();
                if self.top_is_table() {
                    self.ensure_cell();
                }
                text.background = None;
                if bx.align.is_none() {
                    bx.align = parent.legacy_align;
                }
                let border = attr("border").and_then(css::html_number).unwrap_or(0.0).min(20.0);
                let border_color = attr("bordercolor").and_then(css::html_color).unwrap_or(HTML_BORDER);
                if border > 0.0 && !bx.border.iter().any(|s| s.shown) {
                    bx.border = [Side::solid(border, border_color); 4];
                }
                let spacing = if bx.collapse { 0.0 } else { bx.spacing.or_else(|| attr("cellspacing").and_then(css::html_number)).unwrap_or(2.0).min(100.0) };
                let padding = attr("cellpadding").and_then(css::html_number).unwrap_or(1.0).min(100.0);
                let id = self.next_id();
                self.frames.push(Frame { name, text, under, container: true });
                self.containers.push(Container::Table(TableBuild { id, style: bx, spacing, padding, cell_border: border > 0.0, rows: Vec::new() }));
            }
            // A row or a cell outside a table, and the other blocks.
            _ => {
                self.flush_para();
                if self.top_is_table() {
                    self.ensure_cell();
                }
                text.background = None;
                if bx.align.is_none() {
                    bx.align = parent.legacy_align;
                }
                let role = match name.as_str() {
                    "ul" | "dir" | "menu" => Role::List { ordered: false, next: 1 },
                    "ol" => Role::List { ordered: true, next: 1 },
                    _ => Role::Plain,
                };
                let marker = if name == "li" && text.markers { self.marker(&text, under) } else { None };
                let id = self.next_id();
                self.frames.push(Frame { name, text, under, container: true });
                self.containers.push(Container::Block { block: Block { id, style: bx, children: Vec::new(), marker }, para: ParaBuild::default(), role });
            }
        }
    }

    /// A list item's marker: a bullet, or the next number of the list it is in.
    fn marker(&mut self, text: &TextStyle, under: Option<Rgba>) -> Option<usize> {
        let depth = self.containers.iter().filter(|c| matches!(c, Container::Block { role: Role::List { .. }, .. })).count();
        let mark = self.containers.iter_mut().rev().find_map(|c| match c {
            Container::Block { role: Role::List { ordered, next }, .. } => {
                let mark = if *ordered { format!("{next}.") } else { ["•", "◦", "▪"][depth.saturating_sub(1) % 3].to_owned() };
                *next = next.saturating_add(1);
                Some(mark)
            }
            _ => None,
        })?;
        if self.doc.pieces.len() >= MAX_PIECES {
            return None;
        }
        let mut style = RunStyle::of(text);
        style.link = None;
        style.underline = false;
        let mut piece = TextPiece { runs: Vec::new(), align: HAlign::Right, under, chars: 0, size: style.size };
        for c in mark.chars() {
            piece.push(c, &style);
        }
        self.doc.pieces.push(piece);
        Some(self.doc.pieces.len() - 1)
    }

    /// Closes an open element named in `names` if it is more recent than any named in `until`
    /// (an implied end tag).
    fn close_open(&mut self, names: &[&str], until: &[&str]) {
        let mut found = None;
        for (i, f) in self.frames.iter().enumerate().rev() {
            if names.contains(&f.name.as_str()) {
                found = Some(i);
                break;
            }
            if until.contains(&f.name.as_str()) {
                break;
            }
        }
        if let Some(i) = found {
            self.pop_to(i);
        }
    }

    /// Closes the elements from index `i` up.
    fn pop_to(&mut self, i: usize) {
        while self.frames.len() > i {
            self.close_top();
        }
    }

    /// Closes the innermost element, and puts its box where it goes.
    fn close_top(&mut self) {
        let Some(frame) = self.frames.pop() else { return };
        if !frame.container || self.containers.len() <= 1 {
            return;
        }
        let Some(container) = self.containers.pop() else { return };
        match container {
            Container::Block { mut block, para, role } => {
                if let Some(node) = self.close_para(para) {
                    block.children.push(node);
                }
                match role {
                    Role::Cell { colspan, rowspan } => self.add_cell(block, colspan, rowspan),
                    Role::Atom { link, full } => {
                        let align = self.style().align;
                        self.add_inline(Inline::Atom(Box::new(Atom { block, link, full })), align);
                    }
                    Role::Plain | Role::List { .. } => self.add_node(Node::Block(block)),
                }
            }
            Container::Table(t) => {
                let table = t.place();
                self.add_node(Node::Table(table));
            }
        }
    }

    /// A block or a table into the innermost box.
    fn add_node(&mut self, node: Node) {
        if self.top_is_table() {
            self.ensure_cell();
        }
        self.flush_para();
        if let Some(Container::Block { block, .. }) = self.containers.last_mut() {
            block.children.push(node);
        }
    }

    /// A cell into its table's last row.
    fn add_cell(&mut self, block: Block, colspan: usize, rowspan: usize) {
        match self.containers.last_mut() {
            Some(Container::Table(t)) => {
                if t.rows.is_empty() {
                    t.rows.push(RowBuild::default());
                }
                if let Some(row) = t.rows.last_mut() {
                    row.cells.push((block, colspan, rowspan));
                }
            }
            _ => self.add_node(Node::Block(block)),
        }
    }

    /// The innermost box's paragraph, ended and put in it.
    fn flush_para(&mut self) {
        let para = match self.containers.last_mut() {
            Some(Container::Block { para, .. }) => std::mem::take(para),
            _ => return,
        };
        if let Some(node) = self.close_para(para)
            && let Some(Container::Block { block, .. }) = self.containers.last_mut()
        {
            block.children.push(node);
        }
    }

    /// A paragraph ended: its last line break dropped (an empty paragraph keeps one empty line).
    fn close_para(&mut self, mut para: ParaBuild) -> Option<Node> {
        if let Some(mut piece) = para.piece.take() {
            piece.strip_newline();
            if (piece.chars > 0 || para.items.is_empty()) && self.doc.pieces.len() < MAX_PIECES {
                para.items.push(Inline::Text(self.doc.pieces.len()));
                self.doc.pieces.push(piece);
            }
        }
        if matches!(para.items.last(), Some(Inline::Break)) {
            para.items.pop();
        }
        if para.items.is_empty() {
            return None;
        }
        Some(Node::Para(Para { id: self.next_id(), items: para.items, align: para.align }))
    }

    /// Ends the piece of text being filled (before a picture or an inline box); a line break at
    /// its end becomes a break between the parts.
    fn end_piece(&mut self) {
        let Some(Container::Block { para, .. }) = self.containers.last_mut() else { return };
        let Some(mut piece) = para.piece.take() else { return };
        let broke = piece.strip_newline();
        if piece.chars > 0 {
            if self.doc.pieces.len() >= MAX_PIECES {
                self.full = true;
                return;
            }
            para.items.push(Inline::Text(self.doc.pieces.len()));
            self.doc.pieces.push(piece);
        }
        if broke {
            para.items.push(Inline::Break);
        }
    }

    /// A picture or an inline box into the innermost paragraph.
    fn add_inline(&mut self, item: Inline, align: HAlign) {
        if self.top_is_table() {
            self.ensure_cell();
        }
        if let Some(Container::Block { para, .. }) = self.containers.last_mut() {
            // A space before it stays with the text before.
            if let Some(space) = para.space.take()
                && let Some(piece) = para.piece.as_mut()
            {
                piece.push(' ', &space);
            }
            if para.is_empty() {
                para.align = align;
            }
        }
        self.end_piece();
        if let Some(Container::Block { para, .. }) = self.containers.last_mut() {
            para.items.push(item);
        }
    }

    fn push_char(&mut self, c: char, style: &RunStyle, align: HAlign, under: Option<Rgba>) {
        if self.text_size >= MAX_TEXT {
            self.full = true;
            return;
        }
        let Some(Container::Block { para, .. }) = self.containers.last_mut() else { return };
        if para.is_empty() {
            para.align = align;
        }
        let piece_align = para.align;
        let piece = para.piece.get_or_insert_with(|| TextPiece { runs: Vec::new(), align: piece_align, under, chars: 0, size: style.size });
        piece.push(c, style);
        self.text_size += c.len_utf8();
    }

    fn text(&mut self, text: &str) {
        if !self.skipping.is_empty() {
            return;
        }
        let style = self.style().clone();
        if style.hidden || style.size <= 0.0 {
            return;
        }
        if self.top_is_table() {
            if text.chars().all(|c| matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c')) {
                return;
            }
            self.ensure_cell();
        }
        let run = RunStyle::of(&style);
        let under = self.under();
        for c in text.chars() {
            if self.full {
                return;
            }
            if style.pre {
                match c {
                    '\r' => {}
                    '\n' | '\t' => self.push_char(c, &run, style.align, under),
                    c if c.is_control() || is_hidden(c) || c == OBJECT => {}
                    c => self.push_char(c, &run, style.align, under),
                }
                continue;
            }
            if matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0c') {
                if let Some(Container::Block { para, .. }) = self.containers.last_mut()
                    && para.space.is_none()
                    && para.has_content()
                {
                    para.space = Some(run.clone());
                }
                continue;
            }
            if c.is_control() || is_hidden(c) || c == OBJECT {
                continue;
            }
            let space = match self.containers.last_mut() {
                Some(Container::Block { para, .. }) => para.space.take(),
                _ => None,
            };
            if let Some(space) = space {
                self.push_char(' ', &space, style.align, under);
            }
            self.push_char(c, &run, style.align, under);
        }
    }

    fn line_break(&mut self) {
        let style = self.style().clone();
        if style.hidden || style.size <= 0.0 || self.top_is_table() {
            return;
        }
        let under = self.under();
        let Some(Container::Block { para, .. }) = self.containers.last_mut() else { return };
        para.space = None;
        if para.piece.is_none() && !para.items.is_empty() {
            para.items.push(Inline::Break);
            return;
        }
        self.push_char('\n', &RunStyle::of(&style), style.align, under);
    }

    /// `<hr>`: a thin line across, or the box its style gives.
    fn rule(&mut self, attrs: &[(String, String)]) {
        let attr = |key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let parent = self.style().clone();
        if parent.hidden || self.boxes >= MAX_BOXES {
            return;
        }
        let mut text = parent.clone();
        let mut bx = BoxStyle { margin: [7.0, 0.0, 7.0, 0.0], ..BoxStyle::default() };
        bx.border[0] = Side::solid(1.0, Rgba::rgb(170, 170, 170));
        bx.width = attr("width").and_then(css::html_len);
        bx.align = attr("align").and_then(css::html_align).or(parent.legacy_align);
        if let Some(c) = attr("color").and_then(css::html_color) {
            bx.border[0].color = Some(c);
        }
        if let Some(style) = attr("style") {
            css::apply_style(style, &mut text, &mut bx, parent.size);
        }
        if bx.hidden {
            return;
        }
        let id = self.next_id();
        self.add_node(Node::Block(Block { id, style: bx, ..Block::default() }));
    }

    /// `<img>`: shown if it is a `cid:` picture provided or a web one the caller loaded; else a
    /// box of its declared size with its alternative text, and a web address is listed.
    fn picture(&mut self, attrs: &[(String, String)]) {
        let attr = |key: &str| attrs.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str());
        let parent = self.style().clone();
        let src = attr("src").unwrap_or("").trim();
        let alt: String = attr("alt").unwrap_or("").trim().chars().filter(|c| !c.is_control() && !is_hidden(*c)).take(MAX_ALT).collect();
        let style = attr("style");
        let mut text = parent.clone();
        let mut bx = BoxStyle::default();
        if let Some(s) = style {
            css::apply_style(s, &mut text, &mut bx, parent.size);
        }
        let hidden = parent.hidden || bx.hidden || attr("hidden").is_some();
        let (provided, loaded) = (self.provided, self.loaded);
        let cid = src.get(..4).filter(|s| s.eq_ignore_ascii_case("cid:")).and_then(|_| src.get(4..)).map(html_in::percent_decode);
        let found = match cid {
            Some(cid) => provided.iter().find(|i| i.content_id == cid),
            None if src.is_empty() => None,
            None => loaded.iter().find(|(url, _)| url == src).map(|(_, image)| image),
        };
        if found.is_none() && html_in::is_web(src) && self.doc.remote.len() < html_in::MAX_REMOTE && !self.doc.remote.iter().any(|r| r.url == src) {
            let (width, height) = if hidden {
                (Some(0), Some(0))
            } else {
                (html_in::dimension(attr("width"), style, "width"), html_in::dimension(attr("height"), style, "height"))
            };
            self.doc.remote.push(RemoteImage { url: src.to_owned(), width, height });
        }
        if hidden || self.doc.pictures.len() >= MAX_PICTURES {
            return;
        }
        let shown = found.and_then(|image| match self.doc.images.iter().position(|i| i.content_id == image.content_id) {
            Some(i) => Some(i),
            None if self.doc.images.len() < MAX_IMAGES => {
                self.doc.images.push(image.clone());
                Some(self.doc.images.len() - 1)
            }
            None => None,
        });
        let natural = shown.and_then(|i| self.doc.images.get(i)).map(|i| (i.width as f32, i.height as f32));
        let width = bx.width.or_else(|| attr("width").and_then(css::html_len));
        let height = bx.height.or_else(|| match attr("height").and_then(css::html_len) {
            Some(Len::Px(h)) => Some(h),
            _ => None,
        });
        self.doc.pictures.push(Picture { shown, natural, width, height, alt, link: parent.link });
        let item = Inline::Picture(self.doc.pictures.len() - 1);
        if bx.display == Display::Block {
            // A picture on a line of its own, placed as a block is.
            let align = if bx.auto[0] && bx.auto[1] { HAlign::Center } else { parent.legacy_align.unwrap_or(HAlign::Left) };
            if self.top_is_table() {
                self.ensure_cell();
            }
            self.flush_para();
            self.add_inline(item, align);
            self.flush_para();
        } else {
            self.add_inline(item, parent.align);
        }
    }

    fn end(&mut self, name: &str) {
        if !self.skipping.is_empty() {
            if let Some(i) = self.skipping.iter().rposition(|n| n == name) {
                self.skipping.truncate(i);
            }
            return;
        }
        if name == "br" {
            return self.line_break();
        }
        // An end tag does not reach past a table or a cell, unless it closes one.
        let stops: &[&str] = match name {
            "table" => &["html"],
            "tr" | "tbody" | "thead" | "tfoot" | "td" | "th" | "caption" => &["table", "html"],
            _ => &["td", "th", "caption", "table", "html"],
        };
        let mut found = None;
        for (i, f) in self.frames.iter().enumerate().rev() {
            if f.name == name {
                found = Some(i);
                break;
            }
            if stops.contains(&f.name.as_str()) {
                break;
            }
        }
        match found {
            Some(i) => self.pop_to(i),
            // `</p>` without a `<p>`: a paragraph's end all the same.
            None if name == "p" => self.flush_para(),
            None => {}
        }
    }
}

/// A cell's box in table `t`: its own, with the table's `cellpadding` when it gives no padding
/// and the thin border of a table with `border`.
fn cell_box(t: &TableBuild, mut bx: BoxStyle) -> BoxStyle {
    if !bx.padding_set {
        bx.padding = [t.padding; 4];
    }
    if t.cell_border && !bx.border.iter().any(|s| s.shown) {
        bx.border = [Side::solid(1.0, HTML_BORDER); 4];
    }
    bx
}

/// What an element is by default, as browsers show it.
fn element_defaults(name: &str, text: &mut TextStyle, bx: &mut BoxStyle, containers: &[Container]) {
    match name {
        "b" | "strong" => text.bold = true,
        "i" | "em" | "cite" | "var" | "dfn" | "address" => text.italic = true,
        "u" | "ins" => text.underline = true,
        "s" | "strike" | "del" => text.strike = true,
        "code" | "tt" | "kbd" | "samp" => text.mono = true,
        "pre" | "xmp" | "listing" => {
            text.mono = true;
            text.pre = true;
            bx.margin = [em(text, 1.0), 0.0, em(text, 1.0), 0.0];
        }
        "small" | "sub" | "sup" => text.size = css::clamp_font(text.size / 1.2),
        "big" => text.size = css::clamp_font(text.size * 1.2),
        "mark" => {
            bx.background = Some(Rgba::rgb(255, 255, 0));
            text.color = Rgba::BLACK;
        }
        "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
            let (size, margin) = match name {
                "h1" => (2.0, 0.67),
                "h2" => (1.5, 0.83),
                "h3" => (1.17, 1.0),
                "h4" => (1.0, 1.33),
                "h5" => (0.83, 1.67),
                _ => (0.67, 2.33),
            };
            text.size = css::clamp_font(text.size * size);
            text.bold = true;
            bx.margin = [em(text, margin), 0.0, em(text, margin), 0.0];
        }
        "p" | "dl" => bx.margin = [em(text, 1.0), 0.0, em(text, 1.0), 0.0],
        "blockquote" | "figure" => bx.margin = [em(text, 1.0), 40.0, em(text, 1.0), 40.0],
        "ul" | "ol" | "dir" | "menu" => {
            let nested = containers.iter().any(|c| matches!(c, Container::Block { role: Role::List { .. }, .. }));
            let m = if nested { 0.0 } else { em(text, 1.0) };
            bx.margin = [m, 0.0, m, 0.0];
            bx.padding[3] = 40.0;
        }
        "dd" => bx.margin[3] = 40.0,
        "center" => {
            text.align = HAlign::Center;
            text.legacy_align = Some(HAlign::Center);
        }
        "th" => {
            text.bold = true;
            text.align = HAlign::Center;
        }
        _ => {}
    }
}

/// `f` times the text size of `text` (a length in `em`).
fn em(text: &TextStyle, f: f32) -> f32 {
    text.size.max(css::MIN_FONT) * f
}

/// The classic HTML attributes of an element.
fn html_attributes<'v>(name: &str, attr: &dyn Fn(&str) -> Option<&'v str>, text: &mut TextStyle, bx: &mut BoxStyle) {
    if let Some(c) = attr("bgcolor").and_then(css::html_color).filter(|c| c.0[3] > 0) {
        bx.background = Some(c);
    }
    match name {
        "font" => {
            if let Some(c) = attr("color").and_then(css::html_color) {
                text.color = c;
            }
            if let Some(s) = attr("size").and_then(css::font_element_size) {
                text.size = s;
            }
            if let Some(face) = attr("face") {
                let f = face.to_ascii_lowercase();
                text.mono = f.contains("courier") || f.contains("monospace") || f.contains("consolas");
            }
        }
        "body" => {
            if let Some(c) = attr("text").and_then(css::html_color) {
                text.color = c;
            }
            if let Some(c) = attr("link").and_then(css::html_color) {
                text.link_color = Some(c);
            }
        }
        _ => {}
    }
    if let Some(a) = attr("align").and_then(css::html_align) {
        match name {
            // A table's own place.
            "table" => bx.align = Some(a),
            "img" | "hr" | "input" | "object" | "iframe" => {}
            // Text, and blocks inside (as browsers' `-webkit-` alignments).
            _ => {
                text.align = a;
                text.legacy_align = Some(a);
            }
        }
    }
    if let Some(v) = attr("valign").and_then(css::valign) {
        bx.valign = Some(v);
    }
    if matches!(name, "table" | "td" | "th") {
        if let Some(w) = attr("width").and_then(css::html_len) {
            bx.width = Some(w);
        }
        if let Some(Len::Px(h)) = attr("height").and_then(css::html_len) {
            bx.height = Some(h);
        }
    }
    if name == "tr"
        && let Some(Len::Px(h)) = attr("height").and_then(css::html_len)
    {
        bx.height = Some(h);
    }
}
