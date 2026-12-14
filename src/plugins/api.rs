//! The `spotifast` global every plugin sees.

use std::cell::RefCell;
use std::rc::Rc;

use mlua::{Function, Lua, LuaSerdeExt, Table, Value, Variadic};

use super::events::{EVENT_NAMES, Event};
use super::local::{self, Local};
use super::manifest::API_VERSION;
use super::player::{self, Link};
use super::theme::{self, Overrides};

const MAX_PENDING_TOASTS: usize = 16;
const MAX_TOAST_CHARS: usize = 200;
const MAX_JSON_BYTES: usize = 1024 * 1024;
const MAX_TEXT_BYTES: usize = 1024 * 1024;

pub type Toasts = Rc<RefCell<Vec<String>>>;

/// Installs `spotifast` and returns the table the handlers are stored in
/// (event name -> list of functions).
pub fn install(
    lua: &Lua,
    plugin_id: &str,
    toasts: &Toasts,
    link: &Link,
    overrides: &Overrides,
    own: &Local,
) -> mlua::Result<Table> {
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

    api.set("json", json_helpers(lua)?)?;
    api.set("text", text_helpers(lua)?)?;
    player::install(lua, &api, link)?;
    theme::install(lua, &api, overrides)?;
    local::install(lua, &api, own)?;

    lua.globals().set("spotifast", api)?;
    Ok(handlers)
}

fn json_helpers(lua: &Lua) -> mlua::Result<Table> {
    let json = lua.create_table()?;
    json.set(
        "decode",
        lua.create_function(|lua, text: String| {
            if text.len() > MAX_JSON_BYTES {
                return Err(mlua::Error::runtime("json.decode: input too large"));
            }
            let value: serde_json::Value =
                serde_json::from_str(&text).map_err(mlua::Error::external)?;
            lua.to_value(&value)
        })?,
    )?;
    json.set(
        "encode",
        lua.create_function(|lua, value: Value| {
            let value: serde_json::Value = lua.from_value(value)?;
            let text = serde_json::to_string(&value).map_err(mlua::Error::external)?;
            if text.len() > MAX_JSON_BYTES {
                return Err(mlua::Error::runtime("json.encode: output too large"));
            }
            Ok(text)
        })?,
    )?;
    Ok(json)
}

fn text_helpers(lua: &Lua) -> mlua::Result<Table> {
    let text = lua.create_table()?;
    text.set(
        "split",
        lua.create_function(|lua, (subject, separator): (String, String)| {
            if separator.is_empty() {
                return Err(mlua::Error::runtime("text.split: empty separator"));
            }
            if subject.len() > MAX_TEXT_BYTES {
                return Err(mlua::Error::runtime("text.split: input too large"));
            }
            lua.create_sequence_from(subject.split(separator.as_str()))
        })?,
    )?;
    Ok(text)
}

fn join_values(values: &[mlua::Value]) -> String {
    values
        .iter()
        .map(|value| value.to_string().unwrap_or_default())
        .collect::<Vec<_>>()
        .join("\t")
}

pub fn payload(lua: &Lua, event: &Event) -> mlua::Result<Table> {
    if let Event::TrackChanged(track) = event {
        return player::snapshot_table(lua, track);
    }
    let table = lua.create_table()?;
    match event {
        Event::TrackChanged(_) => {}
        Event::PlaybackChanged {
            playing,
            position_ms,
            source,
            this_device,
        } => {
            table.set("playing", *playing)?;
            table.set("position_ms", *position_ms)?;
            table.set("source", source.as_str())?;
            table.set("this_device", *this_device)?;
        }
        Event::Position {
            position_ms,
            duration_ms,
        } => {
            table.set("position_ms", *position_ms)?;
            table.set("duration_ms", *duration_ms)?;
        }
        Event::QueueChanged { count } => table.set("count", *count)?,
        Event::LyricsLoaded {
            uri,
            synced,
            instrumental,
            lines,
        } => {
            table.set("uri", uri.as_str())?;
            table.set("synced", *synced)?;
            table.set("instrumental", *instrumental)?;
            table.set("lines", *lines)?;
        }
        Event::ThemeChanged { dark } => table.set("dark", *dark)?,
        Event::WindowChanged(window) => table.set("window", window.as_str())?,
        Event::SettingChanged { key, value } => {
            table.set("key", key.as_str())?;
            table.set("value", lua.to_value(value)?)?;
        }
    }
    Ok(table)
}
