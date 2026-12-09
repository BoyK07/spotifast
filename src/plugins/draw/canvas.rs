//! The scoped `ui` and `painter` objects a draw callback receives.
//!
//! Both wrap the same live egui `Ui`. They are created inside an mlua scope
//! and are destroyed when the callback returns, so nothing a plugin keeps
//! can touch egui outside of the call.

use std::cell::{Cell, RefCell};
use std::collections::{HashSet, VecDeque};
use std::rc::Rc;

use egui::emath::GuiRounding as _;
use egui::{
    Align2, Color32, CornerRadius, Pos2, Rect, RichText, Sense, Shape, Stroke, StrokeKind, Ui, vec2,
};
use mlua::{AnyUserData, FromLua, Function, Lua, Table, UserDataMethods, UserDataRegistry, Value};

use super::Registry;
use super::blur_atlas;
use super::glyphs::{self, Fade, Sweep};
use super::hold::Record;
use super::value::{self, color_or, font_size, number, numbers};
use super::wash::{self, Wash};
use crate::images::ArtLoader;
use crate::theme::{self, Icon, Palette};

/// Calls into the ui and painter one callback may make.
const MAX_CALLS: u32 = 10_000;
const MAX_INPUT_CHARS: usize = 2_000;
const MAX_STROKE: f32 = 64.0;
/// The widest blur or glow a piece of text gets, and the most it is scaled.
const MAX_BLUR: f32 = 64.0;
const MAX_TEXT_SCALE: f32 = 8.0;
/// Layouts one callback may nest inside each other.
const MAX_NESTING: u32 = 32;
/// Limits on the images one plugin draws. Every image the app has not seen
/// from this plugin recently is a fetch, so a frame may start only a few; the
/// rest of that frame's images are skipped and appear on later frames.
const MAX_IMAGES_PER_FRAME: usize = 32;
const MAX_NEW_IMAGES_PER_FRAME: usize = 4;
/// Images remembered as recently drawn; the oldest is forgotten first.
const RECENT_IMAGES: usize = 256;

/// The images a plugin has asked to draw.
#[derive(Default)]
pub struct Images {
    frame: u64,
    this_frame: HashSet<String>,
    new_this_frame: usize,
    /// Least recently drawn first.
    recent: VecDeque<String>,
}

impl Images {
    /// Whether `url` may be drawn in frame number `frame`.
    pub fn admit(&mut self, frame: u64, url: &str) -> bool {
        if self.frame != frame {
            self.frame = frame;
            self.this_frame.clear();
            self.new_this_frame = 0;
        }
        if self.this_frame.contains(url) {
            return true;
        }
        if self.this_frame.len() >= MAX_IMAGES_PER_FRAME {
            return false;
        }
        match self.recent.iter().position(|known| known == url) {
            Some(at) => {
                if let Some(known) = self.recent.remove(at) {
                    self.recent.push_back(known);
                }
            }
            None => {
                if self.new_this_frame >= MAX_NEW_IMAGES_PER_FRAME {
                    return false;
                }
                self.new_this_frame += 1;
                self.recent.push_back(url.to_owned());
                if self.recent.len() > RECENT_IMAGES {
                    self.recent.pop_front();
                }
            }
        }
        self.this_frame.insert(url.to_owned());
        true
    }
}

/// What a draw callback draws into.
pub struct Target<'a> {
    pub ui: &'a mut Ui,
    pub palette: Palette,
    pub art: &'a ArtLoader,
    /// The cover of what plays now, which plugins may always draw.
    pub now_art: Option<&'a str>,
    /// The skin a mini-player window sits in, framed by it.
    pub skin: Option<MiniSkin>,
}

/// The classic skin's playlist colours and face, for a mini-player window
/// drawn inside the skin's frame, so its contents can match the skin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MiniSkin {
    pub text: Color32,
    pub current: Color32,
    pub background: Color32,
    pub selected: Color32,
    /// Whether the face the skin's playlist is drawn in is installed, so
    /// `font = "skin"` can use it.
    pub font: bool,
}

struct Canvas<'a> {
    ui: &'a mut Ui,
    palette: Palette,
    art: &'a ArtLoader,
    now_art: Option<String>,
    /// Whether `font = "skin"` has the skin's face to draw with.
    skin_font: bool,
    /// Coordinates plugins pass are relative to this point.
    origin: Pos2,
    calls: Rc<Cell<u32>>,
    images: Rc<RefCell<Images>>,
    wash: Rc<RefCell<Wash>>,
    record: Rc<RefCell<Record>>,
    /// Text drawn now fades out towards the edges of this band.
    fade: Option<Fade>,
    depth: u32,
    hits: u32,
}

type Shared<'a> = Rc<RefCell<Canvas<'a>>>;

struct UiHandle<'a>(Shared<'a>);
struct PaintHandle<'a>(Shared<'a>);

/// Runs `function(ui, painter, info)` with fresh scoped objects. `part`
/// becomes `info.part`. Answers false when the function returned `false`
/// (a slot replacement declining to draw that part).
pub fn call(
    lua: &Lua,
    function: &Function,
    target: Target<'_>,
    registry: &Registry,
    part: Option<&str>,
) -> mlua::Result<bool> {
    let Target {
        ui,
        palette,
        art,
        now_art,
        skin,
    } = target;
    let origin = ui.cursor().min;
    let info = info_table(lua, ui, origin)?;
    if let Some(skin) = skin {
        info.set("skin", skin_table(lua, &skin)?)?;
    }
    if let Some(part) = part {
        info.set("part", part)?;
    }
    let canvas = Canvas {
        ui,
        palette,
        art,
        now_art: now_art.map(str::to_owned),
        skin_font: skin.is_some_and(|skin| skin.font),
        origin,
        calls: Rc::new(Cell::new(MAX_CALLS)),
        images: registry.images(),
        wash: registry.wash(),
        record: registry.record(),
        fade: None,
        depth: 0,
        hits: 0,
    };
    let mut declined = false;
    run(lua, canvas, |ui, painter| {
        let result: Value = function.call((ui, painter, info))?;
        declined = matches!(result, Value::Boolean(false));
        Ok(())
    })?;
    Ok(!declined)
}

fn run(
    lua: &Lua,
    canvas: Canvas<'_>,
    body: impl FnOnce(AnyUserData, AnyUserData) -> mlua::Result<()>,
) -> mlua::Result<()> {
    let shared = Rc::new(RefCell::new(canvas));
    lua.scope(|scope| {
        let ui = scope.create_any_userdata(UiHandle(Rc::clone(&shared)), register_ui)?;
        let painter =
            scope.create_any_userdata(PaintHandle(Rc::clone(&shared)), register_painter)?;
        body(ui, painter)
    })
}

/// `info.skin`: the skin's playlist colours as `#rrggbb`, and `font`
/// naming the face to pass on to `painter:text`.
fn skin_table(lua: &Lua, skin: &MiniSkin) -> mlua::Result<Table> {
    let hex = |colour: Color32| format!("#{:02x}{:02x}{:02x}", colour.r(), colour.g(), colour.b());
    let table = lua.create_table()?;
    table.set("text", hex(skin.text))?;
    table.set("current", hex(skin.current))?;
    table.set("background", hex(skin.background))?;
    table.set("selected", hex(skin.selected))?;
    table.set("font", if skin.font { "skin" } else { "app" })?;
    Ok(table)
}

/// The seconds since the last frame that plugins get as `info.dt`: the time
/// between the two frames, or one predicted frame after a pause of more than
/// a tenth of a second. egui's `stable_dt` also picks between those, but
/// since 0.37 by whether the last frame asked for a repaint at once, which a
/// cover arriving on another thread decides; `info.dt` must not depend on it.
pub(crate) fn frame_dt(input: &egui::InputState) -> f32 {
    if input.unstable_dt > 0.0 && input.unstable_dt <= 0.1 {
        input.unstable_dt
    } else {
        input.predicted_dt
    }
}

fn info_table(lua: &Lua, ui: &Ui, origin: Pos2) -> mlua::Result<Table> {
    let info = lua.create_table()?;
    let size = ui.available_size();
    info.set("width", size.x)?;
    info.set("height", size.y)?;
    let (time, dt, scale) = ui.input(|input| (input.time, frame_dt(input), input.pixels_per_point));
    info.set("time", time)?;
    info.set("dt", dt)?;
    info.set("scale", scale)?;
    let hovered = ui.rect_contains_pointer(ui.max_rect());
    info.set("hovered", hovered)?;
    if let Some(pos) = ui.ctx().pointer_latest_pos() {
        let pointer = lua.create_table()?;
        pointer.set("x", pos.x - origin.x)?;
        pointer.set("y", pos.y - origin.y)?;
        pointer.set("down", ui.input(|input| input.pointer.primary_down()))?;
        info.set("pointer", pointer)?;
    }
    info.set("wheel", ui.input(|input| input.smooth_scroll_delta.y))?;
    Ok(info)
}

impl Canvas<'_> {
    fn point(&self, x: f32, y: f32) -> mlua::Result<Pos2> {
        let [x, y] = numbers([x, y])?;
        Ok(self.origin + vec2(x, y))
    }

    fn rect(&self, x: f32, y: f32, w: f32, h: f32) -> mlua::Result<Rect> {
        let [w, h] = numbers([w, h])?;
        Ok(Rect::from_min_size(
            self.point(x, y)?,
            vec2(w.max(0.0), h.max(0.0)),
        ))
    }

    fn relative(&self, rect: Rect) -> (f32, f32, f32, f32) {
        let min = rect.min - self.origin;
        (min.x, min.y, rect.width(), rect.height())
    }
}

fn busy() -> mlua::Error {
    mlua::Error::runtime(
        "this ui is inside a nested layout: use the ui that layout's callback received",
    )
}

/// Runs `body` on the canvas, charging one call against the callback's
/// allowance.
fn with<'a, R>(
    shared: &Shared<'a>,
    body: impl FnOnce(&mut Canvas<'a>) -> mlua::Result<R>,
) -> mlua::Result<R> {
    let mut canvas = shared.try_borrow_mut().map_err(|_| busy())?;
    let left = canvas.calls.get();
    if left == 0 {
        return Err(mlua::Error::runtime("too many draw calls in one frame"));
    }
    canvas.calls.set(left - 1);
    body(&mut canvas)
}

fn option<T: FromLua>(options: &Option<Table>, key: &str) -> mlua::Result<Option<T>> {
    options.as_ref().map_or(Ok(None), |table| table.get(key))
}

fn corner(radius: Option<f32>) -> mlua::Result<CornerRadius> {
    let radius = number(radius.unwrap_or(0.0))?.clamp(0.0, 255.0);
    Ok(CornerRadius::same(radius.round() as u8))
}

fn stroke_width(width: Option<f32>) -> mlua::Result<f32> {
    Ok(number(width.unwrap_or(1.0))?.clamp(0.0, MAX_STROKE))
}

/// Which face `painter:text` draws in: `"app"` (the default) or `"skin"`,
/// the face of the classic skin's playlist, which comes in one weight.
/// `"skin"` falls back to the app's face where there is none.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Face {
    App,
    Skin,
}

fn face(name: Option<&str>, skin_font: bool) -> mlua::Result<Face> {
    match name {
        None | Some("app") => Ok(Face::App),
        Some("skin") => Ok(if skin_font { Face::Skin } else { Face::App }),
        Some(other) => Err(mlua::Error::runtime(format!(
            "text: font must be \"app\" or \"skin\", got {other:?}"
        ))),
    }
}

/// The font for the weight a plugin named, or for its `bold` flag when it
/// named none.
fn font(
    size: f32,
    bold: Option<bool>,
    weight: Option<&str>,
    face: Face,
) -> mlua::Result<egui::FontId> {
    // egui keeps the glyphs of every size it has drawn on the GPU. Sizes that
    // follow a window's width would add a set for each pixel it is resized by.
    let size = (size * 2.0).round() / 2.0;
    if face == Face::Skin {
        return Ok(theme::skin_face(size));
    }
    Ok(match (weight, bold) {
        (Some("regular"), _) | (None, None | Some(false)) => theme::regular(size),
        (Some("medium"), _) => theme::medium(size),
        (Some("semibold"), _) => theme::semibold(size),
        (Some("bold"), _) | (None, Some(true)) => theme::bold(size),
        (Some(other), _) => {
            return Err(mlua::Error::runtime(format!(
                "text: weight must be \"regular\", \"medium\", \"semibold\" or \"bold\", got {other:?}"
            )));
        }
    })
}

/// `galley` at `at` blurred by `radius` points from the blurred glyphs'
/// texture, shaped by `look`; `None` when those glyphs are not ready.
fn blurred_text(
    ctx: &egui::Context,
    galley: &egui::Galley,
    at: egui::Pos2,
    look: &glyphs::Look,
    radius: f32,
) -> Option<egui::epaint::Mesh> {
    let _span = crate::profile::span("painter.blur");
    let quads = glyphs::texel_quads(galley, at);
    let atlas = blur_atlas::of(ctx);
    let mut atlas = atlas
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (texture, quads) = atlas.blurred(ctx, &quads, radius)?;
    let mut mesh = glyphs::shaped(quads, at, look);
    mesh.texture_id = texture;
    Some(mesh)
}

/// The options of one `painter:text` call, read in a single walk over the
/// table: a text call per word makes reading each key by name the largest
/// cost of drawing lyrics.
#[derive(Default)]
struct TextOptions {
    size: Option<f32>,
    bold: Option<bool>,
    weight: Option<String>,
    family: Option<String>,
    align: Option<String>,
    tint: Option<Value>,
    blur: Option<f32>,
    scale: Option<f32>,
    origin_x: Option<f32>,
    origin_y: Option<f32>,
    glow: Option<Table>,
    sweep: Option<Table>,
}

/// The keys `painter:text` reads, in the order they are converted (so the
/// first bad one is the one reported).
#[rustfmt::skip]
const TEXT_KEYS: [&str; 12] = [
    "size", "bold", "weight", "font", "align", "color", "blur", "scale", "origin_x", "origin_y",
    "glow", "sweep",
];

fn convert<T: FromLua>(lua: &Lua, value: Option<Value>) -> mlua::Result<Option<T>> {
    value.map(|value| T::from_lua(value, lua)).transpose()
}

impl TextOptions {
    fn read(lua: &Lua, options: &Option<Table>) -> mlua::Result<Self> {
        let Some(table) = options else {
            return Ok(Self::default());
        };
        let mut raw: [Option<Value>; 12] = Default::default();
        if table.metatable().is_some() {
            // Inherited options (`__index`) are only seen by a lookup by key.
            for (slot, key) in raw.iter_mut().zip(TEXT_KEYS) {
                *slot = Some(table.get::<Value>(key)?);
            }
        } else {
            for pair in table.pairs::<Value, Value>() {
                let (key, value) = pair?;
                let Value::String(key) = key else {
                    continue;
                };
                let key = key.as_bytes();
                if let Some(at) = TEXT_KEYS.iter().position(|name| name.as_bytes() == &*key) {
                    raw[at] = Some(value);
                }
            }
        }
        let [
            size,
            bold,
            weight,
            family,
            align,
            tint,
            blur,
            scale,
            origin_x,
            origin_y,
            glow,
            sweep,
        ] = raw.map(|value| value.filter(|value| !value.is_nil()));
        Ok(Self {
            size: convert(lua, size)?,
            bold: convert(lua, bold)?,
            weight: convert(lua, weight)?,
            family: convert(lua, family)?,
            align: convert(lua, align)?,
            tint,
            blur: convert(lua, blur)?,
            scale: convert(lua, scale)?,
            origin_x: convert(lua, origin_x)?,
            origin_y: convert(lua, origin_y)?,
            glow: convert(lua, glow)?,
            sweep: convert(lua, sweep)?,
        })
    }
}

/// What `painter:text` does to the text beyond drawing it.
struct Effects {
    blur: f32,
    glow: Option<(f32, Color32)>,
    sweep: Option<Sweep>,
    scale: f32,
    origin: egui::Vec2,
}

impl Effects {
    fn new(
        blur: Option<f32>,
        scale: Option<f32>,
        origin_x: Option<f32>,
        origin_y: Option<f32>,
        glow: Option<Table>,
        sweep: Option<Table>,
    ) -> mlua::Result<Self> {
        let glow = match glow {
            Some(glow) => {
                let radius: Option<f32> = glow.get("radius")?;
                let tint: Option<Value> = glow.get("color")?;
                let radius = number(radius.unwrap_or(6.0))?.clamp(0.0, MAX_BLUR);
                Some((radius, color_or(tint, Color32::WHITE)?))
            }
            None => None,
        };
        let sweep = match sweep {
            Some(sweep) => {
                let from: f32 = sweep.get("from")?;
                let to: f32 = sweep.get("to")?;
                let vertical: Option<bool> = sweep.get("vertical")?;
                let [from, to] = numbers([from, to])?;
                Some(Sweep {
                    from,
                    to: to.max(from),
                    color: value::color(&sweep.get("color")?)?,
                    vertical: vertical.unwrap_or(false),
                })
            }
            None => None,
        };
        Ok(Self {
            blur: number(blur.unwrap_or(0.0))?.clamp(0.0, MAX_BLUR),
            glow: glow.filter(|(_, tint)| tint.a() > 0),
            sweep,
            scale: number(scale.unwrap_or(1.0))?.clamp(0.0, MAX_TEXT_SCALE),
            origin: vec2(
                number(origin_x.unwrap_or(0.5))?,
                number(origin_y.unwrap_or(0.5))?,
            ),
        })
    }

    fn none(&self) -> bool {
        self.blur < 0.3 && self.glow.is_none() && self.sweep.is_none() && self.scale == 1.0
    }
}

/// Runs `body` with `enter` applied to the ui and `leave` afterwards, even
/// when `body` fails. The canvas is not borrowed while `body` runs.
fn scoped<'a, S>(
    shared: &Shared<'a>,
    enter: impl FnOnce(&mut Canvas<'a>) -> mlua::Result<S>,
    leave: impl FnOnce(&mut Ui, S),
    body: &Function,
) -> mlua::Result<()> {
    let saved = with(shared, enter)?;
    let outcome = body.call::<()>(());
    if let Ok(mut canvas) = shared.try_borrow_mut() {
        leave(canvas.ui, saved);
    }
    outcome
}

/// Lays out `body` in a child ui made by `layout`, handing it fresh scoped
/// objects.
fn nest(
    lua: &Lua,
    shared: &Shared<'_>,
    body: &Function,
    layout: impl FnOnce(&mut Ui, &mut dyn FnMut(&mut Ui)),
) -> mlua::Result<()> {
    let mut parent = shared.try_borrow_mut().map_err(|_| busy())?;
    let left = parent.calls.get();
    if left == 0 {
        return Err(mlua::Error::runtime("too many draw calls in one frame"));
    }
    parent.calls.set(left - 1);
    if parent.depth >= MAX_NESTING {
        return Err(mlua::Error::runtime("layouts are nested too deeply"));
    }
    let depth = parent.depth + 1;
    let (palette, art, calls) = (parent.palette, parent.art, Rc::clone(&parent.calls));
    let images = Rc::clone(&parent.images);
    let wash = Rc::clone(&parent.wash);
    let record = Rc::clone(&parent.record);
    // A nested layout's room and state are egui's to keep.
    record.borrow_mut().live();
    let fade = parent.fade;
    let now_art = parent.now_art.clone();
    let skin_font = parent.skin_font;
    let mut outcome = Ok(());
    layout(&mut *parent.ui, &mut |child: &mut Ui| {
        let canvas = Canvas {
            origin: child.cursor().min,
            ui: child,
            palette,
            art,
            now_art: now_art.clone(),
            skin_font,
            calls: Rc::clone(&calls),
            images: Rc::clone(&images),
            wash: Rc::clone(&wash),
            record: Rc::clone(&record),
            fade,
            depth,
            hits: 0,
        };
        outcome = run(lua, canvas, |ui, painter| body.call::<()>((ui, painter)));
    });
    outcome
}

fn register_ui<'a>(reg: &mut UserDataRegistry<UiHandle<'a>>) {
    reg.add_method(
        "label",
        |_, this, (text, options): (String, Option<Table>)| {
            let size: Option<f32> = option(&options, "size")?;
            let bold: Option<bool> = option(&options, "bold")?;
            let tint: Option<Value> = option(&options, "color")?;
            with(&this.0, |canvas| {
                canvas.record.borrow_mut().live();
                let color = color_or(tint, canvas.palette.text)?;
                let font = font(font_size(size, 13.0)?, bold, None, Face::App)?;
                canvas
                    .ui
                    .label(RichText::new(value::text(text)).font(font).color(color));
                Ok(())
            })
        },
    );
    reg.add_method("button", |_, this, text: String| {
        with(&this.0, |canvas| {
            canvas.record.borrow_mut().live();
            Ok(canvas.ui.button(value::text(text)).clicked())
        })
    });
    reg.add_method("toggle", |_, this, (text, on): (String, bool)| {
        with(&this.0, |canvas| {
            canvas.record.borrow_mut().live();
            let mut on = on;
            canvas.ui.checkbox(&mut on, value::text(text));
            Ok(on)
        })
    });
    reg.add_method(
        "slider",
        |_, this, (current, min, max, options): (f64, f64, f64, Option<Table>)| {
            let label: Option<String> = option(&options, "label")?;
            with(&this.0, |canvas| {
                canvas.record.borrow_mut().live();
                if !(current.is_finite() && min.is_finite() && max.is_finite() && min < max) {
                    return Err(mlua::Error::runtime(
                        "slider: need finite value and min < max",
                    ));
                }
                let mut current = current.clamp(min, max);
                let mut slider = egui::Slider::new(&mut current, min..=max);
                if let Some(label) = label {
                    slider = slider.text(value::text(label));
                }
                canvas.ui.add(slider);
                Ok(current)
            })
        },
    );
    reg.add_method(
        "text_input",
        |_, this, (text, options): (String, Option<Table>)| {
            let hint: Option<String> = option(&options, "hint")?;
            let id: Option<String> = option(&options, "id")?;
            with(&this.0, |canvas| {
                canvas.record.borrow_mut().live();
                let mut text: String = text.chars().take(MAX_INPUT_CHARS).collect();
                let mut edit = egui::TextEdit::singleline(&mut text).desired_width(f32::INFINITY);
                if let Some(hint) = hint {
                    edit = edit.hint_text(value::text(hint));
                }
                if let Some(id) = id {
                    edit = edit.id_salt(("plugin-input", id));
                }
                canvas.ui.add(edit);
                Ok(text)
            })
        },
    );
    reg.add_method("space", |_, this, height: f32| {
        with(&this.0, |canvas| {
            canvas.record.borrow_mut().live();
            canvas.ui.add_space(number(height)?);
            Ok(())
        })
    });
    reg.add_method("separator", |_, this, ()| {
        with(&this.0, |canvas| {
            canvas.record.borrow_mut().live();
            canvas.ui.separator();
            Ok(())
        })
    });
    reg.add_method("size", |_, this, ()| {
        with(&this.0, |canvas| {
            let size = canvas.ui.available_size();
            Ok((size.x, size.y))
        })
    });
    reg.add_method("pointer", |_, this, ()| {
        with(&this.0, |canvas| {
            let pos = canvas.ui.ctx().pointer_latest_pos();
            Ok(match pos {
                Some(pos) => (Some(pos.x - canvas.origin.x), Some(pos.y - canvas.origin.y)),
                None => (None, None),
            })
        })
    });
    reg.add_method("allocate", |_, this, (width, height): (f32, f32)| {
        with(&this.0, |canvas| {
            let [width, height] = numbers([width, height])?;
            let size = vec2(width.max(0.0), height.max(0.0));
            canvas.record.borrow_mut().allocate(size);
            let (rect, _) = canvas.ui.allocate_exact_size(size, Sense::hover());
            Ok(canvas.relative(rect))
        })
    });
    reg.add_method(
        "hit",
        |_, this, (x, y, w, h, opts): (f32, f32, f32, f32, Option<Table>)| {
            let drag = match &opts {
                Some(opts) => opts.get::<Option<bool>>("drag")?.unwrap_or(true),
                None => true,
            };
            with(&this.0, |canvas| {
                let rect = canvas.rect(x, y, w, h)?;
                let id = canvas.ui.scope_id().with(("plugin-hit", canvas.hits));
                canvas.hits += 1;
                let sense = hit_sense(drag);
                canvas.record.borrow_mut().hit(rect, id, sense);
                let response = canvas.ui.interact(rect, id, sense);
                // What a click changes shows in the next frame, not in a
                // replay of this one.
                if response.clicked() {
                    canvas.record.borrow_mut().live();
                }
                Ok((
                    response.hovered(),
                    response.clicked(),
                    response.is_pointer_button_down_on(),
                ))
            })
        },
    );
    reg.add_method("horizontal", |lua, this, body: Function| {
        nest(lua, &this.0, &body, |ui, run| {
            ui.horizontal(|ui| run(ui));
        })
    });
    reg.add_method("vertical", |lua, this, body: Function| {
        nest(lua, &this.0, &body, |ui, run| {
            ui.vertical(|ui| run(ui));
        })
    });
    reg.add_method("scroll", |lua, this, body: Function| {
        nest(lua, &this.0, &body, |ui, run| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| run(ui));
        })
    });
}

/// A hit area that leaves dragging to what lies under it only claims clicks.
fn hit_sense(drag: bool) -> Sense {
    if drag {
        Sense::click_and_drag()
    } else {
        Sense::click()
    }
}

fn register_painter<'a>(reg: &mut UserDataRegistry<PaintHandle<'a>>) {
    reg.add_method(
        "rect",
        |_, this, (x, y, w, h, tint, radius): (f32, f32, f32, f32, Value, Option<f32>)| {
            with(&this.0, |canvas| {
                let rect = canvas.rect(x, y, w, h)?;
                let (color, corner) = (value::color(&tint)?, corner(radius)?);
                canvas.ui.painter().rect_filled(rect, corner, color);
                Ok(())
            })
        },
    );
    reg.add_method(
        "rect_stroke",
        |_,
         this,
         (x, y, w, h, tint, width, radius): (
            f32,
            f32,
            f32,
            f32,
            Value,
            Option<f32>,
            Option<f32>,
        )| {
            with(&this.0, |canvas| {
                let rect = canvas.rect(x, y, w, h)?;
                let stroke = Stroke::new(stroke_width(width)?, value::color(&tint)?);
                canvas
                    .ui
                    .painter()
                    .rect_stroke(rect, corner(radius)?, stroke, StrokeKind::Inside);
                Ok(())
            })
        },
    );
    reg.add_method(
        "circle",
        |_, this, (x, y, radius, tint): (f32, f32, f32, Value)| {
            with(&this.0, |canvas| {
                let center = canvas.point(x, y)?;
                let color = value::color(&tint)?;
                canvas
                    .ui
                    .painter()
                    .circle_filled(center, number(radius)?.max(0.0), color);
                Ok(())
            })
        },
    );
    reg.add_method(
        "circle_stroke",
        |_, this, (x, y, radius, tint, width): (f32, f32, f32, Value, Option<f32>)| {
            with(&this.0, |canvas| {
                let center = canvas.point(x, y)?;
                let stroke = Stroke::new(stroke_width(width)?, value::color(&tint)?);
                canvas
                    .ui
                    .painter()
                    .circle_stroke(center, number(radius)?.max(0.0), stroke);
                Ok(())
            })
        },
    );
    reg.add_method(
        "line",
        |_, this, (x1, y1, x2, y2, tint, width): (f32, f32, f32, f32, Value, Option<f32>)| {
            with(&this.0, |canvas| {
                let points = [canvas.point(x1, y1)?, canvas.point(x2, y2)?];
                let stroke = Stroke::new(stroke_width(width)?, value::color(&tint)?);
                canvas.ui.painter().line_segment(points, stroke);
                Ok(())
            })
        },
    );
    reg.add_method(
        "gradient",
        |_, this, (x, y, w, h, top, bottom): (f32, f32, f32, f32, Value, Value)| {
            with(&this.0, |canvas| {
                let rect = canvas.rect(x, y, w, h)?;
                let (top, bottom) = (value::color(&top)?, value::color(&bottom)?);
                crate::ui::widgets::paint_vertical_gradient(canvas.ui, rect, top, bottom);
                Ok(())
            })
        },
    );
    reg.add_method(
        "text",
        |lua, this, (x, y, text, options): (f32, f32, String, Option<Table>)| {
            let _span = crate::profile::span("painter.text");
            let TextOptions {
                size,
                bold,
                weight,
                family,
                align,
                tint,
                blur,
                scale,
                origin_x,
                origin_y,
                glow,
                sweep,
            } = TextOptions::read(lua, &options)?;
            let effects = Effects::new(blur, scale, origin_x, origin_y, glow, sweep)?;
            with(&this.0, |canvas| {
                let anchor = match align.as_deref() {
                    None | Some("left") => Align2::LEFT_TOP,
                    Some("center") => Align2::CENTER_TOP,
                    Some("right") => Align2::RIGHT_TOP,
                    Some(other) => {
                        return Err(mlua::Error::runtime(format!(
                            "text: align must be \"left\", \"center\" or \"right\", got {other:?}"
                        )));
                    }
                };
                let color = color_or(tint, canvas.palette.text)?;
                let face = face(family.as_deref(), canvas.skin_font)?;
                let font = font(font_size(size, 14.0)?, bold, weight.as_deref(), face)?;
                let pos = canvas.point(x, y)?;
                let painter = canvas.ui.painter();
                if effects.none() && canvas.fade.is_none() {
                    let shown = painter.text(pos, anchor, value::text(text), font, color);
                    return Ok((shown.width(), shown.height()));
                }
                let galley = painter.layout_no_wrap(value::text(text), font, Color32::WHITE);
                let size = galley.size();
                let mut at = anchor.anchor_size(pos, size).min;
                if effects.scale == 1.0 {
                    at = at.round_to_pixels(painter.pixels_per_point());
                }
                let texture = canvas.ui.ctx().fonts(|fonts| fonts.font_image_resolution());
                let look = glyphs::Look {
                    color,
                    sweep: effects.sweep,
                    fade: canvas.fade,
                    scale: effects.scale,
                    pivot: glyphs::pivot(at, size, effects.origin),
                };
                // The sharp text is only made into a mesh when it is drawn, or
                // when a blur has to be made of copies of it.
                let sharp = || glyphs::mesh(&galley, at, texture, &look);
                let mut made = None;
                let ctx = canvas.ui.ctx();
                if let Some((radius, tint)) = effects.glow {
                    let glow = match blurred_text(ctx, &galley, at, &look, radius) {
                        Some(mut glow) => {
                            for vertex in &mut glow.vertices {
                                // The glow follows how visible the text is there.
                                vertex.color =
                                    tint.gamma_multiply(f32::from(vertex.color.a()) / 255.0);
                            }
                            glow
                        }
                        None => glyphs::soften(made.get_or_insert_with(sharp), radius, Some(tint)),
                    };
                    painter.add(Shape::mesh(glow));
                }
                if effects.blur < 0.3 {
                    painter.add(Shape::mesh(made.unwrap_or_else(sharp)));
                } else {
                    let soft = match blurred_text(ctx, &galley, at, &look, effects.blur) {
                        Some(soft) => soft,
                        None => glyphs::soften(made.get_or_insert_with(sharp), effects.blur, None),
                    };
                    painter.add(Shape::mesh(soft));
                }
                Ok((size.x, size.y))
            })
        },
    );
    reg.add_method(
        "text_size",
        |_,
         this,
         (text, size, weight, family): (String, Option<f32>, Option<Value>, Option<String>)| {
            with(&this.0, |canvas| {
                let (bold, weight) = match &weight {
                    Some(Value::Boolean(bold)) => (Some(*bold), None),
                    Some(Value::String(name)) => (None, Some(name.to_str()?.to_owned())),
                    _ => (None, None),
                };
                let face = face(family.as_deref(), canvas.skin_font)?;
                let font = font(font_size(size, 14.0)?, bold, weight.as_deref(), face)?;
                let galley =
                    canvas
                        .ui
                        .painter()
                        .layout_no_wrap(value::text(text), font, Color32::WHITE);
                let size = galley.size();
                Ok((size.x, size.y))
            })
        },
    );
    reg.add_method(
        "shadow",
        |_, this, (x, y, w, h, options): (f32, f32, f32, f32, Option<Table>)| {
            let radius: Option<f32> = option(&options, "radius")?;
            let blur: Option<f32> = option(&options, "blur")?;
            let spread: Option<f32> = option(&options, "spread")?;
            let dx: Option<f32> = option(&options, "x")?;
            let dy: Option<f32> = option(&options, "y")?;
            let tint: Option<Value> = option(&options, "color")?;
            with(&this.0, |canvas| {
                let rect = canvas.rect(x, y, w, h)?;
                let byte = |value: Option<f32>, default: f32| -> mlua::Result<u8> {
                    Ok(number(value.unwrap_or(default))?.clamp(0.0, 255.0).round() as u8)
                };
                let shift = |value: Option<f32>| -> mlua::Result<i8> {
                    Ok(number(value.unwrap_or(0.0))?.clamp(-127.0, 127.0).round() as i8)
                };
                let shadow = egui::epaint::Shadow {
                    offset: [shift(dx)?, shift(dy)?],
                    blur: byte(blur, 16.0)?,
                    spread: byte(spread, 0.0)?,
                    color: color_or(tint, Color32::from_black_alpha(96))?,
                };
                canvas
                    .ui
                    .painter()
                    .add(shadow.as_shape(rect, corner(radius)?));
                Ok(())
            })
        },
    );
    reg.add_method(
        "wash",
        |_, this, (x, y, w, h, options): (f32, f32, f32, f32, Option<Table>)| {
            let time: Option<f64> = option(&options, "time")?;
            let warp: Option<f32> = option(&options, "warp")?;
            let brightness: Option<f32> = option(&options, "brightness")?;
            let vignette: Option<f32> = option(&options, "vignette")?;
            let base: Option<Value> = option(&options, "base")?;
            with(&this.0, |canvas| {
                let rect = canvas.rect(x, y, w, h)?;
                let default = wash::Options::default();
                let time = match time {
                    Some(time) if time.is_finite() => time,
                    Some(_) => return Err(mlua::Error::runtime("wash: time must be a number")),
                    None => canvas.ui.input(|input| input.time),
                };
                let look = wash::Options {
                    time,
                    warp: number(warp.unwrap_or(default.warp))?.clamp(0.0, 4.0),
                    brightness: number(brightness.unwrap_or(default.brightness))?.clamp(0.0, 1.0),
                    vignette: number(vignette.unwrap_or(default.vignette))?.clamp(0.0, 2.0),
                };
                let base = base.as_ref().map(value::color).transpose()?;
                let cover = canvas.now_art.clone();
                let washed = canvas.wash.borrow_mut().paint(
                    canvas.ui,
                    canvas.art,
                    cover.as_deref(),
                    rect,
                    look,
                );
                if !washed || !canvas.wash.borrow().settled() {
                    canvas.record.borrow_mut().live();
                }
                if let Some(base) = base.filter(|_| !washed) {
                    canvas.ui.painter().rect_filled(rect, 0.0, base);
                }
                Ok(())
            })
        },
    );
    reg.add_method(
        "image",
        |_, this, (url, x, y, w, h, options): (String, f32, f32, f32, f32, Option<Table>)| {
            let radius: Option<f32> = option(&options, "radius")?;
            with(&this.0, |canvas| {
                let Some(url) = value::image_allowed(&url, canvas.now_art.as_deref()) else {
                    return Err(mlua::Error::runtime(
                        "image: only Spotify artwork URLs and the current cover can be drawn",
                    ));
                };
                if canvas.now_art.as_deref() != Some(url.as_str()) {
                    let frame = canvas.ui.ctx().cumulative_frame_nr();
                    if !canvas.images.borrow_mut().admit(frame, &url) {
                        canvas.record.borrow_mut().live();
                        return Ok(());
                    }
                }
                if !canvas.art.is_ready(&url) {
                    canvas.record.borrow_mut().live();
                }
                let rect = canvas.rect(x, y, w, h)?;
                let radius = number(radius.unwrap_or(0.0))?.clamp(0.0, 255.0);
                crate::ui::widgets::paint_cover(
                    canvas.ui,
                    &canvas.palette,
                    Some(&url),
                    rect,
                    radius,
                    Icon::Music,
                    Some(canvas.art),
                );
                Ok(())
            })
        },
    );
    reg.add_method(
        "clip",
        |_, this, (x, y, w, h, body): (f32, f32, f32, f32, Function)| {
            scoped(
                &this.0,
                |canvas| {
                    let rect = canvas.rect(x, y, w, h)?;
                    let before = canvas.ui.clip_rect();
                    canvas.ui.set_clip_rect(before.intersect(rect));
                    Ok(before)
                },
                |ui, before| ui.set_clip_rect(before),
                &body,
            )
        },
    );
    reg.add_method(
        "fade",
        |_,
         this,
         (clear_above, solid_from, solid_to, clear_below, body): (f32, f32, f32, f32, Function)| {
            let before = with(&this.0, |canvas| {
                let [clear_above, solid_from, solid_to, clear_below] =
                    numbers([clear_above, solid_from, solid_to, clear_below])?;
                let top = canvas.origin.y;
                Ok(canvas.fade.replace(Fade {
                    clear_above: top + clear_above,
                    solid_from: top + solid_from,
                    solid_to: top + solid_to,
                    clear_below: top + clear_below,
                }))
            })?;
            let outcome = body.call::<()>(());
            if let Ok(mut canvas) = this.0.try_borrow_mut() {
                canvas.fade = before;
            }
            outcome
        },
    );
    reg.add_method("opacity", |_, this, (alpha, body): (f32, Function)| {
        scoped(
            &this.0,
            |canvas| {
                let before = canvas.ui.opacity();
                let alpha = number(alpha)?.clamp(0.0, 1.0);
                canvas.ui.set_opacity(before * alpha);
                Ok(before)
            },
            |ui, before| ui.set_opacity(before),
            &body,
        )
    });
}
