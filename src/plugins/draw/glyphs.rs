//! Text as a mesh a plugin can shape: a colour sweep across it, a soft blur
//! or glow, a scale about a point and a fade towards the edges of a region.
//!
//! egui paints a piece of text in one flat colour. This takes the glyph
//! quads egui laid out and gives every corner its own colour, cutting a quad
//! in two where a colour change starts or ends inside it, so a sweep is as
//! sharp or as soft as asked whatever the size of the letters.

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, Galley, Pos2, Rect, Vec2, pos2, vec2};

/// The fewest and the most copies of the text one blur or glow is made of.
/// Every copy is drawn over the others, so their number is what a blur
/// costs the graphics card; letters are wide enough for this few to blend.
const MIN_TAPS: usize = 5;
const MAX_TAPS: usize = 9;
/// The golden angle, which spreads the copies evenly over a disc.
const GOLDEN_ANGLE: f32 = 2.399_963_1;

/// A second colour on one side of the text. Before `from` the text has
/// `color`, after `to` its own colour, with an even change in between. Both
/// are distances from the text's left edge, or from its top when `vertical`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Sweep {
    pub from: f32,
    pub to: f32,
    pub color: Color32,
    pub vertical: bool,
}

/// Text fades out towards the top and bottom of a region: invisible above
/// `clear_above` and below `clear_below`, untouched between `solid_from` and
/// `solid_to`. All four are heights on the screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub clear_above: f32,
    pub solid_from: f32,
    pub solid_to: f32,
    pub clear_below: f32,
}

impl Fade {
    fn at(&self, y: f32) -> f32 {
        if y < self.solid_from {
            ramp(y, self.clear_above, self.solid_from)
        } else if y > self.solid_to {
            1.0 - ramp(y, self.solid_to, self.clear_below)
        } else {
            1.0
        }
    }
}

/// How far `value` is from `low` to `high`, as 0 to 1.
fn ramp(value: f32, low: f32, high: f32) -> f32 {
    if high <= low {
        return if value >= high { 1.0 } else { 0.0 };
    }
    ((value - low) / (high - low)).clamp(0.0, 1.0)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub color: Color32,
    pub sweep: Option<Sweep>,
    pub fade: Option<Fade>,
    /// Size about `pivot`; 1 leaves the text as laid out.
    pub scale: f32,
    pub pivot: Pos2,
}

/// One glyph: where it goes and where on a texture it comes from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub pos: Rect,
    pub uv: Rect,
}

/// The glyph quads of `galley` placed at `at`, with texture coordinates as
/// fractions of a font texture of `texture` texels.
fn quads(galley: &Galley, at: Pos2, texture: [usize; 2]) -> Vec<Quad> {
    let texel = vec2(
        1.0 / texture[0].max(1) as f32,
        1.0 / texture[1].max(1) as f32,
    );
    let mut quads = texel_quads(galley, at);
    for quad in &mut quads {
        quad.uv = Rect::from_min_max(
            (quad.uv.min.to_vec2() * texel).to_pos2(),
            (quad.uv.max.to_vec2() * texel).to_pos2(),
        );
    }
    quads
}

/// The glyph quads of `galley` placed at `at`, with texture coordinates in
/// texels of the font texture.
pub fn texel_quads(galley: &Galley, at: Pos2) -> Vec<Quad> {
    let mut quads = Vec::new();
    for row in &galley.rows {
        let origin = at + row.pos.to_vec2();
        let visuals = &row.visuals;
        let Some(glyphs) = visuals
            .mesh
            .vertices
            .get(visuals.glyph_vertex_range.clone())
        else {
            continue;
        };
        for corners in glyphs.as_chunks::<4>().0 {
            let (first, last) = (corners[0], corners[3]);
            quads.push(Quad {
                pos: Rect::from_min_max(origin + first.pos.to_vec2(), origin + last.pos.to_vec2()),
                uv: Rect::from_min_max(first.uv, last.uv),
            });
        }
    }
    quads
}

/// Cuts every quad that `at` runs through in two: along a horizontal line
/// when `across` is false, along a vertical one otherwise.
fn cut(quads: &mut Vec<Quad>, across: bool, at: f32) {
    let whole = quads.len();
    for index in 0..whole {
        let quad = quads[index];
        let (low, high) = if across {
            (quad.pos.left(), quad.pos.right())
        } else {
            (quad.pos.top(), quad.pos.bottom())
        };
        if at <= low + 0.01 || at >= high - 0.01 {
            continue;
        }
        let t = (at - low) / (high - low);
        let (mut near, mut far) = (quad, quad);
        if across {
            let uv = quad.uv.left() + quad.uv.width() * t;
            near.pos.max.x = at;
            near.uv.max.x = uv;
            far.pos.min.x = at;
            far.uv.min.x = uv;
        } else {
            let uv = quad.uv.top() + quad.uv.height() * t;
            near.pos.max.y = at;
            near.uv.max.y = uv;
            far.pos.min.y = at;
            far.uv.min.y = uv;
        }
        quads[index] = near;
        quads.push(far);
    }
}

fn blend(from: Color32, to: Color32, t: f32) -> Color32 {
    let (from, to) = (from.to_array(), to.to_array());
    let part = |at: usize| {
        (f32::from(from[at]) + (f32::from(to[at]) - f32::from(from[at])) * t).round() as u8
    };
    Color32::from_rgba_premultiplied(part(0), part(1), part(2), part(3))
}

/// The text of `galley` at `at` as a mesh on the font texture, coloured and
/// shaped by `look`.
pub fn mesh(galley: &Galley, at: Pos2, texture: [usize; 2], look: &Look) -> Mesh {
    shaped(quads(galley, at, texture), at, look)
}

/// `quads` (text laid out at `at`) as a mesh, coloured and shaped by `look`.
/// The mesh is on the font texture; a caller with quads on another texture
/// sets the mesh's texture.
pub fn shaped(mut quads: Vec<Quad>, at: Pos2, look: &Look) -> Mesh {
    if let Some(sweep) = look.sweep {
        let start = if sweep.vertical { at.y } else { at.x };
        cut(&mut quads, !sweep.vertical, start + sweep.from);
        cut(&mut quads, !sweep.vertical, start + sweep.to);
    }
    let scaled = |pos: Pos2| look.pivot + (pos - look.pivot) * look.scale;
    if let Some(fade) = look.fade {
        // The fade is judged where the text ends up, so its turning points
        // are brought back to where the text was laid out.
        let unscaled = |y: f32| {
            if look.scale > 0.0 {
                look.pivot.y + (y - look.pivot.y) / look.scale
            } else {
                y
            }
        };
        for knot in [
            fade.clear_above,
            fade.solid_from,
            fade.solid_to,
            fade.clear_below,
        ] {
            cut(&mut quads, false, unscaled(knot));
        }
    }
    let color_at = |pos: Pos2| {
        let mut color = look.color;
        if let Some(sweep) = look.sweep {
            let along = if sweep.vertical {
                pos.y - at.y
            } else {
                pos.x - at.x
            };
            color = blend(sweep.color, look.color, ramp(along, sweep.from, sweep.to));
        }
        match look.fade {
            Some(fade) => color.gamma_multiply(fade.at(scaled(pos).y)),
            None => color,
        }
    };
    let mut mesh = Mesh::default();
    mesh.vertices.reserve(quads.len() * 4);
    mesh.indices.reserve(quads.len() * 6);
    for quad in quads {
        let first = mesh.vertices.len() as u32;
        mesh.indices
            .extend([0, 1, 2, 2, 1, 3].map(|corner| first + corner));
        let corners = [
            (quad.pos.left_top(), quad.uv.left_top()),
            (quad.pos.right_top(), quad.uv.right_top()),
            (quad.pos.left_bottom(), quad.uv.left_bottom()),
            (quad.pos.right_bottom(), quad.uv.right_bottom()),
        ];
        mesh.vertices.extend(corners.map(|(pos, uv)| Vertex {
            pos: scaled(pos),
            uv,
            color: color_at(pos),
        }));
    }
    mesh
}

/// Where the copies of a blur of `radius` go and how much each one counts.
/// `radius` is the radius of a CSS text shadow: twice the deviation of the
/// Gaussian it stands for. The weights add up to 1.
fn taps(radius: f32) -> Vec<(Vec2, f32)> {
    if radius < 0.3 {
        return vec![(Vec2::ZERO, 1.0)];
    }
    let count = ((4.0 + radius).round() as usize).clamp(MIN_TAPS, MAX_TAPS);
    let deviation = radius / 2.0;
    let mut taps: Vec<(Vec2, f32)> = (0..count)
        .map(|index| {
            let distance = radius * ((index as f32 + 0.5) / count as f32).sqrt();
            let angle = index as f32 * GOLDEN_ANGLE;
            let weight = (-distance * distance / (2.0 * deviation * deviation)).exp();
            (vec2(angle.cos(), angle.sin()) * distance, weight)
        })
        .collect();
    let total: f32 = taps.iter().map(|(_, weight)| weight).sum();
    for (_, weight) in &mut taps {
        *weight /= total;
    }
    taps
}

/// `text` blurred by `radius`: copies of it around where it was, each as
/// faint as its share. `tint` replaces the text's colours when given (a
/// glow); otherwise every copy keeps the colours of the text.
pub fn soften(text: &Mesh, radius: f32, tint: Option<Color32>) -> Mesh {
    let taps = taps(radius);
    let mut soft = Mesh::default();
    soft.vertices.reserve(text.vertices.len() * taps.len());
    soft.indices.reserve(text.indices.len() * taps.len());
    for (offset, weight) in taps {
        let first = soft.vertices.len() as u32;
        soft.indices
            .extend(text.indices.iter().map(|index| first + index));
        soft.vertices.extend(text.vertices.iter().map(|vertex| {
            let color = match tint {
                // The glow follows how visible the text is at that corner.
                Some(tint) => tint.gamma_multiply(f32::from(vertex.color.a()) / 255.0),
                None => vertex.color,
            };
            Vertex {
                pos: vertex.pos + offset,
                uv: vertex.uv,
                color: color.gamma_multiply(weight),
            }
        }));
    }
    soft
}

/// The corner of a text block of `size` drawn at `at` that `origin` names,
/// as fractions of the block (0.5, 0.5 is its middle).
pub fn pivot(at: Pos2, size: Vec2, origin: Vec2) -> Pos2 {
    pos2(at.x + size.x * origin.x, at.y + size.y * origin.y)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(left: f32, right: f32) -> Quad {
        Quad {
            pos: Rect::from_min_max(pos2(left, 0.0), pos2(right, 10.0)),
            uv: Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
        }
    }

    #[test]
    fn a_cut_through_a_glyph_makes_two_that_share_the_texture_where_they_meet() {
        let mut quads = vec![quad(0.0, 10.0), quad(20.0, 30.0)];
        cut(&mut quads, true, 2.5);
        assert_eq!(quads.len(), 3);
        assert_eq!(quads[0].pos.right(), 2.5);
        assert_eq!(quads[0].uv.right(), 0.25);
        assert_eq!(quads[2].pos.left(), 2.5);
        assert_eq!(quads[2].uv.left(), 0.25);
        assert_eq!(quads[2].uv.right(), 1.0);
        assert_eq!(
            quads[1].pos.left(),
            20.0,
            "a glyph the cut misses is left alone"
        );
    }

    #[test]
    fn a_cut_on_a_glyphs_edge_cuts_nothing() {
        let mut quads = vec![quad(0.0, 10.0)];
        cut(&mut quads, true, 0.0);
        cut(&mut quads, true, 10.0);
        assert_eq!(quads.len(), 1);
    }

    #[test]
    fn blur_copies_weigh_one_in_all_and_a_tiny_blur_is_the_text_itself() {
        for radius in [0.5, 1.25, 3.75, 6.83, 40.0] {
            let taps = taps(radius);
            let total: f32 = taps.iter().map(|(_, weight)| weight).sum();
            assert!((total - 1.0).abs() < 1e-4, "radius {radius}: {total}");
            assert!(taps.len() <= MAX_TAPS);
            assert!(
                taps.iter().all(|(offset, _)| offset.length() <= radius),
                "copies stay within the radius"
            );
        }
        assert_eq!(taps(0.1), vec![(Vec2::ZERO, 1.0)]);
    }

    #[test]
    fn a_fade_is_clear_outside_solid_inside_and_even_in_between() {
        let fade = Fade {
            clear_above: 16.0,
            solid_from: 64.0,
            solid_to: 200.0,
            clear_below: 248.0,
        };
        assert_eq!(fade.at(0.0), 0.0);
        assert_eq!(fade.at(16.0), 0.0);
        assert_eq!(fade.at(40.0), 0.5);
        assert_eq!(fade.at(64.0), 1.0);
        assert_eq!(fade.at(130.0), 1.0);
        assert_eq!(fade.at(224.0), 0.5);
        assert_eq!(fade.at(300.0), 0.0);
    }

    #[test]
    fn a_sweep_blends_from_its_colour_to_the_texts_own() {
        let white = Color32::WHITE;
        let clear = Color32::TRANSPARENT;
        assert_eq!(blend(white, clear, 0.0), white);
        assert_eq!(blend(white, clear, 1.0), clear);
        assert_eq!(blend(white, clear, 0.5).a(), 128);
    }
}
