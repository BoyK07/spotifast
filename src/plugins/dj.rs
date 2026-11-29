//! `spotifast.dj`: the switch for Spotify DJ.
//!
//! A plugin that calls `spotifast.dj.enable()` turns the DJ on for as long as
//! it runs: the app then shows the DJ card and plays its context. The plugin
//! never sees a token or a track list, only whether the DJ plays.

use std::cell::Cell;
use std::rc::Rc;

use mlua::{Lua, Table};

use super::player::{Control, Link};

/// Whether this plugin asked for the DJ.
#[derive(Default)]
pub struct Registry {
    enabled: Cell<bool>,
}

impl Registry {
    pub fn enabled(&self) -> bool {
        self.enabled.get()
    }
}

/// What a plugin may know about the DJ, as of one tick.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct View {
    /// The player plays the DJ's session.
    pub active: bool,
    /// The DJ speaks right now.
    pub narrating: bool,
    /// Spotify named a next set to jump to.
    pub can_next_set: bool,
}

pub fn install(lua: &Lua, api: &Table, link: &Link) -> mlua::Result<Rc<Registry>> {
    let registry = Rc::new(Registry::default());
    let dj = lua.create_table()?;

    let store = Rc::clone(&registry);
    dj.set(
        "enable",
        lua.create_function(move |_, on: Option<bool>| {
            store.enabled.set(on.unwrap_or(true));
            Ok(())
        })?,
    )?;

    for (name, control) in [("play", Control::DjPlay), ("next_set", Control::DjNextSet)] {
        let store = Rc::clone(&registry);
        let link = link.clone();
        dj.set(
            name,
            lua.create_function(move |_, ()| {
                if !store.enabled.get() {
                    return Err(mlua::Error::runtime(format!(
                        "dj.{name}: call spotifast.dj.enable() first"
                    )));
                }
                link.push(control.clone());
                Ok(())
            })?,
        )?;
    }

    let link = link.clone();
    dj.set(
        "state",
        lua.create_function(move |lua, ()| {
            let view = link.observed().dj;
            let table = lua.create_table()?;
            table.set("active", view.active)?;
            table.set("narrating", view.narrating)?;
            table.set("can_next_set", view.can_next_set)?;
            Ok(table)
        })?,
    )?;

    api.set("dj", dj)?;
    Ok(registry)
}
