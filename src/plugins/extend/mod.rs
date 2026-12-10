//! Extension points a plugin can add to the app: playbar and top-bar
//! buttons, context-menu items, keyboard shortcuts and simple modal dialogs,
//! built-in buttons it can hide and built-in features it switches on.
//!
//! A plugin only registers Lua callbacks here. The app's own UI code draws
//! the buttons and menu items, matches the keys and shows the dialogs, and
//! calls the callbacks back; what a callback does to the player still goes
//! through [`super::Control`] and so the app's own actions.

mod keys;
mod ui;

#[cfg(test)]
mod tests;

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;

use mlua::{Function, Lua, Table};

use crate::theme::Icon;

pub use keys::Combo;
pub use ui::{
    BUTTON_EDGE, button, buttons_width, context_menu, dialogs, handle_keys, playbar_buttons,
    press_button, topbar_buttons,
};

const MAX_BUTTONS_PER_PLACE: usize = 3;
const MAX_MENU_ITEMS_PER_TARGET: usize = 4;
const MAX_SHORTCUTS: usize = 16;
const MAX_PENDING_DIALOGS: usize = 4;
const MAX_LABEL_CHARS: usize = 40;
const MAX_TOOLTIP_CHARS: usize = 80;
const MAX_DIALOG_CHARS: usize = 400;
const MAX_INPUT_CHARS: usize = 200;

/// A fixed list of names a plugin may pass to `spotifast.hide` or
/// `spotifast.enable`.
trait Named: Copy + 'static {
    const ALL: &'static [(&'static str, Self)];

    fn parse(name: &str) -> Option<Self> {
        Self::ALL
            .iter()
            .find(|(known, _)| *known == name)
            .map(|(_, item)| *item)
    }

    fn names() -> String {
        Self::ALL
            .iter()
            .map(|(name, _)| *name)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

/// A built-in part of the app a plugin may hide while it runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    /// The MilkDrop button in the top bar.
    Milkdrop,
}

impl Named for Builtin {
    const ALL: &'static [(&'static str, Self)] = &[("milkdrop", Self::Milkdrop)];
}

/// A built-in feature that stays off until a plugin switches it on, and off
/// again when that plugin stops.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Feature {
    /// Profile pages: the top-bar menu entry, owner and friend names that
    /// open one, and `spotify:user:` links.
    Profiles,
    /// Spotify DJ: its card, its playlist and its spoken parts.
    Dj,
}

impl Named for Feature {
    const ALL: &'static [(&'static str, Self)] = &[("profiles", Self::Profiles), ("dj", Self::Dj)];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Playbar,
    Topbar,
}

/// Which context menus an item appears in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuTarget {
    /// Tracks and episodes.
    Track,
    /// Albums, artists, playlists and shows.
    Context,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DialogKind {
    Message,
    Confirm,
    Input,
}

/// How the person closed a dialog.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    Ok,
    Yes,
    No,
    Text(String),
    Cancel,
}

/// Something the person did that runs plugin code. The views only queue
/// these; the host runs them after the frame is drawn.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Call {
    Button {
        plugin: String,
        index: usize,
    },
    Menu {
        plugin: String,
        index: usize,
        uri: String,
    },
    Shortcut {
        plugin: String,
        index: usize,
    },
    Answer {
        plugin: String,
        answer: Answer,
    },
    TurnOff {
        plugin: String,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ButtonView {
    pub plugin: String,
    pub plugin_name: String,
    pub index: usize,
    pub label: String,
    pub tooltip: String,
    pub icon: Option<Icon>,
    /// How long the button stays in a narrowing player bar: the higher, the
    /// later it moves into the overflow menu.
    pub priority: u8,
}

/// The priority of a playbar button whose plugin gave none: it stays longer
/// than the DJ button and goes before the listening activity button.
pub const DEFAULT_PRIORITY: u8 = 40;
const MAX_PRIORITY: f64 = 100.0;

/// The icons a plugin may draw in place of a button's text, by name.
const PLUGIN_ICONS: [(&str, Icon); 3] = [
    ("picture-in-picture", Icon::PictureInPicture),
    ("headphones", Icon::Headphones),
    ("sparkles", Icon::Sparkles),
];

fn plugin_icon(name: &str) -> mlua::Result<Icon> {
    PLUGIN_ICONS
        .iter()
        .find(|(known, _)| *known == name)
        .map(|(_, icon)| *icon)
        .ok_or_else(|| {
            let names: Vec<&str> = PLUGIN_ICONS.iter().map(|(name, _)| *name).collect();
            mlua::Error::runtime(format!(
                "unknown button icon {name:?}; use one of {}",
                names.join(", ")
            ))
        })
}

/// What a plugin's button registration carries beyond its label.
fn button_options(options: Option<Table>) -> mlua::Result<(Option<Icon>, u8)> {
    let Some(options) = options else {
        return Ok((None, DEFAULT_PRIORITY));
    };
    let icon = options
        .get::<Option<String>>("icon")?
        .map(|name| plugin_icon(&name))
        .transpose()?;
    let priority = match options.get::<Option<f64>>("priority")? {
        Some(priority) if priority.is_finite() => priority.round().clamp(0.0, MAX_PRIORITY) as u8,
        Some(_) => return Err(mlua::Error::runtime("button priority must be a number")),
        None => DEFAULT_PRIORITY,
    };
    Ok((icon, priority))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuView {
    pub plugin: String,
    pub plugin_name: String,
    pub index: usize,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DialogView {
    pub plugin: String,
    pub plugin_name: String,
    pub kind: DialogKind,
    pub text: String,
    pub default: String,
}

/// How a registered button is shown.
pub struct ButtonLook {
    pub label: String,
    pub tooltip: String,
    pub icon: Option<Icon>,
    pub priority: u8,
}

struct Button {
    place: Place,
    label: String,
    tooltip: String,
    icon: Option<Icon>,
    priority: u8,
    on_click: Function,
}

struct MenuItem {
    target: MenuTarget,
    label: String,
    on_click: Function,
}

struct Shortcut {
    combo: Combo,
    on_press: Function,
}

struct Pending {
    kind: DialogKind,
    text: String,
    default: String,
    done: Option<Function>,
}

/// The extension points one plugin registered.
#[derive(Default)]
pub struct Registry {
    buttons: RefCell<Vec<Button>>,
    menu: RefCell<Vec<MenuItem>>,
    shortcuts: RefCell<Vec<Shortcut>>,
    dialogs: RefCell<VecDeque<Pending>>,
    hidden: RefCell<Vec<Builtin>>,
    enabled: RefCell<Vec<Feature>>,
}

impl Registry {
    pub fn enables(&self, feature: Feature) -> bool {
        self.enabled.borrow().contains(&feature)
    }

    /// The buttons for `place`, by their index in the registry.
    pub fn buttons(&self, place: Place) -> Vec<(usize, ButtonLook)> {
        self.buttons
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, button)| button.place == place)
            .map(|(index, button)| {
                (
                    index,
                    ButtonLook {
                        label: button.label.clone(),
                        tooltip: button.tooltip.clone(),
                        icon: button.icon,
                        priority: button.priority,
                    },
                )
            })
            .collect()
    }

    pub fn button_callback(&self, index: usize) -> Option<Function> {
        Some(self.buttons.borrow().get(index)?.on_click.clone())
    }

    /// `(index, label)` of the menu items for `target`.
    pub fn menu_items(&self, target: MenuTarget) -> Vec<(usize, String)> {
        self.menu
            .borrow()
            .iter()
            .enumerate()
            .filter(|(_, item)| item.target == target)
            .map(|(index, item)| (index, item.label.clone()))
            .collect()
    }

    pub fn menu_callback(&self, index: usize) -> Option<Function> {
        Some(self.menu.borrow().get(index)?.on_click.clone())
    }

    pub fn has_shortcuts(&self) -> bool {
        !self.shortcuts.borrow().is_empty()
    }

    pub fn shortcut(&self, key: egui::Key, command: bool, alt: bool, shift: bool) -> Option<usize> {
        self.shortcuts
            .borrow()
            .iter()
            .position(|shortcut| shortcut.combo.matches(key, command, alt, shift))
    }

    pub fn shortcut_callback(&self, index: usize) -> Option<Function> {
        Some(self.shortcuts.borrow().get(index)?.on_press.clone())
    }

    pub fn hides(&self, builtin: Builtin) -> bool {
        self.hidden.borrow().contains(&builtin)
    }

    pub fn front_dialog(&self) -> Option<(DialogKind, String, String)> {
        self.dialogs
            .borrow()
            .front()
            .map(|dialog| (dialog.kind, dialog.text.clone(), dialog.default.clone()))
    }

    /// Removes the dialog at the front of the queue and returns its kind and
    /// callback.
    pub fn close_front_dialog(&self) -> Option<(DialogKind, Option<Function>)> {
        let dialog = self.dialogs.borrow_mut().pop_front()?;
        Some((dialog.kind, dialog.done))
    }
}

/// Removes control characters and cuts `text` to `max` characters. Newlines
/// become spaces unless `multiline`.
fn clean(text: &str, max: usize, multiline: bool) -> String {
    text.chars()
        .map(|c| if c == '\n' && !multiline { ' ' } else { c })
        .filter(|c| !c.is_control() || (multiline && *c == '\n'))
        .take(max)
        .collect::<String>()
        .trim()
        .to_owned()
}

fn too_many(what: &str, max: usize) -> mlua::Error {
    mlua::Error::runtime(format!("too many {what} (at most {max})"))
}

fn non_empty(text: String, what: &str) -> mlua::Result<String> {
    if text.is_empty() {
        return Err(mlua::Error::runtime(format!("{what} must not be empty")));
    }
    Ok(text)
}

/// Adds `spotifast.button`, `spotifast.menu`, `spotifast.shortcut`,
/// `spotifast.dialog`, `spotifast.hide` and `spotifast.enable` and returns the
/// registry they fill.
pub fn install(lua: &Lua, plugin_id: &str) -> mlua::Result<Rc<Registry>> {
    let registry = Rc::new(Registry::default());
    let api: Table = lua.globals().get("spotifast")?;

    let button = lua.create_table()?;
    for (name, place) in [("playbar", Place::Playbar), ("topbar", Place::Topbar)] {
        let store = Rc::clone(&registry);
        button.set(
            name,
            lua.create_function(
                move |_,
                      (label, tooltip, on_click, options): (
                    String,
                    Option<String>,
                    Function,
                    Option<Table>,
                )| {
                    let mut buttons = store.buttons.borrow_mut();
                    if buttons.iter().filter(|b| b.place == place).count() >= MAX_BUTTONS_PER_PLACE
                    {
                        return Err(too_many("buttons", MAX_BUTTONS_PER_PLACE));
                    }
                    let label = non_empty(clean(&label, MAX_LABEL_CHARS, false), "button label")?;
                    let tooltip = clean(&tooltip.unwrap_or_default(), MAX_TOOLTIP_CHARS, false);
                    let (icon, priority) = button_options(options)?;
                    buttons.push(Button {
                        place,
                        label,
                        tooltip,
                        icon,
                        priority,
                        on_click,
                    });
                    Ok(())
                },
            )?,
        )?;
    }
    api.set("button", button)?;

    let menu = lua.create_table()?;
    for (name, target) in [
        ("track", MenuTarget::Track),
        ("context", MenuTarget::Context),
    ] {
        let store = Rc::clone(&registry);
        menu.set(
            name,
            lua.create_function(move |_, (label, on_click): (String, Function)| {
                let mut items = store.menu.borrow_mut();
                if items.iter().filter(|i| i.target == target).count() >= MAX_MENU_ITEMS_PER_TARGET
                {
                    return Err(too_many("menu items", MAX_MENU_ITEMS_PER_TARGET));
                }
                let label = non_empty(clean(&label, MAX_LABEL_CHARS, false), "menu label")?;
                items.push(MenuItem {
                    target,
                    label,
                    on_click,
                });
                Ok(())
            })?,
        )?;
    }
    api.set("menu", menu)?;

    let store = Rc::clone(&registry);
    let id = plugin_id.to_owned();
    api.set(
        "shortcut",
        lua.create_function(move |_, (combo, on_press): (String, Function)| {
            let combo = Combo::parse(&combo).map_err(mlua::Error::runtime)?;
            if let Some(builtin) = combo.builtin_conflict() {
                log::warn!(
                    "[plugin {id}] shortcut {combo} ignored: {builtin} is the app's own shortcut"
                );
                return Ok(false);
            }
            let mut shortcuts = store.shortcuts.borrow_mut();
            if shortcuts.iter().any(|shortcut| shortcut.combo == combo) {
                return Ok(false);
            }
            if shortcuts.len() >= MAX_SHORTCUTS {
                return Err(too_many("shortcuts", MAX_SHORTCUTS));
            }
            shortcuts.push(Shortcut { combo, on_press });
            Ok(true)
        })?,
    )?;

    let dialog = lua.create_table()?;
    let store = Rc::clone(&registry);
    dialog.set(
        "message",
        lua.create_function(move |_, (text, done): (String, Option<Function>)| {
            queue_dialog(&store, DialogKind::Message, &text, "", done)
        })?,
    )?;
    let store = Rc::clone(&registry);
    dialog.set(
        "confirm",
        lua.create_function(move |_, (text, done): (String, Option<Function>)| {
            queue_dialog(&store, DialogKind::Confirm, &text, "", done)
        })?,
    )?;
    let store = Rc::clone(&registry);
    dialog.set(
        "input",
        lua.create_function(
            move |_, (text, done, default): (String, Option<Function>, Option<String>)| {
                let default = default.unwrap_or_default();
                queue_dialog(&store, DialogKind::Input, &text, &default, done)
            },
        )?,
    )?;
    api.set("dialog", dialog)?;

    let store = Rc::clone(&registry);
    api.set(
        "hide",
        lua.create_function(move |_, name: String| {
            let builtin = Builtin::parse(&name).ok_or_else(|| {
                mlua::Error::runtime(format!(
                    "cannot hide {name:?}: use one of {}",
                    Builtin::names()
                ))
            })?;
            let mut hidden = store.hidden.borrow_mut();
            if !hidden.contains(&builtin) {
                hidden.push(builtin);
            }
            Ok(())
        })?,
    )?;

    let store = Rc::clone(&registry);
    api.set(
        "enable",
        lua.create_function(move |_, name: String| {
            let feature = Feature::parse(&name).ok_or_else(|| {
                mlua::Error::runtime(format!(
                    "cannot enable {name:?}: use one of {}",
                    Feature::names()
                ))
            })?;
            let mut enabled = store.enabled.borrow_mut();
            if !enabled.contains(&feature) {
                enabled.push(feature);
            }
            Ok(())
        })?,
    )?;
    Ok(registry)
}

fn queue_dialog(
    registry: &Registry,
    kind: DialogKind,
    text: &str,
    default: &str,
    done: Option<Function>,
) -> mlua::Result<()> {
    let mut dialogs = registry.dialogs.borrow_mut();
    if dialogs.len() >= MAX_PENDING_DIALOGS {
        return Err(too_many("open dialogs", MAX_PENDING_DIALOGS));
    }
    dialogs.push_back(Pending {
        kind,
        text: clean(text, MAX_DIALOG_CHARS, true),
        default: clean(default, MAX_INPUT_CHARS, false),
        done,
    });
    Ok(())
}
