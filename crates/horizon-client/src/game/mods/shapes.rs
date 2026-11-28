//! A mod's shapes (capability `ui`: `ui.show`, `ui.paint`, `ui.overlay`) into the GUI's vertices.
//!
//! The old cases are drawn as before; the richer ones go through `hud_vector`'s anti-aliased pen (sectors, lines,
//! fans, rounded rectangles, images clipped to rounded corners) and the game's font (labels, at a whole number of
//! screen pixels a font pixel, set on the screen's pixel grid). All in the order given, in the one batch.
use horizon_client::hud::{HudAtlas, HudBatch, rgba};
use horizon_client::hud_vector::{self, Line, Pen};
use horizon_mods::{Align, Draw, Point, Sector, Shape, Stroke, label_size};
use std::collections::HashSet;
use std::f32::consts::TAU;

/// The most vertices one list of shapes may add to a frame (a few hundred shapes take some tens of thousands).
const MAX_VERTICES: usize = 1 << 20;

/// 0xAARRGGBB as the GUI's vertex colour.
pub(super) fn argb(c: u32) -> u32 {
    let [a, r, g, b] = c.to_be_bytes();
    rgba(r, g, b, a)
}

fn line(s: &Stroke) -> Line {
    Line { width: s.width, color: hud_vector::argb(s.color), dash: Some((s.dash_on, s.dash_off)) }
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
    let shared = SharedEdges::find(shapes);
    let first = batch.vertices.len();
    for shape in shapes {
        // However big a mod draws its shapes, one list's triangles stay within a frame's reach.
        if batch.vertices.len() - first > MAX_VERTICES {
            break;
        }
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
                let c = [cx + s.center.x, cy + s.center.y];
                let mut pen = Pen::new(batch, white);
                if *inner_color != 0 || *outer_color != 0 {
                    let (ci, co) = (hud_vector::argb(*inner_color), hud_vector::argb(*outer_color));
                    pen.sector(c, s.inner, s.outer, s.start, s.end, ci, co, shared.edges(s));
                }
                if let Some(stroke) = stroke {
                    pen.sector_outline(c, s.inner, s.outer, s.start, s.end, &line(stroke));
                }
            }
            Shape::Line((points, stroke, closed)) => {
                let p: Vec<[f32; 2]> = points.iter().map(|p| [cx + p.x, cy + p.y]).collect();
                Pen::new(batch, white).line(&p, *closed, &line(stroke));
            }
            Shape::Fan((centre, rim, centre_color, rim_color)) => {
                let p: Vec<[f32; 2]> = rim.iter().map(|p| [cx + p.x, cy + p.y]).collect();
                let (cc, rc) = (hud_vector::argb(*centre_color), hud_vector::argb(*rim_color));
                Pen::new(batch, white).fan([cx + centre.x, cy + centre.y], &p, cc, rc);
            }
            Shape::Rounded((r, radius, color, stroke)) => {
                let stroke = stroke.as_ref().map(line);
                let fill = hud_vector::argb(*color);
                Pen::new(batch, white).rounded(cx + r.x, cy + r.y, r.w, r.h, *radius, fill, stroke.as_ref());
            }
            Shape::Image((name, r, tint, radius)) => {
                // The atlas keeps the game's GUI sprites under `gui/sprites/`; a mod names them as the game does
                // (`hud/heart/full`), or by the full path, or its own as `<mod>:<path>`.
                let found = atlas.sprites.get(name.as_str()).or_else(|| {
                    (!name.contains(':')).then(|| atlas.sprites.get(&format!("gui/sprites/{name}"))).flatten()
                });
                let Some(uv) = found.copied() else {
                    continue;
                };
                let tint = hud_vector::argb(*tint);
                Pen::new(batch, white).image(uv, (uv.w, uv.h), cx + r.x, cy + r.y, r.w, r.h, tint, *radius);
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
                // On the screen's pixel grid, so each font pixel is the same whole number of screen pixels.
                let snap = |v: f32| (v * batch.scale).round() / batch.scale;
                let (x, y) = (snap(x), snap(cy + at.y));
                if !(x.is_finite() && y.is_finite()) {
                    continue;
                }
                let start = batch.vertices.len();
                batch.text(atlas, text, x, y, argb(style.color), style.shadow);
                if (s - 1.0).abs() > 1e-4 {
                    batch.scale_since(start, x, y, s, s);
                }
            }
        }
    }
}

/// The sector edges two filled sectors of one list share (one's inner radius the other's outer about the same
/// centre, or one's start bearing the other's end): drawn reaching a ramp past the edge, so the two close up with no
/// seam of what is under them.
#[derive(Default)]
struct SharedEdges {
    /// Inner radii, outer radii, start bearings, end bearings.
    sets: [HashSet<(i32, i32, i32)>; 4],
}
impl SharedEdges {
    fn key(c: &Point, v: f32) -> (i32, i32, i32) {
        let q = |v: f32| (v * 16.0).round().clamp(-1.0e9, 1.0e9) as i32;
        (q(c.x), q(c.y), q(v))
    }
    fn bearing(c: &Point, a: f32) -> (i32, i32, i32) {
        let turn = (a.rem_euclid(TAU) / TAU * 4096.0).round() as i32 % 4096;
        (Self::key(c, 0.0).0, Self::key(c, 0.0).1, turn)
    }
    fn whole(s: &Sector) -> bool {
        s.end - s.start >= TAU - 1.0e-5
    }
    fn keys(s: &Sector) -> [Option<(i32, i32, i32)>; 4] {
        let r = |v: f32| (v > 0.0 && v.is_finite()).then(|| Self::key(&s.center, v));
        let b = |a: f32| (!Self::whole(s) && a.is_finite()).then(|| Self::bearing(&s.center, a));
        [r(s.inner), r(s.outer), b(s.start), b(s.end)]
    }
    fn find(shapes: &[Shape]) -> Self {
        let mut out = Self::default();
        // Most lists have at most one sector, and nothing to share.
        if shapes.iter().filter(|s| matches!(s, Shape::Sector(_))).nth(1).is_none() {
            return out;
        }
        for shape in shapes {
            if let Shape::Sector((s, ci, co, _)) = shape
                && (*ci != 0 || *co != 0)
            {
                for (set, key) in out.sets.iter_mut().zip(Self::keys(s)) {
                    set.extend(key);
                }
            }
        }
        out
    }
    /// Which of the sector's edges (inner, outer, start, end) another meets: its inner radius another's outer, and
    /// so on.
    fn edges(&self, s: &Sector) -> [bool; 4] {
        let k = Self::keys(s);
        let meets = |i: usize, other: usize| k[i].is_some_and(|key| self.sets[other].contains(&key));
        [meets(0, 1), meets(1, 0), meets(2, 3), meets(3, 2)]
    }
}
