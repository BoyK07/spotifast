//! Plugin pages and the mini-player window: what a plugin registers for
//! them and the navigation state the host reads back.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};

use super::{MAX_TITLE_CHARS, MiniSlot, PanelSlot, Registry, Surface};
use crate::plugins::player::Link;

/// The mini-player window's height in skin pixels; the player is 275 wide.
pub const MINI_MIN_HEIGHT: u32 = 24;
pub const MINI_MAX_HEIGHT: u32 = 480;
/// A window in the skin's frame keeps room for the frame's title bar, sides
/// and bottom.
pub const MINI_FRAMED_MIN_HEIGHT: u32 = crate::skin::generic::STRIP_MIN_HEIGHT;
/// The frame spells its title with the skin's letters, A to Z and gaps.
const MAX_FRAME_TITLE_CHARS: usize = 24;

/// The frame title `mini.set`'s options ask for: `{ frame = true,
/// title = "Lyrics" }` frames the window, an absent `frame` leaves it bare.
fn frame_title(options: Option<&Table>) -> mlua::Result<Option<String>> {
    let Some(options) = options else {
        return Ok(None);
    };
    match options.get::<Value>("frame")? {
        Value::Boolean(true) => {}
        Value::Nil | Value::Boolean(false) => return Ok(None),
        _ => return Err(mlua::Error::runtime("mini: frame must be true or false")),
    }
    let title: Option<String> = options
        .get("title")
        .map_err(|_| mlua::Error::runtime("mini: title must be a string"))?;
    Ok(Some(
        title
            .unwrap_or_default()
            .chars()
            .take(MAX_FRAME_TITLE_CHARS)
            .collect(),
    ))
}

/// What plugins ask of navigation and of the mini-player window, shared
/// between the host and the Lua states.
#[derive(Clone, Default)]
pub struct NavState(Rc<RefCell<Nav>>);

#[derive(Default)]
struct Nav {
    page_requests: Vec<String>,
    mini_open: HashSet<String>,
    /// Plugins that opened or closed their window since the last read.
    mini_changed: HashSet<String>,
    /// The plugin whose picture-in-picture window is open; one at a time.
    pip_owner: Option<String>,
}

impl NavState {
    fn request_page(&self, plugin: &str) {
        let mut nav = self.0.borrow_mut();
        if !nav.page_requests.iter().any(|id| id == plugin) {
            nav.page_requests.push(plugin.to_owned());
        }
    }

    /// The plugins that asked to have their page shown since the last call.
    pub fn take_page_requests(&self) -> Vec<String> {
        std::mem::take(&mut self.0.borrow_mut().page_requests)
    }

    pub fn mini_is_open(&self, plugin: &str) -> bool {
        self.0.borrow().mini_open.contains(plugin)
    }

    /// Sets the window's state without counting it as the plugin's choice.
    pub fn seed_mini(&self, plugin: &str, open: bool) {
        let mut nav = self.0.borrow_mut();
        if open {
            nav.mini_open.insert(plugin.to_owned());
        } else {
            nav.mini_open.remove(plugin);
        }
    }

    /// Closes the window from the host's side, as the plugin's `close()`
    /// would, so the choice is remembered.
    pub fn close_mini(&self, plugin: &str) {
        self.set_mini(plugin, false);
    }

    fn set_mini(&self, plugin: &str, open: bool) {
        let mut nav = self.0.borrow_mut();
        let changed = if open {
            nav.mini_open.insert(plugin.to_owned())
        } else {
            nav.mini_open.remove(plugin)
        };
        if changed {
            nav.mini_changed.insert(plugin.to_owned());
        }
    }

    /// The windows plugins opened (true) or closed (false) since the last
    /// call.
    pub fn take_mini_changes(&self) -> Vec<(String, bool)> {
        let mut nav = self.0.borrow_mut();
        let changed = std::mem::take(&mut nav.mini_changed);
        changed
            .into_iter()
            .map(|id| {
                let open = nav.mini_open.contains(&id);
                (id, open)
            })
            .collect()
    }
}

impl NavState {
    /// Opens `plugin`'s picture-in-picture window, closing any other's, or
    /// closes it when it is the one open.
    pub(super) fn set_pip(&self, plugin: &str, open: bool) {
        let mut nav = self.0.borrow_mut();
        if open {
            nav.pip_owner = Some(plugin.to_owned());
        } else if nav.pip_owner.as_deref() == Some(plugin) {
            nav.pip_owner = None;
        }
    }

    pub fn pip_owner(&self) -> Option<String> {
        self.0.borrow().pip_owner.clone()
    }

    pub fn pip_is_open(&self, plugin: &str) -> bool {
        self.0.borrow().pip_owner.as_deref() == Some(plugin)
    }

    /// Closes the picture-in-picture window whoever owns it.
    pub fn close_pip(&self) {
        self.0.borrow_mut().pip_owner = None;
    }
}

/// Adds `spotifast.page`, `spotifast.mini` and `spotifast.pip` to the
/// `spotifast` table.
pub fn install(
    lua: &Lua,
    api: &Table,
    plugin_id: &str,
    link: &Link,
    registry: &Rc<Registry>,
) -> mlua::Result<()> {
    install_page(lua, api, plugin_id, link, registry)?;
    install_mini(lua, api, plugin_id, link, registry)?;
    super::pip::install(lua, api, plugin_id, link, registry)
}

fn install_page(
    lua: &Lua,
    api: &Table,
    plugin_id: &str,
    link: &Link,
    registry: &Rc<Registry>,
) -> mlua::Result<()> {
    let page = lua.create_table()?;
    let store = Rc::clone(registry);
    page.set(
        "set",
        lua.create_function(move |_, (title, draw): (String, Function)| {
            let title = title.chars().take(MAX_TITLE_CHARS).collect();
            *store.page.borrow_mut() = Some(PanelSlot { title, draw });
            Ok(())
        })?,
    )?;
    let store = Rc::clone(registry);
    let (nav, id) = (link.nav().clone(), plugin_id.to_owned());
    page.set(
        "open",
        lua.create_function(move |_, ()| {
            if !store.has(Surface::Page) {
                return Err(mlua::Error::runtime(
                    "page: register one first with spotifast.page.set(title, draw)",
                ));
            }
            nav.request_page(&id);
            Ok(())
        })?,
    )?;
    api.set("page", page)
}

fn install_mini(
    lua: &Lua,
    api: &Table,
    plugin_id: &str,
    link: &Link,
    registry: &Rc<Registry>,
) -> mlua::Result<()> {
    let mini = lua.create_table()?;
    let store = Rc::clone(registry);
    mini.set(
        "set",
        lua.create_function(
            move |_, (height, draw, options): (f64, Function, Option<Table>)| {
                if !height.is_finite() {
                    return Err(mlua::Error::runtime("mini: height must be a number"));
                }
                let frame = frame_title(options.as_ref())?;
                let lowest = if frame.is_some() {
                    MINI_FRAMED_MIN_HEIGHT
                } else {
                    MINI_MIN_HEIGHT
                };
                let height = height.clamp(lowest.into(), MINI_MAX_HEIGHT.into());
                *store.mini.borrow_mut() = Some(MiniSlot {
                    height: height.round() as u32,
                    draw,
                    frame,
                });
                Ok(())
            },
        )?,
    )?;
    // `None` toggles.
    let switch = |wanted: Option<bool>| {
        let store = Rc::clone(registry);
        let (nav, id) = (link.nav().clone(), plugin_id.to_owned());
        move |_: &Lua, ()| -> mlua::Result<()> {
            let open = wanted.unwrap_or_else(|| !nav.mini_is_open(&id));
            if open && !store.has(Surface::Mini) {
                return Err(mlua::Error::runtime(
                    "mini: register one first with spotifast.mini.set(height, draw)",
                ));
            }
            nav.set_mini(&id, open);
            Ok(())
        }
    };
    mini.set("open", lua.create_function(switch(Some(true)))?)?;
    mini.set("close", lua.create_function(switch(Some(false)))?)?;
    mini.set("toggle", lua.create_function(switch(None))?)?;
    let (nav, id) = (link.nav().clone(), plugin_id.to_owned());
    mini.set(
        "is_open",
        lua.create_function(move |_, ()| Ok(nav.mini_is_open(&id)))?,
    )?;
    api.set("mini", mini)
}
