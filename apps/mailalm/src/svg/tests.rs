use super::path::{self, Pt, Seg, pt};
use super::*;

/// The picture of an SVG at `side` pixels.
fn draw(svg: &str, side: u32) -> Vec<u8> {
    render(&parse(svg.as_bytes()).expect("a logo"), side).expect("drawn")
}

/// The RGBA of a pixel.
fn px(picture: &[u8], side: u32, x: u32, y: u32) -> [u8; 4] {
    let at = ((y * side + x) * 4) as usize;
    [picture[at], picture[at + 1], picture[at + 2], picture[at + 3]]
}

/// Whether two curves are the same, to rounding.
fn near(a: Seg, b: Seg) -> bool {
    let close = |p: Pt, q: Pt| (p.x - q.x).abs() < 1e-9 && (p.y - q.y).abs() < 1e-9;
    match (a, b) {
        (Seg::Cubic(a1, a2, a3), Seg::Cubic(b1, b2, b3)) => close(a1, b1) && close(a2, b2) && close(a3, b3),
        _ => a == b,
    }
}

fn alpha(picture: &[u8], side: u32, x: u32, y: u32) -> u8 {
    px(picture, side, x, y)[3]
}

#[test]
fn a_filled_square_covers_its_pixels_exactly() {
    let p = draw(r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><rect x="2" y="3" width="4" height="5" fill="#ff0000"/></svg>"##, 10);
    assert_eq!(p.len(), 10 * 10 * 4);
    for y in 0..10 {
        for x in 0..10 {
            let inside = (2..6).contains(&x) && (3..8).contains(&y);
            let want = if inside { [255, 0, 0, 255] } else { [0, 0, 0, 0] };
            assert_eq!(px(&p, 10, x, y), want, "pixel {x}, {y}");
        }
    }
}

#[test]
fn even_odd_leaves_a_hole_non_zero_does_not() {
    let svg = |rule: &str| format!(r#"<svg viewBox="0 0 10 10"><path fill-rule="{rule}" d="M0 0 H10 V10 H0 Z M3 3 H7 V7 H3 Z"/></svg>"#);
    let odd = draw(&svg("evenodd"), 10);
    assert_eq!(alpha(&odd, 10, 5, 5), 0);
    assert_eq!(alpha(&odd, 10, 1, 1), 255);
    assert_eq!(px(&odd, 10, 1, 1), [0, 0, 0, 255], "black by default");
    let nonzero = draw(&svg("nonzero"), 10);
    assert_eq!(alpha(&nonzero, 10, 5, 5), 255);
    assert_eq!(alpha(&nonzero, 10, 1, 1), 255);
}

#[test]
fn edges_between_pixels_are_anti_aliased() {
    // The viewBox is twice as wide as high: met in the middle, the bar covers rows 2.5 to 7.5.
    let p = draw(r#"<svg viewBox="0 0 20 10"><rect width="20" height="10"/></svg>"#, 10);
    assert_eq!(alpha(&p, 10, 5, 1), 0);
    assert_eq!(alpha(&p, 10, 5, 2), 128);
    assert_eq!(alpha(&p, 10, 5, 5), 255);
    assert_eq!(alpha(&p, 10, 5, 7), 128);
    assert_eq!(alpha(&p, 10, 5, 8), 0);
}

#[test]
fn the_aspect_ratio_can_be_stretched_or_aligned() {
    let stretched = draw(r#"<svg viewBox="0 0 20 10" preserveAspectRatio="none"><rect width="20" height="10"/></svg>"#, 10);
    assert_eq!(alpha(&stretched, 10, 5, 0), 255);
    let top = draw(r#"<svg viewBox="0 0 20 10" preserveAspectRatio="xMinYMin meet"><rect width="20" height="10"/></svg>"#, 10);
    assert_eq!(alpha(&top, 10, 5, 0), 255);
    assert_eq!(alpha(&top, 10, 5, 6), 0);
}

#[test]
fn arcs_draw_a_circle() {
    let p = draw(r#"<svg viewBox="0 0 10 10"><path d="M5 0 A5 5 0 1 1 5 10 A5 5 0 1 1 5 0 Z"/></svg>"#, 10);
    assert_eq!(alpha(&p, 10, 5, 5), 255);
    assert_eq!(alpha(&p, 10, 4, 4), 255);
    assert_eq!(alpha(&p, 10, 0, 0), 0, "the corners are outside");
    assert_eq!(alpha(&p, 10, 9, 9), 0);
    let circle = draw(r#"<svg viewBox="0 0 10 10"><circle cx="5" cy="5" r="5"/></svg>"#, 10);
    assert_eq!(alpha(&circle, 10, 5, 5), 255, "the same circle as an element");
    assert_eq!(alpha(&circle, 10, 0, 0), 0);
}

#[test]
fn an_arc_ends_where_it_is_asked_on_its_ellipse() {
    let curves = path::arc(pt(5.0, 0.0), 5.0, 5.0, 0.0, true, true, pt(5.0, 10.0));
    assert_eq!(curves.len(), 2, "a half turn is two quarter turns");
    assert_eq!(curves.last().map(|c| c.2), Some(pt(5.0, 10.0)));
    for (_, _, end) in &curves {
        let r = ((end.x - 5.0).powi(2) + (end.y - 5.0).powi(2)).sqrt();
        assert!((r - 5.0).abs() < 1e-9, "on the circle: {r}");
    }
    // Radii too small to reach the end are scaled up: a half circle of radius 5.
    let scaled = path::arc(pt(0.0, 0.0), 1.0, 1.0, 0.0, false, true, pt(10.0, 0.0));
    let (_, _, mid) = scaled[0];
    assert!((((mid.x - 5.0).powi(2) + mid.y.powi(2)).sqrt() - 5.0).abs() < 1e-9, "{mid:?}");
    // A radius of zero: a straight line; the same ends: nothing.
    assert_eq!(path::arc(pt(0.0, 0.0), 0.0, 3.0, 0.0, false, true, pt(4.0, 0.0)), vec![(pt(0.0, 0.0), pt(4.0, 0.0), pt(4.0, 0.0))]);
    assert!(path::arc(pt(1.0, 1.0), 3.0, 3.0, 0.0, false, true, pt(1.0, 1.0)).is_empty());
}

#[test]
fn path_data_is_read_in_all_its_forms() {
    let mut budget = 100;
    // Relative commands, implicit lines after a move, H and V, compact numbers and flags.
    let segs = path::parse("m1 1 2 0v2h-2z M0,0L-1-1 .5.5 a1 1 0 00 1 1", &mut budget);
    assert_eq!(segs[0], Seg::Move(pt(1.0, 1.0)));
    assert_eq!(segs[1], Seg::Line(pt(3.0, 1.0)));
    assert_eq!(segs[2], Seg::Line(pt(3.0, 3.0)));
    assert_eq!(segs[3], Seg::Line(pt(1.0, 3.0)));
    assert_eq!(segs[4], Seg::Close);
    assert_eq!(segs[5], Seg::Move(pt(0.0, 0.0)));
    assert_eq!(segs[6], Seg::Line(pt(-1.0, -1.0)));
    assert_eq!(segs[7], Seg::Line(pt(0.5, 0.5)));
    assert!(matches!(segs.last(), Some(Seg::Cubic(_, _, end)) if *end == pt(1.5, 1.5)));
    // Quadratic curves become the cubic curves they are; S and T reflect the last control point.
    let mut budget = 100;
    let segs = path::parse("M0 0 Q3 3 6 0 T12 0", &mut budget);
    assert!(near(segs[1], Seg::Cubic(pt(2.0, 2.0), pt(4.0, 2.0), pt(6.0, 0.0))), "{:?}", segs[1]);
    assert!(near(segs[2], Seg::Cubic(pt(8.0, -2.0), pt(10.0, -2.0), pt(12.0, 0.0))), "{:?}", segs[2]);
    let mut budget = 100;
    let segs = path::parse("M0 0 C0 1 1 1 1 0 S2 -1 2 0", &mut budget);
    assert_eq!(segs[2], Seg::Cubic(pt(1.0, -1.0), pt(2.0, -1.0), pt(2.0, 0.0)));
    // Not starting with a move: nothing. An error: what came before it.
    let mut budget = 100;
    assert!(path::parse("L1 1", &mut budget).is_empty());
    let mut budget = 100;
    assert_eq!(path::parse("M0 0 L1 1 L2 x L3 3", &mut budget).len(), 2);
}

#[test]
fn path_commands_are_capped() {
    let mut budget = 10;
    let segs = path::parse(&format!("M0 0{}", " l1 0".repeat(100)), &mut budget);
    assert_eq!((segs.len(), budget), (10, 0));
    // In a whole logo: the rest of a long path is not read, the logo still shows.
    let svg = format!(r#"<svg viewBox="0 0 10 10"><path d="M0 0{}V10 H0 Z"/></svg>"#, "h1".repeat(15_000));
    let logo = parse(svg.as_bytes()).expect("a logo");
    assert_eq!(logo.items[0].path.len(), MAX_PATH_COMMANDS);
}

#[test]
fn transforms_move_shapes() {
    let p = draw(r#"<svg viewBox="0 0 10 10"><g transform="translate(5 5)"><rect width="2" height="2" transform="scale(2)"/></g></svg>"#, 10);
    assert_eq!(alpha(&p, 10, 1, 1), 0);
    assert_eq!(alpha(&p, 10, 5, 5), 255);
    assert_eq!(alpha(&p, 10, 8, 8), 255);
    let rotated = draw(r#"<svg viewBox="0 0 10 10"><rect x="0" y="0" width="10" height="4" transform="rotate(90 5 5)"/></svg>"#, 10);
    assert_eq!(alpha(&rotated, 10, 8, 5), 255);
    assert_eq!(alpha(&rotated, 10, 2, 5), 0);
}

#[test]
fn strokes_are_drawn_around_the_line() {
    let p = draw(r##"<svg viewBox="0 0 10 10"><line x1="0" y1="5" x2="10" y2="5" stroke="#00f" stroke-width="2"/></svg>"##, 10);
    assert_eq!(px(&p, 10, 5, 4), [0, 0, 255, 255]);
    assert_eq!(px(&p, 10, 5, 5), [0, 0, 255, 255]);
    assert_eq!(alpha(&p, 10, 5, 2), 0);
    assert_eq!(alpha(&p, 10, 5, 7), 0);
    // A closed outline's stroke, over its fill.
    let q = draw(r##"<svg viewBox="0 0 10 10"><rect x="2" y="2" width="6" height="6" fill="#fff" stroke="#000" stroke-width="2"/></svg>"##, 10);
    assert_eq!(px(&q, 10, 2, 5), [0, 0, 0, 255]);
    assert_eq!(px(&q, 10, 5, 5), [255, 255, 255, 255]);
    assert_eq!(alpha(&q, 10, 0, 5), 0);
}

#[test]
fn gradients_paint_from_stop_to_stop() {
    let p = draw(
        r##"<svg viewBox="0 0 10 10">
            <defs><linearGradient id="g"><stop offset="0" stop-color="#ff0000"/><stop offset="100%" stop-color="#0000ff"/></linearGradient></defs>
            <rect width="10" height="10" fill="url(#g)"/>
        </svg>"##,
        10,
    );
    let (left, right) = (px(&p, 10, 0, 5), px(&p, 10, 9, 5));
    assert!(left[0] > 200 && left[2] < 50, "{left:?}");
    assert!(right[2] > 200 && right[0] < 50, "{right:?}");
    assert_eq!((left[3], right[3]), (255, 255));
    // Through `href`, a loop of them included: no end, the stops of the first that has some.
    let looped = draw(
        r##"<svg viewBox="0 0 10 10">
            <radialGradient id="a" href="#b"/>
            <radialGradient id="b" xlink:href="#a"><stop stop-color="#00ff00"/><stop offset="1" stop-color="#00ff00"/></radialGradient>
            <rect width="10" height="10" fill="url(#a)"/>
        </svg>"##,
        10,
    );
    assert_eq!(px(&looped, 10, 5, 5), [0, 255, 0, 255]);
    // A missing gradient paints nothing.
    assert!(parse(br#"<svg viewBox="0 0 10 10"><rect width="10" height="10" fill="url(#nothing)"/></svg>"#).is_err());
}

#[test]
fn style_sheets_classes_and_style_attributes_count_in_order() {
    let svg = |rect: &str| format!(r##"<svg viewBox="0 0 10 10"><style>/* rules */ rect {{ fill: #ff0000 }} .a {{ fill: #00ff00 }} @media print {{ .a {{ fill: #000 }} }}</style>{rect}</svg>"##);
    let red = draw(&svg(r##"<rect width="10" height="10" fill="#0000ff"/>"##), 10);
    assert_eq!(px(&red, 10, 5, 5), [255, 0, 0, 255], "an element rule beats an attribute");
    let green = draw(&svg(r#"<rect class="b a" width="10" height="10"/>"#), 10);
    assert_eq!(px(&green, 10, 5, 5), [0, 255, 0, 255], "a class rule beats an element rule");
    let blue = draw(&svg(r#"<rect class="a" style="fill:#0000ff" width="10" height="10"/>"#), 10);
    assert_eq!(px(&blue, 10, 5, 5), [0, 0, 255, 255], "the style attribute beats them all");
    // Inherited from a group, with the opacities multiplied.
    let faint = draw(r##"<svg viewBox="0 0 10 10"><g fill="#fff" opacity="0.5"><rect width="10" height="10" fill-opacity="0.5"/></g></svg>"##, 10);
    assert_eq!(px(&faint, 10, 5, 5), [255, 255, 255, 64]);
    // Not displayed, not visible: not drawn.
    assert!(parse(br#"<svg viewBox="0 0 10 10"><g display="none"><rect width="10" height="10"/></g></svg>"#).is_err());
    assert!(parse(br#"<svg viewBox="0 0 10 10"><rect visibility="hidden" width="10" height="10"/></svg>"#).is_err());
}

#[test]
fn unknown_elements_are_skipped_with_what_they_hold() {
    let p = draw(
        r##"<svg viewBox="0 0 10 10">
            <foo><rect width="10" height="10"/></foo>
            <svg:rect width="5" height="10" fill="#0000ff"/>
            <mask id="m"><rect width="10" height="10"/></mask>
        </svg>"##,
        10,
    );
    assert_eq!(px(&p, 10, 2, 5), [0, 0, 255, 255]);
    assert_eq!(alpha(&p, 10, 7, 5), 0);
}

#[test]
fn scripts_pictures_text_and_links_are_ignored() {
    let p = draw(
        r##"<svg viewBox="0 0 10 10" onload="alert(1)">
            <script type="text/javascript"><![CDATA[ document.location = "https://example.invalid/" ]]></script>
            <image href="https://example.invalid/tracker.png" width="10" height="10"/>
            <use href="https://example.invalid/logo.svg#x"/>
            <foreignObject width="10" height="10"><p xmlns="http://www.w3.org/1999/xhtml">hi</p></foreignObject>
            <text x="0" y="5">text</text>
            <a href="https://example.invalid/"><rect width="5" height="10" onclick="alert(2)"/></a>
            <rect x="5" width="5" height="10" fill="url(https://example.invalid/paint.svg#g)"/>
        </svg>"##,
        10,
    );
    // Only the rect in the link is drawn: the other's paint is outside the logo.
    assert_eq!(alpha(&p, 10, 2, 5), 255);
    assert_eq!(alpha(&p, 10, 7, 5), 0);
    assert!(parse(br#"<svg viewBox="0 0 1 1"><script>alert(1)</script></svg>"#).is_err(), "nothing to show");
}

#[test]
fn entities_are_never_expanded() {
    // A "billion laughs": the DTD is skipped, its entities are left as written.
    let svg = r#"<?xml version="1.0"?>
<!DOCTYPE svg [
  <!ENTITY a "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa">
  <!ENTITY b "&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;&a;">
  <!ENTITY c "&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;&b;">
]>
<!-- a comment -->
<svg viewBox="0 0 10 10"><title>&c;</title><rect id="&c;" width="10" height="10" fill="&#x23;00ff00"/></svg>"#;
    let p = draw(svg, 10);
    assert_eq!(px(&p, 10, 5, 5), [0, 255, 0, 255], "character references are read");
    let root = xml::parse(svg).expect("read");
    assert_eq!(root.children[1].attr("id"), Some("&c;"));
}

#[test]
fn hostile_documents_are_refused_within_the_caps() {
    let elements = format!(r#"<svg viewBox="0 0 1 1">{}<rect width="1" height="1"/></svg>"#, "<g/>".repeat(4_001));
    assert_eq!(parse(elements.as_bytes()).err(), Some("the SVG has too many elements"));
    let deep = format!(r#"<svg viewBox="0 0 1 1">{}<rect width="1" height="1"/>{}</svg>"#, "<g>".repeat(40), "</g>".repeat(40));
    assert_eq!(parse(deep.as_bytes()).err(), Some("the SVG is nested too deep"));
    let attributes: String = (0..70).map(|i| format!(r#" a{i}="1""#)).collect();
    let many = format!(r#"<svg viewBox="0 0 1 1"><rect{attributes} width="1" height="1"/></svg>"#);
    assert!(parse(many.as_bytes()).is_err());
    let large = format!(r#"<svg viewBox="0 0 1 1"><rect width="1" height="1"/>{}</svg>"#, " ".repeat(MAX_INPUT));
    assert_eq!(parse(large.as_bytes()).err(), Some("the SVG is too large"));
    // Many shapes: at most MAX_ITEMS are drawn.
    let shapes = format!(r#"<svg viewBox="0 0 1 1">{}</svg>"#, r#"<rect width="1" height="1"/>"#.repeat(MAX_ITEMS + 10));
    assert_eq!(parse(shapes.as_bytes()).map(|l| l.items.len()), Ok(MAX_ITEMS));
}

#[test]
fn broken_documents_are_refused() {
    assert!(parse(b"").is_err());
    assert!(parse(&[0xff, 0xfe, 0x00]).is_err(), "not UTF-8");
    assert!(parse(br#"<svg viewBox="0 0 10 10"><rect width="10" height="10"/>"#).is_err(), "cut short");
    assert!(parse(br#"<svg viewBox="0 0 10 10"><rect width="10" height="10"></svg>"#).is_err(), "unclosed");
    assert!(parse(br#"<svg viewBox="0 0 10 10"><rect width=10 height=10/></svg>"#).is_err(), "unquoted");
    assert!(parse(br#"<html><rect width="10" height="10"/></html>"#).is_err(), "not an SVG");
    assert!(parse(br#"<svg><rect width="10" height="10"/></svg>"#).is_err(), "no size");
    assert!(parse(br#"<svg viewBox="0 0 0 10"><rect width="10" height="10"/></svg>"#).is_err(), "no width");
    assert!(parse(br#"<svg viewBox="0 0 10"><rect width="10" height="10"/></svg>"#).is_err(), "a short viewBox");
    // A size without a viewBox, and a byte order mark, are fine.
    assert!(parse("\u{feff}<svg width=\"10px\" height=\"10\"><rect width=\"10\" height=\"10\"/></svg>".as_bytes()).is_ok());
}

#[test]
fn huge_numbers_and_sides_stay_in_bounds() {
    let logo = parse(br#"<svg viewBox="0 0 10 10"><rect x="-1e300" y="-1e300" width="1e308" height="1e308"/><path d="M0 0 L1e200 5 L-1e200 9 Z" stroke="red" stroke-width="1e300"/></svg>"#).expect("a logo");
    assert_eq!(render(&logo, 10).map(|p| p.len()), Some(10 * 10 * 4));
    assert_eq!(render(&logo, 100_000).map(|p| p.len()), Some((MAX_SIDE * MAX_SIDE * 4) as usize));
    assert_eq!(render(&logo, 0).map(|p| p.len()), Some(4));
}

/// About 3,000 curves, each blown up to the whole picture: some 90,000 points, as many edges
/// filled; stroked wide, a hundred thousand polygons more. The work is capped for the whole logo,
/// not each shape: such a logo is refused, never drawn for minutes.
#[test]
fn a_logo_too_costly_to_draw_is_refused() {
    let curves = " c1 1 -1 1 0 0".repeat(3_000);
    let filled = format!(r#"<svg viewBox="0 0 1 1"><path d="M0 0{curves}"/></svg>"#);
    assert!(render(&parse(filled.as_bytes()).expect("read"), 96).is_none(), "too many edges");
    let stroked = format!(r#"<svg viewBox="0 0 1 1"><path fill="none" stroke="red" stroke-width="0.5" d="M0 0{curves}"/></svg>"#);
    assert!(render(&parse(stroked.as_bytes()).expect("read"), 96).is_none(), "too many points");
    // A few curves of the same kind are drawn.
    let few = format!(r#"<svg viewBox="0 0 1 1"><path fill="none" stroke="red" stroke-width="0.5" d="M0 0{}"/></svg>"#, " c1 1 -1 1 0 0".repeat(3));
    assert!(render(&parse(few.as_bytes()).expect("read"), 96).is_some());
}

/// 6,000 edges, each from the top of the picture to its bottom: drawn on 96 pixels (some 9
/// million crossings with the sub-scanlines), refused on 256 (some 25 million, past the cap).
#[test]
fn the_crossings_of_edges_and_scanlines_are_capped() {
    let points: Vec<String> = (0..6_000).map(|i| format!("{i},{}", if i % 2 == 0 { 0 } else { 10 })).collect();
    let svg = format!(r#"<svg viewBox="0 0 6000 10" preserveAspectRatio="none"><polygon points="{}"/></svg>"#, points.join(" "));
    let logo = parse(svg.as_bytes()).expect("read");
    assert!(render(&logo, 96).is_some());
    assert!(render(&logo, 256).is_none());
}

/// A stroke far wider than the picture is drawn as one twice its side: it covers it all.
#[test]
fn a_very_wide_stroke_covers_the_picture() {
    let p = draw(r#"<svg viewBox="0 0 10 10"><line x1="5" y1="5" x2="5.1" y2="5" stroke="red" stroke-width="1e9" stroke-linecap="round"/></svg>"#, 10);
    assert_eq!(px(&p, 10, 0, 0), [255, 0, 0, 255]);
    assert_eq!(px(&p, 10, 9, 9), [255, 0, 0, 255]);
}

/// A style sheet's rules are copied into each element they match up to a cap, not each in full.
#[test]
fn the_declarations_a_sheet_gives_an_element_are_capped() {
    let rule = format!(".a {{ {} }}", "fill: #ff0000; ".repeat(64));
    let sheet = style::Sheet::parse(&rule.repeat(512));
    let e = xml::parse(r#"<rect class="a" style="fill: #00ff00"/>"#).expect("read");
    let declarations = sheet.declarations(&e);
    assert_eq!(declarations.len(), 128 + 1, "the sheet's first 128, then the style attribute");
    assert_eq!(declarations.last().map(|(k, v)| (k.as_str(), v.as_str())), Some(("fill", "#00ff00")), "the style attribute still counts last");
}
