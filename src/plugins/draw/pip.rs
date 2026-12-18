//! The plugin-owned picture-in-picture window.
//!
//! While it is open it is the only window: the app closes the window it
//! shows (main or mini player) and opens a small frameless, always-on-top
//! one that draws nothing but the plugin's callback. Closing it brings the
//! previous window back. Only one window is ever drawn, so there are no
//! extra egui viewports.

use std::path::{Path, PathBuf};
use std::rc::Rc;

use egui::{
    Context, CursorIcon, Id, Key, Modifiers, PointerButton, Pos2, Rect, ResizeDirection, Sense,
    UiBuilder, Vec2, ViewportCommand, vec2,
};
use fastframe_shell::window::Geometry;
use mlua::{Function, Lua, Table};

use super::{Registry, Surface, Target};
use crate::app::App;
use crate::model::Action;
use crate::plugins::player::Link;
use crate::theme::{self, Palette};

const MIN_WIDTH: f64 = 160.0;
const MAX_WIDTH: f64 = 1600.0;
const MIN_HEIGHT: f64 = 80.0;
const MAX_HEIGHT: f64 = 1200.0;
const MIN_WIDTH_FLOOR: f64 = 120.0;
const MIN_HEIGHT_FLOOR: f64 = 60.0;
/// How thick the draggable edges are, and how large the corners.
const EDGE: f32 = 6.0;
const CORNER: f32 = 14.0;

/// The size a plugin asked for, in logical points, after clamping.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PipOptions {
    pub width: f32,
    pub height: f32,
    pub min_width: f32,
    pub min_height: f32,
}

impl Default for PipOptions {
    fn default() -> Self {
        Self {
            width: 380.0,
            height: 150.0,
            min_width: 200.0,
            min_height: 90.0,
        }
    }
}

impl PipOptions {
    pub fn size(self) -> Vec2 {
        vec2(self.width, self.height)
    }

    pub fn min_size(self) -> Vec2 {
        vec2(self.min_width, self.min_height)
    }

    /// Reads the options table; every key is optional.
    fn parse(table: Option<&Table>) -> mlua::Result<Self> {
        let defaults = Self::default();
        let number = |name: &str, default: f32| -> mlua::Result<f64> {
            let Some(table) = table else {
                return Ok(f64::from(default));
            };
            match table.get::<Option<f64>>(name)? {
                None => Ok(f64::from(default)),
                Some(value) if value.is_finite() => Ok(value),
                Some(_) => Err(mlua::Error::runtime(format!(
                    "pip: {name} must be a number"
                ))),
            }
        };
        let width = number("width", defaults.width)?.clamp(MIN_WIDTH, MAX_WIDTH);
        let height = number("height", defaults.height)?.clamp(MIN_HEIGHT, MAX_HEIGHT);
        let min_width = number("min_width", defaults.min_width)?.clamp(MIN_WIDTH_FLOOR, width);
        let min_height = number("min_height", defaults.min_height)?.clamp(MIN_HEIGHT_FLOOR, height);
        Ok(Self {
            width: width as f32,
            height: height as f32,
            min_width: min_width as f32,
            min_height: min_height as f32,
        })
    }
}

pub(super) struct PipSlot {
    pub(super) options: PipOptions,
    pub(super) draw: Function,
}

/// What the app tracks about the window: which plugin's picture-in-picture
/// the native window shows (`None` while it is the main or mini window) and
/// where the person left it.
#[derive(Default)]
pub struct PipShown {
    native: Option<(String, PipOptions)>,
    geometry: Geometry,
}

/// What a new native window needs to open as the picture-in-picture window.
#[derive(Clone, Debug, PartialEq)]
pub struct PipWindow {
    pub size: Vec2,
    pub min_size: Vec2,
    pub position: Option<[f32; 2]>,
    pub storage_path: PathBuf,
}

/// Adds `spotifast.pip` to the `spotifast` table.
pub(super) fn install(
    lua: &Lua,
    api: &Table,
    plugin_id: &str,
    link: &Link,
    registry: &Rc<Registry>,
) -> mlua::Result<()> {
    let pip = lua.create_table()?;
    let store = Rc::clone(registry);
    pip.set(
        "set",
        lua.create_function(move |_, (options, draw): (Option<Table>, Function)| {
            let options = PipOptions::parse(options.as_ref())?;
            *store.pip.borrow_mut() = Some(PipSlot { options, draw });
            Ok(())
        })?,
    )?;
    // `None` toggles.
    let switch = |wanted: Option<bool>| {
        let store = Rc::clone(registry);
        let (nav, id) = (link.nav().clone(), plugin_id.to_owned());
        move |_: &Lua, ()| -> mlua::Result<()> {
            let open = wanted.unwrap_or_else(|| !nav.pip_is_open(&id));
            if open && !store.has(Surface::Pip) {
                return Err(mlua::Error::runtime(
                    "pip: register one first with spotifast.pip.set(options, draw)",
                ));
            }
            nav.set_pip(&id, open);
            Ok(())
        }
    };
    pip.set("open", lua.create_function(switch(Some(true)))?)?;
    pip.set("close", lua.create_function(switch(Some(false)))?)?;
    pip.set("toggle", lua.create_function(switch(None))?)?;
    let (nav, id) = (link.nav().clone(), plugin_id.to_owned());
    pip.set(
        "is_open",
        lua.create_function(move |_, ()| Ok(nav.pip_is_open(&id)))?,
    )?;
    api.set("pip", pip)
}

/// Whether the native window is the picture-in-picture window.
pub fn pip_window(app: &App) -> bool {
    app.plugins.pip.native.is_some()
}

/// Makes the app think its native window is the picture-in-picture window.
#[cfg(test)]
pub fn pretend_pip_window(app: &mut App) {
    app.plugins.pip.native = Some(("test".to_owned(), PipOptions::default()));
}

/// The window to open instead of the main or mini window, while a plugin's
/// picture-in-picture is open: its remembered size and position, so it
/// opens where it was without moving after the first frame.
pub fn pip_wanted(app: &App) -> Option<PipWindow> {
    let (_, options) = app.plugins.pip_open()?;
    Some(window_for(
        options,
        app.plugins.pip.geometry,
        &app.dirs.cache,
    ))
}

fn window_for(options: PipOptions, geometry: Geometry, cache: &Path) -> PipWindow {
    let size = geometry
        .size
        .map_or_else(|| options.size(), |[width, height]| vec2(width, height))
        .max(options.min_size());
    PipWindow {
        size,
        min_size: options.min_size(),
        position: geometry.position,
        storage_path: cache.join("pip.ron"),
    }
}

/// Records which kind of window the app just opened.
pub fn pip_attached(app: &mut App, shown: bool) {
    app.plugins.pip.native = if shown { app.plugins.pip_open() } else { None };
}

/// The window's ground colour: opaque dark, so nothing flashes white.
pub fn pip_clear_color() -> [f32; 4] {
    Palette::dark().window.to_normalized_gamma_f32()
}

/// Follows the window's size and position while it is the picture-in-picture
/// window, so it reopens where it was. True when it handled this.
pub fn remember_pip_geometry(app: &mut App, ctx: &Context) -> bool {
    if app.plugins.pip.native.is_none() {
        return false;
    }
    app.plugins.pip.geometry.remember(ctx);
    true
}

/// Once per logic pass: makes the native window the kind the plugins want.
/// Opening or closing the picture-in-picture window replaces the native
/// window (the app closes it and the shell opens the other kind, as for the
/// mini player); another plugin taking over keeps the window.
pub fn pip_sync(app: &mut App, ctx: &Context) {
    let wanted = app.plugins.pip_open();
    let shown = app.plugins.pip.native.clone();
    if shown.is_some()
        && !app.switch_intent
        && !app.hide_intent
        && !app.quit_requested
        && ctx.input(|input| input.viewport().close_requested())
    {
        // The window is closing by itself: come back as the previous one
        // instead of quitting.
        app.plugins.close_pip();
        app.switch_intent = true;
        return;
    }
    if app.window_hidden {
        // No window to put it in; a plugin asking now is not kept waiting.
        if wanted.is_some() {
            app.plugins.close_pip();
        }
        return;
    }
    if app.switch_intent {
        return;
    }
    match (wanted, shown) {
        (None, None) => {}
        (Some(wanted), Some(shown)) if wanted == shown => {}
        (Some(wanted), Some(_)) => {
            ctx.send_viewport_cmd(ViewportCommand::MinInnerSize(wanted.1.min_size()));
            app.plugins.pip.native = Some(wanted);
        }
        (wanted, _) => {
            if ctx.input(|input| input.viewport().minimized == Some(true)) {
                return;
            }
            if wanted.is_some() && app.lyrics_fullscreen.is_some() {
                app.plugins.close_pip();
                return;
            }
            app.switch_intent = true;
            ctx.send_viewport_cmd(ViewportCommand::Close);
        }
    }
}

/// The edge and corner zones that start a resize, with the pointer they
/// show. Corners come first so they win over the edges they overlap.
fn resize_zones(rect: Rect) -> [(Rect, ResizeDirection, CursorIcon); 8] {
    let corner = |x: f32, y: f32| Rect::from_min_size(Pos2::new(x, y), vec2(CORNER, CORNER));
    let (left, top) = (rect.left(), rect.top());
    let (right, bottom) = (rect.right() - CORNER, rect.bottom() - CORNER);
    let inner_width = (rect.width() - 2.0 * CORNER).max(0.0);
    let inner_height = (rect.height() - 2.0 * CORNER).max(0.0);
    [
        (
            corner(left, top),
            ResizeDirection::NorthWest,
            CursorIcon::ResizeNwSe,
        ),
        (
            corner(right, top),
            ResizeDirection::NorthEast,
            CursorIcon::ResizeNeSw,
        ),
        (
            corner(left, bottom),
            ResizeDirection::SouthWest,
            CursorIcon::ResizeNeSw,
        ),
        (
            corner(right, bottom),
            ResizeDirection::SouthEast,
            CursorIcon::ResizeNwSe,
        ),
        (
            Rect::from_min_size(Pos2::new(left + CORNER, top), vec2(inner_width, EDGE)),
            ResizeDirection::North,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_size(
                Pos2::new(left + CORNER, rect.bottom() - EDGE),
                vec2(inner_width, EDGE),
            ),
            ResizeDirection::South,
            CursorIcon::ResizeVertical,
        ),
        (
            Rect::from_min_size(Pos2::new(left, top + CORNER), vec2(EDGE, inner_height)),
            ResizeDirection::West,
            CursorIcon::ResizeHorizontal,
        ),
        (
            Rect::from_min_size(
                Pos2::new(rect.right() - EDGE, top + CORNER),
                vec2(EDGE, inner_height),
            ),
            ResizeDirection::East,
            CursorIcon::ResizeHorizontal,
        ),
    ]
}

/// Draws the whole picture-in-picture window: the plugin's callback fills
/// it, a press anywhere the plugin did not claim moves it, its edges resize
/// it, Esc closes it and Space plays or pauses.
pub fn pip(app: &mut App, ui: &mut egui::Ui) {
    let ctx = ui.ctx().clone();
    let rect = ui.max_rect();
    keys(app, &ctx);
    let palette = app.plugins.map_palette(Palette::dark());
    ui.painter().rect_filled(rect, 0.0, Palette::dark().window);
    // Under the plugin's own hit areas, which are added later and win.
    let backdrop = ui.interact(rect, Id::unique("plugin-pip-move"), Sense::drag());
    if backdrop.drag_started_by(PointerButton::Primary) {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
    if let Some((plugin, _)) = app.plugins.pip_open() {
        let art = app.backend.art();
        app.plugins.draw_surface(&plugin, |runtime, now_art| {
            ui.scope_builder(UiBuilder::new().max_rect(rect), |ui| {
                ui.set_clip_rect(rect.intersect(ui.clip_rect()));
                theme::apply_local(ui, &palette);
                runtime.draw(
                    Surface::Pip,
                    Target {
                        ui,
                        palette,
                        art,
                        now_art,
                        skin: None,
                    },
                )
            })
            .inner
        });
    }
    resize_edges(ui, &ctx, rect);
    super::surfaces::schedule_repaint(&ctx, &app.plugins);
    if app.plugins.pip_open().is_none() {
        // The plugin closed or failed: the next logic pass swaps the window
        // back.
        ctx.request_repaint();
    }
}

fn resize_edges(ui: &mut egui::Ui, ctx: &Context, rect: Rect) {
    for (index, (zone, direction, cursor)) in resize_zones(rect).into_iter().enumerate() {
        let response = ui.interact(
            zone,
            Id::unique(("plugin-pip-resize", index)),
            Sense::drag(),
        );
        if response.hovered() || response.dragged() {
            ctx.set_cursor_icon(cursor);
        }
        if response.drag_started_by(PointerButton::Primary) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

fn keys(app: &mut App, ctx: &Context) {
    if ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Escape)) {
        app.plugins.close_pip();
        ctx.request_repaint();
        return;
    }
    if !ctx.text_edit_focused()
        && ctx.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Space))
    {
        app.actions.push(Action::TogglePlay);
    }
    crate::plugins::handle_keys(app, ctx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_window_opens_at_its_remembered_size_and_position() {
        let options = PipOptions::default();
        let remembered = Geometry {
            size: Some([500.0, 320.0]),
            position: Some([40.0, 60.0]),
            maximized: false,
        };
        let window = window_for(options, remembered, Path::new("cache"));
        assert_eq!(window.size, vec2(500.0, 320.0));
        assert_eq!(window.position, Some([40.0, 60.0]));
        assert_eq!(window.min_size, options.min_size());
        assert_eq!(window.storage_path, Path::new("cache").join("pip.ron"));
    }

    #[test]
    fn a_window_never_opened_uses_the_plugins_size_and_a_small_one_grows_to_the_minimum() {
        let options = PipOptions::default();
        let fresh = window_for(options, Geometry::default(), Path::new("cache"));
        assert_eq!(fresh.size, options.size());
        assert_eq!(fresh.position, None);
        let tiny = Geometry {
            size: Some([50.0, 20.0]),
            ..Geometry::default()
        };
        assert_eq!(
            window_for(options, tiny, Path::new("cache")).size,
            options.min_size()
        );
    }

    #[test]
    fn resize_zones_cover_the_edges_and_corners_of_the_window() {
        let rect = Rect::from_min_size(Pos2::ZERO, vec2(300.0, 200.0));
        let zones = resize_zones(rect);
        let direction_at = |point: Pos2| {
            zones
                .iter()
                .find(|(zone, ..)| zone.contains(point))
                .map(|(_, direction, _)| *direction)
        };
        assert_eq!(
            direction_at(Pos2::new(2.0, 2.0)),
            Some(ResizeDirection::NorthWest)
        );
        assert_eq!(
            direction_at(Pos2::new(298.0, 198.0)),
            Some(ResizeDirection::SouthEast)
        );
        assert_eq!(
            direction_at(Pos2::new(150.0, 1.0)),
            Some(ResizeDirection::North)
        );
        assert_eq!(
            direction_at(Pos2::new(150.0, 199.0)),
            Some(ResizeDirection::South)
        );
        assert_eq!(
            direction_at(Pos2::new(1.0, 100.0)),
            Some(ResizeDirection::West)
        );
        assert_eq!(
            direction_at(Pos2::new(299.0, 100.0)),
            Some(ResizeDirection::East)
        );
        assert_eq!(direction_at(Pos2::new(150.0, 100.0)), None);
    }
}
