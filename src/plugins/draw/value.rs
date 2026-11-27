//! Converting what plugins pass in into drawing types, refusing anything
//! that would make egui misbehave.

use egui::Color32;
use mlua::{Table, Value};

/// Coordinates and sizes beyond this are refused.
const MAX_COORD: f32 = 100_000.0;
const MAX_TEXT_CHARS: usize = 2_000;
const MAX_FONT_SIZE: f32 = 512.0;

pub fn number(value: f32) -> mlua::Result<f32> {
    if value.is_finite() && value.abs() <= MAX_COORD {
        Ok(value)
    } else {
        Err(mlua::Error::runtime(format!(
            "number out of range: {value}"
        )))
    }
}

pub fn numbers<const N: usize>(values: [f32; N]) -> mlua::Result<[f32; N]> {
    for value in values {
        number(value)?;
    }
    Ok(values)
}

pub fn text(text: String) -> String {
    match text.char_indices().nth(MAX_TEXT_CHARS) {
        Some((end, _)) => text[..end].to_owned(),
        None => text,
    }
}

pub fn font_size(size: Option<f32>, default: f32) -> mlua::Result<f32> {
    Ok(number(size.unwrap_or(default))?.clamp(1.0, MAX_FONT_SIZE))
}

/// `"#rrggbb"`, `"#rrggbbaa"`, or `{r, g, b[, a]}` with 0-255 parts.
pub fn color(value: &Value) -> mlua::Result<Color32> {
    match value {
        Value::String(text) => {
            let text = text.to_str()?;
            parse_hex(&text).ok_or_else(|| mlua::Error::runtime(format!("bad colour {:?}", &*text)))
        }
        Value::Table(table) => parse_parts(table),
        _ => Err(mlua::Error::runtime(
            "colour must be \"#rrggbb[aa]\" or {r, g, b[, a]}",
        )),
    }
}

pub fn color_or(value: Option<Value>, default: Color32) -> mlua::Result<Color32> {
    match value {
        None | Some(Value::Nil) => Ok(default),
        Some(value) => color(&value),
    }
}

fn parse_hex(text: &str) -> Option<Color32> {
    let digits = text.strip_prefix('#')?;
    if !digits.is_ascii() || !matches!(digits.len(), 6 | 8) {
        return None;
    }
    let byte = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    let alpha = if digits.len() == 8 { byte(6)? } else { 255 };
    Some(Color32::from_rgba_unmultiplied(
        byte(0)?,
        byte(2)?,
        byte(4)?,
        alpha,
    ))
}

fn parse_parts(table: &Table) -> mlua::Result<Color32> {
    let part = |index: i64| -> mlua::Result<Option<u8>> {
        let value: Option<f64> = table.get(index)?;
        Ok(value.map(|value| value.clamp(0.0, 255.0).round() as u8))
    };
    match (part(1)?, part(2)?, part(3)?) {
        (Some(r), Some(g), Some(b)) => Ok(Color32::from_rgba_unmultiplied(
            r,
            g,
            b,
            part(4)?.unwrap_or(255),
        )),
        _ => Err(mlua::Error::runtime("colour table needs r, g and b")),
    }
}

/// The URL to fetch if a plugin may have the app load this image: Spotify's
/// artwork hosts over https, or the cover of what is playing right now.
pub fn image_allowed(url: &str, now_art: Option<&str>) -> Option<String> {
    if now_art == Some(url) {
        return Some(url.to_owned());
    }
    if url.contains('\\') || url.chars().any(char::is_control) {
        return None;
    }
    let parsed = reqwest::Url::parse(url).ok()?;
    crate::http::is_spotify_cdn(&parsed).then(|| parsed.into())
}
