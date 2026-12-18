//! The drawing API: an immediate-mode `ui` and `painter` handed to a plugin's
//! draw callbacks, for the full-window overlay, the plugin panel, plugin pages
//! and the mini-player window.
//!
//! Both objects are Lua userdata created inside an mlua scope, so they only
//! exist for the duration of the callback; a plugin that keeps one gets an
//! error when it uses it later. Images go through the app's own art loader
//! and cache.

mod anim;
mod blur_atlas;
mod canvas;
pub(crate) use canvas::frame_dt;
mod glyphs;
mod hold;
mod hook;
mod pacing;
mod pip;
mod slots;
mod surfaces;
mod value;
mod wash;
mod windows;

#[cfg(test)]
mod tests;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use mlua::{Function, Lua, Table};

use super::player::Link;

pub use hook::{SlotOpen, slot_begin, slot_end, slot_replaced};
#[cfg(test)]
pub use pip::pretend_pip_window;
pub use pip::{
    PipOptions, PipShown, PipWindow, pip, pip_attached, pip_clear_color, pip_sync, pip_wanted,
    pip_window, remember_pip_geometry,
};
pub use slots::Slot;
pub use surfaces::{backdrop, mini_window, mini_windows_drawn, overlay, page, panel};
pub use windows::NavState;

pub use canvas::MiniSkin;
pub(super) use canvas::{Images, Target, call};
pub(super) use slots::{Mode, Placement};

const MAX_TITLE_CHARS: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Backdrop,
    Overlay,
    Panel,
    Page,
    Mini,
    Pip,
}

/// How opaque the window, panels and surfaces stay over a backdrop unless
/// the plugin says otherwise.
const DEFAULT_BACKDROP_OPACITY: f32 = 0.6;
const MIN_BACKDROP_OPACITY: f32 = 0.1;

struct BackdropSlot {
    draw: Function,
    opacity: f32,
}

struct PanelSlot {
    title: String,
    draw: Function,
}

struct MiniSlot {
    height: u32,
    draw: Function,
    /// The title on the skin's frame, when the window asked for one.
    frame: Option<String>,
}

/// The draw callbacks one plugin registered.
#[derive(Default)]
pub struct Registry {
    backdrop: RefCell<Option<BackdropSlot>>,
    overlay: RefCell<Option<Function>>,
    panel: RefCell<Option<PanelSlot>>,
    slots: RefCell<HashMap<(Slot, Mode), Function>>,
    anim: anim::Anim,
    images: Rc<RefCell<Images>>,
    wash: Rc<RefCell<wash::Wash>>,
    record: Rc<RefCell<hold::Record>>,
    held: RefCell<hold::Held>,
    /// Counts the plugin's event handlers run, which may change what it draws.
    generation: Cell<u64>,
    page: RefCell<Option<PanelSlot>>,
    mini: RefCell<Option<MiniSlot>>,
    pip: RefCell<Option<pip::PipSlot>>,
}

impl Registry {
    pub fn has(&self, surface: Surface) -> bool {
        match surface {
            Surface::Backdrop => self.backdrop.borrow().is_some(),
            Surface::Overlay => self.overlay.borrow().is_some(),
            Surface::Panel => self.panel.borrow().is_some(),
            Surface::Page => self.page.borrow().is_some(),
            Surface::Mini => self.mini.borrow().is_some(),
            Surface::Pip => self.pip.borrow().is_some(),
        }
    }

    pub fn function(&self, surface: Surface) -> Option<Function> {
        match surface {
            Surface::Backdrop => self
                .backdrop
                .borrow()
                .as_ref()
                .map(|slot| slot.draw.clone()),
            Surface::Overlay => self.overlay.borrow().clone(),
            Surface::Panel => self.panel.borrow().as_ref().map(|slot| slot.draw.clone()),
            Surface::Page => self.page.borrow().as_ref().map(|slot| slot.draw.clone()),
            Surface::Mini => self.mini.borrow().as_ref().map(|slot| slot.draw.clone()),
            Surface::Pip => self.pip.borrow().as_ref().map(|slot| slot.draw.clone()),
        }
    }

    /// How opaque the window, panels and surfaces stay while this plugin
    /// draws a backdrop.
    pub fn backdrop_opacity(&self) -> Option<f32> {
        self.backdrop.borrow().as_ref().map(|slot| slot.opacity)
    }

    pub fn panel_title(&self) -> Option<String> {
        self.panel.borrow().as_ref().map(|slot| slot.title.clone())
    }

    fn set_slot(&self, slot: Slot, mode: Mode, function: Function) {
        self.slots.borrow_mut().insert((slot, mode), function);
    }

    pub fn has_slot(&self, slot: Slot, mode: Mode) -> bool {
        self.slots.borrow().contains_key(&(slot, mode))
    }

    pub fn slot_function(&self, slot: Slot, mode: Mode) -> Option<Function> {
        self.slots.borrow().get(&(slot, mode)).cloned()
    }

    /// Starts a frame of this plugin's drawing: its animations read the
    /// frame's clock and the reduced-motion preference.
    pub fn begin_frame(&self, ctx: &egui::Context) {
        let now = ctx.input(|input| input.time);
        self.anim.begin_frame(now, crate::motion::reduced(ctx));
    }

    /// Marks that what follows (event handlers) runs between frames.
    pub fn leave_frame(&self) {
        self.anim.leave_frame();
        self.generation.set(self.generation.get().wrapping_add(1));
    }

    /// Runs `draw` for `key` (a surface or slot part) in `ui`, or puts its
    /// last drawing back when that may stand in for it. `draw` answers false
    /// when the plugin declined to draw.
    pub fn draw_or_reuse<E>(
        &self,
        key: &str,
        ui: &mut egui::Ui,
        draw: impl FnOnce(&mut egui::Ui) -> Result<bool, E>,
    ) -> Result<bool, E> {
        let generation = self.generation.get();
        if let Some(answer) = self.held.borrow().reuse(key, ui, generation) {
            crate::profile::reused(key);
            return Ok(answer);
        }
        self.record.borrow_mut().start();
        let pending = hold::Held::begin(ui);
        let started = std::time::Instant::now();
        let outcome = draw(ui);
        crate::profile::drawn(key, started.elapsed());
        let mut held = self.held.borrow_mut();
        match &outcome {
            Ok(answer) => held.keep(
                key,
                pending,
                ui,
                &self.record.borrow(),
                generation,
                self.anim.wanted_in_draw(),
                *answer,
            ),
            Err(_) => held.forget(key),
        }
        outcome
    }

    /// Drops what the plugin keeps of the egui context it drew in -- its
    /// wash and the drawings held for reuse, whose meshes name that context's
    /// textures -- for a new window with a context of its own. That window's
    /// clock starts over too, so animations and held drawings forget theirs.
    pub fn forget_textures(&self) {
        self.anim.forget_clock();
        self.wash.borrow_mut().forget_textures();
        self.held.borrow_mut().forget_all();
    }

    pub(super) fn record(&self) -> Rc<RefCell<hold::Record>> {
        Rc::clone(&self.record)
    }

    /// In how many seconds the plugin wants its next frame, when it is
    /// animating or asked for one since the last call.
    pub fn take_repaint(&self) -> Option<f64> {
        self.anim.take_wanted()
    }

    pub(super) fn images(&self) -> Rc<RefCell<Images>> {
        Rc::clone(&self.images)
    }

    pub(super) fn wash(&self) -> Rc<RefCell<wash::Wash>> {
        Rc::clone(&self.wash)
    }

    pub fn page_title(&self) -> Option<String> {
        self.page.borrow().as_ref().map(|slot| slot.title.clone())
    }

    pub fn mini_height(&self) -> Option<u32> {
        self.mini.borrow().as_ref().map(|slot| slot.height)
    }

    /// The title of the skin frame around the mini-player window, when the
    /// plugin asked for the frame.
    pub fn mini_frame(&self) -> Option<String> {
        self.mini
            .borrow()
            .as_ref()
            .and_then(|slot| slot.frame.clone())
    }

    pub fn pip_options(&self) -> Option<PipOptions> {
        self.pip.borrow().as_ref().map(|slot| slot.options)
    }
}

#[derive(Default)]
struct PanelShared {
    owner: Option<String>,
    opened: bool,
    width: f32,
}

/// The right-hand plugin panel, shared by every plugin: at most one plugin
/// shows its panel at a time.
#[derive(Clone, Default)]
pub struct PanelState(Rc<RefCell<PanelShared>>);

impl PanelState {
    pub fn owner(&self) -> Option<String> {
        self.0.borrow().owner.clone()
    }

    fn open(&self, plugin: &str) {
        let mut slot = self.0.borrow_mut();
        slot.owner = Some(plugin.to_owned());
        slot.opened = true;
    }

    pub fn close(&self) {
        let mut slot = self.0.borrow_mut();
        slot.owner = None;
        slot.opened = false;
    }

    fn is_open_for(&self, plugin: &str) -> bool {
        self.0.borrow().owner.as_deref() == Some(plugin)
    }

    /// Whether a plugin opened the panel since the last call.
    pub fn take_opened(&self) -> bool {
        std::mem::take(&mut self.0.borrow_mut().opened)
    }

    /// The width the person gave the panel; 0 until they drag it.
    pub fn width(&self) -> f32 {
        self.0.borrow().width
    }

    pub fn set_width(&self, width: f32) {
        self.0.borrow_mut().width = width;
    }
}

/// Adds `spotifast.overlay`, `spotifast.panel`, `spotifast.slot` and the
/// animation helpers to the `spotifast` table and returns the registry they
/// fill.
pub fn install(lua: &Lua, plugin_id: &str, link: &Link) -> mlua::Result<Rc<Registry>> {
    let registry = Rc::new(Registry::default());
    let api: Table = lua.globals().get("spotifast")?;

    let store = Rc::clone(&registry);
    api.set(
        "overlay",
        lua.create_function(move |_, draw: Function| {
            *store.overlay.borrow_mut() = Some(draw);
            Ok(())
        })?,
    )?;

    let store = Rc::clone(&registry);
    api.set(
        "backdrop",
        lua.create_function(move |_, (draw, options): (Function, Option<Table>)| {
            let opacity = match &options {
                Some(options) => options.get::<Option<f32>>("opacity")?,
                None => None,
            };
            let opacity = match opacity {
                Some(value) if value.is_finite() => value.clamp(MIN_BACKDROP_OPACITY, 1.0),
                Some(_) => return Err(mlua::Error::runtime("backdrop: opacity must be a number")),
                None => DEFAULT_BACKDROP_OPACITY,
            };
            *store.backdrop.borrow_mut() = Some(BackdropSlot { draw, opacity });
            Ok(())
        })?,
    )?;

    let panel = lua.create_table()?;
    let store = Rc::clone(&registry);
    panel.set(
        "set",
        lua.create_function(move |_, (title, draw): (String, Function)| {
            let title = title.chars().take(MAX_TITLE_CHARS).collect();
            *store.panel.borrow_mut() = Some(PanelSlot { title, draw });
            Ok(())
        })?,
    )?;

    let opener = Opener {
        registry: Rc::clone(&registry),
        state: link.panel().clone(),
        id: plugin_id.to_owned(),
    };
    let open = Rc::new(opener);
    let call = Rc::clone(&open);
    panel.set("open", lua.create_function(move |_, ()| call.open())?)?;

    let (state, id) = (link.panel().clone(), plugin_id.to_owned());
    panel.set(
        "close",
        lua.create_function(move |_, ()| {
            if state.is_open_for(&id) {
                state.close();
            }
            Ok(())
        })?,
    )?;

    panel.set(
        "toggle",
        lua.create_function(move |_, ()| {
            if open.state.is_open_for(&open.id) {
                open.state.close();
                Ok(())
            } else {
                open.open()
            }
        })?,
    )?;

    let (state, id) = (link.panel().clone(), plugin_id.to_owned());
    panel.set(
        "is_open",
        lua.create_function(move |_, ()| Ok(state.is_open_for(&id)))?,
    )?;
    api.set("panel", panel)?;
    slots::install(lua, &registry)?;
    anim::install(lua, &registry.anim)?;
    windows::install(lua, &api, plugin_id, link, &registry)?;
    Ok(registry)
}

struct Opener {
    registry: Rc<Registry>,
    state: PanelState,
    id: String,
}

impl Opener {
    fn open(&self) -> mlua::Result<()> {
        if !self.registry.has(Surface::Panel) {
            return Err(mlua::Error::runtime(
                "panel: register one first with spotifast.panel.set(title, draw)",
            ));
        }
        self.state.open(&self.id);
        Ok(())
    }
}
