//! `spotifast.dj`: controls and state for Spotify DJ.
//!
//! A plugin switches the DJ on with `spotifast.enable("dj")`, for as long as
//! it runs: the app then shows the DJ card and plays its context. The plugin
//! never sees a token or a track list, only whether the DJ plays.

use std::rc::Rc;

use mlua::{Lua, Table};

use super::extend::{Feature, Registry};
use super::player::{Control, Link};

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

pub fn install(lua: &Lua, api: &Table, link: &Link, ext: &Rc<Registry>) -> mlua::Result<()> {
    let dj = lua.create_table()?;

    for (name, control) in [("play", Control::DjPlay), ("next_set", Control::DjNextSet)] {
        let ext = Rc::clone(ext);
        let link = link.clone();
        dj.set(
            name,
            lua.create_function(move |_, ()| {
                if !ext.enables(Feature::Dj) {
                    return Err(mlua::Error::runtime(format!(
                        "dj.{name}: call spotifast.enable(\"dj\") first"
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
    Ok(())
}
