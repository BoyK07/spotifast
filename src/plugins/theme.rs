//! Palette overrides: `spotifast.theme.set{...}`, `reset()` and `get()`.
//!
//! An override replaces opaque colours of the app palette. It lives in the
//! plugin's runtime, so it disappears with the plugin. The window clear
//! colour, overlay, shadow and header tint are not slots, so panels stay
//! opaque.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use mlua::{Function, Lua, Table, Value};

/// The palette colours a plugin may replace.
pub const SLOTS: [&str; 14] = [
    "window",
    "panel",
    "surface",
    "surface_hover",
    "surface_active",
    "outline",
    "text",
    "secondary",
    "dim",
    "accent",
    "accent_hover",
    "on_accent",
    "danger",
    "warning",
];

pub type Overrides = Rc<RefCell<BTreeMap<&'static str, [u8; 3]>>>;

fn slot_name(name: &str) -> Option<&'static str> {
    SLOTS.iter().copied().find(|slot| *slot == name)
}

fn hex_byte(digits: &str) -> Option<u8> {
    u8::from_str_radix(digits, 16).ok()
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa` (alpha is ignored).
fn parse_hex(text: &str) -> Option<[u8; 3]> {
    let digits = text.strip_prefix('#')?;
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    match digits.len() {
        3 => {
            let nibble = |i: usize| hex_byte(&digits[i..=i]).map(|value| value * 17);
            Some([nibble(0)?, nibble(1)?, nibble(2)?])
        }
        6 | 8 => Some([
            hex_byte(&digits[0..2])?,
            hex_byte(&digits[2..4])?,
            hex_byte(&digits[4..6])?,
        ]),
        _ => None,
    }
}

fn channel(table: &Table, key: &str) -> mlua::Result<u8> {
    let value: f64 = table
        .get(key)
        .map_err(|_| mlua::Error::runtime(format!("colour needs a number {key:?}")))?;
    if value.is_nan() {
        return Err(mlua::Error::runtime(format!(
            "colour {key:?} is not a number"
        )));
    }
    Ok(value.round().clamp(0.0, 255.0) as u8)
}

fn parse_color(value: &Value) -> mlua::Result<[u8; 3]> {
    match value {
        Value::String(text) => {
            let text = text.to_str()?;
            parse_hex(&text)
                .ok_or_else(|| mlua::Error::runtime(format!("not a hex colour: {text:?}")))
        }
        Value::Table(table) => Ok([
            channel(table, "r")?,
            channel(table, "g")?,
            channel(table, "b")?,
        ]),
        _ => Err(mlua::Error::runtime(
            "colour must be \"#rrggbb\" or {r=, g=, b=}",
        )),
    }
}

/// Turns `spotifast.theme` (the read-only getter installed before this) into
/// a table that stays callable and also carries `set`, `reset` and `get`.
pub fn install(lua: &Lua, api: &Table, overrides: &Overrides) -> mlua::Result<()> {
    let theme = lua.create_table()?;
    let getter: Function = api.get("theme")?;
    let meta = lua.create_table()?;
    meta.set(
        "__call",
        lua.create_function(move |_, (_this, args): (Value, mlua::Variadic<Value>)| {
            getter.call::<Value>(args)
        })?,
    )?;
    theme.set_metatable(Some(meta))?;

    let slot = Rc::clone(overrides);
    theme.set(
        "set",
        lua.create_function(move |_, colors: Table| {
            let mut parsed = Vec::new();
            for pair in colors.pairs::<String, Value>() {
                let (name, value) = pair?;
                let name = slot_name(&name).ok_or_else(|| {
                    mlua::Error::runtime(format!("unknown theme colour {name:?}"))
                })?;
                parsed.push((name, parse_color(&value)?));
            }
            slot.borrow_mut().extend(parsed);
            Ok(())
        })?,
    )?;

    let slot = Rc::clone(overrides);
    theme.set(
        "reset",
        lua.create_function(move |_, ()| {
            slot.borrow_mut().clear();
            Ok(())
        })?,
    )?;

    let slot = Rc::clone(overrides);
    theme.set(
        "get",
        lua.create_function(move |lua, ()| {
            let table = lua.create_table()?;
            for (name, [r, g, b]) in slot.borrow().iter() {
                table.set(*name, format!("#{r:02x}{g:02x}{b:02x}"))?;
            }
            Ok(table)
        })?,
    )?;

    api.set("theme", theme)
}
