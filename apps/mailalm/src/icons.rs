//! The line icons of the validated mockups, drawn with egui's painter (no image, icon font or SVG
//! library to embed).
//!
//! Each icon is the SVG path the mockups use, in a 24 x 24 box ([`Icon::path`]). This module reads
//! that path once (moves, lines, cubic and quadratic curves, arcs), turns it into polylines, and
//! draws them with a round-ended line in the colour asked, at any size: the icons follow the theme.

use std::sync::OnceLock;

use egui::epaint::PathShape;
use egui::{Atom, Color32, Painter, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2, pos2};

mod table;

pub use table::Icon;

/// The mockups' usual line width, in the 24 x 24 box.
const LINE: f32 = 2.0;

/// One piece of a path, in the 24 x 24 box.
#[derive(Clone, Debug, PartialEq)]
struct Piece {
    points: Vec<Pos2>,
    closed: bool,
}

/// Every icon's pieces, read once, in the order of [`Icon::ALL`].
fn outlines() -> &'static [Vec<Piece>] {
    static OUTLINES: OnceLock<Vec<Vec<Piece>>> = OnceLock::new();
    OUTLINES.get_or_init(|| Icon::ALL.iter().map(|icon| parse(icon.path())).collect())
}

fn pieces(icon: Icon) -> &'static [Piece] {
    // `Icon::ALL` lists the variants in their order (checked by a test).
    &outlines()[icon as usize]
}

/// Draws `icon` centred in `rect`, as big as its smaller side, with the mockups' line width.
pub fn paint(painter: &Painter, rect: Rect, icon: Icon, color: Color32) {
    paint_with(painter, rect, icon, color, LINE);
}

/// Draws `icon` centred in `rect` with a line `width` wide in the 24 x 24 box (the mockups use 1.8 to
/// 2.6).
pub fn paint_with(painter: &Painter, rect: Rect, icon: Icon, color: Color32, width: f32) {
    draw(painter, rect, pieces(icon), color, width);
}

/// The flag of a flagged message: [`Icon::Flag`] with its cloth filled, in `rect` as [`paint`].
pub fn paint_flag_filled(painter: &Painter, rect: Rect, color: Color32) {
    let side = rect.width().min(rect.height());
    if side <= 0.0 {
        return;
    }
    let scale = side / 24.0;
    let origin = rect.center() - Vec2::splat(12.0 * scale);
    let place = |(x, y): (f32, f32)| origin + Vec2::new(x, y) * scale;
    // The cloth (4,4 → 17,4 → 15,8 → 17,12 → 4,12) has a notch: two convex halves.
    for half in [[(4.0, 4.0), (17.0, 4.0), (15.0, 8.0), (4.0, 8.0)], [(4.0, 8.0), (15.0, 8.0), (17.0, 12.0), (4.0, 12.0)]] {
        painter.add(PathShape::convex_polygon(half.into_iter().map(place).collect(), color, Stroke::NONE));
    }
    paint(painter, rect, Icon::Flag, color);
}

/// Draws an SVG path `d` of a 24 x 24 box that is not one of the mockups' icons (the editor's
/// quote, heading, undo…), as [`paint_with`] does. It is read at each call: for a few small paths.
pub fn paint_path(painter: &Painter, rect: Rect, d: &str, color: Color32, width: f32) {
    draw(painter, rect, &parse(d), color, width);
}

fn draw(painter: &Painter, rect: Rect, pieces: &[Piece], color: Color32, width: f32) {
    let side = rect.width().min(rect.height());
    if side <= 0.0 {
        return;
    }
    let scale = side / 24.0;
    let origin = rect.center() - Vec2::splat(12.0 * scale);
    let place = |p: Pos2| origin + p.to_vec2() * scale;
    let w = (width * scale).max(1.0);
    let stroke = Stroke::new(w, color);
    for piece in pieces {
        let mut points: Vec<Pos2> = piece.points.iter().map(|p| place(*p)).collect();
        let span = points.iter().fold(Rect::NOTHING, |r, p| r.union(Rect::from_min_max(*p, *p)));
        if span.width().max(span.height()) < 0.5 {
            // A dot ("h.01"): a round end on its own.
            painter.circle_filled(points[0], w / 2.0, color);
            continue;
        }
        // A closed piece is drawn as a line back to its start: the corner there gets round ends,
        // as every other sharp corner does below.
        if piece.closed {
            points.push(points[0]);
        }
        // egui joins the segments of a line with a pointed corner: on a turn of nearly 180° (a
        // book's spine where its bottom curve comes back up) the point becomes a long needle. The
        // mockups' joins are round: the line is cut at sharp turns and each run has round ends.
        for run in runs(&points) {
            painter.circle_filled(run[0], w / 2.0, color);
            painter.circle_filled(run[run.len() - 1], w / 2.0, color);
            painter.add(PathShape::line(run.to_vec(), stroke));
        }
    }
}

/// `points` cut where the line turns sharply (more than 120°), each run with at least two points;
/// repeated points are left out first.
fn runs(points: &[Pos2]) -> Vec<&[Pos2]> {
    // Indexes of the points kept: a point equal to the one before adds nothing but a turn of no
    // direction.
    let kept: Vec<usize> = (0..points.len()).filter(|&i| i == 0 || (points[i] - points[i - 1]).length_sq() > 1e-6).collect();
    let mut out = Vec::new();
    let mut start = 0;
    for k in 1..kept.len().saturating_sub(1) {
        let (a, b, c) = (points[kept[k - 1]], points[kept[k]], points[kept[k + 1]]);
        let (d1, d2) = ((b - a).normalized(), (c - b).normalized());
        if d1.dot(d2) < -0.5 {
            out.push((start, k));
            start = k;
        }
    }
    if kept.len() >= 2 {
        out.push((start, kept.len() - 1));
    }
    // A run of the kept points is a run of the original ones minus repeats, which draw nothing.
    out.into_iter().filter(|(a, b)| b > a).map(|(a, b)| &points[kept[a]..=kept[b]]).collect()
}

/// The icon as a piece of a widget's label, 12 points square (a menu's chevron, e.g.
/// `ui.menu_button((tr("Move"), icons::atom(Icon::ChevronDown)), …)`). It takes the label's text
/// colour. A toolbar button's icon is [`atom_sized`] at 16: `(icons::atom_sized(Icon::Reply, 16.0), tr("Reply"))`.
pub fn atom(icon: Icon) -> Atom<'static> {
    atom_sized(icon, 12.0)
}

/// [`atom`] at another size.
pub fn atom_sized(icon: Icon, size: f32) -> Atom<'static> {
    Atom::paint(Vec2::splat(size), move |ui, args| paint(ui.painter(), args.rect, icon, args.fallback_text_color))
}

/// A flat icon button with a tooltip. `hover_fill` is drawn under the icon on hover. The icon is
/// drawn at 16 points, or smaller when `size` is.
pub fn button(ui: &mut Ui, icon: Icon, size: Vec2, color: Color32, hover_fill: Color32, tooltip: &str) -> Response {
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    if response.hovered() {
        ui.painter().rect_filled(rect, 4.0, hover_fill);
    }
    let side = size.x.min(size.y).min(16.0);
    paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(side)), icon, color);
    response.on_hover_text(tooltip)
}

// ---------------------------------------------------------------------------------------------
// The SVG path reader.

/// Steps for a curve, and for a full turn of an arc.
const CURVE_STEPS: usize = 10;
const TURN_STEPS: f32 = 32.0;

/// Reads an SVG path (`d`) into polylines. Unknown letters end the reading: the pieces read so far
/// are kept.
fn parse(d: &str) -> Vec<Piece> {
    let mut reader = Reader { s: d.as_bytes(), i: 0 };
    let mut pieces: Vec<Piece> = Vec::new();
    let mut current: Vec<Pos2> = Vec::new();
    let mut pen = pos2(0.0, 0.0);
    let mut start = pen;
    // The second control point of the last curve, for S and T.
    let mut last_cubic: Option<Pos2> = None;
    let mut last_quad: Option<Pos2> = None;
    let mut command = b'M';

    let flush = |current: &mut Vec<Pos2>, pieces: &mut Vec<Piece>, closed: bool| {
        if !current.is_empty() {
            pieces.push(Piece { points: std::mem::take(current), closed });
        }
    };

    loop {
        reader.skip_separators();
        let Some(c) = reader.peek() else { break };
        if c.is_ascii_alphabetic() {
            command = c;
            reader.i += 1;
            if command == b'Z' || command == b'z' {
                flush(&mut current, &mut pieces, true);
                pen = start;
                last_cubic = None;
                last_quad = None;
                continue;
            }
        } else if !(c.is_ascii_digit() || c == b'-' || c == b'+' || c == b'.') {
            break;
        }
        let relative = command.is_ascii_lowercase();
        let base = if relative { pen.to_vec2() } else { Vec2::ZERO };
        let point = |r: &mut Reader| -> Option<Pos2> { Some(pos2(r.number()?, r.number()?) + base) };
        let mut cubic = None;
        let mut quad = None;
        match command.to_ascii_uppercase() {
            b'M' => {
                let Some(p) = point(&mut reader) else { break };
                flush(&mut current, &mut pieces, false);
                current.push(p);
                pen = p;
                start = p;
                // More pairs after a move are lines.
                command = if relative { b'l' } else { b'L' };
            }
            b'L' => {
                let Some(p) = point(&mut reader) else { break };
                line_to(&mut current, pen, p);
                pen = p;
            }
            b'H' => {
                let Some(x) = reader.number() else { break };
                let p = pos2(x + base.x, pen.y);
                line_to(&mut current, pen, p);
                pen = p;
            }
            b'V' => {
                let Some(y) = reader.number() else { break };
                let p = pos2(pen.x, y + base.y);
                line_to(&mut current, pen, p);
                pen = p;
            }
            b'C' => {
                let (Some(c1), Some(c2), Some(p)) = (point(&mut reader), point(&mut reader), point(&mut reader)) else { break };
                cubic_to(&mut current, pen, c1, c2, p);
                cubic = Some(c2);
                pen = p;
            }
            b'S' => {
                let (Some(c2), Some(p)) = (point(&mut reader), point(&mut reader)) else { break };
                let c1 = last_cubic.map_or(pen, |c| pen + (pen - c));
                cubic_to(&mut current, pen, c1, c2, p);
                cubic = Some(c2);
                pen = p;
            }
            b'Q' => {
                let (Some(c1), Some(p)) = (point(&mut reader), point(&mut reader)) else { break };
                quad_to(&mut current, pen, c1, p);
                quad = Some(c1);
                pen = p;
            }
            b'T' => {
                let Some(p) = point(&mut reader) else { break };
                let c1 = last_quad.map_or(pen, |c| pen + (pen - c));
                quad_to(&mut current, pen, c1, p);
                quad = Some(c1);
                pen = p;
            }
            b'A' => {
                let (Some(rx), Some(ry), Some(rotation)) = (reader.number(), reader.number(), reader.number()) else { break };
                let (Some(large), Some(sweep)) = (reader.flag(), reader.flag()) else { break };
                let Some(p) = point(&mut reader) else { break };
                arc_to(&mut current, pen, rx, ry, rotation, large, sweep, p);
                pen = p;
            }
            _ => break,
        }
        last_cubic = cubic;
        last_quad = quad;
    }
    flush(&mut current, &mut pieces, false);
    pieces
}

struct Reader<'a> {
    s: &'a [u8],
    i: usize,
}

impl Reader<'_> {
    fn peek(&self) -> Option<u8> {
        self.s.get(self.i).copied()
    }

    fn skip_separators(&mut self) {
        while matches!(self.peek(), Some(b' ' | b',' | b'\t' | b'\n' | b'\r')) {
            self.i += 1;
        }
    }

    /// A number: "-14.7", ".01", "4e-3". A second "." or a sign starts the next number ("0-14.7").
    fn number(&mut self) -> Option<f32> {
        self.skip_separators();
        let begin = self.i;
        if matches!(self.peek(), Some(b'-' | b'+')) {
            self.i += 1;
        }
        let mut dot = false;
        let mut digits = false;
        while let Some(c) = self.peek() {
            if c.is_ascii_digit() {
                digits = true;
            } else if c == b'.' && !dot {
                dot = true;
            } else {
                break;
            }
            self.i += 1;
        }
        if digits && matches!(self.peek(), Some(b'e' | b'E')) {
            let mark = self.i;
            self.i += 1;
            if matches!(self.peek(), Some(b'-' | b'+')) {
                self.i += 1;
            }
            if self.peek().is_some_and(|c| c.is_ascii_digit()) {
                while self.peek().is_some_and(|c| c.is_ascii_digit()) {
                    self.i += 1;
                }
            } else {
                self.i = mark;
            }
        }
        if !digits {
            self.i = begin;
            return None;
        }
        std::str::from_utf8(&self.s[begin..self.i]).ok()?.parse().ok()
    }

    /// An arc's flag: one "0" or "1", which may touch the next number ("a8 8 0 0114 4").
    fn flag(&mut self) -> Option<bool> {
        self.skip_separators();
        let flag = match self.peek()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.i += 1;
        Some(flag)
    }
}

fn line_to(current: &mut Vec<Pos2>, pen: Pos2, p: Pos2) {
    if current.is_empty() {
        current.push(pen);
    }
    current.push(p);
}

fn cubic_to(current: &mut Vec<Pos2>, p0: Pos2, c1: Pos2, c2: Pos2, p3: Pos2) {
    if current.is_empty() {
        current.push(p0);
    }
    for step in 1..=CURVE_STEPS {
        let t = step as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let p = p0.to_vec2() * (u * u * u) + c1.to_vec2() * (3.0 * u * u * t) + c2.to_vec2() * (3.0 * u * t * t) + p3.to_vec2() * (t * t * t);
        current.push(p.to_pos2());
    }
}

fn quad_to(current: &mut Vec<Pos2>, p0: Pos2, c1: Pos2, p2: Pos2) {
    if current.is_empty() {
        current.push(p0);
    }
    for step in 1..=CURVE_STEPS {
        let t = step as f32 / CURVE_STEPS as f32;
        let u = 1.0 - t;
        let p = p0.to_vec2() * (u * u) + c1.to_vec2() * (2.0 * u * t) + p2.to_vec2() * (t * t);
        current.push(p.to_pos2());
    }
}

/// An SVG arc from `p0` to `p1`, through its centre (SVG 1.1, appendix F.6.5).
#[allow(clippy::too_many_arguments)]
fn arc_to(current: &mut Vec<Pos2>, p0: Pos2, rx: f32, ry: f32, rotation: f32, large: bool, sweep: bool, p1: Pos2) {
    if current.is_empty() {
        current.push(p0);
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || p0 == p1 {
        current.push(p1);
        return;
    }
    let (sin, cos) = rotation.to_radians().sin_cos();
    let dx = (p0.x - p1.x) / 2.0;
    let dy = (p0.y - p1.y) / 2.0;
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    // Radii too small for the two points are scaled up.
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let k = lambda.sqrt();
        rx *= k;
        ry *= k;
    }
    let num = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1;
    let den = rx * rx * y1 * y1 + ry * ry * x1 * x1;
    let mut root = if den == 0.0 { 0.0 } else { (num / den).max(0.0).sqrt() };
    if large == sweep {
        root = -root;
    }
    let cx1 = root * rx * y1 / ry;
    let cy1 = -root * ry * x1 / rx;
    let cx = cos * cx1 - sin * cy1 + (p0.x + p1.x) / 2.0;
    let cy = sin * cx1 + cos * cy1 + (p0.y + p1.y) / 2.0;
    let angle = |ux: f32, uy: f32| uy.atan2(ux);
    let theta1 = angle((x1 - cx1) / rx, (y1 - cy1) / ry);
    let theta2 = angle((-x1 - cx1) / rx, (-y1 - cy1) / ry);
    let tau = std::f32::consts::TAU;
    let mut delta = theta2 - theta1;
    if sweep && delta < 0.0 {
        delta += tau;
    } else if !sweep && delta > 0.0 {
        delta -= tau;
    }
    let steps = ((delta.abs() / tau) * TURN_STEPS).ceil().max(2.0) as usize;
    for step in 1..=steps {
        let t = theta1 + delta * step as f32 / steps as f32;
        let (s, c) = t.sin_cos();
        let x = cx + rx * c * cos - ry * s * sin;
        let y = cy + rx * c * sin + ry * s * cos;
        current.push(pos2(x, y));
    }
    // The last point is exactly where the path says.
    if let Some(last) = current.last_mut() {
        *last = p1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_is_in_the_order_of_the_variants() {
        for (i, icon) in Icon::ALL.iter().enumerate() {
            assert_eq!(*icon as usize, i, "{icon:?}");
        }
    }

    #[test]
    fn every_icon_is_read_whole_and_fits_its_box() {
        for icon in Icon::ALL {
            let pieces = parse(icon.path());
            assert!(!pieces.is_empty(), "{icon:?}");
            // As many pieces as moves: nothing was left unread.
            let moves = icon.path().bytes().filter(|c| *c == b'M' || *c == b'm').count();
            assert_eq!(pieces.len(), moves, "{icon:?}");
            for piece in &pieces {
                for p in &piece.points {
                    assert!(p.x.is_finite() && p.y.is_finite(), "{icon:?}");
                    assert!((-0.5..=24.5).contains(&p.x) && (-0.5..=24.5).contains(&p.y), "{icon:?}: {p:?}");
                }
            }
        }
    }

    #[test]
    fn numbers_that_touch_are_split() {
        let pieces = parse("M20 11a8 8 0 0 0-14.7-4.3L4 8");
        assert_eq!(pieces.len(), 1);
        let last = *pieces[0].points.last().unwrap();
        assert_eq!(last, pos2(4.0, 8.0));
        let arc_end = pieces[0].points.iter().find(|p| (p.x - 5.3).abs() < 1e-3 && (p.y - 6.7).abs() < 1e-3);
        assert!(arc_end.is_some(), "{:?}", pieces[0].points);
    }

    #[test]
    fn two_half_arcs_make_a_circle() {
        // The mockups' circle: "M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18".
        let pieces = parse("M12 3a9 9 0 1 0 0 18a9 9 0 1 0 0-18");
        assert_eq!(pieces.len(), 1);
        for p in &pieces[0].points {
            let r = (p.to_vec2() - Vec2::splat(12.0)).length();
            assert!((r - 9.0).abs() < 0.01, "{p:?} is {r} from the centre");
        }
        // It goes round the left side first (sweep 0 from the top), then the right side.
        assert!(pieces[0].points.iter().any(|p| p.x < 4.0));
        assert!(pieces[0].points.iter().any(|p| p.x > 20.0));
    }

    #[test]
    fn closed_paths_and_dots() {
        let pieces = parse("M5 5h14v14H5zM12 17h.01");
        assert_eq!(pieces.len(), 2);
        assert!(pieces[0].closed);
        assert_eq!(pieces[0].points, vec![pos2(5.0, 5.0), pos2(19.0, 5.0), pos2(19.0, 19.0), pos2(5.0, 19.0)]);
        assert!(!pieces[1].closed);
        assert_eq!(pieces[1].points.len(), 2);
    }

    #[test]
    fn smooth_curves_mirror_the_last_control_point() {
        // "c0 4 4 4 4 0" bulges to y > 0; "s4-4 4 0" mirrors its second control point (4, 4) into
        // (4, -4), so it bulges to y < 0.
        let pieces = parse("M0 0c0 4 4 4 4 0s4-4 4 0");
        let points = &pieces[0].points;
        assert_eq!(*points.last().unwrap(), pos2(8.0, 0.0));
        assert!(points.iter().any(|p| p.y > 2.0));
        assert!(points.iter().any(|p| p.y < -2.0));
    }

    #[test]
    fn lines_are_cut_at_sharp_turns() {
        // A right angle and a gentle bend stay joined.
        let square = [pos2(0.0, 0.0), pos2(10.0, 0.0), pos2(10.0, 10.0), pos2(12.0, 14.0)];
        assert_eq!(runs(&square), vec![&square[..]]);
        // A turn back (the book's spine) cuts the line there; both runs share the corner.
        let back = [pos2(0.0, 0.0), pos2(0.0, 10.0), pos2(1.0, 0.0)];
        assert_eq!(runs(&back), vec![&back[..2], &back[1..]]);
        // Repeated points neither cut nor make a run of their own.
        let repeated = [pos2(0.0, 0.0), pos2(0.0, 0.0), pos2(5.0, 0.0), pos2(5.0, 0.0)];
        assert_eq!(runs(&repeated).len(), 1);
        assert!(runs(&[pos2(1.0, 1.0)]).is_empty());
    }

    #[test]
    fn the_book_is_cut_where_its_bottom_turns_back_up() {
        let pieces = parse(Icon::Book.path());
        let mut outline = pieces[0].points.clone();
        assert!(pieces[0].closed);
        outline.push(outline[0]);
        let cut = runs(&outline);
        assert_eq!(cut.len(), 2, "{cut:?}");
        // The cut is at the bottom of the spine, (4, 21).
        assert_eq!(*cut[0].last().unwrap(), pos2(4.0, 21.0));
        assert_eq!(cut[1], &[pos2(4.0, 21.0), pos2(4.0, 5.0)][..]);
    }

    #[test]
    fn relative_moves_after_a_move_are_lines() {
        let pieces = parse("m2 2 3 0 0 3");
        assert_eq!(pieces[0].points, vec![pos2(2.0, 2.0), pos2(5.0, 2.0), pos2(5.0, 5.0)]);
    }
}
