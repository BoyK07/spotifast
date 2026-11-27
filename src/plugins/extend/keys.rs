//! Key combinations a plugin can register, and the ones the app keeps for
//! itself.

use std::fmt;

use egui::Key;

/// A key with the modifiers that must be held with it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Combo {
    key: Key,
    /// Ctrl, or Cmd on macOS.
    command: bool,
    alt: bool,
    shift: bool,
}

const fn combo(key: Key, command: bool, alt: bool, shift: bool) -> Combo {
    Combo {
        key,
        command,
        alt,
        shift,
    }
}

/// The app's own shortcuts and the keys its lists, fields and navigation
/// use. A plugin never gets these. A combo without Shift or Alt also matches
/// with it held (egui ignores an extra Shift or Alt), so those entries
/// shadow the variants that add them.
const BUILTIN: &[Combo] = &[
    // Global shortcuts, including the macOS-only ones.
    combo(Key::A, true, false, true),
    combo(Key::B, true, false, true),
    combo(Key::Q, true, false, true),
    combo(Key::K, true, false, true),
    combo(Key::M, true, false, true),
    combo(Key::H, true, false, true),
    combo(Key::F, true, false, false),
    combo(Key::B, true, false, false),
    combo(Key::Comma, true, false, false),
    combo(Key::Q, true, false, false),
    combo(Key::W, true, false, false),
    combo(Key::H, true, false, false),
    combo(Key::L, true, false, false),
    combo(Key::M, true, false, false),
    combo(Key::U, true, false, false),
    combo(Key::Slash, true, false, false),
    combo(Key::ArrowLeft, true, false, false),
    combo(Key::ArrowRight, true, false, false),
    combo(Key::ArrowUp, true, false, false),
    combo(Key::ArrowDown, true, false, false),
    combo(Key::ArrowLeft, false, true, false),
    combo(Key::ArrowRight, false, true, false),
    combo(Key::ArrowLeft, false, false, true),
    combo(Key::ArrowRight, false, false, true),
    combo(Key::Space, false, false, false),
    combo(Key::Questionmark, false, false, false),
    combo(Key::M, false, false, false),
    combo(Key::S, false, false, false),
    combo(Key::R, false, false, false),
    combo(Key::Q, false, false, false),
    combo(Key::L, false, false, false),
    combo(Key::F, false, false, false),
    combo(Key::B, false, false, false),
    combo(Key::V, false, false, false),
    combo(Key::N, false, false, false),
    combo(Key::P, false, false, false),
    combo(Key::Slash, false, false, false),
    // Song lists, text fields and navigation.
    combo(Key::A, true, false, false),
    combo(Key::C, true, false, false),
    combo(Key::V, true, false, false),
    combo(Key::X, true, false, false),
    combo(Key::Z, true, false, false),
    combo(Key::Y, true, false, false),
    // egui's own zoom keys.
    combo(Key::Plus, true, false, false),
    combo(Key::Equals, true, false, false),
    combo(Key::Minus, true, false, false),
    combo(Key::Num0, true, false, false),
    combo(Key::Escape, false, false, false),
    combo(Key::Enter, false, false, false),
    combo(Key::Tab, false, false, false),
    combo(Key::Delete, false, false, false),
    combo(Key::Backspace, false, false, false),
    combo(Key::Home, false, false, false),
    combo(Key::End, false, false, false),
    combo(Key::PageUp, false, false, false),
    combo(Key::PageDown, false, false, false),
    combo(Key::ArrowUp, false, false, false),
    combo(Key::ArrowDown, false, false, false),
    combo(Key::ArrowLeft, false, false, false),
    combo(Key::ArrowRight, false, false, false),
];

impl Combo {
    /// Parses `"ctrl+shift+k"`: any of `ctrl`/`cmd`, `alt`, `shift`, then one
    /// key. Ctrl with Alt is refused: that pair is how AltGr types text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let (mut command, mut alt, mut shift) = (false, false, false);
        let mut key = None;
        for part in text.split('+') {
            let part = part.trim();
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => command = true,
                "alt" | "option" => alt = true,
                "shift" => shift = true,
                "" => return Err(format!("shortcut {text:?}: empty part")),
                _ => {
                    if key.replace(key_named(part)?).is_some() {
                        return Err(format!("shortcut {text:?}: more than one key"));
                    }
                }
            }
        }
        let Some(key) = key else {
            return Err(format!("shortcut {text:?}: no key"));
        };
        if command && alt {
            return Err(format!("shortcut {text:?}: Ctrl+Alt is not available"));
        }
        Ok(combo(key, command, alt, shift))
    }

    /// Whether a key press with these modifiers is exactly this combo.
    pub fn matches(&self, key: Key, command: bool, alt: bool, shift: bool) -> bool {
        self.key == key && self.command == command && self.alt == alt && self.shift == shift
    }

    /// The app's own shortcut this combo would clash with, if any.
    pub fn builtin_conflict(&self) -> Option<Self> {
        BUILTIN.iter().copied().find(|builtin| {
            builtin.key == self.key
                && builtin.command == self.command
                && (!builtin.alt || self.alt)
                && (!builtin.shift || self.shift)
        })
    }
}

impl fmt::Display for Combo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.command, "Ctrl"),
            (self.alt, "Alt"),
            (self.shift, "Shift"),
        ] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        write!(f, "{}", self.key.name())
    }
}

fn key_named(name: &str) -> Result<Key, String> {
    if let Some(key) = Key::from_name(name) {
        return Ok(key);
    }
    let lower = name.to_ascii_lowercase();
    let canonical = match lower.as_str() {
        "up" => "ArrowUp".to_owned(),
        "down" => "ArrowDown".to_owned(),
        "left" => "ArrowLeft".to_owned(),
        "right" => "ArrowRight".to_owned(),
        "esc" => "Escape".to_owned(),
        "return" => "Enter".to_owned(),
        "del" => "Delete".to_owned(),
        "spacebar" => "Space".to_owned(),
        "," => "Comma".to_owned(),
        "." => "Period".to_owned(),
        "/" => "Slash".to_owned(),
        "-" => "Minus".to_owned(),
        "=" => "Equals".to_owned(),
        other => {
            let mut chars = other.chars();
            let first = chars.next().map(|c| c.to_ascii_uppercase());
            first.into_iter().chain(chars).collect()
        }
    };
    Key::from_name(&canonical).ok_or_else(|| format!("unknown key {name:?}"))
}
