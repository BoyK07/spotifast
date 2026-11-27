//! What belongs to one plugin alone: its stored values and its current
//! settings, and the `spotifast.storage` / `spotifast.settings` functions
//! that expose them.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::time::Instant;

use mlua::{Lua, LuaSerdeExt, Table};
use serde_json::Value;

use super::storage::{MAX_BYTES, MAX_KEY_BYTES, Storage};

/// The current value of every setting the plugin declares.
pub type Values = Rc<RefCell<BTreeMap<String, Value>>>;

#[derive(Clone, Default)]
pub struct Local {
    pub storage: Storage,
    pub values: Values,
}

fn check_key(key: &str) -> mlua::Result<()> {
    if key.is_empty() || key.len() > MAX_KEY_BYTES {
        return Err(mlua::Error::runtime(format!(
            "storage key must be 1 to {MAX_KEY_BYTES} bytes"
        )));
    }
    Ok(())
}

pub fn install(lua: &Lua, api: &Table, local: &Local) -> mlua::Result<()> {
    api.set("storage", storage_functions(lua, &local.storage)?)?;
    api.set("settings", settings_functions(lua, &local.values)?)?;
    Ok(())
}

fn storage_functions(lua: &Lua, storage: &Storage) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    let data = Rc::clone(storage);
    table.set(
        "get",
        lua.create_function(move |lua, key: String| {
            check_key(&key)?;
            data.borrow()
                .get(&key)
                .map(|value| lua.to_value(value))
                .transpose()
        })?,
    )?;

    let data = Rc::clone(storage);
    table.set(
        "set",
        lua.create_function(move |lua, (key, value): (String, mlua::Value)| {
            check_key(&key)?;
            if value.is_nil() {
                data.borrow_mut().delete(&key, Instant::now());
                return Ok(true);
            }
            let value: Value = lua
                .from_value(value)
                .map_err(|error| mlua::Error::runtime(format!("storage.set: {error}")))?;
            Ok(data.borrow_mut().set(&key, value, Instant::now()))
        })?,
    )?;

    let data = Rc::clone(storage);
    table.set(
        "delete",
        lua.create_function(move |_, key: String| {
            check_key(&key)?;
            data.borrow_mut().delete(&key, Instant::now());
            Ok(())
        })?,
    )?;

    let data = Rc::clone(storage);
    table.set(
        "keys",
        lua.create_function(move |lua, ()| lua.create_sequence_from(data.borrow().keys()))?,
    )?;
    table.set("limit_bytes", MAX_BYTES)?;
    Ok(table)
}

fn settings_functions(lua: &Lua, values: &Values) -> mlua::Result<Table> {
    let table = lua.create_table()?;

    let current = Rc::clone(values);
    table.set(
        "get",
        lua.create_function(move |lua, key: String| {
            current
                .borrow()
                .get(&key)
                .map(|value| lua.to_value(value))
                .transpose()
        })?,
    )?;

    let current = Rc::clone(values);
    table.set(
        "all",
        lua.create_function(move |lua, ()| {
            let all = lua.create_table()?;
            for (key, value) in current.borrow().iter() {
                all.set(key.as_str(), lua.to_value(value)?)?;
            }
            Ok(all)
        })?,
    )?;
    Ok(table)
}
