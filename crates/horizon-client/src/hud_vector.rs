//! Anti-aliased vector shapes for the GUI (a mod's `ui.paint` and `ui.overlay`): ring sectors with a radial fill,
//! strokes with round joins and caps (dashed or not), fans, rounded rectangles, and textures clipped to them.
//!
//! Everything is triangles in the GUI's own vertex stream ([`HudBatch`]): the same buffer, pipeline and draw as the
//! rest of the GUI, so shapes keep their order among the old ones and a frame of a few hundred costs one upload.
//! Edges are anti-aliased by a fringe: each edge is a ramp one screen pixel wide, from full colour half a pixel
//! inside it to nothing half a pixel outside, so the coverage the vertex colours interpolate is a box filter of the
//! edge. Geometry is worked out in screen pixels (arcs split finely enough that no chord strays a sixth of a pixel
//! from the circle) and handed back in GUI pixels, so it is as smooth at GUI scale 1 as at 4. A band or stroke
//! thinner than a pixel keeps its ink: it is drawn a pixel wide at the strength its width gives.
use crate::hud::{HudBatch, HudVertex, Rect};
use std::f32::consts::{PI, TAU};

type V2 = [f32; 2];
/// A straight (not premultiplied) colour, each channel 0 to 1.
pub type Rgba = [f32; 4];

/// 0xAARRGGBB as [`Rgba`].
pub fn argb(c: u32) -> Rgba {
    let [a, r, g, b] = c.to_be_bytes();
    [r, g, b, a].map(|v| f32::from(v) / 255.0)
}
fn pack(c: Rgba) -> u32 {
    let [r, g, b, a] = c.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32);
    a << 24 | b << 16 | g << 8 | r
}
fn lerp(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}
fn with_alpha(c: Rgba, k: f32) -> Rgba {
    [c[0], c[1], c[2], c[3] * k]
}
fn add(a: V2, b: V2) -> V2 {
    [a[0] + b[0], a[1] + b[1]]
}
fn sub(a: V2, b: V2) -> V2 {
    [a[0] - b[0], a[1] - b[1]]
}
fn mul(a: V2, k: f32) -> V2 {
    [a[0] * k, a[1] * k]
}
fn dot(a: V2, b: V2) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}
fn cross(a: V2, b: V2) -> f32 {
    a[0] * b[1] - a[1] * b[0]
}
fn len(a: V2) -> f32 {
    dot(a, a).sqrt()
}
/// The left normal of a direction (on screen, with y down, a quarter turn anticlockwise).
fn perp(d: V2) -> V2 {
    [-d[1], d[0]]
}
fn rot(v: V2, a: f32) -> V2 {
    let (s, c) = a.sin_cos();
    [v[0] * c - v[1] * s, v[0] * s + v[1] * c]
}
fn dir(a: f32) -> V2 {
    let (s, c) = a.sin_cos();
    [c, s]
}

/// How far (screen pixels) a chord may stray from its arc.
const TOLERANCE: f32 = 0.15;
/// The most pieces one arc is split into.
const MAX_STEPS: usize = 1024;
/// The step (radians) that keeps chords of an arc of radius `r` (screen pixels) within [`TOLERANCE`].
fn arc_step(r: f32) -> f32 {
    if r <= TOLERANCE * 2.0 { PI / 2.0 } else { 2.0 * (1.0 - TOLERANCE / r).acos() }
}
/// How far out an arc's points are set, for pieces of `step` radians, so its chords enclose the arc's own area.
fn bulge(step: f32) -> f32 {
    if step > 1.0e-3 { (step / step.sin()).sqrt() } else { 1.0 }
}
fn arc_steps(r: f32, sweep: f32) -> usize {
    ((sweep.abs() / arc_step(r)).ceil() as usize).clamp(1, MAX_STEPS)
}

/// How wide (screen pixels across an edge) the ramp of an edge with normal `n` is: a pixel's width along the axis
/// the edge crosses most, seen across the edge (1 for an edge along x or y, 0.71 for one at 45 degrees). So in
/// every row or column a line crosses its ramps are a pixel long: a thin line sums to its own ink in each, evenly,
/// whatever its slope or where it falls between pixels.
fn ramp(n: V2) -> f32 {
    let l = len(n);
    if l > 0.0 { (n[0].abs().max(n[1].abs()) / l).clamp(std::f32::consts::FRAC_1_SQRT_2, 1.0) } else { 1.0 }
}

/// Where a band's four levels lie across it, and how strong its middle is: a band from `lo` to `hi` (screen
/// pixels), each edge's ramp (`f_lo`, `f_hi` wide, see [`ramp`]) centred on the edge or, with `out_lo`/`out_hi`,
/// reaching from the edge to a ramp's width past it (so that two shapes sharing that edge close up with no seam of
/// what is under them). The levels are the outer end of the low ramp, its inner end, the inner end of the high ramp
/// and its outer end; a band narrower than its ramps is drawn as wide as they are (both inner ends in its middle) at
/// the strength that keeps its ink.
fn levels(lo: f32, hi: f32, out: [bool; 2], f: [f32; 2]) -> ([f32; 4], f32) {
    let e0 = lo - if out[0] { f[0] / 2.0 } else { 0.0 };
    let e1 = hi + if out[1] { f[1] / 2.0 } else { 0.0 };
    let (w, mean) = (e1 - e0, (f[0] + f[1]) / 2.0);
    if w >= mean {
        ([e0 - f[0] / 2.0, e0 + f[0] / 2.0, e1 - f[1] / 2.0, e1 + f[1] / 2.0], 1.0)
    } else if w > 0.0 {
        let m = (e0 + e1) / 2.0;
        ([m - (w + f[0]) / 2.0, m, m, m + (w + f[1]) / 2.0], 2.0 * w / (w + mean))
    } else {
        ([e0; 4], 0.0)
    }
}

/// A vertex in screen pixels.
#[derive(Clone, Copy)]
struct Vx {
    p: V2,
    c: Rgba,
    uv: V2,
}
/// A cross-section of a band: its four levels.
type Section = [Vx; 4];

/// A line's look in GUI pixels: its width, colour and dashes (what is drawn and what is left out along it, each
/// seen as it looks: a dash's round ends lie inside its length).
#[derive(Clone, Copy, Debug)]
pub struct Line {
    pub width: f32,
    pub color: Rgba,
    pub dash: Option<(f32, f32)>,
}

/// Draws anti-aliased shapes into a [`HudBatch`]; coordinates are GUI pixels.
pub struct Pen<'a> {
    pub batch: &'a mut HudBatch,
    /// The atlas's white texel, for untextured shapes.
    white: V2,
    /// Screen pixels a GUI pixel, and GUI pixels a screen pixel.
    s: f32,
    inv: f32,
    /// The batch's length past which this pen adds nothing more (see [`SHAPE_VERTICES`]).
    limit: usize,
}

/// The most vertices one shape may add, however big or finely cut a mod asks for it: what is past it is left out.
pub const SHAPE_VERTICES: usize = 1 << 18;
/// The most cross-sections (or rim points) one shape is drawn with.
const MAX_SECTIONS: usize = SHAPE_VERTICES / 18;
/// The widest line, in screen pixels.
const MAX_WIDTH: f32 = 4096.0;
/// The most dashes one line is cut into (more and they are spaced out so this many fit).
const MAX_DASHES: f32 = 4096.0;

impl<'a> Pen<'a> {
    pub fn new(batch: &'a mut HudBatch, white: V2) -> Self {
        let s = if batch.scale.is_finite() && batch.scale > 0.0 { batch.scale } else { 1.0 };
        let limit = batch.vertices.len() + SHAPE_VERTICES;
        Self { batch, white, s, inv: 1.0 / s, limit }
    }
    /// The shape has used its vertices: the loops that make more stop.
    fn full(&self) -> bool {
        self.batch.vertices.len() >= self.limit
    }
    fn px(&self, p: V2) -> V2 {
        mul(p, self.s)
    }
    fn vertex(&self, v: Vx) -> HudVertex {
        HudVertex { pos: mul(v.p, self.inv), uv: v.uv, color: pack(v.c), depth: 0.0 }
    }
    fn tri(&mut self, a: Vx, b: Vx, c: Vx) {
        if a.c[3] < 1.0 / 512.0 && b.c[3] < 1.0 / 512.0 && c.c[3] < 1.0 / 512.0 {
            return;
        }
        if self.full() {
            return;
        }
        let v = [self.vertex(a), self.vertex(b), self.vertex(c)];
        self.batch.vertices.extend_from_slice(&v);
    }
    /// A quad `a b c d` (in order round it), unless it is clear or has no area.
    fn quad(&mut self, a: HudVertex, b: HudVertex, c: HudVertex, d: HudVertex) {
        if self.full() || (a.color | b.color | c.color | d.color) >> 24 == 0 || (a.pos == d.pos && b.pos == c.pos) || (a.pos == b.pos && c.pos == d.pos) {
            return;
        }
        self.batch.vertices.extend_from_slice(&[a, b, c, a, c, d]);
    }
    /// The GUI's quad-based helpers (clipping) read the vertices six at a time: keep a shape's to a multiple of six.
    fn finish(&mut self) {
        while self.batch.vertices.len() % 6 != 0 {
            let last = *self.batch.vertices.last().expect("a vertex was pushed");
            self.batch.vertices.push(last);
        }
    }
    fn strips(&mut self, sections: &[Section], closed: bool) {
        let v: Vec<[HudVertex; 4]> = sections.iter().map(|s| s.map(|x| self.vertex(x))).collect();
        self.batch.vertices.reserve(v.len() * 18);
        let mut strip = |a: &[HudVertex; 4], b: &[HudVertex; 4]| {
            for k in 0..3 {
                self.quad(a[k], a[k + 1], b[k + 1], b[k]);
            }
        };
        for w in v.windows(2) {
            strip(&w[0], &w[1]);
        }
        if closed && v.len() > 2 {
            strip(&v[v.len() - 1], &v[0]);
        }
    }

    /// A ring sector about `c` from radius `inner` to `outer` and bearing `start` to `end` (radians, clockwise on
    /// screen from +x; a whole ring when `end - start` is 2 pi or more, a disc or pie slice when `inner` is 0),
    /// filled from `ci` at the inner radius to `co` at the outer one. `out` says which edges (inner, outer, start,
    /// end) another shape shares, to be drawn reaching half a pixel past them so the two close up.
    #[allow(clippy::too_many_arguments)]
    pub fn sector(&mut self, c: V2, inner: f32, outer: f32, start: f32, end: f32, ci: Rgba, co: Rgba, out: [bool; 4]) {
        let (c, ri, ro) = (self.px(c), inner.max(0.0) * self.s, outer.max(0.0) * self.s);
        if !(ro > ri && start.is_finite() && end.is_finite() && c[0].is_finite() && c[1].is_finite())
            || !(ro < 1.0e6)
            || ci[3] <= 0.0 && co[3] <= 0.0
        {
            return;
        }
        let whole = end - start >= TAU - 1.0e-5;
        let sweep = if whole { TAU } else { end - start };
        if !(sweep > 0.0) {
            return;
        }
        // (bearings far from 0 lose their fractions: start from the same bearing within one turn)
        let (start, end) = (start.rem_euclid(TAU), start.rem_euclid(TAU) + sweep);
        let n = arc_steps(ro + 1.0, sweep);
        let k = bulge(sweep / n as f32);
        // Across the band at a bearing: four radii, and each level's colour.
        let radial = |a: f32| -> ([f32; 4], [Rgba; 4]) {
            let f = ramp(dir(a));
            let (radii, ra) = if ri <= 0.0 {
                let (lv, a) = levels(-ro, ro, [out[1]; 2], [f; 2]);
                ([0.0, 0.0, lv[2].max(0.0) * k, lv[3] * k], [a, a, a, 0.0])
            } else {
                let (lv, a) = levels(ri, ro, [out[0], out[1]], [f; 2]);
                (lv.map(|r| r.max(0.0) * k), [0.0, a, a, 0.0])
            };
            let colours = std::array::from_fn(|k| {
                let t = ((radii[k] - ri) / (ro - ri).max(1.0e-6)).clamp(0.0, 1.0);
                with_alpha(lerp(ci, co, t), ra[k])
            });
            (radii, colours)
        };
        let white = self.white;
        let vx = |p: V2, c: Rgba| Vx { p, c, uv: white };
        let plain = |a: f32| -> Section {
            let (radii, colours) = radial(a);
            let d = dir(a);
            std::array::from_fn(|k| vx(add(c, mul(d, radii[k])), colours[k]))
        };
        if whole {
            let sections: Vec<Section> = (0..n).map(|i| plain(start + TAU * i as f32 / n as f32)).collect();
            self.strips(&sections, true);
            self.finish();
            return;
        }
        // Along the arc, at a level's radius: where the start and end edges' ramps lie (arc length from the start
        // bearing; past either end the ramp runs on straight, along the edge's tangent).
        let (t0, t1) = (perp(dir(start)), perp(dir(end)));
        let ends = [ramp(t0), ramp(t1)];
        let along = |r: f32| if r <= 0.0 { ([0.0; 4], 1.0) } else { levels(0.0, r * sweep, [out[2], out[3]], ends) };
        let at = |r: f32, p: f32| -> V2 {
            if r <= 0.0 {
                return c;
            }
            let w = r * sweep;
            if p < 0.0 {
                add(add(c, mul(dir(start), r)), mul(t0, p))
            } else if p > w {
                add(add(c, mul(dir(end), r)), mul(t1, p - w))
            } else {
                add(c, mul(dir(start + p / r), r))
            }
        };
        let section = |j: usize, edge: bool, (radii, colours): ([f32; 4], [Rgba; 4])| -> Section {
            std::array::from_fn(|k| {
                let (lv, strength) = along(radii[k]);
                vx(at(radii[k], lv[j]), with_alpha(colours[k], if edge { 0.0 } else { strength }))
            })
        };
        let (first, last) = (radial(start), radial(end));
        let mut sections = Vec::with_capacity(n + 4);
        sections.push(section(0, true, first));
        sections.push(section(1, false, first));
        for i in 1..n {
            let a = sweep * i as f32 / n as f32;
            let inside = radial(start + a).0.iter().all(|&r| {
                let (lv, _) = along(r);
                r <= 0.0 || (r * a > lv[1] && r * a < lv[2])
            });
            if inside {
                sections.push(plain(start + a));
            }
        }
        sections.push(section(2, false, last));
        sections.push(section(3, true, last));
        self.strips(&sections, false);
        self.finish();
    }

    /// The outline of a ring sector (as [`Pen::sector`] takes it), centred on its edges.
    pub fn sector_outline(&mut self, c: V2, inner: f32, outer: f32, start: f32, end: f32, line: &Line) {
        let (c, ri, ro) = (self.px(c), inner.max(0.0) * self.s, outer.max(0.0) * self.s);
        if !(ro > ri && start.is_finite() && end.is_finite() && ro < 1.0e6) {
            return;
        }
        if !(end - start > 0.0) {
            return;
        }
        let sweep = (end - start).min(TAU);
        let (start, end) = (start.rem_euclid(TAU), start.rem_euclid(TAU) + sweep);
        let half = (line.width * self.s / 2.0).clamp(0.0, MAX_WIDTH / 2.0);
        let arc = |r: f32, a0: f32, a1: f32, out: &mut Vec<V2>, closed: bool| {
            let n = arc_steps(r + half + 0.5, a1 - a0);
            let (last, r) = (if closed { n - 1 } else { n }, r * bulge((a1 - a0).abs() / n as f32));
            for i in 0..=last {
                out.push(add(c, mul(dir(a0 + (a1 - a0) * i as f32 / n as f32), r)));
            }
        };
        if end - start >= TAU - 1.0e-5 {
            let mut rim = Vec::new();
            arc(ro, start, start + TAU, &mut rim, true);
            self.stroke_px(&rim, true, line);
            if ri > 0.0 {
                let mut hole = Vec::new();
                arc(ri, start, start + TAU, &mut hole, true);
                self.stroke_px(&hole, true, line);
            }
            return;
        }
        if !(end > start) {
            return;
        }
        let mut path = Vec::new();
        arc(ro, start, end, &mut path, false);
        if ri > 0.0 {
            arc(ri, end, start, &mut path, false);
        } else {
            path.push(c);
        }
        self.stroke_px(&path, true, line);
    }

    /// A line through `points` (GUI pixels) with round joins and ends; closed back to the first when `closed`.
    pub fn line(&mut self, points: &[V2], closed: bool, line: &Line) {
        let pts: Vec<V2> = points.iter().map(|p| self.px(*p)).collect();
        self.stroke_px(&pts, closed, line);
    }

    fn stroke_px(&mut self, points: &[V2], closed: bool, line: &Line) {
        let half = line.width * self.s / 2.0;
        let half = if half.is_finite() { half.min(MAX_WIDTH / 2.0) } else { 0.0 };
        if !(half > 0.0) || !(line.color[3] > 0.0) {
            return;
        }
        let mut pts: Vec<V2> = Vec::with_capacity(points.len());
        for p in points {
            if !(p[0].is_finite() && p[1].is_finite() && p[0].abs() < 1.0e6 && p[1].abs() < 1.0e6) {
                continue;
            }
            if pts.last().is_none_or(|q| len(sub(*p, *q)) > 1.0e-3) {
                pts.push(*p);
            }
        }
        let closed = closed && pts.len() > 2;
        if closed && len(sub(pts[0], pts[pts.len() - 1])) <= 1.0e-3 {
            pts.pop();
        }
        if pts.is_empty() {
            return;
        }
        let band = Band { half, colour: line.color, white: self.white };
        match line.dash {
            Some((on, off)) if on > 0.0 && off > 0.0 && on.is_finite() && off.is_finite() => {
                let (mut on, mut off) = (on * self.s, off * self.s);
                if !(on + off).is_finite() {
                    return;
                }
                let mut path = pts.clone();
                if closed {
                    path.push(pts[0]);
                }
                if path.len() < 2 {
                    self.stroke_open(&pts, &band);
                    self.finish();
                    return;
                }
                let total: f32 = path.windows(2).map(|w| len(sub(w[1], w[0]))).sum();
                if closed {
                    // Whole periods round a closed line, so its dashes are all alike.
                    let n = (total / (on + off)).round().max(1.0);
                    let k = total / (n * (on + off));
                    (on, off) = (on * k, off * k);
                }
                // A dash's round ends lie inside its length: its middle line is shorter by the width.
                let core = (on - 2.0 * half).max(0.0);
                let mut period = on + off;
                if !(total.is_finite() && period > 0.0) {
                    return;
                }
                if total / period > MAX_DASHES {
                    period = total / MAX_DASHES;
                }
                let mut cursor = Cursor::new(&path);
                // Counted, not stepped: however the lengths round, the dashes end.
                for i in 0..=(MAX_DASHES as usize) {
                    let at = i as f32 * period;
                    if !(at < total) || self.full() {
                        break;
                    }
                    let piece = cursor.take(at, (at + core).min(total));
                    self.stroke_open(&piece, &band);
                }
            }
            _ if closed => self.stroke_closed(&pts, &band),
            _ => self.stroke_open(&pts, &band),
        }
        self.finish();
    }

    /// A round end at `p`, behind the band whose section there runs along `n`, bulging towards `back`.
    fn cap(&mut self, p: V2, n: V2, back: V2, band: &Band) {
        let turn = if cross(n, back) >= 0.0 { PI } else { -PI };
        // A round end is small: a coarser step than a long arc's reads as just as round.
        let steps = ((PI / arc_step((band.half + 1.0) * 0.45)).ceil() as usize).clamp(2, MAX_STEPS);
        let ray = |u: V2| -> Section {
            let (o, c) = band.levels(u);
            [
                Vx { p, c: c[1], uv: band.white },
                Vx { p, c: c[1], uv: band.white },
                Vx { p: add(p, mul(u, o[2])), c: c[2], uv: band.white },
                Vx { p: add(p, mul(u, o[3])), c: c[3], uv: band.white },
            ]
        };
        let rays: Vec<Section> = (0..=steps).map(|j| ray(rot(n, turn * j as f32 / steps as f32))).collect();
        self.strips(&rays, false);
    }

    fn stroke_open(&mut self, pts: &[V2], band: &Band) {
        let pts: Vec<V2> = dedup(pts);
        if pts.is_empty() {
            return;
        }
        if pts.len() == 1 {
            // A dot: two round ends back to back.
            self.cap(pts[0], [0.0, 1.0], [1.0, 0.0], band);
            self.cap(pts[0], [0.0, 1.0], [-1.0, 0.0], band);
            return;
        }
        let d0 = norm(sub(pts[1], pts[0]));
        let dn = norm(sub(pts[pts.len() - 1], pts[pts.len() - 2]));
        let mut sections = vec![band.section(pts[0], perp(d0))];
        for i in 1..pts.len() - 1 {
            if sections.len() > MAX_SECTIONS {
                break;
            }
            band.join(&mut sections, pts[i - 1], pts[i], pts[i + 1]);
        }
        sections.push(band.section(pts[pts.len() - 1], perp(dn)));
        self.strips(&sections, false);
        self.cap(pts[0], perp(d0), mul(d0, -1.0), band);
        self.cap(pts[pts.len() - 1], perp(dn), dn, band);
    }

    fn stroke_closed(&mut self, pts: &[V2], band: &Band) {
        let n = pts.len();
        let mut sections = Vec::with_capacity(n * 2);
        for i in 0..n {
            if sections.len() > MAX_SECTIONS {
                break;
            }
            band.join(&mut sections, pts[(i + n - 1) % n], pts[i], pts[(i + 1) % n]);
        }
        self.strips(&sections, true);
    }
    /// A filled shape from a centre and its rim (each point seen from the centre): `colour(t)` at `t` 0 at the
    /// centre to 1 at the rim, `uv(p)` the texture at a point (screen pixels), the rim anti-aliased.
    fn fan_px(&mut self, c: V2, rim: &[V2], colour: impl Fn(f32) -> Rgba, uv: impl Fn(V2) -> V2) {
        let mut pts = dedup(&rim[..rim.len().min(MAX_SECTIONS)]);
        if pts.len() > 2 && len(sub(pts[0], pts[pts.len() - 1])) <= 1.0e-3 {
            pts.pop();
        }
        let n = pts.len();
        if n < 3 || !pts.iter().chain([&c]).all(|p| p[0].abs() < 1.0e6 && p[1].abs() < 1.0e6) {
            return;
        }
        let area: f32 = (0..n).map(|i| cross(pts[i], pts[(i + 1) % n])).sum();
        let side = if area > 0.0 { -1.0 } else { 1.0 };
        let normal = |i: usize| mul(perp(norm(sub(pts[(i + 1) % n], pts[i]))), side);
        let centre = Vx { p: c, c: colour(0.0), uv: uv(c) };
        let mut ring: Vec<(Vx, Vx)> = Vec::with_capacity(n);
        for i in 0..n {
            let (na, nb) = (normal((i + n - 1) % n), normal(i));
            let mut m = mul(add(na, nb), 1.0 / (1.0 + dot(na, nb)).max(1.0e-3));
            let ml = len(m);
            if ml > 4.0 {
                m = mul(m, 4.0 / ml);
            }
            let reach = len(sub(pts[i], c));
            let f = ramp(m) / 2.0;
            let (inner, outer) = (sub(pts[i], mul(m, f)), add(pts[i], mul(m, f)));
            let t = if reach > 0.0 { (len(sub(inner, c)) / reach).min(1.0) } else { 1.0 };
            let ci = colour(t);
            ring.push((Vx { p: inner, c: ci, uv: uv(inner) }, Vx { p: outer, c: with_alpha(colour(1.0), 0.0), uv: uv(outer) }));
        }
        for i in 0..n {
            let (a, b) = (ring[i], ring[(i + 1) % n]);
            self.tri(centre, a.0, b.0);
            let q = [a.0, b.0, b.1, a.1].map(|x| self.vertex(x));
            self.quad(q[0], q[1], q[2], q[3]);
        }
        self.finish();
    }

    /// A fan (GUI pixels): `cc` at `c` running to `rc` at the rim.
    pub fn fan(&mut self, c: V2, rim: &[V2], cc: Rgba, rc: Rgba) {
        let c = self.px(c);
        let rim: Vec<V2> = rim.iter().map(|p| self.px(*p)).collect();
        let white = self.white;
        self.fan_px(c, &rim, |t| lerp(cc, rc, t), |_| white);
    }

    /// A rectangle's outline (screen pixels) with corners rounded to `r`, clockwise on screen from the top left.
    fn rounded_px(&self, x: f32, y: f32, w: f32, h: f32, r: f32) -> Vec<V2> {
        let r = if r.is_finite() { r.clamp(0.0, w.min(h) / 2.0) } else { 0.0 };
        if r <= 0.01 {
            return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
        }
        let n = arc_steps(r + 0.5, PI / 2.0);
        let k = bulge(PI / 2.0 / n as f32);
        let corners = [
            ([x + w - r, y + r], -PI / 2.0),
            ([x + w - r, y + h - r], 0.0),
            ([x + r, y + h - r], PI / 2.0),
            ([x + r, y + r], PI),
        ];
        let mut out = Vec::with_capacity(4 * (n + 1));
        for (c, a0) in corners {
            for i in 0..=n {
                out.push(add(c, mul(dir(a0 + PI / 2.0 * i as f32 / n as f32), r * k)));
            }
        }
        out
    }

    /// A rectangle (GUI pixels) with corners of radius `radius`, filled `fill`, outlined by `line` along its edge.
    pub fn rounded(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, fill: Rgba, line: Option<&Line>) {
        if !(w > 0.0 && h > 0.0 && x.is_finite() && y.is_finite() && w < 1.0e5 && h < 1.0e5) {
            return;
        }
        let s = self.s;
        let outline = self.rounded_px(x * s, y * s, w * s, h * s, radius * s);
        if fill[3] > 0.0 {
            let white = self.white;
            self.fan_px([(x + w / 2.0) * s, (y + h / 2.0) * s], &outline, |_| fill, |_| white);
        }
        if let Some(line) = line {
            self.stroke_px(&outline, true, line);
        }
    }

    /// The atlas region `uv` drawn to cover the rectangle (GUI pixels) keeping its shape (cropped about its middle,
    /// not stretched), tinted `tint`, clipped to corners of radius `radius`. `texels` is the region's size.
    #[allow(clippy::too_many_arguments)]
    pub fn image(&mut self, mut uv: Rect, texels: (u32, u32), x: f32, y: f32, w: f32, h: f32, tint: Rgba, radius: f32) {
        if !(w > 0.0 && h > 0.0 && x.is_finite() && y.is_finite() && w < 1.0e5 && h < 1.0e5)
            || texels.0 == 0
            || texels.1 == 0
            || tint[3] <= 0.0
        {
            return;
        }
        let (tex, want) = (texels.0 as f32 / texels.1 as f32, w / h);
        if tex > want {
            let (mid, half) = ((uv.u0 + uv.u1) / 2.0, (uv.u1 - uv.u0) * want / tex / 2.0);
            (uv.u0, uv.u1) = (mid - half, mid + half);
        } else if tex < want {
            let (mid, half) = ((uv.v0 + uv.v1) / 2.0, (uv.v1 - uv.v0) * tex / want / 2.0);
            (uv.v0, uv.v1) = (mid - half, mid + half);
        }
        let s = self.s;
        let (px, py, pw, ph) = (x * s, y * s, w * s, h * s);
        let outline = self.rounded_px(px, py, pw, ph, radius * s);
        let map = |p: V2| -> V2 {
            let (fx, fy) = (((p[0] - px) / pw).clamp(0.0, 1.0), ((p[1] - py) / ph).clamp(0.0, 1.0));
            [uv.u0 + (uv.u1 - uv.u0) * fx, uv.v0 + (uv.v1 - uv.v0) * fy]
        };
        self.fan_px([px + pw / 2.0, py + ph / 2.0], &outline, |_| tint, map);
    }
}

/// A stroke's band: half its width (screen pixels) and its colour.
struct Band {
    half: f32,
    colour: Rgba,
    white: V2,
}
impl Band {
    /// The levels across the band where it runs across `n` (a normal, any length), and their colours.
    fn levels(&self, n: V2) -> ([f32; 4], [Rgba; 4]) {
        let (o, a) = levels(-self.half, self.half, [false; 2], [ramp(n); 2]);
        let c = with_alpha(self.colour, a);
        (o, [with_alpha(c, 0.0), c, c, with_alpha(c, 0.0)])
    }
    fn section(&self, p: V2, n: V2) -> Section {
        let (o, c) = self.levels(n);
        std::array::from_fn(|k| Vx { p: add(p, mul(n, o[k])), c: c[k], uv: self.white })
    }
    /// The sections at a corner `p` between `a` and `b`: the inside of the turn meets at its mitre point, the
    /// outside goes round in an arc.
    fn join(&self, out: &mut Vec<Section>, a: V2, p: V2, b: V2) {
        let (din, dout) = (sub(p, a), sub(b, p));
        let (lin, lout) = (len(din), len(dout));
        let (din, dout) = (mul(din, 1.0 / lin), mul(dout, 1.0 / lout));
        let (nin, nout) = (perp(din), perp(dout));
        let (cos, sin) = (dot(din, dout), cross(din, dout));
        let phi = sin.atan2(cos);
        // The mitre vector (its projection on either normal is 1), cut back on the inside of the turn where it would
        // run past the shorter neighbouring segment.
        let m = if 1.0 + cos > 1.0e-6 { mul(add(nin, nout), 1.0 / (1.0 + cos)) } else { [0.0, 0.0] };
        let tan_half = if 1.0 + cos > 1.0e-6 { sin.abs() / (1.0 + cos) } else { f32::INFINITY };
        let room = lin.min(lout);
        let inner = |o: f32| -> V2 {
            let reach = o.abs() * tan_half;
            add(p, mul(m, o * if reach > room { room / reach } else { 1.0 }))
        };
        let is_inner = |o: f32| o != 0.0 && (o > 0.0) == (sin > 0.0);
        // A gentle turn is mitred both sides (the outside's corner standing under a tenth of a pixel proud of a round
        // join's arc); a sharper one goes round outside.
        let outer_reach = self.half + 1.0;
        if outer_reach * (1.0 / (0.5 * phi).cos() - 1.0) < 0.1 {
            let (o, c) = self.levels(m);
            out.push(std::array::from_fn(|k| {
                let p = if is_inner(o[k]) { inner(o[k]) } else { add(p, mul(m, o[k])) };
                Vx { p, c: c[k], uv: self.white }
            }));
            return;
        }
        let steps = arc_steps(outer_reach, phi);
        for j in 0..=steps {
            let n = rot(nin, phi * j as f32 / steps as f32);
            let (o, c) = self.levels(n);
            out.push(std::array::from_fn(|k| {
                let p = if is_inner(o[k]) { inner(o[k]) } else { add(p, mul(n, o[k])) };
                Vx { p, c: c[k], uv: self.white }
            }));
        }
    }
}
fn norm(v: V2) -> V2 {
    let l = len(v);
    if l > 0.0 { mul(v, 1.0 / l) } else { [1.0, 0.0] }
}
fn dedup(pts: &[V2]) -> Vec<V2> {
    let mut out: Vec<V2> = Vec::with_capacity(pts.len());
    for p in pts {
        if out.last().is_none_or(|q| len(sub(*p, *q)) > 1.0e-3) {
            out.push(*p);
        }
    }
    out
}

/// Walks a polyline by length, handing out the pieces between two lengths (each asked for after the last).
struct Cursor<'a> {
    path: &'a [V2],
    /// The segment the walk is on, and the length at its start.
    seg: usize,
    base: f32,
}
impl<'a> Cursor<'a> {
    fn new(path: &'a [V2]) -> Self {
        Self { path, seg: 0, base: 0.0 }
    }
    fn seg_len(&self, i: usize) -> f32 {
        len(sub(self.path[i + 1], self.path[i]))
    }
    fn point(&mut self, at: f32) -> V2 {
        while self.seg + 2 < self.path.len() && self.base + self.seg_len(self.seg) < at {
            self.base += self.seg_len(self.seg);
            self.seg += 1;
        }
        let l = self.seg_len(self.seg);
        let t = if l > 0.0 { ((at - self.base) / l).clamp(0.0, 1.0) } else { 0.0 };
        add(self.path[self.seg], mul(sub(self.path[self.seg + 1], self.path[self.seg]), t))
    }
    fn take(&mut self, from: f32, to: f32) -> Vec<V2> {
        let mut out = vec![self.point(from)];
        loop {
            let end = self.base + self.seg_len(self.seg);
            if end >= to || self.seg + 2 >= self.path.len() {
                break;
            }
            out.push(self.path[self.seg + 1]);
            self.base = end;
            self.seg += 1;
        }
        out.push(self.point(to));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The batch's triangles drawn over a black `w x h` picture of single-channel coverage, as the GPU would with
    /// straight alpha blending (pixel centres sampled; vertex alpha interpolated).
    fn raster(batch: &HudBatch, w: usize, h: usize) -> Vec<f32> {
        let mut px = vec![0.0f32; w * h];
        let s = batch.scale;
        for t in batch.vertices.chunks(3) {
            let mut t = [t[0], t[1], t[2]];
            let pos = |v: &HudVertex| mul(v.pos, s);
            if cross(sub(pos(&t[1]), pos(&t[0])), sub(pos(&t[2]), pos(&t[0]))) < 0.0 {
                t.swap(1, 2);
            }
            let p: Vec<V2> = t.iter().map(pos).collect();
            let a: Vec<f32> = t.iter().map(|v| (v.color >> 24) as f32 / 255.0).collect();
            let g: Vec<f32> = t.iter().map(|v| (v.color & 0xff) as f32 / 255.0).collect();
            let area = cross(sub(p[1], p[0]), sub(p[2], p[0]));
            if area < 1.0e-9 {
                continue;
            }
            let (x0, x1) = (p.iter().map(|q| q[0]).fold(f32::MAX, f32::min), p.iter().map(|q| q[0]).fold(f32::MIN, f32::max));
            let (y0, y1) = (p.iter().map(|q| q[1]).fold(f32::MAX, f32::min), p.iter().map(|q| q[1]).fold(f32::MIN, f32::max));
            // An edge's own pixels count for one of the two triangles sharing it (a top-left rule).
            let owns = |i: usize, e: f32| {
                let d = sub(p[(i + 2) % 3], p[(i + 1) % 3]);
                e > 1.0e-4 || (e > -1.0e-4 && (d[1] > 0.0 || (d[1] == 0.0 && d[0] < 0.0)))
            };
            for y in (y0.floor().max(0.0) as usize)..(y1.ceil().max(0.0) as usize).min(h) {
                for x in (x0.floor().max(0.0) as usize)..(x1.ceil().max(0.0) as usize).min(w) {
                    let q = [x as f32 + 0.5, y as f32 + 0.5];
                    let e0 = cross(sub(p[2], p[1]), sub(q, p[1]));
                    let e1 = cross(sub(p[0], p[2]), sub(q, p[2]));
                    let e2 = cross(sub(p[1], p[0]), sub(q, p[0]));
                    if !(owns(0, e0) && owns(1, e1) && owns(2, e2)) {
                        continue;
                    }
                    let (w0, w1) = (e0 / area, e1 / area);
                    let w2 = 1.0 - w0 - w1;
                    let alpha = w0 * a[0] + w1 * a[1] + w2 * a[2];
                    let value = w0 * g[0] + w1 * g[1] + w2 * g[2];
                    let d = &mut px[y * w + x];
                    *d = value * alpha + *d * (1.0 - alpha);
                }
            }
        }
        px
    }
    fn batch(w: u32, h: u32, scale: u32) -> HudBatch {
        crate::hud::GUI_SCALE.store(scale, std::sync::atomic::Ordering::Relaxed);
        let b = HudBatch::new([w, h]);
        crate::hud::GUI_SCALE.store(0, std::sync::atomic::Ordering::Relaxed);
        b
    }
    const WHITE: Rgba = [1.0; 4];

    #[test]
    fn levels_keep_a_thin_bands_ink() {
        for w in [0.1f32, 0.3, 0.5, 0.9, 1.0, 1.5, 4.0] {
            let (lv, a) = levels(0.0, w, [false; 2], [1.0; 2]);
            // The ink of the trapezoid: core width plus half of each ramp, times its strength.
            let ink = a * ((lv[2] - lv[1]) + (lv[1] - lv[0]) / 2.0 + (lv[3] - lv[2]) / 2.0);
            assert!((ink - w).abs() < 1.0e-5, "{w}: {ink}");
        }
    }

    #[test]
    fn a_disc_covers_its_area_and_its_edge_is_smooth() {
        let mut b = batch(640, 480, 2);
        Pen::new(&mut b, [0.0, 0.0]).sector([100.0, 100.0], 0.0, 40.0, 0.0, TAU, WHITE, WHITE, [false; 4]);
        let px = raster(&b, 640, 480);
        let ink: f32 = px.iter().sum();
        let want = PI * 80.0 * 80.0;
        assert!((ink - want).abs() / want < 0.002, "{ink} vs {want}");
        // Along a row through the edge, coverage steps by about the edge's slope, never jumps from 0 to 1.
        let row = &px[200 * 640..201 * 640];
        let partial = row.iter().filter(|v| **v > 0.02 && **v < 0.98).count();
        assert!((1..=4).contains(&partial), "{partial}");
    }

    #[test]
    fn sectors_sharing_an_edge_leave_no_seam() {
        // Twelve opaque white sectors round a ring: every pixel inside the band is fully covered.
        for scale in [1, 2, 3, 4] {
            let mut b = batch(640 * scale, 480 * scale, scale);
            let mut pen = Pen::new(&mut b, [0.0, 0.0]);
            for i in 0..12 {
                let a0 = 0.3 + i as f32 * TAU / 12.0;
                pen.sector([160.0, 120.0], 40.0, 90.0, a0, a0 + TAU / 12.0, WHITE, WHITE, [true, true, true, true]);
            }
            let (w, h) = (640 * scale as usize, 480 * scale as usize);
            let px = raster(&b, w, h);
            let s = scale as f32;
            let mut worst: f32 = 1.0;
            for y in 0..h {
                for x in 0..w {
                    let r = len(sub([x as f32 + 0.5, y as f32 + 0.5], [160.0 * s, 120.0 * s]));
                    if r > 40.0 * s + 1.5 && r < 90.0 * s - 1.5 {
                        worst = worst.min(px[y * w + x]);
                    }
                }
            }
            assert!(worst > 0.99, "scale {scale}: a seam at {worst}");
        }
    }

    #[test]
    fn concentric_bands_sharing_a_radius_leave_no_seam() {
        let mut b = batch(640, 480, 1);
        let mut pen = Pen::new(&mut b, [0.0, 0.0]);
        pen.sector([200.0, 200.0], 20.0, 50.5, 0.0, TAU, WHITE, WHITE, [false, true, false, false]);
        pen.sector([200.0, 200.0], 50.5, 80.0, 0.0, TAU, WHITE, WHITE, [true, false, false, false]);
        let px = raster(&b, 640, 480);
        for i in 0..720 {
            let a = i as f32 / 720.0 * TAU;
            let p = add([200.0, 200.0], mul(dir(a), 50.5));
            let (x, y) = (p[0] as usize, p[1] as usize);
            assert!(px[y * 640 + x] > 0.99, "{a}: {}", px[y * 640 + x]);
        }
    }

    #[test]
    fn a_one_pixel_line_is_even_at_every_angle() {
        for deg in [0.0f32, 7.0, 22.5, 45.0, 63.0, 90.0, 133.0] {
            let mut b = batch(400, 400, 1);
            let d = dir(deg.to_radians());
            let line = Line { width: 1.0, color: WHITE, dash: None };
            Pen::new(&mut b, [0.0, 0.0]).line(&[sub([200.3, 200.7], mul(d, 150.0)), add([200.3, 200.7], mul(d, 150.0))], false, &line);
            let px = raster(&b, 400, 400);
            // Ink across the line (summed along the axis it crosses most) is one pixel's worth everywhere.
            let steep = d[1].abs() > d[0].abs();
            for t in -100..100 {
                let c = add([200.3, 200.7], mul(d, t as f32));
                let ink: f32 = if steep {
                    let y = c[1] as usize;
                    (0..400).map(|x| px[y * 400 + x]).sum()
                } else {
                    let x = c[0] as usize;
                    (0..400).map(|y| px[y * 400 + x]).sum()
                };
                let want = 1.0 / if steep { d[1].abs() } else { d[0].abs() };
                assert!((ink - want).abs() < 0.08 * want, "{deg} at {t}: {ink} vs {want}");
            }
        }
    }

    #[test]
    fn a_translucent_polyline_is_not_darker_at_its_joins() {
        // A closed 96-point circle in half-transparent white: no bead at any vertex.
        let mut b = batch(400, 400, 1);
        let rim: Vec<V2> = (0..96).map(|i| add([200.0, 200.0], mul(dir(i as f32 * TAU / 96.0), 120.0))).collect();
        let line = Line { width: 3.0, color: [1.0, 1.0, 1.0, 0.5], dash: None };
        Pen::new(&mut b, [0.0, 0.0]).line(&rim, true, &line);
        let px = raster(&b, 400, 400);
        let peak = px.iter().fold(0.0f32, |a, b| a.max(*b));
        assert!(peak < 0.51, "{peak}");
    }

    #[test]
    fn dashes_round_a_ring_are_all_alike() {
        let mut b = batch(800, 800, 1);
        let line = Line { width: 2.0, color: WHITE, dash: Some((9.0, 5.0)) };
        Pen::new(&mut b, [0.0, 0.0]).sector_outline([400.0, 400.0], 0.0, 300.0, 0.0, TAU, &line);
        let px = raster(&b, 800, 800);
        // Walk the ring: lengths of the lit runs.
        let steps = 20000;
        let mut runs = Vec::new();
        let (mut run, mut first) = (0usize, None);
        for i in 0..steps {
            let p = add([400.0, 400.0], mul(dir(i as f32 / steps as f32 * TAU), 300.0));
            let lit = px[p[1] as usize * 800 + p[0] as usize] > 0.5;
            if lit {
                run += 1;
            } else if run > 0 {
                if first.is_none() {
                    first = Some(run);
                } else {
                    runs.push(run);
                }
                run = 0;
            }
        }
        let step_len = TAU * 300.0 / steps as f32;
        let lens: Vec<f32> = runs.iter().map(|r| *r as f32 * step_len).collect();
        // Each run is measured to a sample on the pixel grid, so to within a pixel or so at either end.
        let (lo, hi) = lens.iter().fold((f32::MAX, 0.0f32), |(a, b), l| (a.min(*l), b.max(*l)));
        let mean = lens.iter().sum::<f32>() / lens.len() as f32;
        assert!(lens.len() > 100 && hi - lo < 2.5, "{} dashes, {lo} to {hi}", lens.len());
        assert!((mean - 9.0).abs() < 0.6, "{mean}");
    }

    #[test]
    fn a_rounded_rectangle_fills_its_area() {
        let mut b = batch(640 * 3, 480 * 3, 3);
        Pen::new(&mut b, [0.0, 0.0]).rounded(10.25, 20.5, 60.0, 30.0, 8.0, WHITE, None);
        let px = raster(&b, 640 * 3, 480 * 3);
        let ink: f32 = px.iter().sum::<f32>() / 9.0;
        let want = 60.0 * 30.0 - (4.0 - PI) * 64.0;
        assert!((ink - want).abs() / want < 0.003, "{ink} vs {want}");
        assert_eq!(b.vertices.len() % 6, 0);
    }

    #[test]
    fn a_star_fan_fills_its_area() {
        let mut b = batch(400, 400, 1);
        let rim: Vec<V2> = (0..10)
            .map(|i| add([200.0, 200.0], mul(dir(i as f32 * TAU / 10.0), if i % 2 == 0 { 100.0 } else { 40.0 })))
            .collect();
        Pen::new(&mut b, [0.0, 0.0]).fan([200.0, 200.0], &rim, WHITE, WHITE);
        let px = raster(&b, 400, 400);
        let ink: f32 = px.iter().sum();
        let want = 10.0 * 0.5 * 100.0 * 40.0 * (TAU / 10.0).sin();
        assert!((ink - want).abs() / want < 0.01, "{ink} vs {want}");
    }

    #[test]
    fn a_few_hundred_shapes_are_cheap() {
        // A busy wheel at 2560 x 1440: 120 sectors (40 of them with dashed outlines), 40 rims of 96 points, 40
        // outlined rounded rectangles, 20 ragged fans.
        let mut b = batch(2560, 1440, 4);
        let t = std::time::Instant::now();
        let dashed = Line { width: 0.5, color: WHITE, dash: Some((3.0, 2.0)) };
        let thin = Line { width: 0.5, color: WHITE, dash: None };
        let rim = |k: usize, r: f32| -> Vec<V2> {
            (0..96).map(|i| add([320.0, 180.0], mul(dir(i as f32 * TAU / 96.0), r + ((i * 7 + k) % 5) as f32))).collect()
        };
        // (a pen a shape, as the game draws a mod's list)
        let mut pen = |f: &mut dyn FnMut(&mut Pen)| f(&mut Pen::new(&mut b, [0.0, 0.0]));
        for i in 0..120 {
            let a = i as f32 * 0.3;
            let r = 50.0 + (i % 3) as f32 * 10.0;
            pen(&mut |p| p.sector([320.0, 180.0], r, r + 10.0, a, a + 0.25, WHITE, [0.5; 4], [false; 4]));
            if i % 3 == 0 {
                pen(&mut |p| p.sector_outline([320.0, 180.0], 50.0, 92.0, a, a + 0.25, &dashed));
            }
        }
        for k in 0..40 {
            pen(&mut |p| p.line(&rim(k, 30.0), true, &thin));
            pen(&mut |p| p.rounded(20.0 + k as f32, 20.0, 120.0, 14.0, 4.0, [0.0, 0.0, 0.0, 0.7], Some(&thin)));
        }
        for k in 0..20 {
            pen(&mut |p| p.fan([320.0, 180.0], &rim(k, 20.0), WHITE, [0.5; 4]));
        }
        let took = t.elapsed();
        eprintln!("a busy wheel: {} vertices in {took:?}", b.vertices.len());
        assert!(b.vertices.len() < 450_000, "{}", b.vertices.len());
    }
    #[test]
    fn hostile_and_degenerate_shapes_stay_bounded_and_quick() {
        // The in-play mark that once grew a game without bound (a charge ring of sectors, some of no width or no
        // sweep, dashed), then every number a mod could get wrong.
        let mut b = batch(2560, 1440, 4);
        let t = std::time::Instant::now();
        let nan = f32::NAN;
        let inf = f32::INFINITY;
        let dashes = [(3.0, 2.0), (0.0, 0.0), (0.0, 2.0), (-1.0, 2.0), (1.0e-30, 1.0e-30), (1.0e-6, 1.0e-6), (nan, 1.0), (inf, 1.0), (1.0e30, 1.0e30), (2.999_999_8, 2.0)];
        let widths = [0.5, 0.0, -1.0, 1.0e-30, nan, inf, 1.0e30, 3000.0];
        let (mut shapes, mut most) = (0, 0);
        let mut check = |b: &mut HudBatch, f: &mut dyn FnMut(&mut Pen)| {
            let before = b.vertices.len();
            f(&mut Pen::new(b, [0.0, 0.0]));
            let added = b.vertices.len() - before;
            assert!(added <= SHAPE_VERTICES + 6, "{added}");
            assert_eq!(b.vertices.len() % 6, 0);
            most = most.max(added);
            b.vertices.clear();
            shapes += 1;
        };
        for (on, off) in dashes {
            for w in widths {
                let line = Line { width: w, color: WHITE, dash: Some((on, off)) };
                for (r0, r1, a0, a1) in [
                    (20.0, 30.0, -PI / 2.0, 1.0),
                    (25.0, 25.0, 0.0, 1.0),
                    (20.0, 30.0, 1.0, 1.0),
                    (20.0, 30.0, 2.0, 1.0),
                    (0.0, 30.0, 0.0, TAU),
                    (nan, 30.0, 0.0, 1.0),
                    (20.0, inf, 0.0, 1.0),
                    (20.0, 1.0e30, 0.0, 1.0),
                    (20.0, 30.0, 1.0e20, 1.0e20 + 1.0),
                    (20.0, 30.0, -1.0e30, 1.0e30),
                    (20.0, 30.0, nan, 1.0),
                ] {
                    check(&mut b, &mut |pen| {
                        pen.sector([600.0, 40.0], r0, r1, a0, a1, WHITE, WHITE, [true; 4]);
                        pen.sector_outline([600.0, 40.0], r0, r1, a0, a1, &line);
                    });
                }
                check(&mut b, &mut |pen| pen.rounded(560.0, 10.0, 80.0, 60.0, 6.0, [0.0, 0.0, 0.0, 0.6], Some(&line)));
                check(&mut b, &mut |pen| pen.line(&[[0.0, 0.0]], false, &line));
                check(&mut b, &mut |pen| pen.line(&[[nan, 0.0], [inf, 1.0], [1.0e30, 2.0]], true, &line));
            }
        }
        // The in-play mark exactly as a mod sent it, at 1280 x 720 (scale 3): a hairline-outlined rounded rectangle
        // and a picture, every frame for a while.
        let mut mark = batch(1280, 720, 0);
        for frame in 0..600 {
            let (cx, cy) = (mark.width / 2.0, mark.height / 2.0);
            let fill = argb(0x2D08_0E0E | (frame as u32 % 200) << 24);
            let hair = Line { width: 0.5, color: argb(0x04FF_FFFF), dash: Some((0.0, 0.0)) };
            let mut pen = Pen::new(&mut mark, [0.0, 0.0]);
            pen.rounded(cx - 27.0, cy + 112.0, 54.0, 20.0, 2.0, fill, Some(&hair));
            let sprite = Rect { u0: 0.0, v0: 0.0, u1: 0.1, v1: 0.1, w: 16, h: 16 };
            pen.image(sprite, (16, 16), cx - 23.0, cy + 115.0, 14.0, 14.0, argb(0x34FF_FFFF), 0.0);
            assert!(mark.vertices.len() < 2000, "frame {frame}: {}", mark.vertices.len());
            mark.vertices.clear();
        }
        let zig: Vec<V2> = (0..4096).map(|i| [i as f32 * 0.1, if i % 2 == 0 { 0.0 } else { 300.0 }]).collect();
        let fat = Line { width: 1.0e30, color: WHITE, dash: None };
        check(&mut b, &mut |pen| pen.line(&zig, false, &fat));
        check(&mut b, &mut |pen| pen.line(&zig, true, &Line { width: 2.0, color: WHITE, dash: Some((1.0e-3, 1.0e-3)) }));
        check(&mut b, &mut |pen| pen.fan([nan, 0.0], &zig, WHITE, WHITE));
        check(&mut b, &mut |pen| pen.fan([10.0, 10.0], &zig, WHITE, WHITE));
        check(&mut b, &mut |pen| pen.fan([10.0, 10.0], &[], WHITE, WHITE));
        check(&mut b, &mut |pen| pen.rounded(nan, 0.0, 10.0, 10.0, 2.0, WHITE, None));
        check(&mut b, &mut |pen| pen.rounded(0.0, 0.0, 1.0e30, 10.0, nan, WHITE, None));
        check(&mut b, &mut |pen| pen.rounded(0.0, 0.0, 100.0, 10.0, inf, WHITE, None));
        let took = t.elapsed();
        eprintln!("{shapes} hostile shapes, at most {most} vertices one, in {took:?}");
        assert!(took < std::time::Duration::from_secs(5), "{took:?}");
    }
}
