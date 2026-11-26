//! The `spotifast` global every plugin sees.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Function, Lua, Table, Variadic};

use super::events::{EVENT_NAMES, Event};
use super::manifest::API_VERSION;

const MAX_PENDING_TOASTS: usize = 16;
const MAX_TOAST_CHARS: usize = 200;

pub type Toasts = Rc<RefCell<Vec<String>>>;

/// Installs `spotifast` and returns the table the handlers are stored in
/// (event name -> list of functions).
pub fn install(lua: &Lua, plugin_id: &str, toasts: &Toasts) -> mlua::Result<Table> {
    let handlers = lua.create_table()?;
    let api = lua.create_table()?;
    api.set("api_version", API_VERSION)?;

    let store = handlers.clone();
    api.set(
        "on",
        lua.create_function(move |lua, (event, handler): (String, Function)| {
            if !EVENT_NAMES.contains(&event.as_str()) {
                return Err(mlua::Error::runtime(format!("unknown event {event:?}")));
            }
            let list: Table = match store.get(event.as_str())? {
                Some(list) => list,
                None => {
                    let list = lua.create_table()?;
                    store.set(event.as_str(), list.clone())?;
                    list
                }
            };
            list.push(handler)
        })?,
    )?;

    let outbox = Rc::clone(toasts);
    api.set(
        "toast",
        lua.create_function(move |_, message: String| {
            let mut outbox = outbox.borrow_mut();
            if outbox.len() < MAX_PENDING_TOASTS {
                outbox.push(message.chars().take(MAX_TOAST_CHARS).collect());
            }
            Ok(())
        })?,
    )?;

    let id = plugin_id.to_owned();
    let log = lua.create_function(move |_, parts: Variadic<mlua::Value>| {
        log::info!("[plugin {id}] {}", join_values(&parts));
        Ok(())
    })?;
    api.set("log", log.clone())?;
    lua.globals().set("print", log)?;

    lua.globals().set("spotifast", api)?;
    Ok(handlers)
}

fn join_values(values: &[mlua::Value]) -> String {
    values
        .iter()
        .map(|value| value.to_string().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\t")
}

pub fn payload(lua: &Lua, event: &Event) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    match event {
        Event::TrackChanged(track) => {
            table.set("uri", track.uri.as_str())?;
            table.set("title", track.title.as_str())?;
            table.set(
                "artists",
                lua.create_sequence_from(track.artists.iter().map(String::as_str))?,
            )?;
            table.set("album", track.album.as_str())?;
            table.set("art_url", track.art_url.as_deref())?;
            table.set("duration_ms", track.duration_ms)?;
            table.set("position_ms", track.position_ms)?;
            table.set("playing", track.playing)?;
            table.set("is_episode", track.is_episode)?;
        }
        Event::PlaybackChanged {
            playing,
            position_ms,
        } => {
            table.set("playing", *playing)?;
            table.set("position_ms", *position_ms)?;
        }
    }
    Ok(table)
}
