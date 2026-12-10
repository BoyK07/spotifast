//! The cover of what plays as a soft, slowly drifting wash of its colours,
//! for a plugin to paint behind its content.
//!
//! The cover is shrunk, blurred and saturated once per song into a small
//! texture. Every frame that texture is stretched over the region on a grid
//! whose texture coordinates are pushed around by slow noise, so the colours
//! flow without a full-screen effect per pixel: the graphics card only fills
//! the region once.

use std::sync::mpsc::{Receiver, TryRecvError};
use std::time::{Duration, Instant};

use egui::epaint::{Mesh, Vertex};
use egui::{Color32, ColorImage, Rect, TextureHandle, TextureOptions, Ui, Vec2, vec2};

use crate::images::ArtLoader;

/// The wash is made from the cover at this many pixels a side.
const SIDE: usize = 128;
const BLUR_PASSES: usize = 8;
/// Cells of the grid the wash is drawn on.
const COLUMNS: usize = 32;
const ROWS: usize = 18;
/// Seconds a new cover takes to replace the one before it.
const CROSSFADE: f64 = 0.8;
/// The drift clock is kept within this many seconds either way, where the
/// noise still has the precision to move smoothly.
const MAX_CLOCK: f64 = 1.0e6;
const RETRY: Duration = Duration::from_secs(3);
const MAX_COVER_BYTES: usize = 32 * 1024 * 1024;
/// How much more colourful than the cover the wash is: one boost by weighted
/// grey and one by the luminance a display uses.
const BOOST: f32 = 1.5;
const DISPLAY_BOOST: f32 = 2.5;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Options {
    /// Seconds on the clock the drift follows; a clock that stands still
    /// gives a wash that stands still.
    pub time: f64,
    /// How far the colours wander, 0 for none.
    pub warp: f32,
    pub brightness: f32,
    /// How much darker the corners are than the middle.
    pub vignette: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            time: 0.0,
            warp: 1.0,
            brightness: 0.65,
            vignette: 0.3,
        }
    }
}

#[derive(Default)]
pub struct Wash {
    uri: Option<String>,
    requested: bool,
    retry_at: Option<Instant>,
    pending: Option<Receiver<Result<Option<ColorImage>, String>>>,
    texture: Option<TextureHandle>,
    /// The wash of the cover before this one, shown under the new one while
    /// that fades in from `arrived` on the app clock.
    previous: Option<TextureHandle>,
    arrived: f64,
    /// Whether the newest wash is still fading in.
    fading: bool,
    /// The texture coordinates of the grid for one drift and warp, which a
    /// wash held still asks for again and again.
    flow: Option<Flow>,
}

struct Flow {
    time: u64,
    warp: u32,
    uvs: Vec<Vec2>,
}

impl Wash {
    /// Forgets everything that belongs to the egui context the wash was
    /// painted in. A new window brings a new context whose texture ids are
    /// not these, so the next paint loads the cover again there.
    pub fn forget_textures(&mut self) {
        self.requested = false;
        self.retry_at = None;
        self.pending = None;
        self.texture = None;
        self.previous = None;
        self.flow = None;
    }

    /// Whether the wash shows one cover, with none on its way or fading out.
    pub fn settled(&self) -> bool {
        self.pending.is_none() && self.previous.is_none() && !self.fading
    }

    /// Paints the wash of the cover at `uri` over `rect` and answers
    /// whether it did. Until a cover's wash is ready the one before it
    /// stays, and nothing is painted when there has been none yet.
    pub fn paint(
        &mut self,
        ui: &Ui,
        loader: &ArtLoader,
        uri: Option<&str>,
        rect: Rect,
        options: Options,
    ) -> bool {
        let ctx = ui.ctx();
        if self.uri.as_deref() != uri {
            self.uri = uri.map(str::to_owned);
            self.requested = false;
            self.retry_at = None;
            self.pending = None;
        }
        if uri.is_none() {
            // Nothing with a cover plays: the last song's colours go too.
            self.texture = None;
            self.previous = None;
            self.fading = false;
            return false;
        }
        let due = self.retry_at.is_none_or(|at| Instant::now() >= at);
        if let Some(uri) = uri.filter(|_| !self.requested && due) {
            self.requested = true;
            self.retry_at = None;
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending = Some(rx);
            let (ctx, loader, url) = (ctx.clone(), loader.clone(), uri.to_owned());
            loader.runtime().spawn(async move {
                let result = match loader.fetch(&url).await {
                    Ok(bytes) => loader
                        .runtime()
                        .spawn_blocking(move || washed(&bytes))
                        .await
                        .map_err(|error| error.to_string()),
                    Err(error) => Err(error),
                };
                let _ = tx.send(result);
                ctx.request_repaint();
            });
        }
        let now = ctx.input(|input| input.time);
        if let Some(receiver) = &self.pending {
            match receiver.try_recv() {
                Ok(Ok(Some(image))) => {
                    let texture =
                        ctx.load_texture("plugin-cover-wash", image, TextureOptions::LINEAR);
                    self.previous = self.texture.replace(texture);
                    self.arrived = now;
                    self.pending = None;
                }
                Ok(Ok(None)) => self.pending = None,
                Ok(Err(_)) | Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.requested = false;
                    self.retry_at = Some(Instant::now() + RETRY);
                    ctx.request_repaint_after(RETRY);
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        let Some(texture) = &self.texture else {
            return false;
        };
        let shown = ((now - self.arrived) / CROSSFADE).clamp(0.0, 1.0) as f32;
        if shown >= 1.0 {
            self.previous = None;
        }
        let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
        let (time, warp) = (options.time.to_bits(), options.warp.to_bits());
        let flow = match self.flow.take() {
            Some(flow) if flow.time == time && flow.warp == warp => flow,
            _ => Flow {
                time,
                warp,
                uvs: flowed(&options),
            },
        };
        self.fading = shown < 1.0;
        if let Some(previous) = &self.previous {
            painter.add(grid(rect, previous.id(), &flow.uvs, &options, 1.0));
        }
        if self.fading {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
        painter.add(grid(rect, texture.id(), &flow.uvs, &options, shown));
        self.flow = Some(flow);
        true
    }
}

/// Where in the texture every point of the grid takes its colour from, at
/// the drift of `options.time`, row by row.
fn flowed(options: &Options) -> Vec<Vec2> {
    let drift = (options.time.clamp(-MAX_CLOCK, MAX_CLOCK) * 0.05) as f32;
    let mut uvs = Vec::with_capacity((ROWS + 1) * (COLUMNS + 1));
    for row in 0..=ROWS {
        for column in 0..=COLUMNS {
            let at = vec2(column as f32 / COLUMNS as f32, row as f32 / ROWS as f32);
            uvs.push(warped(at, drift, options.warp));
        }
    }
    uvs
}

/// The wash texture stretched over `rect` with the texture coordinates in
/// `uvs` (from [`flowed`]).
fn grid(
    rect: Rect,
    texture: egui::TextureId,
    uvs: &[Vec2],
    options: &Options,
    opacity: f32,
) -> Mesh {
    let mut mesh = Mesh::with_texture(texture);
    for row in 0..=ROWS {
        for column in 0..=COLUMNS {
            let at = vec2(column as f32 / COLUMNS as f32, row as f32 / ROWS as f32);
            let centre = at - vec2(0.5, 0.5);
            let light = (1.0 - centre.length_sq() * options.vignette) * options.brightness;
            let grey = (light.clamp(0.0, 1.0) * opacity * 255.0).round() as u8;
            mesh.vertices.push(Vertex {
                pos: rect.min + at * rect.size(),
                uv: uvs[row * (COLUMNS + 1) + column].to_pos2(),
                color: Color32::from_rgba_premultiplied(
                    grey,
                    grey,
                    grey,
                    (opacity * 255.0).round() as u8,
                ),
            });
        }
    }
    let across = (COLUMNS + 1) as u32;
    for row in 0..ROWS as u32 {
        for column in 0..COLUMNS as u32 {
            let first = row * across + column;
            mesh.indices.extend([
                first,
                first + 1,
                first + across,
                first + across,
                first + 1,
                first + across + 1,
            ]);
        }
    }
    mesh
}

/// Where in the texture the point `at` (both 0 to 1) takes its colour from:
/// two octaves of slow noise, strongest in the middle of the region.
fn warped(at: Vec2, drift: f32, intensity: f32) -> Vec2 {
    let centre = (at - vec2(0.5, 0.5)).length();
    let weight = 1.0 - smoothstep(0.0, 0.7, centre);
    let slow_x = noise(at * 0.35 + vec2(drift, drift * 0.7));
    let slow_y = noise(at * 0.35 + vec2(-drift * 0.8, drift * 0.5) + vec2(50.0, 50.0));
    let fine_x = noise(at * 0.9 + vec2(drift * 1.2, -drift) + vec2(100.0, 0.0));
    let fine_y = noise(at * 0.9 + vec2(-drift, drift * 1.1) + vec2(0.0, 100.0));
    let push = vec2(slow_x * 0.65 + fine_x * 0.35, slow_y * 0.65 + fine_y * 0.35) * weight;
    (at + push * intensity).clamp(Vec2::ZERO, Vec2::splat(1.0))
}

fn smoothstep(low: f32, high: f32, value: f32) -> f32 {
    let t = ((value - low) / (high - low)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Simplex noise in two dimensions, about -1 to 1.
fn noise(at: Vec2) -> f32 {
    const SKEW: f32 = 0.366_025_42;
    const UNSKEW: f32 = 0.211_324_87;
    let wrap = |value: f32| value - (value / 289.0).floor() * 289.0;
    let permute = |value: f32| wrap((value * 34.0 + 1.0) * value);
    let cell = (at + Vec2::splat((at.x + at.y) * SKEW)).floor();
    let first = at - cell + Vec2::splat((cell.x + cell.y) * UNSKEW);
    let step = if first.x > first.y {
        vec2(1.0, 0.0)
    } else {
        vec2(0.0, 1.0)
    };
    let second = first + Vec2::splat(UNSKEW) - step;
    let third = first + Vec2::splat(2.0 * UNSKEW - 1.0);
    let cell = vec2(wrap(cell.x), wrap(cell.y));
    let corners = [
        (Vec2::ZERO, first),
        (step, second),
        (Vec2::splat(1.0), third),
    ];
    let mut total = 0.0;
    for (offset, from) in corners {
        let hash = permute(permute(cell.y + offset.y) + cell.x + offset.x);
        let reach = (0.5 - from.length_sq()).max(0.0);
        let reach = reach * reach * reach * reach;
        let x = 2.0 * (hash / 41.0).fract() - 1.0;
        let h = x.abs() - 0.5;
        let a = x - (x + 0.5).floor();
        let norm = 1.792_842_9 - 0.853_734_7 * (a * a + h * h);
        total += reach * norm * (a * from.x + h * from.y);
    }
    130.0 * total
}

/// The cover in `bytes` shrunk, blurred and saturated into the wash texture.
fn washed(bytes: &[u8]) -> Option<ColorImage> {
    if bytes.len() > MAX_COVER_BYTES {
        return None;
    }
    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let small = reader
        .decode()
        .ok()?
        .thumbnail_exact(SIDE as u32, SIDE as u32)
        .to_rgb8();
    let mut pixels: Vec<[f32; 3]> = small
        .pixels()
        .map(|pixel| pixel.0.map(|part| f32::from(part) / 255.0))
        .collect();
    for pass in 0..BLUR_PASSES {
        pixels = blurred(&pixels, pass as f32 + 0.5);
    }
    let rgb: Vec<u8> = pixels
        .into_iter()
        .flat_map(|pixel| saturated(pixel).map(|part| (part * 255.0).round() as u8))
        .collect();
    Some(ColorImage::from_rgb([SIDE, SIDE], &rgb))
}

/// One pass of a Kawase blur: every pixel becomes the average of four
/// samples `offset` pixels away along its diagonals.
fn blurred(pixels: &[[f32; 3]], offset: f32) -> Vec<[f32; 3]> {
    let sample = |x: f32, y: f32| -> [f32; 3] {
        let limit = (SIDE - 1) as f32;
        let (x, y) = (x.clamp(0.0, limit), y.clamp(0.0, limit));
        let (left, top) = (x.floor() as usize, y.floor() as usize);
        let (right, bottom) = ((left + 1).min(SIDE - 1), (top + 1).min(SIDE - 1));
        let (tx, ty) = (x - left as f32, y - top as f32);
        let at = |column: usize, row: usize| pixels[row * SIDE + column];
        let (a, b, c, d) = (
            at(left, top),
            at(right, top),
            at(left, bottom),
            at(right, bottom),
        );
        std::array::from_fn(|part| {
            let upper = a[part] + (b[part] - a[part]) * tx;
            let lower = c[part] + (d[part] - c[part]) * tx;
            upper + (lower - upper) * ty
        })
    };
    let mut out = Vec::with_capacity(pixels.len());
    for row in 0..SIDE {
        for column in 0..SIDE {
            let (x, y) = (column as f32, row as f32);
            let taps = [
                sample(x - offset, y - offset),
                sample(x + offset, y - offset),
                sample(x - offset, y + offset),
                sample(x + offset, y + offset),
            ];
            out.push(std::array::from_fn(|part| {
                taps.iter().map(|tap| tap[part]).sum::<f32>() * 0.25
            }));
        }
    }
    out
}

/// `pixel` with its colour pushed away from grey by both boosts.
fn saturated(pixel: [f32; 3]) -> [f32; 3] {
    let grey = pixel[0] * 0.299 + pixel[1] * 0.587 + pixel[2] * 0.114;
    let boosted = pixel.map(|part| (grey + (part - grey) * BOOST).clamp(0.0, 1.0));
    let light = boosted[0] * 0.213 + boosted[1] * 0.715 + boosted[2] * 0.072;
    boosted.map(|part| (light + (part - light) * DISPLAY_BOOST).clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(ctx: &egui::Context, wash: &mut Wash, loader: &ArtLoader) -> bool {
        let mut painted = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let rect = Rect::from_min_size(egui::Pos2::ZERO, vec2(100.0, 100.0));
            painted = wash.paint(
                ui,
                loader,
                Some("http://127.0.0.1:1/c.jpg"),
                rect,
                Options::default(),
            );
        });
        output.textures_delta.clear();
        painted
    }

    #[test]
    fn a_wash_forgets_the_textures_of_a_context_that_is_gone() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let loader = ArtLoader::new(
            crate::http::plain_builder().no_proxy().build().unwrap(),
            runtime.handle().clone(),
            std::env::temp_dir().join(format!("spotifast-wash-test-{}", std::process::id())),
        );
        let first = egui::Context::default();
        let image = ColorImage::filled([4, 4], Color32::RED);
        let mut wash = Wash {
            uri: Some("http://127.0.0.1:1/c.jpg".to_owned()),
            requested: true,
            texture: Some(first.load_texture("wash", image.clone(), TextureOptions::LINEAR)),
            previous: Some(first.load_texture("wash", image, TextureOptions::LINEAR)),
            ..Wash::default()
        };
        let second = egui::Context::default();
        assert!(
            run(&second, &mut wash, &loader),
            "the stale texture is what shows"
        );

        wash.forget_textures();
        assert!(
            !run(&second, &mut wash, &loader),
            "nothing is painted from the old context"
        );
        assert!(wash.requested, "the cover is asked for again");
        assert!(wash.texture.is_none() && wash.previous.is_none());
    }

    #[test]
    fn noise_is_smooth_bounded_and_not_flat() {
        let mut low = f32::MAX;
        let mut high = f32::MIN;
        let mut before = noise(vec2(0.0, 0.3));
        for step in 1..2000 {
            let value = noise(vec2(step as f32 * 0.01, 0.3));
            assert!(value.is_finite() && value.abs() <= 1.05, "{value}");
            assert!(
                (value - before).abs() < 0.12,
                "a small step is a small change"
            );
            low = low.min(value);
            high = high.max(value);
            before = value;
        }
        assert!(
            low < -0.5 && high > 0.5,
            "noise covers its range: {low}..{high}"
        );
    }

    #[test]
    fn the_corners_of_the_wash_stay_put_and_everything_stays_inside_the_cover() {
        for corner in [
            vec2(0.0, 0.0),
            vec2(1.0, 0.0),
            vec2(0.0, 1.0),
            vec2(1.0, 1.0),
        ] {
            assert_eq!(warped(corner, 3.7, 1.0), corner);
        }
        for step in 0..200 {
            let at = vec2((step % 17) as f32 / 16.0, (step % 11) as f32 / 10.0);
            let uv = warped(at, step as f32 * 0.31, 1.0);
            assert!((0.0..=1.0).contains(&uv.x) && (0.0..=1.0).contains(&uv.y));
        }
        assert_eq!(
            warped(vec2(0.4, 0.6), 2.0, 0.0),
            vec2(0.4, 0.6),
            "no warp, no move"
        );
    }

    #[test]
    fn a_blur_pass_evens_out_a_checkerboard_and_keeps_a_flat_colour() {
        let flat = vec![[0.2, 0.4, 0.6]; SIDE * SIDE];
        let after = blurred(&flat, 2.5);
        assert!(after.iter().all(|pixel| (pixel[1] - 0.4).abs() < 1e-5));
        let board: Vec<[f32; 3]> = (0..SIDE * SIDE)
            .map(|index| {
                let lit = (index % SIDE + index / SIDE).is_multiple_of(2);
                [if lit { 1.0 } else { 0.0 }; 3]
            })
            .collect();
        let after = blurred(&board, 0.5);
        let middle = after[SIDE * SIDE / 2 + SIDE / 2][0];
        assert!((middle - 0.5).abs() < 0.01, "{middle}");
    }

    #[test]
    fn saturating_leaves_grey_alone_and_makes_colour_stronger() {
        let grey = saturated([0.5, 0.5, 0.5]);
        assert!(grey.iter().all(|part| (part - 0.5).abs() < 1e-4));
        let red = saturated([0.6, 0.4, 0.4]);
        assert!(red[0] > 0.6 && red[1] < 0.4 && red[2] < 0.4);
    }

    #[test]
    fn a_cover_becomes_a_small_square_wash_and_rubbish_becomes_nothing() {
        let image = image::RgbImage::from_pixel(300, 200, image::Rgb([200, 40, 40]));
        let mut bytes = std::io::Cursor::new(Vec::new());
        image
            .write_to(&mut bytes, image::ImageFormat::Png)
            .expect("encoded");
        let wash = washed(bytes.get_ref()).expect("wash");
        assert_eq!(wash.resolution(), [SIDE, SIDE]);
        let pixel = wash.pixels()[SIDE * SIDE / 2];
        assert!(pixel.r() > pixel.g(), "the wash keeps the cover's colour");
        assert!(washed(b"not an image").is_none());
    }

    #[test]
    fn the_grid_covers_the_region_and_dims_with_brightness_and_opacity() {
        let rect = Rect::from_min_size(egui::pos2(10.0, 20.0), vec2(320.0, 180.0));
        let uvs = flowed(&Options::default());
        let mesh = grid(
            rect,
            egui::TextureId::default(),
            &uvs,
            &Options::default(),
            1.0,
        );
        assert_eq!(mesh.vertices.len(), (COLUMNS + 1) * (ROWS + 1));
        assert_eq!(mesh.indices.len(), COLUMNS * ROWS * 6);
        assert_eq!(mesh.vertices[0].pos, rect.min);
        assert_eq!(mesh.vertices.last().expect("vertex").pos, rect.max);
        let middle = mesh.vertices[(ROWS / 2) * (COLUMNS + 1) + COLUMNS / 2].color;
        assert_eq!(middle.r(), 166, "the middle has the brightness asked for");
        assert!(
            mesh.vertices[0].color.r() < middle.r(),
            "corners are darker"
        );
        let faint = grid(
            rect,
            egui::TextureId::default(),
            &uvs,
            &Options::default(),
            0.5,
        );
        assert_eq!(faint.vertices[0].color.a(), 128);
    }
}
