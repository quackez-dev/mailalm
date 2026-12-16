//! The reading pane's HTML view: the tree built from a message, its layout (measured by a
//! stand-in for egui's fonts: every character half its size wide, rows 1.2 sizes high), and the
//! dark theme's colours. The widget itself is run without a window, for its pictures only (a
//! click, a right-click, Ctrl+C).

use egui::{Context, Event, Id, Modifiers, OutputCommand, PointerButton, Pos2, RawInput, Rect, Vec2, pos2, vec2};

use super::*;
use crate::css::{self, HAlign, Rgba};
use crate::html_layout::{Laid, Measure, PlacedText, layout};
use crate::html_reader::{drawn_size, picture_at, word_bounds};
use crate::html_view::{Doc, Inline, MAX_COLUMNS, MAX_PIECES, Node, Para, Table, TextPiece, build};

/// Text measured without fonts: each character half its size wide, words wrapped at spaces.
struct Fixed<'a>(&'a [TextPiece]);

impl Measure for Fixed<'_> {
    fn text(&mut self, piece: usize, wrap: f32) -> Vec2 {
        let Some(p) = self.0.get(piece) else { return Vec2::ZERO };
        let size = p.runs.first().map_or(p.size, |r| r.style.size);
        let (cw, lh) = (size * 0.5, size * 1.2);
        let (mut rows, mut widest) = (0usize, 0.0f32);
        for line in p.text().split('\n') {
            rows += 1;
            let mut row = 0.0f32;
            for word in line.split(' ') {
                let ww = word.chars().count() as f32 * cw;
                if row > 0.0 && row + cw + ww > wrap {
                    widest = widest.max(row);
                    rows += 1;
                    row = ww;
                } else if row > 0.0 {
                    row += cw + ww;
                } else {
                    row = ww;
                }
            }
            widest = widest.max(row);
        }
        vec2(widest, rows as f32 * lh)
    }

    fn label(&mut self, text: &str, size: f32) -> Vec2 {
        vec2(text.chars().count() as f32 * size * 0.5, size * 1.2)
    }
}

fn laid(doc: &Doc, width: f32) -> Laid {
    layout(doc, width, &mut Fixed(&doc.pieces))
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

/// The first table of a list of nodes, looked for inside blocks and cells too.
fn first_table(nodes: &[Node]) -> Option<&Table> {
    nodes.iter().find_map(|n| match n {
        Node::Table(t) => Some(t),
        Node::Block(b) => first_table(&b.children),
        Node::Para(_) => None,
    })
}

/// The first paragraph of a list of nodes, looked for inside blocks too.
fn first_para(nodes: &[Node]) -> Option<&Para> {
    nodes.iter().find_map(|n| match n {
        Node::Para(p) => Some(p),
        Node::Block(b) => first_para(&b.children),
        Node::Table(_) => None,
    })
}

/// The placed piece whose text is `text`.
fn placed<'a>(doc: &Doc, l: &'a Laid, text: &str) -> &'a PlacedText {
    l.texts.iter().find(|t| doc.pieces[t.piece].text() == text).unwrap_or_else(|| panic!("{text:?} is not placed"))
}

/// The size of the text holding `c`.
fn size_of(doc: &Doc, c: char) -> Option<f32> {
    doc.pieces.iter().flat_map(|p| &p.runs).find(|r| r.text.contains(c)).map(|r| r.style.size)
}

#[test]
fn a_table_is_a_grid_with_its_widths() {
    let doc = build("<table width=\"600\" cellspacing=\"0\" cellpadding=\"0\"><tr><td width=\"200\">a</td><td>b</td><td>c</td></tr></table>", &[], &[]);
    let table = first_table(&doc.root.children).unwrap();
    assert_eq!(table.columns, 3);
    assert_eq!(table.cells.iter().map(|c| (c.row, c.col, c.colspan)).collect::<Vec<_>>(), [(0, 0, 1), (0, 1, 1), (0, 2, 1)]);
    let l = laid(&doc, 760.0);
    // The fixed column keeps its 200; the two others share the rest.
    for (text, x) in [("a", 0.0), ("b", 200.0), ("c", 400.0)] {
        let t = placed(&doc, &l, text);
        assert!(near(t.pos.x, x) && near(t.pos.y, 0.0), "{text}: {:?}", t.pos);
        assert!(near(t.wrap, 200.0), "{text}: {}", t.wrap);
    }
    // The cells of a row are on one line, not run together.
    assert!(!doc.pieces.iter().any(|p| p.text().contains("a b")));
}

#[test]
fn colspan_and_rowspan_place_the_cells() {
    let doc = build("<table><tr><td colspan=\"2\">wide</td></tr><tr><td>x</td><td>y</td></tr></table>", &[], &[]);
    let table = first_table(&doc.root.children).unwrap();
    assert_eq!(table.columns, 2);
    assert_eq!(table.cells.iter().map(|c| (c.row, c.col, c.colspan, c.rowspan)).collect::<Vec<_>>(), [(0, 0, 2, 1), (1, 0, 1, 1), (1, 1, 1, 1)]);

    let doc = build("<table><tr><td rowspan=\"2\">a</td><td>b</td></tr><tr><td>c</td></tr></table>", &[], &[]);
    let table = first_table(&doc.root.children).unwrap();
    assert_eq!(table.cells.iter().map(|c| (c.row, c.col, c.rowspan)).collect::<Vec<_>>(), [(0, 0, 2), (0, 1, 1), (1, 1, 1)]);
    let l = laid(&doc, 500.0);
    assert!(near(placed(&doc, &l, "b").pos.x, placed(&doc, &l, "c").pos.x), "c is under b, beside a");

    // Hostile spans stay within the caps.
    let doc = build("<table><tr><td colspan=\"100000\" rowspan=\"100000\">a</td><td>b</td></tr></table>", &[], &[]);
    let table = first_table(&doc.root.children).unwrap();
    assert!(table.columns <= MAX_COLUMNS, "{}", table.columns);
    assert!(table.cells.iter().all(|c| c.rowspan == 1));
    let _ = laid(&doc, 500.0);
}

#[test]
fn a_fixed_width_table_is_centred_and_narrowed_to_the_pane() {
    let html = "<table width=\"600\" align=\"center\" bgcolor=\"#eeeeee\"><tr><td>x</td></tr></table>";
    let doc = build(html, &[], &[]);
    let l = laid(&doc, 760.0);
    let r = l.boxes[0].rect;
    assert!(near(r.min.x, 80.0) && near(r.width(), 600.0), "{r:?}");
    assert_eq!(l.boxes[0].fill, Some(Rgba::rgb(0xee, 0xee, 0xee)));
    // In a narrower pane, as wide as the pane (as `max-width: 100%`).
    let l = laid(&doc, 400.0);
    assert!(near(l.boxes[0].rect.min.x, 0.0) && near(l.boxes[0].rect.width(), 400.0), "{:?}", l.boxes[0].rect);
    assert!(near(l.size.x, 400.0));

    // Old HTML's alignment places the table inside; `margin: auto` a block.
    let doc = build("<div align=\"center\"><table width=\"300\" bgcolor=\"#eeeeee\"><tr><td>x</td></tr></table></div>", &[], &[]);
    let l = laid(&doc, 760.0);
    assert!(near(l.boxes[0].rect.min.x, 230.0), "{:?}", l.boxes[0].rect);
    let doc = build("<div style=\"max-width:600px;margin:0 auto;background:#ffffff\">x</div>", &[], &[]);
    let l = laid(&doc, 760.0);
    assert!(near(l.boxes[0].rect.min.x, 80.0) && near(l.boxes[0].rect.width(), 600.0), "{:?}", l.boxes[0].rect);

    // What cannot narrow (a long word) makes the layout wider than the pane: it scrolls.
    let doc = build(&format!("<table width=\"600\"><tr><td>{}</td></tr></table>", "w".repeat(200)), &[], &[]);
    assert!(laid(&doc, 400.0).size.x > 1000.0);
}

#[test]
fn a_bar_of_two_coloured_cells_keeps_its_percentages() {
    let doc = build(
        "<table width=\"100%\" cellspacing=\"0\" cellpadding=\"0\"><tr><td width=\"62%\" bgcolor=\"#3c8dbc\" height=\"8\"></td><td width=\"38%\" bgcolor=\"#f39c12\"></td></tr></table>",
        &[],
        &[],
    );
    let l = laid(&doc, 500.0);
    let cells: Vec<(f32, f32, Option<Rgba>)> = l.boxes.iter().map(|b| (b.rect.width(), b.rect.height(), b.fill)).collect();
    assert_eq!(cells.len(), 2, "{cells:?}");
    assert!(near(cells[0].0, 310.0) && near(cells[1].0, 190.0), "{cells:?}");
    assert!(near(cells[0].1, 8.0) && near(cells[1].1, 8.0), "{cells:?}");
    assert_eq!((cells[0].2, cells[1].2), (Some(Rgba::rgb(0x3c, 0x8d, 0xbc)), Some(Rgba::rgb(0xf3, 0x9c, 0x12))));
}

#[test]
fn background_colours_are_read_and_url_is_never_fetched() {
    let doc = build(
        "<table background=\"https://t.example/table.png\"><tr bgcolor=\"#00ff00\"><td bgcolor=\"#ff0000\">a</td>\
         <td style=\"background: #0000ff url(https://t.example/bg.png) no-repeat\">b</td><td bgcolor=\"ffffff\">c</td></tr></table>\
         <div style=\"background-color: rgba(0, 0, 255, 0.5)\">d</div><div style=\"background-image:url('https://t.example/x.png')\">e</div>",
        &[],
        &[],
    );
    assert!(doc.remote.is_empty(), "{:?}", doc.remote);
    assert!(doc.pictures.is_empty());
    let l = laid(&doc, 600.0);
    let fills: Vec<Rgba> = l.boxes.iter().filter_map(|b| b.fill).collect();
    for c in [Rgba::rgb(0, 255, 0), Rgba::rgb(255, 0, 0), Rgba::rgb(0, 0, 255), Rgba::WHITE, Rgba([0, 0, 255, 128])] {
        assert!(fills.contains(&c), "{c:?} in {fills:?}");
    }
    assert_eq!(fills.len(), 5, "{fills:?}");
}

#[test]
fn borders_and_their_styles() {
    let doc = build(
        "<div style=\"border:2px solid #ccc;border-radius:6px;padding:4px\">x</div><div style=\"border-left:3px solid\">y</div>\
         <div style=\"border:1px #000\">a border without a style is not drawn</div>",
        &[],
        &[],
    );
    let l = laid(&doc, 600.0);
    assert_eq!(l.boxes.len(), 2);
    assert_eq!(l.boxes[0].border, [(2.0, Rgba::rgb(0xcc, 0xcc, 0xcc)); 4]);
    assert!(near(l.boxes[0].radius, 6.0));
    assert_eq!(l.boxes[1].border[3], (3.0, Rgba::BLACK));
    assert_eq!(l.boxes[1].border[0].0, 0.0);
    // The padding and the border push the text in.
    assert!(near(placed(&doc, &l, "x").pos.x, 6.0));
}

#[test]
fn font_sizes_are_read_and_kept_within_bounds() {
    let doc = build(
        "<p><span style=\"font-size:20px\">a</span><font size=\"5\">b</font><span style=\"font-size:12pt\">c</span>\
         <span style=\"font-size:150%\">d</span><span style=\"font-size:200px\">e</span><span style=\"font-size:0\">f</span>\
         <span style=\"font-size:larger\">g</span><small>h</small><span style=\"font: bold 18px/24px Arial\">i</span></p>",
        &[],
        &[],
    );
    let expected = [('a', 20.0), ('b', 21.0), ('c', 16.0), ('d', 21.0), ('e', css::MAX_FONT), ('g', 16.8), ('h', 14.0 / 1.2), ('i', 18.0)];
    for (c, size) in expected {
        let got = size_of(&doc, c).unwrap_or_else(|| panic!("{c} missing"));
        assert!(near(got, size), "{c}: {got}");
    }
    assert_eq!(size_of(&doc, 'f'), None, "text of size 0 is hidden");
    let i = doc.pieces.iter().flat_map(|p| &p.runs).find(|r| r.text.contains('i')).unwrap();
    assert!(i.style.bold && i.style.line_height.is_some_and(|h| near(h, 24.0)));
    // `<font size>` steps out of range are bounded, never an overflow.
    let font = |v: &str| css::font_element_size(v).unwrap_or_else(|| panic!("{v}"));
    assert!(near(font("--2147483648"), css::MAX_FONT.min(css::BASE_SIZE * 3.0)));
    assert!(near(font("-2147483647"), css::BASE_SIZE * 10.0 / 16.0));
    assert_eq!(css::font_element_size("-2147483648"), None, "not a number of the right size");
    assert!(near(font("+-2147483648"), css::BASE_SIZE * 10.0 / 16.0));
    assert!(near(font("+2147483647"), css::MAX_FONT.min(css::BASE_SIZE * 3.0)));
    assert!(near(font("2147483647"), css::MAX_FONT.min(css::BASE_SIZE * 3.0)));
}

#[test]
fn hidden_text_spacers_and_preheaders_are_dropped() {
    let doc = build(
        "<div style=\"display:none;max-height:0;overflow:hidden\">preheader</div><span style=\"max-height:0px;overflow:hidden\">too</span>\
         <td style=\"font-size:0;line-height:0\">&nbsp;</td><p hidden>gone</p><p style=\"visibility:hidden\">gone</p><p>body</p>",
        &[],
        &[],
    );
    assert_eq!(MessageHtml { doc, state: Default::default() }.plain_text(), "body");
}

#[test]
fn scripts_styles_frames_and_forms_are_dropped() {
    let html = "<head><style>p{color:red}</style><title>T</title></head><body><script>alert(1)</script>\
                <iframe src=\"https://x.example\">in frame</iframe><object><p>obj</p></object><svg><text>s</text></svg>\
                <form><input value=\"v\"><textarea>secret</textarea><button>btn</button><select><option>o</option></select></form>\
                <p onclick=\"evil()\">ok</p><script>never closed <b>x</b>";
    let view = MessageHtml::new(html, &[], &[]);
    assert_eq!(view.plain_text(), "ok");
    assert!(view.remote().is_empty());
}

#[test]
fn text_lines_lists_and_alignment() {
    let doc = build("<p>a  b<br>c</p><div><br></div><p>d</p>", &[], &[]);
    assert_eq!(doc.pieces.iter().map(TextPiece::text).collect::<Vec<_>>(), ["a b\nc", "", "d"]);

    let view = MessageHtml::new("<ul><li>a</li><li>b</li></ul><ol><li>x</li><li>y</li></ol><ul style=\"list-style:none\"><li>z</li></ul>", &[], &[]);
    assert_eq!(view.plain_text(), "•\na\n•\nb\n1.\nx\n2.\ny\nz");

    let doc = build("<p style=\"text-align:center\">Title</p><table><tr><td align=\"right\">40.00</td></tr></table><center>c</center>", &[], &[]);
    let aligns: Vec<HAlign> = doc.pieces.iter().map(|p| p.align).collect();
    assert_eq!(aligns, [HAlign::Center, HAlign::Right, HAlign::Center]);
    let l = laid(&doc, 400.0);
    assert!(near(placed(&doc, &l, "Title").wrap, 400.0), "a centred paragraph is aligned in its width");
}

#[test]
fn web_pictures_are_listed_not_fetched_and_shown_once_given() {
    let html = "<p>Hi</p><img src=\" https://cdn.example/a.png \" alt=\"Logo\" width=\"120\" height=\"40px\">\
                <img src=\"http://t.example/o.gif\" width=\"1\" height=\"1\">\
                <img src=\"https://t.example/p.gif\" style=\"WIDTH: 2px; height:2px\">\
                <img src=\"https://t.example/h.gif\" style=\"display: none\">\
                <img src=\"https://cdn.example/a.png\">\
                <img src=\"https://cdn.example/w.png\" width=\"100%\">\
                <img src=\"javascript:x\"><img src=\"data:image/png;base64,AAAA\"><img src=\"cid:nothere\">";
    let view = MessageHtml::new(html, &[], &[]);
    // The same list as the editor's import gives the banner.
    assert_eq!(view.remote(), import_message_html(html, &[], &[]).remote.as_slice());
    assert!(view.doc.images.is_empty());
    // Not loaded: a box of the declared size, with the alternative text.
    let l = laid(&view.doc, 600.0);
    let first = l.pictures.first().unwrap();
    assert_eq!(view.doc.pictures[first.picture].alt, "Logo");
    assert!(near(first.rect.width(), 120.0) && near(first.rect.height(), 40.0), "{:?}", first.rect);
    assert!(!l.pictures.iter().any(|p| view.doc.pictures[p.picture].shown.is_some()));

    // A picture inside a hidden block is listed as hidden (never fetched), and not placed.
    let view = MessageHtml::new("<div style=\"display:none\"><img src=\"https://t.example/pre.png\" width=\"600\" height=\"200\"></div><p>x</p>", &[], &[]);
    assert_eq!(view.remote(), [RemoteImage { url: "https://t.example/pre.png".to_owned(), width: Some(0), height: Some(0) }]);
    assert!(view.doc.pictures.is_empty());

    // Given by the window: shown where the message names it, at its size, and no longer listed.
    let logo = InlineImage::with_content_id(png(120, 40), "remote-1.mailalm").unwrap();
    let view = MessageHtml::new(html, &[], &[("https://cdn.example/a.png".to_owned(), logo.clone())]);
    assert_eq!(view.doc.images, vec![logo]);
    assert_eq!(view.doc.pictures.iter().filter(|p| p.shown == Some(0)).count(), 2);
    assert!(!view.remote().iter().any(|r| r.url == "https://cdn.example/a.png"));
    let l = laid(&view.doc, 600.0);
    let shown: Vec<_> = l.pictures.iter().filter(|p| view.doc.pictures[p.picture].shown.is_some()).map(|p| p.rect.size()).collect();
    assert_eq!(shown.len(), 2);
    assert!(shown.iter().all(|s| near(s.x, 120.0) && near(s.y, 40.0)), "{shown:?}");
    // Narrower than a picture: it is scaled down.
    let big = InlineImage::with_content_id(png(800, 400), "big@x").unwrap();
    let doc = build("<img src=\"cid:big@x\">", &[big], &[]);
    let l = laid(&doc, 400.0);
    assert!(near(l.pictures[0].rect.width(), 400.0) && near(l.pictures[0].rect.height(), 200.0), "{:?}", l.pictures[0].rect);
}

#[test]
fn links_and_buttons() {
    let doc = build(
        "<p>See <a href=\"https://dash.example/r\" style=\"background:#f60;padding:10px 20px;border-radius:4px;color:#ffffff;text-decoration:none\">View reports</a> \
         <a href=\"javascript:alert(1)\">bad</a> <a href=\"https://plain.example/\">plain <b>bold</b></a> \
         <a href=\"https://pic.example/\"><img src=\"cid:none\" alt=\"Logo\" width=\"50\" height=\"20\"></a></p>",
        &[],
        &[],
    );
    assert_eq!(doc.links.iter().map(Link::as_str).collect::<Vec<_>>(), ["https://dash.example/r", "https://plain.example/", "https://pic.example/"]);
    // The painted, padded link is a button: a box in the line.
    let p = first_para(&doc.root.children).unwrap();
    let atoms: Vec<_> = p.items.iter().filter_map(|i| if let Inline::Atom(a) = i { Some(a) } else { None }).collect();
    assert_eq!(atoms.len(), 1);
    assert_eq!(atoms[0].link, Some(0));
    assert_eq!(doc.link_text(0), "View reports");
    let l = laid(&doc, 600.0);
    let areas: Vec<(String, u32, Vec2)> = l.links.iter().map(|a| (doc.link_text(a.link), a.link, a.rect.size())).collect();
    assert_eq!(areas.len(), 2, "{areas:?}");
    // As wide as its text (12 characters of 7 points) and its padding.
    assert_eq!((areas[0].0.as_str(), areas[0].1), ("View reports", 0));
    assert!(near(areas[0].2.x, 124.0) && near(areas[0].2.y, 16.8 + 20.0), "{areas:?}");
    assert_eq!((areas[1].0.as_str(), areas[1].1), ("Logo", 2));
    assert!(near(areas[1].2.x, 50.0) && near(areas[1].2.y, 20.0), "{areas:?}");
    assert!(l.boxes.iter().any(|b| b.fill == Some(Rgba::rgb(0xff, 0x66, 0)) && near(b.radius, 4.0)));
    // A linked word's link text is its whole link's.
    let (piece, run) = doc
        .pieces
        .iter()
        .enumerate()
        .find_map(|(i, p)| p.runs.iter().position(|r| r.text == "bold").map(|r| (i, r)))
        .unwrap();
    assert!(doc.pieces[piece].runs[run].style.bold);
    assert_eq!(doc.pieces[piece].runs[run].style.link.map(|l| doc.link_text(l)).as_deref(), Some("plain bold"));
    // `javascript:` is no link: its text is plain.
    assert!(doc.pieces.iter().flat_map(|p| &p.runs).filter(|r| r.text.contains("bad")).all(|r| r.style.link.is_none() && !r.style.underline));
}

#[test]
fn a_links_text_is_all_of_it_as_seen() {
    let dot = InlineImage::with_content_id(png(1, 1), "dot@x").unwrap();
    let doc = build(
        "<p><a href=\"https://one.example/\">bank.ex<img src=\"cid:dot@x\" width=\"0\" height=\"0\" alt=\"zz\">ample</a></p>\
         <p><a href=\"https://two.example/\">bank<span style=\"color:transparent\">-not-</span><span style=\"color:rgba(0,0,0,0.05)\">faint</span>.example</a></p>\
         <p><a href=\"https://three.example/\">ba<img src=\"cid:gone@x\" alt=\"nk\">.example</a> plain</p>\
         <p><a href=\"https://four.example/\" style=\"background:#f60;padding:2px;color:#fff\">bank.example</a></p>",
        &[dot],
        &[],
    );
    let text = |url: &str| {
        let i = doc.links.iter().position(|l| l.as_str() == url).unwrap();
        doc.link_text(u32::try_from(i).unwrap())
    };
    // A picture shown between two parts does not split the name; its alternative text is not seen.
    assert_eq!(text("https://one.example/"), "bank.example");
    // Transparent or nearly transparent text is not seen.
    assert_eq!(text("https://two.example/"), "bank.example");
    // A picture not shown is a box with its alternative text, apart from the text around it.
    assert_eq!(text("https://three.example/"), "ba nk .example");
    // A button's text.
    assert_eq!(text("https://four.example/"), "bank.example");
}

#[test]
fn hostile_html_stays_within_the_caps() {
    let deep = format!("{}deep", "<table><tr><td>".repeat(5_000));
    let view = MessageHtml::new(&deep, &[], &[]);
    assert!(view.plain_text().contains("deep"));
    let _ = laid(&view.doc, 600.0);

    let nested = format!("{}x{}", "<div style=\"padding:1px;border:1px solid red\">".repeat(10_000), "</div>".repeat(10_000));
    let view = MessageHtml::new(&nested, &[], &[]);
    let l = laid(&view.doc, 600.0);
    assert!(l.boxes.len() <= 64, "{}", l.boxes.len());

    let huge = format!("<div style=\"color:red;{}\" title=\"{}\">x</div>", "a".repeat(600_000), "b".repeat(600_000));
    assert_eq!(MessageHtml::new(&huge, &[], &[]).plain_text(), "x");

    let many = "<b>x</b> ".repeat(300_000);
    let doc = build(&many, &[], &[]);
    assert!(doc.pieces.len() <= MAX_PIECES);
    assert!(doc.pieces.iter().map(|p| p.text().len()).sum::<usize>() <= 1 << 20);
    let _ = laid(&doc, 600.0);

    let paragraphs = "<p>x</p>".repeat(30_000);
    let doc = build(&paragraphs, &[], &[]);
    assert!(doc.pieces.len() <= MAX_PIECES);

    let text = format!("<p>{}</p>", "a ".repeat(3 << 20));
    let doc = build(&text, &[], &[]);
    assert!(doc.pieces.iter().map(|p| p.text().len()).sum::<usize>() <= 1 << 20);
}

#[test]
fn the_dark_theme_inverts_lightness_and_keeps_contrast() {
    let page = css::dark_background(Rgba::WHITE);
    assert!(page.0[..3].iter().all(|c| *c < 40), "white becomes the pane's dark: {page:?}");
    assert_eq!(css::dark_background(Rgba::BLACK), Rgba::WHITE);
    let text = css::dark_text(Rgba::BLACK, page);
    assert!(text.0[..3].iter().all(|c| *c > 200), "black text becomes light: {text:?}");
    assert!(css::contrast(text, page) >= css::MIN_CONTRAST);
    // Hue and saturation kept.
    let orange = Rgba::rgb(0xff, 0x66, 0x00);
    let (h, s, _) = css::to_hsl([0xff, 0x66, 0x00]);
    let dark = css::dark_background(orange);
    let (h2, s2, _) = css::to_hsl([dark.0[0], dark.0[1], dark.0[2]]);
    assert!((h - h2).abs() < 0.01 && (s - s2).abs() < 0.02, "{orange:?} -> {dark:?}");
    // Grey text on white, too faint once inverted: made lighter until it reads.
    let grey = css::dark_text(Rgba::rgb(0x99, 0x99, 0x99), page);
    assert!(css::contrast(grey, page) >= css::MIN_CONTRAST, "{grey:?}");
    // On every background, the contrast is reached.
    for bg in [Rgba::rgb(0x2d, 0x37, 0x48), Rgba::rgb(0xff, 0x66, 0), Rgba::rgb(0x77, 0x77, 0x77), Rgba::rgb(0xf4, 0xf4, 0xf4)] {
        for fg in [Rgba::WHITE, Rgba::BLACK, Rgba::rgb(0x88, 0x88, 0x88), Rgba::rgb(0, 0, 238)] {
            let under = css::dark_background(bg);
            assert!(css::contrast(css::dark_text(fg, under), under) >= css::MIN_CONTRAST, "{fg:?} on {bg:?}");
        }
    }
}

#[test]
fn colours_and_lengths_as_css_and_html_write_them() {
    for (value, rgba) in [
        ("#f60", Rgba::rgb(0xff, 0x66, 0)),
        ("#FF6600", Rgba::rgb(0xff, 0x66, 0)),
        ("#ff660080", Rgba([0xff, 0x66, 0, 0x80])),
        ("rgb(255, 102, 0)", Rgba::rgb(0xff, 0x66, 0)),
        ("rgba(0,0,0,0.5)", Rgba([0, 0, 0, 128])),
        ("rgb(100% 0% 0%)", Rgba::rgb(255, 0, 0)),
        ("hsl(120, 100%, 25%)", Rgba::rgb(0, 128, 0)),
        ("WhiteSmoke", Rgba::rgb(245, 245, 245)),
        ("transparent", Rgba([0, 0, 0, 0])),
    ] {
        assert_eq!(css::parse_color(value), Some(rgba), "{value}");
    }
    assert_eq!(css::parse_color("url(https://x.example/a.png)"), None);
    assert_eq!(css::html_color("ffffff"), Some(Rgba::WHITE));
    assert!(matches!(css::parse_len("12pt", 14.0), Some(css::Len::Px(v)) if near(v, 16.0)));
    assert_eq!(css::parse_len("2em", 10.0), Some(css::Len::Px(20.0)));
    assert_eq!(css::parse_len("1.5rem", 10.0), Some(css::Len::Px(21.0)));
    assert_eq!(css::parse_len("50%", 14.0), Some(css::Len::Pct(50.0)));
    assert_eq!(css::parse_len("auto", 14.0), None);
    assert_eq!(css::html_len("600"), Some(css::Len::Px(600.0)));
    assert_eq!(css::html_len("100%"), Some(css::Len::Pct(100.0)));
    assert_eq!(css::parse_len("1e30px", 14.0), Some(css::Len::Px(css::MAX_LENGTH)));
}

#[test]
fn words_for_a_double_click() {
    assert_eq!(word_bounds("Hello, world", 8), (7, 12));
    assert_eq!(word_bounds("Hello, world", 0), (0, 5));
    assert_eq!(word_bounds("Hello, world", 5), (0, 5), "just after a word: that word");
    assert_eq!(word_bounds("a  b", 2), (2, 3));
    assert_eq!(word_bounds("", 0), (0, 0));
}

/// The text sizes drawn come from a short list: each new one fills egui's font atlas with its
/// glyphs again, and a message's sizes may be any number.
#[test]
fn text_sizes_are_drawn_from_a_short_list() {
    assert_eq!(drawn_size(14.0), 14.0);
    assert_eq!(drawn_size(11.0 * 4.0 / 3.0), 14.5, "11pt");
    assert_eq!(drawn_size(16.8), 17.0);
    assert_eq!(drawn_size(14.0 / 1.2), 11.5);
    let mut drawn: Vec<u32> = (0..=4000).map(|i| drawn_size(css::MIN_FONT + (css::MAX_FONT - css::MIN_FONT) * i as f32 / 4000.0).to_bits()).collect();
    drawn.sort_unstable();
    drawn.dedup();
    assert_eq!(drawn.len(), 81, "half a point apart, from 8 to 48");
    // Never further than a quarter of a point from the message's own size.
    for i in 0..=4000 {
        let size = css::MIN_FONT + (css::MAX_FONT - css::MIN_FONT) * i as f32 / 4000.0;
        assert!((drawn_size(size) - size).abs() <= 0.25 + 1e-4, "{size}");
    }
}

/// A message built again as its web pictures arrive keeps the pictures already decoded (and on
/// the GPU) that it still shows; those it no longer shows go.
#[test]
fn pictures_decoded_before_are_kept_when_the_message_is_built_again() {
    let a = InlineImage::with_content_id(png(4, 4), "a@x").unwrap();
    let b = InlineImage::with_content_id(png(4, 4), "b@x").unwrap();
    let mut old = MessageHtml::new("<img src=\"cid:a@x\"><img src=\"cid:b@x\">", &[a.clone(), b], &[]);
    for id in ["a@x", "b@x", "gone@x"] {
        old.state.textures.insert(id.to_owned(), None);
    }
    let mut new = MessageHtml::new("<img src=\"cid:a@x\">", &[a], &[]);
    new.keep_pictures_of(old);
    let mut kept: Vec<&str> = new.state.textures.keys().map(String::as_str).collect();
    kept.sort_unstable();
    assert_eq!(kept, ["a@x"]);
}

/// The message built again as web pictures arrive keeps the picture selected; another message
/// does not.
#[test]
fn the_picture_selected_stays_when_the_message_is_built_again() {
    let html = "<img src=\"cid:a@x\"><img src=\"https://cdn.example/b.png\">";
    let a = InlineImage::with_content_id(png(40, 20), "a@x").unwrap();
    let b = InlineImage::with_content_id(png(40, 20), "web1-0.mailalm").unwrap();
    let selected = || {
        let mut old = MessageHtml::new(html, std::slice::from_ref(&a), &[]);
        old.state.picture = Some(0);
        old
    };
    let mut new = MessageHtml::new(html, std::slice::from_ref(&a), &[("https://cdn.example/b.png".to_owned(), b)]);
    new.keep_pictures_of(selected());
    assert_eq!(new.state.picture, Some(0));
    let mut other = MessageHtml::new("<img src=\"cid:a@x\">", std::slice::from_ref(&a), &[]);
    other.keep_pictures_of(selected());
    assert_eq!(other.state.picture, None);
}

/// The picture pointed at is one that is shown, not the box of one that is blocked.
#[test]
fn only_a_picture_shown_is_pointed_at() {
    let a = InlineImage::with_content_id(png(40, 20), "a@x").unwrap();
    let doc = build("<div><img src=\"cid:a@x\"></div><div><img src=\"https://cdn.example/b.png\" width=\"40\" height=\"20\"></div>", &[a], &[]);
    let l = laid(&doc, 400.0);
    assert_eq!(l.pictures.len(), 2);
    let at = |i: usize| picture_at(&doc, &l, l.pictures[i].rect.center());
    assert_eq!((at(0), at(1)), (Some(0), None));
    assert_eq!(picture_at(&doc, &l, pos2(300.0, 10.0)), None, "beside them");
}

/// One frame of the reader, 400 points wide, with what the mouse and the keyboard did; the
/// pictures copied, by their size.
fn frame(ctx: &Context, html: &mut MessageHtml, events: Vec<Event>) -> Vec<[usize; 2]> {
    let input = RawInput { screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(400.0, 300.0))), events, ..RawInput::default() };
    let output = ctx.run_ui(input, |ui| {
        HtmlReader::new(html).id(Id::unique("mailalm-test-reader")).show(ui);
    });
    let copied = output.platform_output.commands.iter().filter_map(|c| match c {
        OutputCommand::CopyImage(image) => Some(image.size),
        _ => None,
    });
    let copied = copied.collect();
    output.drop_without_applying_deltas();
    copied
}

/// The mouse moved to `pos`, its button pressed, then let go, each in a frame of its own.
fn click(ctx: &Context, html: &mut MessageHtml, pos: Pos2, button: PointerButton) {
    frame(ctx, html, vec![Event::PointerMoved(pos)]);
    for pressed in [true, false] {
        frame(ctx, html, vec![Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }]);
    }
}

/// A picture clicked is selected, and Ctrl+C copies it at its own size, not the one it is shown
/// at; a click beside it selects none; a right-click selects it and opens the menu on it, also
/// when it is a link (which a click only follows).
#[test]
fn a_picture_is_selected_and_copied() {
    let image = InlineImage::from_pixels(40, 20, &[200; 40 * 20 * 4]).unwrap();
    let ctx = Context::default();
    ctx.set_fonts(egui::FontDefinitions::empty());
    let (on, beside) = (pos2(10.0, 5.0), pos2(200.0, 5.0));

    let mut html = MessageHtml::new(&format!("<img src=\"cid:{}\" width=\"20\">", image.content_id), std::slice::from_ref(&image), &[]);
    assert!(frame(&ctx, &mut html, Vec::new()).is_empty());
    click(&ctx, &mut html, on, PointerButton::Primary);
    assert_eq!(html.state.picture, Some(0));
    assert_eq!(frame(&ctx, &mut html, vec![Event::Copy]), [[40, 20]]);
    click(&ctx, &mut html, beside, PointerButton::Primary);
    assert_eq!(html.state.picture, None);
    assert!(frame(&ctx, &mut html, vec![Event::Copy]).is_empty());

    let ctx = Context::default();
    ctx.set_fonts(egui::FontDefinitions::empty());
    let mut html = MessageHtml::new(&format!("<a href=\"https://shop.example/\"><img src=\"cid:{}\"></a>", image.content_id), &[image], &[]);
    frame(&ctx, &mut html, Vec::new());
    click(&ctx, &mut html, on, PointerButton::Primary);
    assert_eq!(html.state.picture, None);
    assert!(html.take_clicked_link().is_some());
    click(&ctx, &mut html, on, PointerButton::Secondary);
    assert_eq!((html.state.menu, html.state.picture), (Some(0), Some(0)));
    assert!(html.take_clicked_link().is_none());
    assert!(html.take_picture_to_save().is_none(), "only when the menu asks it");
}
