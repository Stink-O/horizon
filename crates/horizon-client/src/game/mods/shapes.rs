//! A mod's shapes (capability `ui`: `ui.show`, `ui.paint`, `ui.overlay`) into the GUI's vertices.
//!
//! The richer cases are drawn here from the GUI's own quads: sectors, lines, fans and rounded rectangles as
//! polygons (their edges not yet anti-aliased), labels as the game's text scaled to their snapped size, images
//! cover-fitted (their rounded corners not yet clipped).
use horizon_client::hud::{HudAtlas, HudBatch, HudVertex, rgba};
use horizon_mods::{Align, Draw, Point, Shape, Stroke, label_size};
use std::f32::consts::TAU;

/// 0xAARRGGBB as the GUI's vertex colour.
pub(super) fn argb(c: u32) -> u32 {
    let [a, r, g, b] = c.to_be_bytes();
    rgba(r, g, b, a)
}

/// Draws `shapes` with the GUI's centre at `cx`, `cy`; `item` draws an item (`Draw::Item`) as the hotbar does.
pub(super) fn draw(
    batch: &mut HudBatch,
    atlas: &HudAtlas,
    shapes: &[Shape],
    cx: f32,
    cy: f32,
    mut item: impl FnMut(&mut HudBatch, &str, &str, f32, f32, f32),
) {
    let white = atlas.white_uv();
    for shape in shapes {
        match shape {
            Shape::Basic(d) => match d {
                Draw::Fill((r, color)) => batch.fill(atlas, cx + r.x, cy + r.y, r.w, r.h, argb(*color)),
                Draw::Quad((points, color)) if points.len() >= 4 => {
                    let p = std::array::from_fn(|i| [cx + points[i].x, cy + points[i].y]);
                    batch.quad(p, [white; 4], argb(*color));
                }
                Draw::Quad(_) => {}
                Draw::Sprite((name, r, color)) => {
                    batch.sprite_scaled(atlas, name, cx + r.x, cy + r.y, r.w, r.h, argb(*color));
                }
                Draw::Item((id, model, at, scale)) => item(batch, id, model, cx + at.x, cy + at.y, *scale),
                Draw::Text((text, at, color, centred)) => {
                    let [_, r, g, b] = color.to_be_bytes();
                    let x = if *centred {
                        cx + at.x - (HudBatch::text_width(atlas, text) / 2.0).floor()
                    } else {
                        cx + at.x
                    };
                    batch.text(atlas, text, x, cy + at.y, rgba(r, g, b, 255), true);
                }
            },
            Shape::Sector((s, inner_color, outer_color, stroke)) => {
                let (c, inner, outer) = ([cx + s.center.x, cy + s.center.y], s.inner.max(0.0), s.outer.max(0.0));
                if !(s.start.is_finite() && s.end.is_finite() && outer > inner) {
                    continue;
                }
                let whole = s.end - s.start >= TAU;
                let (start, sweep) = if whole { (0.0, TAU) } else { (s.start, (s.end - s.start).max(0.0)) };
                let n = arc_steps(outer, sweep);
                let at = |r: f32, i: usize| {
                    let a = start + sweep * i as f32 / n as f32;
                    [c[0] + r * a.cos(), c[1] + r * a.sin()]
                };
                if *inner_color != 0 || *outer_color != 0 {
                    let (ci, co) = (argb(*inner_color), argb(*outer_color));
                    for i in 0..n {
                        quad(batch, white, [at(inner, i), at(outer, i), at(outer, i + 1), at(inner, i + 1)], [ci, co, co, ci]);
                    }
                }
                if let Some(stroke) = stroke {
                    let mut rim: Vec<[f32; 2]> = (0..=n).map(|i| at(outer, i)).collect();
                    if whole {
                        rim.pop();
                        polyline(batch, white, &rim, stroke, true);
                        if inner > 0.0 {
                            let hole: Vec<[f32; 2]> = (0..n).map(|i| at(inner, i)).collect();
                            polyline(batch, white, &hole, stroke, true);
                        }
                    } else {
                        if inner > 0.0 {
                            rim.extend((0..=n).rev().map(|i| at(inner, i)));
                        } else {
                            rim.push(c);
                        }
                        polyline(batch, white, &rim, stroke, true);
                    }
                }
            }
            Shape::Line((points, stroke, closed)) => {
                let p: Vec<[f32; 2]> = points.iter().map(|p| [cx + p.x, cy + p.y]).collect();
                polyline(batch, white, &p, stroke, *closed);
            }
            Shape::Fan((centre, rim, centre_color, rim_color)) => {
                if rim.len() < 2 {
                    continue;
                }
                let c = [cx + centre.x, cy + centre.y];
                let (cc, cr) = (argb(*centre_color), argb(*rim_color));
                let at = |p: &Point| [cx + p.x, cy + p.y];
                for i in 0..rim.len() {
                    let (a, b) = (at(&rim[i]), at(&rim[(i + 1) % rim.len()]));
                    quad(batch, white, [c, a, b, b], [cc, cr, cr, cr]);
                }
            }
            Shape::Rounded((r, radius, color, stroke)) => {
                let outline = rounded_outline(cx + r.x, cy + r.y, r.w, r.h, *radius);
                if *color != 0 && outline.len() >= 3 {
                    let c = [cx + r.x + r.w / 2.0, cy + r.y + r.h / 2.0];
                    let col = argb(*color);
                    for i in 0..outline.len() {
                        let (a, b) = (outline[i], outline[(i + 1) % outline.len()]);
                        quad(batch, white, [c, a, b, b], [col; 4]);
                    }
                }
                if let Some(stroke) = stroke {
                    polyline(batch, white, &outline, stroke, true);
                }
            }
            Shape::Image((name, r, tint, _radius)) => {
                let Some(mut uv) = atlas.sprites.get(name.as_str()).copied() else {
                    continue;
                };
                if r.w <= 0.0 || r.h <= 0.0 || uv.w == 0 || uv.h == 0 {
                    continue;
                }
                // Cover: crop the texture's longer side about its middle to the rectangle's shape.
                let (tex, want) = (uv.w as f32 / uv.h as f32, r.w / r.h);
                if tex > want {
                    let keep = want / tex;
                    let (mid, half) = ((uv.u0 + uv.u1) / 2.0, (uv.u1 - uv.u0) * keep / 2.0);
                    (uv.u0, uv.u1) = (mid - half, mid + half);
                } else if tex < want {
                    let keep = tex / want;
                    let (mid, half) = ((uv.v0 + uv.v1) / 2.0, (uv.v1 - uv.v0) * keep / 2.0);
                    (uv.v0, uv.v1) = (mid - half, mid + half);
                }
                batch.rect_uv(cx + r.x, cy + r.y, r.w, r.h, uv, argb(*tint));
            }
            Shape::Label((text, at, style)) => {
                let s = label_size(style.size, batch.scale);
                let w = HudBatch::text_width(atlas, text) * s;
                let x = cx + at.x
                    - match style.align {
                        Align::Left => 0.0,
                        Align::Center => w / 2.0,
                        Align::Right => w,
                    };
                let y = cy + at.y;
                let start = batch.vertices.len();
                batch.text(atlas, text, x, y, argb(style.color), style.shadow);
                if (s - 1.0).abs() > 1e-4 {
                    batch.scale_since(start, x, y, s, s);
                }
            }
        }
    }
}

/// How many straight pieces an arc of radius `r` (GUI pixels) sweeping `sweep` radians is drawn with.
fn arc_steps(r: f32, sweep: f32) -> usize {
    ((r.sqrt() * 4.0 * sweep / TAU).ceil() as usize).clamp(4, 256)
}

/// A quad with a colour a corner (a triangle when the last two corners are the same).
fn quad(batch: &mut HudBatch, uv: [f32; 2], p: [[f32; 2]; 4], c: [u32; 4]) {
    for i in [0, 1, 2, 0, 2, 3] {
        batch.vertices.push(HudVertex { pos: p[i], uv, color: c[i], depth: 0.0 });
    }
}

/// A rectangle's outline with its corners rounded to `radius` (at most half the shorter side).
fn rounded_outline(x: f32, y: f32, w: f32, h: f32, radius: f32) -> Vec<[f32; 2]> {
    if !(w > 0.0 && h > 0.0) {
        return Vec::new();
    }
    let r = if radius.is_finite() { radius.clamp(0.0, w.min(h) / 2.0) } else { 0.0 };
    if r <= 0.0 {
        return vec![[x, y], [x + w, y], [x + w, y + h], [x, y + h]];
    }
    let n = arc_steps(r, TAU / 4.0);
    let corners = [
        ([x + w - r, y + r], -TAU / 4.0),
        ([x + w - r, y + h - r], 0.0),
        ([x + r, y + h - r], TAU / 4.0),
        ([x + r, y + r], TAU / 2.0),
    ];
    let mut out = Vec::with_capacity(4 * (n + 1));
    for (c, a0) in corners {
        for i in 0..=n {
            let a = a0 + TAU / 4.0 * i as f32 / n as f32;
            out.push([c[0] + r * a.cos(), c[1] + r * a.sin()]);
        }
    }
    out
}

/// A line through `points` `stroke.width` wide, dashed as the stroke says (segment quads; round joins and ends come
/// with the anti-aliased renderer).
fn polyline(batch: &mut HudBatch, uv: [f32; 2], points: &[[f32; 2]], stroke: &Stroke, closed: bool) {
    let half = stroke.width.max(0.0) / 2.0;
    if points.len() < 2 || half <= 0.0 || !half.is_finite() || stroke.color >> 24 == 0 {
        return;
    }
    let color = argb(stroke.color);
    let dashed = stroke.dash_on > 0.0 && stroke.dash_off > 0.0;
    let period = stroke.dash_on + stroke.dash_off;
    let mut along = 0.0f32;
    let count = if closed { points.len() } else { points.len() - 1 };
    for i in 0..count {
        let (a, b) = (points[i], points[(i + 1) % points.len()]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if !(len > 1e-6) {
            continue;
        }
        let mut piece = |t0: f32, t1: f32| {
            let (ux, uy) = (dx / len, dy / len);
            let (nx, ny) = (-uy * half, ux * half);
            let p0 = [a[0] + ux * t0, a[1] + uy * t0];
            let p1 = [a[0] + ux * t1, a[1] + uy * t1];
            quad(
                batch,
                uv,
                [[p0[0] + nx, p0[1] + ny], [p1[0] + nx, p1[1] + ny], [p1[0] - nx, p1[1] - ny], [p0[0] - nx, p0[1] - ny]],
                [color; 4],
            );
        };
        if !dashed {
            piece(0.0, len);
        } else {
            let mut t = 0.0;
            while t < len {
                let phase = (along + t) % period;
                if phase < stroke.dash_on {
                    let end = (t + stroke.dash_on - phase).min(len);
                    piece(t, end);
                    t = end;
                } else {
                    t = (t + period - phase).min(len);
                }
                if t >= len {
                    break;
                }
            }
        }
        along += len;
    }
}
