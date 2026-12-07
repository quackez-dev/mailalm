//! Outlines: path data (every command: moves, lines, cubic and quadratic curves with their short
//! forms, elliptical arcs, close) and the basic shapes, as moves, lines and cubic curves.

use std::f64::consts::{FRAC_PI_2, TAU};

use super::style::{self, Numbers};
use super::xml::Element;

/// A point.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Pt {
    pub(crate) x: f64,
    pub(crate) y: f64,
}

pub(crate) fn pt(x: f64, y: f64) -> Pt {
    Pt { x, y }
}

/// A piece of an outline.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Seg {
    Move(Pt),
    Line(Pt),
    /// Two control points, then the end.
    Cubic(Pt, Pt, Pt),
    Close,
}

/// An element's outline, in its own units; empty when it has none. Each command (a shape counts
/// as its commands) takes one from `budget`: once it is spent, nothing more is read.
pub(crate) fn of_element(e: &Element, view_box: [f64; 4], budget: &mut usize) -> Vec<Seg> {
    if e.name == "path" {
        return parse(e.attr("d").unwrap_or(""), budget);
    }
    let [_, _, vw, vh] = view_box;
    let diagonal = (vw * vw + vh * vh).sqrt() / std::f64::consts::SQRT_2;
    let len = |name: &str, reference: f64| e.attr(name).and_then(|v| style::length(v, reference));
    let mut b = Builder { segs: Vec::new(), budget, cur: pt(0.0, 0.0), start: pt(0.0, 0.0) };
    match e.name.as_str() {
        "rect" => {
            let (x, y) = (len("x", vw).unwrap_or(0.0), len("y", vh).unwrap_or(0.0));
            let (w, h) = (len("width", vw).unwrap_or(0.0), len("height", vh).unwrap_or(0.0));
            if !(w > 0.0 && h > 0.0) {
                return Vec::new();
            }
            let (rx, ry) = match (len("rx", vw).filter(|r| *r > 0.0), len("ry", vh).filter(|r| *r > 0.0)) {
                (Some(rx), Some(ry)) => (rx, ry),
                (Some(r), None) | (None, Some(r)) => (r, r),
                (None, None) => (0.0, 0.0),
            };
            let (rx, ry) = (rx.min(w / 2.0), ry.min(h / 2.0));
            if rx > 0.0 && ry > 0.0 {
                b.move_to(pt(x + rx, y));
                b.line_to(pt(x + w - rx, y));
                b.arc_to(rx, ry, 0.0, false, true, pt(x + w, y + ry));
                b.line_to(pt(x + w, y + h - ry));
                b.arc_to(rx, ry, 0.0, false, true, pt(x + w - rx, y + h));
                b.line_to(pt(x + rx, y + h));
                b.arc_to(rx, ry, 0.0, false, true, pt(x, y + h - ry));
                b.line_to(pt(x, y + ry));
                b.arc_to(rx, ry, 0.0, false, true, pt(x + rx, y));
            } else {
                b.move_to(pt(x, y));
                b.line_to(pt(x + w, y));
                b.line_to(pt(x + w, y + h));
                b.line_to(pt(x, y + h));
            }
            b.close();
        }
        "circle" | "ellipse" => {
            let (cx, cy) = (len("cx", vw).unwrap_or(0.0), len("cy", vh).unwrap_or(0.0));
            let (rx, ry) = if e.name == "circle" {
                let r = len("r", diagonal).unwrap_or(0.0);
                (r, r)
            } else {
                match (len("rx", vw).filter(|r| *r > 0.0), len("ry", vh).filter(|r| *r > 0.0)) {
                    (Some(rx), Some(ry)) => (rx, ry),
                    (Some(r), None) | (None, Some(r)) => (r, r),
                    (None, None) => (0.0, 0.0),
                }
            };
            if !(rx > 0.0 && ry > 0.0) {
                return Vec::new();
            }
            b.move_to(pt(cx + rx, cy));
            b.arc_to(rx, ry, 0.0, false, true, pt(cx - rx, cy));
            b.arc_to(rx, ry, 0.0, false, true, pt(cx + rx, cy));
            b.close();
        }
        "line" => {
            b.move_to(pt(len("x1", vw).unwrap_or(0.0), len("y1", vh).unwrap_or(0.0)));
            b.line_to(pt(len("x2", vw).unwrap_or(0.0), len("y2", vh).unwrap_or(0.0)));
        }
        "polyline" | "polygon" => {
            let n = style::numbers(e.attr("points").unwrap_or(""));
            let mut pairs = n.chunks_exact(2);
            let Some(first) = pairs.next() else { return Vec::new() };
            b.move_to(pt(first[0], first[1]));
            for p in pairs {
                b.line_to(pt(p[0], p[1]));
            }
            if e.name == "polygon" {
                b.close();
            }
        }
        _ => {}
    }
    let segs = b.segs;
    if segs.iter().any(|s| !finite(s)) { Vec::new() } else { segs }
}

/// Whether every number of a piece is finite.
fn finite(s: &Seg) -> bool {
    match s {
        Seg::Move(p) | Seg::Line(p) => p.x.is_finite() && p.y.is_finite(),
        Seg::Cubic(a, b, c) => [a, b, c].iter().all(|p| p.x.is_finite() && p.y.is_finite()),
        Seg::Close => true,
    }
}

/// The box of an outline's points (its control points included): min x, min y, width, height.
pub(crate) fn bbox(segs: &[Seg]) -> Option<[f64; 4]> {
    let mut points = segs.iter().flat_map(|s| match s {
        Seg::Move(p) | Seg::Line(p) => vec![*p],
        Seg::Cubic(a, b, c) => vec![*a, *b, *c],
        Seg::Close => Vec::new(),
    });
    let first = points.next()?;
    let (mut x0, mut y0, mut x1, mut y1) = (first.x, first.y, first.x, first.y);
    for p in points {
        x0 = x0.min(p.x);
        y0 = y0.min(p.y);
        x1 = x1.max(p.x);
        y1 = y1.max(p.y);
    }
    Some([x0, y0, x1 - x0, y1 - y0])
}

/// What builds an outline: the pieces, the commands left, the pen and its subpath's start.
struct Builder<'b> {
    segs: Vec<Seg>,
    budget: &'b mut usize,
    cur: Pt,
    start: Pt,
}

impl Builder<'_> {
    /// Takes one command from the budget: false when it is spent.
    fn take(&mut self) -> bool {
        if *self.budget == 0 {
            return false;
        }
        *self.budget -= 1;
        true
    }

    fn move_to(&mut self, p: Pt) {
        if self.take() {
            self.segs.push(Seg::Move(p));
            self.cur = p;
            self.start = p;
        }
    }

    fn line_to(&mut self, p: Pt) {
        if self.take() {
            self.segs.push(Seg::Line(p));
            self.cur = p;
        }
    }

    fn cubic_to(&mut self, c1: Pt, c2: Pt, p: Pt) {
        if self.take() {
            self.segs.push(Seg::Cubic(c1, c2, p));
            self.cur = p;
        }
    }

    fn close(&mut self) {
        if self.take() {
            self.segs.push(Seg::Close);
            self.cur = self.start;
        }
    }

    /// An elliptical arc from the pen to `p` (SVG 1.1, appendix F.6), as cubic curves of a
    /// quarter turn at most.
    fn arc_to(&mut self, rx: f64, ry: f64, rotation: f64, large: bool, sweep: bool, p: Pt) {
        if !self.take() {
            return;
        }
        for (c1, c2, end) in arc(self.cur, rx, ry, rotation, large, sweep, p) {
            self.segs.push(Seg::Cubic(c1, c2, end));
        }
        self.cur = p;
    }
}

/// The cubic curves of an elliptical arc from `p0` to `p1`: none when the ends are the same,
/// a straight line (as a curve) when a radius is 0.
pub(crate) fn arc(p0: Pt, rx: f64, ry: f64, rotation: f64, large: bool, sweep: bool, p1: Pt) -> Vec<(Pt, Pt, Pt)> {
    if p0 == p1 {
        return Vec::new();
    }
    let (mut rx, mut ry) = (rx.abs(), ry.abs());
    if rx == 0.0 || ry == 0.0 || !rx.is_finite() || !ry.is_finite() {
        return vec![(p0, p1, p1)];
    }
    let (sin, cos) = (rotation % 360.0).to_radians().sin_cos();
    // The ends in the ellipse's frame, from their middle.
    let (dx, dy) = ((p0.x - p1.x) / 2.0, (p0.y - p1.y) / 2.0);
    let x1 = cos * dx + sin * dy;
    let y1 = -sin * dx + cos * dy;
    // Radii too small to reach: scaled up just enough.
    let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }
    let (rx2, ry2) = (rx * rx, ry * ry);
    let num = rx2 * ry2 - rx2 * y1 * y1 - ry2 * x1 * x1;
    let den = rx2 * y1 * y1 + ry2 * x1 * x1;
    let mut coef = if den > 0.0 { (num / den).max(0.0).sqrt() } else { 0.0 };
    if large == sweep {
        coef = -coef;
    }
    let cxp = coef * rx * y1 / ry;
    let cyp = -coef * ry * x1 / rx;
    let cx = cos * cxp - sin * cyp + (p0.x + p1.x) / 2.0;
    let cy = sin * cxp + cos * cyp + (p0.y + p1.y) / 2.0;
    let angle = |ux: f64, uy: f64, vx: f64, vy: f64| (ux * vy - uy * vx).atan2(ux * vx + uy * vy);
    let (ux, uy) = ((x1 - cxp) / rx, (y1 - cyp) / ry);
    let (vx, vy) = ((-x1 - cxp) / rx, (-y1 - cyp) / ry);
    let theta = angle(1.0, 0.0, ux, uy);
    let mut delta = angle(ux, uy, vx, vy);
    if !sweep && delta > 0.0 {
        delta -= TAU;
    } else if sweep && delta < 0.0 {
        delta += TAU;
    }
    if !(theta.is_finite() && delta.is_finite()) {
        return vec![(p0, p1, p1)];
    }
    // At most a quarter turn per curve.
    let n = (delta.abs() / FRAC_PI_2).ceil().clamp(1.0, 4.0);
    let step = delta / n;
    let k = 4.0 / 3.0 * (step / 4.0).tan();
    let point = |a: f64| {
        let (s, c) = a.sin_cos();
        pt(cx + rx * c * cos - ry * s * sin, cy + rx * c * sin + ry * s * cos)
    };
    let tangent = |a: f64| {
        let (s, c) = a.sin_cos();
        (-rx * s * cos - ry * c * sin, -rx * s * sin + ry * c * cos)
    };
    let count = n as usize;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let a0 = theta + step * i as f64;
        let a1 = a0 + step;
        let (e0, e1) = (point(a0), if i + 1 == count { p1 } else { point(a1) });
        let (t0, t1) = (tangent(a0), tangent(a1));
        out.push((pt(e0.x + k * t0.0, e0.y + k * t0.1), pt(e1.x - k * t1.0, e1.y - k * t1.1), e1));
    }
    out
}

/// Path data (`d`), up to its end, an error or the budget: as moves, lines and cubic curves.
/// Data that doesn't start with a move draws nothing.
pub(crate) fn parse(d: &str, budget: &mut usize) -> Vec<Seg> {
    let mut s = Numbers::new(d);
    let mut b = Builder { segs: Vec::new(), budget, cur: pt(0.0, 0.0), start: pt(0.0, 0.0) };
    let mut command: Option<u8> = None;
    // The last cubic's second control point, or quadratic's control point, for S and T.
    let mut last_cubic: Option<Pt> = None;
    let mut last_quad: Option<Pt> = None;
    loop {
        if s.at_end() || *b.budget == 0 {
            break;
        }
        let Some(c) = s.peek() else { break };
        let letter = if c.is_ascii_alphabetic() {
            s.bump();
            c
        } else {
            match command {
                Some(c) => c,
                None => break,
            }
        };
        if b.segs.is_empty() && !matches!(letter, b'M' | b'm') {
            break;
        }
        let rel = letter.is_ascii_lowercase();
        let base = if rel { b.cur } else { pt(0.0, 0.0) };
        let at = |x: f64, y: f64| pt(base.x + x, base.y + y);
        let (mut next_cubic, mut next_quad) = (None, None);
        let ok = match letter.to_ascii_uppercase() {
            b'Z' => {
                b.close();
                // A command that follows needs its own letter.
                command = None;
                true
            }
            b'M' => match (s.number(), s.number()) {
                (Some(x), Some(y)) => {
                    b.move_to(at(x, y));
                    // Pairs after a move's first are lines.
                    command = Some(if rel { b'l' } else { b'L' });
                    true
                }
                _ => false,
            },
            b'L' => match (s.number(), s.number()) {
                (Some(x), Some(y)) => {
                    b.line_to(at(x, y));
                    command = Some(letter);
                    true
                }
                _ => false,
            },
            b'H' => match s.number() {
                Some(x) => {
                    let y = b.cur.y;
                    b.line_to(pt(if rel { b.cur.x + x } else { x }, y));
                    command = Some(letter);
                    true
                }
                None => false,
            },
            b'V' => match s.number() {
                Some(y) => {
                    let x = b.cur.x;
                    b.line_to(pt(x, if rel { b.cur.y + y } else { y }));
                    command = Some(letter);
                    true
                }
                None => false,
            },
            b'C' => match (s.number(), s.number(), s.number(), s.number(), s.number(), s.number()) {
                (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) => {
                    let c2 = at(x2, y2);
                    b.cubic_to(at(x1, y1), c2, at(x, y));
                    next_cubic = Some(c2);
                    command = Some(letter);
                    true
                }
                _ => false,
            },
            b'S' => match (s.number(), s.number(), s.number(), s.number()) {
                (Some(x2), Some(y2), Some(x), Some(y)) => {
                    let p0 = b.cur;
                    let c1 = last_cubic.map_or(p0, |c| pt(2.0 * p0.x - c.x, 2.0 * p0.y - c.y));
                    let c2 = at(x2, y2);
                    b.cubic_to(c1, c2, at(x, y));
                    next_cubic = Some(c2);
                    command = Some(letter);
                    true
                }
                _ => false,
            },
            b'Q' => match (s.number(), s.number(), s.number(), s.number()) {
                (Some(x1), Some(y1), Some(x), Some(y)) => {
                    let q = at(x1, y1);
                    quad(&mut b, q, at(x, y));
                    next_quad = Some(q);
                    command = Some(letter);
                    true
                }
                _ => false,
            },
            b'T' => match (s.number(), s.number()) {
                (Some(x), Some(y)) => {
                    let p0 = b.cur;
                    let q = last_quad.map_or(p0, |c| pt(2.0 * p0.x - c.x, 2.0 * p0.y - c.y));
                    quad(&mut b, q, at(x, y));
                    next_quad = Some(q);
                    command = Some(letter);
                    true
                }
                _ => false,
            },
            b'A' => {
                let radii = (s.number(), s.number(), s.number());
                let flags = (s.flag(), s.flag());
                let end = (s.number(), s.number());
                match (radii, flags, end) {
                    ((Some(rx), Some(ry), Some(rotation)), (Some(large), Some(sweep)), (Some(x), Some(y))) => {
                        b.arc_to(rx, ry, rotation, large, sweep, at(x, y));
                        command = Some(letter);
                        true
                    }
                    _ => false,
                }
            }
            _ => false,
        };
        if !ok {
            break;
        }
        last_cubic = next_cubic;
        last_quad = next_quad;
    }
    let segs = b.segs;
    if segs.iter().any(|s| !finite(s)) { Vec::new() } else { segs }
}

/// A quadratic curve from the pen, as the cubic curve it is.
fn quad(b: &mut Builder<'_>, q: Pt, p: Pt) {
    let p0 = b.cur;
    let c1 = pt(p0.x + 2.0 / 3.0 * (q.x - p0.x), p0.y + 2.0 / 3.0 * (q.y - p0.y));
    let c2 = pt(p.x + 2.0 / 3.0 * (q.x - p.x), p.y + 2.0 / 3.0 * (q.y - p.y));
    b.cubic_to(c1, c2, p);
}
