//! The rasterizer: each shape's outline flattened to polygons in pixels, its coverage found on
//! 16 sub-scanlines per row with the exact covered length of each pixel along them (anti-aliased
//! edges), the non-zero or even-odd rule applied; strokes are drawn as the union of a quad per
//! segment and round joins (and the caps asked for), filled non-zero. Paints are composited
//! "source over", in premultiplied alpha.
//!
//! The work of one render is capped for the whole logo, every shape and stroke together
//! ([`Budget`]): the points its outlines and strokes are made of, the edges filled, and the edge
//! crossings found along the sub-scanlines (each edge on each sub-scanline it spans). Each is
//! counted before what it stands for is made; past one, the logo is refused, never drawn slowly
//! or in part.

use super::path::{Pt, Seg, pt};
use super::style::{Matrix, Rgba};
use super::{Cap, Fill, FillRule, Gradient, Logo, Shape, Spread};

/// Sub-scanlines per row of pixels.
const SUBSAMPLES: usize = 16;
/// The most points the whole logo is made of, once flattened: its outlines' and its strokes'
/// polygons'.
const MAX_POINTS: usize = 200_000;
/// The most edges filled in one render, every shape and stroke together.
const MAX_EDGES: usize = 50_000;
/// The most edge crossings found in one render (each edge on each sub-scanline it spans): the
/// rasterizer's work, a fraction of a second.
const MAX_CROSSINGS: u64 = 20_000_000;
/// The widest stroke drawn, its half-width in sides of the picture: wider covers the picture
/// whole anyway.
const MAX_HALF_WIDTH: f64 = 2.0;
/// The farthest a point is drawn from the picture: beyond, coordinates are clamped.
const FAR: f64 = 1.0e6;

/// A polygon or polyline, in pixels.
type Poly = Vec<Pt>;

/// What one render may still make and do; past any of it, the logo is refused.
pub(crate) struct Budget {
    points: usize,
    edges: usize,
    crossings: u64,
}

impl Default for Budget {
    fn default() -> Budget {
        Budget { points: MAX_POINTS, edges: MAX_EDGES, crossings: MAX_CROSSINGS }
    }
}

impl Budget {
    /// `n` points taken: false (and nothing taken) when there aren't as many left.
    fn take_points(&mut self, n: usize) -> bool {
        match self.points.checked_sub(n) {
            Some(left) => {
                self.points = left;
                true
            }
            None => false,
        }
    }
}

/// Draws `logo` on `side` × `side` pixels: RGBA, straight alpha. `None` when that is more work
/// than a logo may take ([`Budget`]).
pub(crate) fn render(logo: &Logo, side: u32) -> Option<Vec<u8>> {
    let n = side as usize;
    let mut budget = Budget::default();
    let mut canvas = vec![[0.0f32; 4]; n * n];
    let p = viewport(logo, f64::from(side));
    let mut cov = vec![0.0f32; n * n];
    let widest = MAX_HALF_WIDTH * f64::from(side);
    for item in &logo.items {
        let m = p.mul(&item.ctm);
        let lines = flatten(&item.path, &m, &mut budget)?;
        if lines.is_empty() {
            continue;
        }
        if let Some(fill) = &item.fill {
            let polys: Vec<Poly> = lines.iter().map(|(l, _)| l.clone()).collect();
            coverage(&polys, item.fill_rule, n, &mut cov, &mut budget)?;
            paint(&mut canvas, &cov, n, fill, &m, item.bbox);
        }
        if let Some(stroke) = &item.stroke {
            let half = stroke.width * m.det().abs().sqrt() / 2.0;
            // Not a number: nothing; wider than the picture's twice (infinite included): as wide.
            if half > 0.0 {
                let polys = stroke_polygons(&lines, half.min(widest), stroke.cap, &mut budget)?;
                coverage(&polys, FillRule::NonZero, n, &mut cov, &mut budget)?;
                paint(&mut canvas, &cov, n, &stroke.fill, &m, item.bbox);
            }
        }
    }
    let mut out = Vec::with_capacity(n * n * 4);
    for [r, g, b, a] in canvas {
        let a = a.clamp(0.0, 1.0);
        let un = |c: f32| if a > 0.0 { (c / a).clamp(0.0, 1.0) } else { 0.0 };
        out.extend([un(r), un(g), un(b), a].map(|v| (v * 255.0).round() as u8));
    }
    Some(out)
}

/// The matrix from the logo's units to the picture's pixels (`viewBox` and
/// `preserveAspectRatio`).
pub(crate) fn viewport(logo: &Logo, side: f64) -> Matrix {
    let [x, y, w, h] = logo.view_box;
    let (sx, sy) = (side / w, side / h);
    let a = logo.align;
    let (sx, sy) = if a.stretch {
        (sx, sy)
    } else {
        let s = if a.slice { sx.max(sy) } else { sx.min(sy) };
        (s, s)
    };
    let (tx, ty) = if a.stretch { (0.0, 0.0) } else { ((side - w * sx) * a.x, (side - h * sy) * a.y) };
    Matrix { a: sx, b: 0.0, c: 0.0, d: sy, e: tx - x * sx, f: ty - y * sy }
}

/// An outline in pixels: each subpath's points, and whether it was closed; empty when a point
/// isn't finite. Curves are cut into straight pieces by their length, at most 64 each. Each point
/// is taken from `budget` before it is made: `None` when it runs out.
pub(crate) fn flatten(path: &[Seg], m: &Matrix, budget: &mut Budget) -> Option<Vec<(Poly, bool)>> {
    let to = |p: Pt| {
        let (x, y) = m.apply(p.x, p.y);
        pt(x.clamp(-FAR, FAR), y.clamp(-FAR, FAR))
    };
    let mut out: Vec<(Poly, bool)> = Vec::new();
    let mut cur: Poly = Vec::new();
    let mut start = pt(0.0, 0.0);
    let mut pen = pt(0.0, 0.0);
    for s in path {
        match *s {
            Seg::Move(p) => {
                if !budget.take_points(1) {
                    return None;
                }
                if cur.len() > 1 {
                    out.push((std::mem::take(&mut cur), false));
                }
                let q = to(p);
                cur = vec![q];
                start = q;
                pen = q;
            }
            Seg::Line(p) => {
                if !budget.take_points(2) {
                    return None;
                }
                if cur.is_empty() {
                    cur.push(pen);
                }
                let q = to(p);
                cur.push(q);
                pen = q;
            }
            Seg::Cubic(c1, c2, p) => {
                let (a, b, c, d) = (pen, to(c1), to(c2), to(p));
                let length = dist(a, b) + dist(b, c) + dist(c, d);
                let steps = (length * 2.0).sqrt().ceil().clamp(1.0, 64.0) as usize;
                if !budget.take_points(steps + 1) {
                    return None;
                }
                if cur.is_empty() {
                    cur.push(pen);
                }
                for i in 1..=steps {
                    let t = i as f64 / steps as f64;
                    let u = 1.0 - t;
                    let (w0, w1, w2, w3) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    cur.push(pt(w0 * a.x + w1 * b.x + w2 * c.x + w3 * d.x, w0 * a.y + w1 * b.y + w2 * c.y + w3 * d.y));
                }
                pen = d;
            }
            Seg::Close => {
                if cur.len() > 1 {
                    out.push((std::mem::take(&mut cur), true));
                }
                cur.clear();
                pen = start;
            }
        }
    }
    if cur.len() > 1 {
        out.push((cur, false));
    }
    let finite = out.iter().all(|(l, _)| l.iter().all(|p| p.x.is_finite() && p.y.is_finite()));
    Some(if finite { out } else { Vec::new() })
}

fn dist(a: Pt, b: Pt) -> f64 {
    ((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt()
}

/// An edge of a polygon, top to bottom, and its winding direction.
struct Edge {
    x0: f64,
    y0: f64,
    x1: f64,
    y1: f64,
    dir: i32,
}

/// How much of each pixel the polygons cover with this rule (each closed by a line back to its
/// first point), from 0 to 1, into `cov` (`side` × `side`). Each edge, and its crossings with the
/// sub-scanlines it spans, are taken from `budget` before any is drawn: `None` when it runs out.
pub(crate) fn coverage(polys: &[Poly], rule: FillRule, side: usize, cov: &mut [f32], budget: &mut Budget) -> Option<()> {
    cov.iter_mut().for_each(|c| *c = 0.0);
    let bottom = side as f64;
    let mut edges: Vec<Edge> = Vec::new();
    let mut crossings = 0u64;
    for poly in polys {
        let k = poly.len();
        if k < 2 {
            continue;
        }
        for i in 0..k {
            let (a, b) = (poly[i], poly[(i + 1) % k]);
            if a.y == b.y {
                continue;
            }
            let (top, low, dir) = if a.y < b.y { (a, b, 1) } else { (b, a, -1) };
            if low.y <= 0.0 || top.y >= bottom {
                continue;
            }
            budget.edges = budget.edges.checked_sub(1)?;
            // The sub-scanlines it spans within the picture (one more for where it starts).
            let spanned = (low.y.min(bottom) - top.y.max(0.0)) * SUBSAMPLES as f64;
            crossings = crossings.saturating_add(spanned.ceil() as u64 + 1);
            edges.push(Edge { x0: top.x, y0: top.y, x1: low.x, y1: low.y, dir });
        }
    }
    budget.crossings = budget.crossings.checked_sub(crossings)?;
    if edges.is_empty() {
        return Some(());
    }
    edges.sort_by(|a, b| a.y0.total_cmp(&b.y0));
    let weight = 1.0 / SUBSAMPLES as f32;
    let mut active: Vec<usize> = Vec::new();
    let mut next = 0usize;
    let mut crossings: Vec<(f64, i32)> = Vec::new();
    for row in 0..side {
        let line = &mut cov[row * side..(row + 1) * side];
        for k in 0..SUBSAMPLES {
            let y = row as f64 + (k as f64 + 0.5) / SUBSAMPLES as f64;
            while next < edges.len() && edges[next].y0 <= y {
                active.push(next);
                next += 1;
            }
            active.retain(|&i| edges[i].y1 > y);
            crossings.clear();
            for &i in &active {
                let e = &edges[i];
                if e.y0 <= y && y < e.y1 {
                    let x = e.x0 + (y - e.y0) * (e.x1 - e.x0) / (e.y1 - e.y0);
                    crossings.push((x, e.dir));
                }
            }
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            for pair in crossings.windows(2) {
                winding += pair[0].1;
                let inside = match rule {
                    FillRule::NonZero => winding != 0,
                    FillRule::EvenOdd => winding % 2 != 0,
                };
                if inside {
                    span(line, pair[0].0, pair[1].0, weight);
                }
            }
        }
    }
    cov.iter_mut().for_each(|c| *c = c.clamp(0.0, 1.0));
    Some(())
}

/// Adds `weight` times the covered length of each pixel of `[xa, xb)` to a row.
fn span(line: &mut [f32], xa: f64, xb: f64, weight: f32) {
    let width = line.len() as f64;
    let (xa, xb) = (xa.max(0.0), xb.min(width));
    if xb <= xa {
        return;
    }
    let first = xa.floor() as usize;
    let last = (xb.ceil() as usize).min(line.len());
    for (px, c) in line.iter_mut().enumerate().take(last).skip(first) {
        let left = px as f64;
        let covered = xb.min(left + 1.0) - xa.max(left);
        if covered > 0.0 {
            *c += covered as f32 * weight;
        }
    }
}

/// The polygons a stroke of half-width `half` covers: a quad per segment; round joins at the
/// inner points (and every point of a closed line); round or square caps at the ends of an open
/// line when asked. Each turns the same way, so that filled non-zero they make their union. Each
/// polygon's points are taken from `budget` before it is made: `None` when it runs out.
pub(crate) fn stroke_polygons(lines: &[(Poly, bool)], half: f64, cap: Cap, budget: &mut Budget) -> Option<Vec<Poly>> {
    let mut out: Vec<Poly> = Vec::new();
    let sides = ((half * 4.0).ceil() as usize).clamp(8, 32);
    for (line, closed) in lines {
        let mut pts: Vec<Pt> = Vec::with_capacity(line.len());
        for p in line {
            if pts.last().is_none_or(|q: &Pt| dist(*q, *p) > 1e-9) {
                pts.push(*p);
            }
        }
        if *closed && pts.len() > 2 && pts.first().zip(pts.last()).is_some_and(|(a, b)| dist(*a, *b) <= 1e-9) {
            pts.pop();
        }
        let k = pts.len();
        if k < 2 {
            continue;
        }
        let segments = if *closed { k } else { k - 1 };
        // The most this line makes: a quad per segment, a circle per point and two caps.
        if !budget.take_points(segments.saturating_mul(4).saturating_add(k.saturating_add(2).saturating_mul(sides))) {
            return None;
        }
        for i in 0..segments {
            let (mut a, mut b) = (pts[i], pts[(i + 1) % k]);
            let d = dist(a, b);
            if d <= 0.0 {
                continue;
            }
            let (ux, uy) = ((b.x - a.x) / d, (b.y - a.y) / d);
            if cap == Cap::Square && !*closed {
                if i == 0 {
                    a = pt(a.x - ux * half, a.y - uy * half);
                }
                if i + 1 == segments {
                    b = pt(b.x + ux * half, b.y + uy * half);
                }
            }
            let (nx, ny) = (-uy * half, ux * half);
            out.push(oriented(vec![pt(a.x + nx, a.y + ny), pt(b.x + nx, b.y + ny), pt(b.x - nx, b.y - ny), pt(a.x - nx, a.y - ny)]));
        }
        let joins: Vec<Pt> = if *closed { pts.clone() } else { pts.get(1..k - 1).map(<[Pt]>::to_vec).unwrap_or_default() };
        for p in joins {
            out.push(circle(p, half, sides));
        }
        if !*closed && cap == Cap::Round {
            out.push(circle(pts[0], half, sides));
            out.push(circle(pts[k - 1], half, sides));
        }
    }
    Some(out)
}

/// A polygon of `sides` points around `c`.
fn circle(c: Pt, r: f64, sides: usize) -> Poly {
    oriented((0..sides).map(|i| {
        let a = std::f64::consts::TAU * i as f64 / sides as f64;
        pt(c.x + r * a.cos(), c.y + r * a.sin())
    })
    .collect())
}

/// The polygon turned so that its signed area is positive.
fn oriented(mut p: Poly) -> Poly {
    let k = p.len();
    let area: f64 = (0..k).map(|i| p[i].x * p[(i + 1) % k].y - p[(i + 1) % k].x * p[i].y).sum();
    if area < 0.0 {
        p.reverse();
    }
    p
}

/// Composites a paint over the canvas where `cov` says, source over.
fn paint(canvas: &mut [[f32; 4]], cov: &[f32], side: usize, fill: &Fill, m: &Matrix, bbox: Option<[f64; 4]>) {
    let sampler = match fill {
        Fill::Solid(c) => Sampler::Solid(*c),
        Fill::Gradient(g, opacity) => match gradient_space(g, m, bbox) {
            Some(inverse) => Sampler::Gradient(&**g, *opacity, inverse),
            // A box with no width or height, or a flat transform: the last stop's colour.
            None => match g.stops.last() {
                Some((_, c)) => Sampler::Solid(Rgba { a: c.a * opacity, ..*c }),
                None => return,
            },
        },
    };
    for (i, (px, c)) in canvas.iter_mut().zip(cov).enumerate() {
        if *c <= 0.0 {
            continue;
        }
        let (x, y) = ((i % side) as f64 + 0.5, (i / side) as f64 + 0.5);
        let color = sampler.at(x, y);
        let alpha = (color.a as f32) * c;
        if alpha <= 0.0 {
            continue;
        }
        let keep = 1.0 - alpha;
        px[0] = color.r as f32 * alpha + px[0] * keep;
        px[1] = color.g as f32 * alpha + px[1] * keep;
        px[2] = color.b as f32 * alpha + px[2] * keep;
        px[3] = alpha + px[3] * keep;
    }
}

/// The matrix from pixels to a gradient's own units: the inverse of (shape's matrix × box ×
/// gradient transform). `None` when it has none.
fn gradient_space(g: &Gradient, m: &Matrix, bbox: Option<[f64; 4]>) -> Option<Matrix> {
    let to_user = if g.bbox_units {
        let [x, y, w, h] = bbox?;
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        Matrix { a: w, b: 0.0, c: 0.0, d: h, e: x, f: y }
    } else {
        Matrix::IDENTITY
    };
    m.mul(&to_user).mul(&g.transform).inverse()
}

/// What gives a pixel its colour.
enum Sampler<'a> {
    Solid(Rgba),
    Gradient(&'a Gradient, f64, Matrix),
}

impl Sampler<'_> {
    fn at(&self, x: f64, y: f64) -> Rgba {
        match self {
            Sampler::Solid(c) => *c,
            Sampler::Gradient(g, opacity, inverse) => {
                let (gx, gy) = inverse.apply(x, y);
                let t = match g.shape {
                    Shape::Linear { x1, y1, x2, y2 } => {
                        let (dx, dy) = (x2 - x1, y2 - y1);
                        let len2 = dx * dx + dy * dy;
                        if len2 > 0.0 { ((gx - x1) * dx + (gy - y1) * dy) / len2 } else { 1.0 }
                    }
                    Shape::Radial { cx, cy, r } => {
                        if r > 0.0 {
                            ((gx - cx).powi(2) + (gy - cy).powi(2)).sqrt() / r
                        } else {
                            1.0
                        }
                    }
                };
                let c = stop_at(&g.stops, spread(t, g.spread));
                Rgba { a: c.a * opacity, ..c }
            }
        }
    }
}

/// `t` brought into 0..1 as the gradient goes on past its ends.
fn spread(t: f64, how: Spread) -> f64 {
    if !t.is_finite() {
        return 0.0;
    }
    match how {
        Spread::Pad => t.clamp(0.0, 1.0),
        Spread::Repeat => t - t.floor(),
        Spread::Reflect => {
            let m = t.rem_euclid(2.0);
            if m > 1.0 { 2.0 - m } else { m }
        }
    }
}

/// The colour at `t` between the stops (in order), each part interpolated.
pub(crate) fn stop_at(stops: &[(f64, Rgba)], t: f64) -> Rgba {
    let Some(&(first_at, first)) = stops.first() else { return Rgba { a: 0.0, ..Rgba::BLACK } };
    if t <= first_at {
        return first;
    }
    for w in stops.windows(2) {
        let ((a_at, a), (b_at, b)) = (w[0], w[1]);
        if t <= b_at {
            let span = b_at - a_at;
            let f = if span > 0.0 { (t - a_at) / span } else { 1.0 };
            let mix = |x: f64, y: f64| x + (y - x) * f;
            return Rgba { r: mix(a.r, b.r), g: mix(a.g, b.g), b: mix(a.b, b.b), a: mix(a.a, b.a) };
        }
    }
    stops.last().map_or(first, |(_, c)| *c)
}
