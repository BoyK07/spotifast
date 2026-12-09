//! Blurred glyphs, made once and kept on a texture of their own.
//!
//! A blur of text used to be several faint copies of it drawn over each
//! other, so every blurred row cost the graphics card five to nine times its
//! text. Here each glyph is blurred once on the processor (three box blurs,
//! which come close to a Gaussian), shrunk where the blur leaves no detail,
//! and put on a shared texture; blurred text is then one quad per glyph,
//! like sharp text.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use egui::{Color32, ColorImage, Context, Id, Rect, TextureHandle, TextureOptions, pos2, vec2};

use super::glyphs::Quad;

/// The texture the blurred glyphs share.
const SIDE: [usize; 2] = [2048, 1024];
/// Texels around every glyph on the texture, so sampling never bleeds into
/// a neighbour.
const BORDER: usize = 1;
/// Texels of blurring done in one pass at most; text needing more is drawn
/// the old way for that pass and blurred over the next ones.
const BUDGET: usize = 600_000;
/// Seconds a full texture lives on after a new one replaced it, for
/// drawings that are put back without being run again.
const RETIRE: f64 = 2.0;
/// Seconds without blurring after which the glyphs are no longer trusted:
/// egui may have started its font texture over and filled it again meanwhile,
/// which moves glyphs without lowering the fill this looks at.
const UNWATCHED: f64 = 2.0;
/// The finest step between two blurs, in pixels of the radius.
const STEP: f32 = 0.5;

/// One glyph of the font texture blurred by one radius.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Key {
    /// The glyph's rectangle on the font texture, in texels.
    glyph: [u16; 4],
    /// The radius in steps of [`STEP`] pixels.
    steps: u16,
}

#[derive(Clone, Copy, Debug)]
struct Entry {
    /// Where the blurred glyph is on the shared texture, in texels.
    at: [usize; 2],
    size: [usize; 2],
    /// How far the blur reaches past the glyph on each side, in font
    /// texels: left, top, right, bottom.
    reach: [f32; 4],
}

/// A copy of the font texture, taken when glyphs were missing from the last.
struct Source {
    image: ColorImage,
    /// The pass it was taken in: at most one copy is taken a pass.
    pass: u64,
}

#[derive(Default)]
pub struct BlurAtlas {
    texture: Option<TextureHandle>,
    retired: Vec<(TextureHandle, f64)>,
    entries: HashMap<Key, Entry>,
    /// Where the next glyph goes: the shelf's left end, its top and height.
    cursor: [usize; 2],
    shelf: usize,
    source: Option<Source>,
    /// The font texture's fill when the entries were made; a lower one
    /// means egui started that texture over, which moves every glyph.
    fill: f32,
    /// The pass the budget was last spent in, and what is left of it.
    pass: u64,
    budget: usize,
    /// Counts the times the texture was started over.
    generation: u64,
    /// Glyphs whose blur costs more than a pass may spend; their text is
    /// drawn the old way.
    too_dear: std::collections::HashSet<Key>,
    /// When text was last blurred, on the app clock.
    seen: f64,
}

/// The blur atlas of `ctx`.
pub fn of(ctx: &Context) -> Arc<Mutex<BlurAtlas>> {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_default::<Arc<Mutex<BlurAtlas>>>(Id::unique("plugin-blur-atlas"))
            .clone()
    })
}

impl BlurAtlas {
    /// `quads` (glyphs on the font texture, texture coordinates in texels)
    /// blurred by `radius` points: the quads grown by the blur's reach and
    /// moved onto the blurred glyphs' texture, which is returned with them.
    /// `None` when they cannot be made in this pass; the caller then draws
    /// the blur another way.
    pub fn blurred(
        &mut self,
        ctx: &Context,
        quads: &[Quad],
        radius: f32,
    ) -> Option<(egui::TextureId, Vec<Quad>)> {
        let now = ctx.input(|input| input.time);
        self.retired.retain(|(_, until)| *until > now);
        let pass = ctx.cumulative_pass_nr();
        if pass != self.pass {
            self.pass = pass;
            self.budget = BUDGET;
        }
        let fill = ctx.fonts(|fonts| fonts.font_atlas_fill_ratio());
        if fill < self.fill || now - self.seen > UNWATCHED {
            self.start_over(now);
            self.source = None;
        }
        self.fill = fill;
        self.seen = now;
        let generation = self.generation;
        let mut out = Vec::with_capacity(quads.len());
        for quad in quads {
            let width = quad.uv.width();
            if width <= 0.0 || quad.pos.width() <= 0.0 {
                continue;
            }
            // Font texels per point, which is the scale the glyph was made at.
            let texels = width / quad.pos.width();
            let steps = (radius * texels / STEP)
                .round()
                .clamp(1.0, f32::from(u16::MAX));
            let key = Key {
                glyph: [
                    quad.uv.min.x as u16,
                    quad.uv.min.y as u16,
                    quad.uv.max.x as u16,
                    quad.uv.max.y as u16,
                ],
                steps: steps as u16,
            };
            if self.too_dear.contains(&key) {
                return None;
            }
            let entry = match self.entries.get(&key) {
                Some(entry) => *entry,
                None => self.make(ctx, key, now)?,
            };
            if entry.size == [0, 0] {
                continue;
            }
            let reach = entry.reach.map(|texel| texel / texels);
            let pos = Rect::from_min_max(
                quad.pos.min - vec2(reach[0], reach[1]),
                quad.pos.max + vec2(reach[2], reach[3]),
            );
            let uv = Rect::from_min_size(
                pos2(
                    entry.at[0] as f32 / SIDE[0] as f32,
                    entry.at[1] as f32 / SIDE[1] as f32,
                ),
                vec2(
                    entry.size[0] as f32 / SIDE[0] as f32,
                    entry.size[1] as f32 / SIDE[1] as f32,
                ),
            );
            out.push(Quad { pos, uv });
        }
        if self.generation != generation {
            // The quads made before the texture started over point into the old one.
            return None;
        }
        let texture = self.texture.as_ref()?.id();
        Some((texture, out))
    }

    /// Blurs the glyph `key` names onto the shared texture.
    fn make(&mut self, ctx: &Context, key: Key, now: f64) -> Option<Entry> {
        let [x0, y0, x1, y1] = key.glyph.map(usize::from);
        let radius = f32::from(key.steps) * STEP;
        let blur = Blur::new(radius, [x1.saturating_sub(x0), y1.saturating_sub(y0)]);
        if blur.cost() > BUDGET {
            self.too_dear.insert(key);
            return None;
        }
        if blur.cost() > self.budget {
            return None;
        }
        // A glyph new since the copy was taken is clear in it; one copy is
        // taken a pass, so such a glyph waits for the next pass.
        let missing = self
            .source
            .as_ref()
            .is_none_or(|source| !covers(&source.image, key.glyph));
        if missing {
            if self
                .source
                .as_ref()
                .is_some_and(|source| source.pass == self.pass)
            {
                return None;
            }
            let image = ctx.fonts(|fonts| fonts.image());
            self.source = Some(Source {
                image,
                pass: self.pass,
            });
        }
        let source = self.source.as_ref()?;
        if !covers(&source.image, key.glyph) {
            if y1 > source.image.resolution()[1] || x1 > source.image.resolution()[0] {
                return None;
            }
            // Clear in a copy taken just now: the glyph shows nothing.
            let nothing = Entry {
                at: [0, 0],
                size: [0, 0],
                reach: [0.0; 4],
            };
            self.entries.insert(key, nothing);
            return Some(nothing);
        }
        self.budget -= blur.cost();
        let image = blur.run(&source.image, [x0, y0]);
        let size = image.resolution();
        let at = match self.place(size) {
            Some(at) => at,
            None => {
                self.start_over(now);
                self.place(size)?
            }
        };
        let texture = self.texture.get_or_insert_with(|| {
            ctx.load_texture(
                "plugin-blurred-glyphs",
                ColorImage::filled(SIDE, Color32::TRANSPARENT),
                TextureOptions::LINEAR,
            )
        });
        texture.set_partial(at, image, TextureOptions::LINEAR);
        let entry = Entry {
            at: [at[0] + BORDER, at[1] + BORDER],
            size: [size[0] - 2 * BORDER, size[1] - 2 * BORDER],
            reach: blur.reach(),
        };
        self.entries.insert(key, entry);
        Some(entry)
    }

    /// A free spot for an image of `size` texels on the shared texture.
    fn place(&mut self, size: [usize; 2]) -> Option<[usize; 2]> {
        if size[0] > SIDE[0] || size[1] > SIDE[1] {
            return None;
        }
        if self.cursor[0] + size[0] > SIDE[0] {
            self.cursor = [0, self.cursor[1] + self.shelf];
            self.shelf = 0;
        }
        if self.cursor[1] + size[1] > SIDE[1] {
            return None;
        }
        let at = self.cursor;
        self.cursor[0] += size[0];
        self.shelf = self.shelf.max(size[1]);
        Some(at)
    }

    /// Forgets every glyph and moves on to a fresh texture, keeping the old
    /// one a little while for drawings still showing it.
    fn start_over(&mut self, now: f64) {
        if let Some(texture) = self.texture.take() {
            self.retired.push((texture, now + RETIRE));
        }
        self.entries.clear();
        self.cursor = [0, 0];
        self.shelf = 0;
        self.generation += 1;
    }
}

/// Whether `glyph` (left, top, right, bottom texels) lies on `font` and
/// shows anything there.
fn covers(font: &ColorImage, glyph: [u16; 4]) -> bool {
    let [x0, y0, x1, y1] = glyph.map(usize::from);
    if x1 > font.resolution()[0] || y1 > font.resolution()[1] {
        return false;
    }
    (y0..y1).any(|y| {
        font.pixels()[y * font.resolution()[0] + x0..y * font.resolution()[0] + x1]
            .iter()
            .any(|pixel| pixel.a() > 0)
    })
}

/// How one glyph of `size` texels is blurred by `radius` pixels: three box
/// blurs of a Gaussian with half the radius as its deviation, then shrunk by
/// `shrink` when the blur leaves nothing that fine.
struct Blur {
    size: [usize; 2],
    pad: usize,
    boxes: [usize; 3],
    shrink: usize,
    /// The blurred image, before shrinking: the glyph, `pad` on every side
    /// and up to `shrink - 1` more on the right and bottom.
    full: [usize; 2],
}

impl Blur {
    fn new(radius: f32, size: [usize; 2]) -> Self {
        let deviation = radius / 2.0;
        let pad = (deviation * 3.0).ceil() as usize + 1;
        let shrink = (deviation / 1.5).floor().clamp(1.0, 3.0) as usize;
        let full = size.map(|side| (side + 2 * pad).div_ceil(shrink) * shrink);
        Self {
            size,
            pad,
            boxes: boxes(deviation),
            shrink,
            full,
        }
    }

    /// Texels touched, as a measure of the time it takes.
    fn cost(&self) -> usize {
        self.full[0] * self.full[1] * 6
    }

    /// How far the blurred image reaches past the glyph, in its texels:
    /// left, top, right, bottom.
    fn reach(&self) -> [f32; 4] {
        let pad = self.pad as f32;
        [
            pad,
            pad,
            (self.full[0] - self.size[0] - self.pad) as f32,
            (self.full[1] - self.size[1] - self.pad) as f32,
        ]
    }

    /// The glyph at `at` on `font` blurred, shrunk and framed by [`BORDER`]
    /// clear texels, as white of the blur's coverage.
    fn run(&self, font: &ColorImage, at: [usize; 2]) -> ColorImage {
        let [width, height] = self.full;
        let mut alpha = vec![0.0_f32; width * height];
        for y in 0..self.size[1] {
            for x in 0..self.size[0] {
                let (fx, fy) = (at[0] + x, at[1] + y);
                if fx < font.resolution()[0] && fy < font.resolution()[1] {
                    alpha[(y + self.pad) * width + x + self.pad] =
                        f32::from(font.pixels()[fy * font.resolution()[0] + fx].a());
                }
            }
        }
        let mut scratch = vec![0.0_f32; width.max(height)];
        for size in self.boxes {
            let reach = size / 2;
            for row in alpha.chunks_mut(width) {
                box_line(row, 1, width, reach, &mut scratch);
            }
            for column in 0..width {
                box_line(&mut alpha[column..], width, height, reach, &mut scratch);
            }
        }
        let shrink = self.shrink;
        let (small_width, small_height) = (width / shrink, height / shrink);
        let framed = [small_width + 2 * BORDER, small_height + 2 * BORDER];
        let mut image = ColorImage::filled(framed, Color32::TRANSPARENT);
        let area = (shrink * shrink) as f32;
        for y in 0..small_height {
            for x in 0..small_width {
                let mut total = 0.0;
                for dy in 0..shrink {
                    let start = (y * shrink + dy) * width + x * shrink;
                    total += alpha[start..start + shrink].iter().sum::<f32>();
                }
                let value = (total / area).round().clamp(0.0, 255.0) as u8;
                image.pixels_mut()[(y + BORDER) * framed[0] + x + BORDER] =
                    Color32::from_rgba_premultiplied(value, value, value, value);
            }
        }
        image
    }
}

/// The widths of three box blurs that together come close to a Gaussian of
/// `deviation`, each odd so it stays centred.
fn boxes(deviation: f32) -> [usize; 3] {
    let ideal = (12.0 * deviation * deviation / 3.0 + 1.0).sqrt();
    let mut lower = ideal.floor() as i32;
    if lower % 2 == 0 {
        lower -= 1;
    }
    let lower = lower.max(1);
    let upper = lower + 2;
    let (l, d) = (lower as f32, deviation);
    let wanted = ((12.0 * d * d - 3.0 * l * l - 12.0 * l - 9.0) / (-4.0 * l - 4.0)).round() as i32;
    let mut out = [0; 3];
    for (index, size) in out.iter_mut().enumerate() {
        *size = if (index as i32) < wanted {
            lower
        } else {
            upper
        } as usize;
    }
    out
}

/// One box blur of `reach` texels either way along `count` values of
/// `values` that lie `stride` apart; the edges count as clear.
fn box_line(values: &mut [f32], stride: usize, count: usize, reach: usize, scratch: &mut [f32]) {
    if reach == 0 {
        return;
    }
    let line = &mut scratch[..count];
    for (index, value) in line.iter_mut().enumerate() {
        *value = values[index * stride];
    }
    let width = (2 * reach + 1) as f32;
    let mut sum: f32 = line.iter().take(reach + 1).sum();
    for index in 0..count {
        values[index * stride] = sum / width;
        if index + reach + 1 < count {
            sum += line[index + reach + 1];
        }
        if index >= reach {
            sum -= line[index - reach];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::Pos2;

    fn middle(a: Pos2, b: Pos2) -> Pos2 {
        pos2((a.x + b.x) / 2.0, (a.y + b.y) / 2.0)
    }

    #[test]
    fn three_boxes_add_up_to_the_spread_of_the_gaussian() {
        for deviation in [0.75_f32, 1.5, 3.4, 6.0] {
            let boxes = boxes(deviation);
            assert!(boxes.iter().all(|size| size % 2 == 1));
            let variance: f32 = boxes
                .iter()
                .map(|&size| ((size * size) as f32 - 1.0) / 12.0)
                .sum();
            assert!(
                (variance.sqrt() - deviation).abs() < 0.6,
                "{deviation}: {boxes:?} spread {}",
                variance.sqrt()
            );
        }
    }

    #[test]
    fn a_box_blur_keeps_what_it_spreads() {
        let mut values = vec![0.0_f32; 21];
        values[10] = 210.0;
        let mut scratch = vec![0.0; 21];
        box_line(&mut values, 1, 21, 3, &mut scratch);
        let total: f32 = values.iter().sum();
        assert!((total - 210.0).abs() < 1e-3);
        assert!((values[10] - 30.0).abs() < 1e-3);
        assert_eq!(values[6], 0.0);
        assert!((values[7] - 30.0).abs() < 1e-3);
    }

    fn font_with_square() -> ColorImage {
        let mut font = ColorImage::filled([64, 64], Color32::TRANSPARENT);
        for y in 20..30 {
            for x in 20..30 {
                font.pixels_mut()[y * 64 + x] = Color32::WHITE;
            }
        }
        font
    }

    #[test]
    fn a_blurred_glyph_keeps_its_coverage_and_reaches_past_its_edges() {
        let font = font_with_square();
        for radius in [1.0_f32, 4.0, 9.0] {
            let blur = Blur::new(radius, [10, 10]);
            let image = blur.run(&font, [20, 20]);
            let area = (blur.shrink * blur.shrink) as f32;
            let coverage: f32 = image
                .pixels()
                .iter()
                .map(|pixel| f32::from(pixel.a()) * area)
                .sum();
            assert!(
                (coverage / (100.0 * 255.0) - 1.0).abs() < 0.08,
                "radius {radius}: coverage {coverage}"
            );
            let reach = blur.reach();
            assert!(reach.iter().all(|&texels| texels >= radius * 1.5));
            let side = (10.0 + reach[0] + reach[2]) / blur.shrink as f32;
            assert!((side - (image.resolution()[0] - 2 * BORDER) as f32).abs() < 1e-3);
            let edge = image.pixels()[image.resolution()[0] * (image.resolution()[1] / 2) + BORDER];
            assert!(edge.a() < 8, "radius {radius}: the edge is nearly clear");
        }
    }

    /// Blurs `text` at 40 points by 4 in a pass of `ctx` and answers how
    /// many of its glyphs came out with something to show.
    fn blur_in_pass(ctx: &Context, text: &str) -> (usize, usize) {
        let mut counts = (0, 0);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                text.to_owned(),
                egui::FontId::proportional(40.0),
                Color32::WHITE,
            );
            let quads = super::super::glyphs::texel_quads(&galley, pos2(0.0, 0.0));
            let atlas = of(ui.ctx());
            let mut atlas = atlas
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some((_, out)) = atlas.blurred(ui.ctx(), &quads, 4.0) {
                counts = (quads.len(), out.len());
            }
        });
        output.textures_delta.clear();
        counts
    }

    #[test]
    fn glyphs_new_since_the_last_copy_of_the_font_texture_are_not_blurred_empty() {
        let ctx = Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let (hello, shown) = blur_in_pass(&ctx, "hello");
        assert!(hello > 0 && shown == hello);
        let (quiz, shown) = blur_in_pass(&ctx, "quiz");
        assert!(quiz > 0);
        assert_eq!(shown, quiz, "every new glyph is blurred from a fresh copy");
    }

    #[test]
    fn glyphs_are_placed_side_by_side_then_on_a_new_shelf_and_never_outside() {
        let mut atlas = BlurAtlas::default();
        assert_eq!(atlas.place([1000, 40]), Some([0, 0]));
        assert_eq!(atlas.place([1000, 60]), Some([1000, 0]));
        assert_eq!(atlas.place([100, 10]), Some([0, 60]));
        assert_eq!(atlas.place([4000, 10]), None);
        let mut full = BlurAtlas {
            cursor: [0, SIDE[1] - 5],
            ..BlurAtlas::default()
        };
        assert_eq!(full.place([10, 10]), None);
    }

    #[test]
    fn blurred_text_is_one_quad_per_glyph_on_its_own_texture() {
        let ctx = Context::default();
        // The fonts are ready from the second pass on.
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let mut blurred = None;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let galley = ui.painter().layout_no_wrap(
                "Blur".to_owned(),
                egui::FontId::proportional(40.0),
                Color32::WHITE,
            );
            let at = pos2(100.0, 100.0);
            let quads = super::super::glyphs::texel_quads(&galley, at);
            let atlas = of(ui.ctx());
            let mut atlas = atlas
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            blurred = atlas
                .blurred(ui.ctx(), &quads, 4.0)
                .map(|(texture, out)| (texture, out, quads.clone()));
            let made = atlas.entries.len();
            let again = atlas.blurred(ui.ctx(), &quads, 4.0);
            assert_eq!(
                again.map(|(_, out)| out),
                blurred.as_ref().map(|(_, out, _)| out.clone())
            );
            assert!(made > 0, "{} glyphs made nothing", quads.len());
            assert_eq!(atlas.entries.len(), made, "each glyph is blurred once");
        });
        output.textures_delta.clear();
        let (texture, out, sharp) = blurred.expect("blurred");
        assert_ne!(texture, egui::TextureId::default());
        assert_eq!(out.len(), sharp.len());
        for (soft, sharp) in out.iter().zip(&sharp) {
            assert!(soft.pos.contains_rect(sharp.pos));
            let shift = middle(soft.pos.min, soft.pos.max) - middle(sharp.pos.min, sharp.pos.max);
            assert!(shift.length() < 2.0, "the blur stays centred on the glyph");
            assert!(soft.uv.max.x <= 1.0 && soft.uv.max.y <= 1.0);
        }
    }
}
