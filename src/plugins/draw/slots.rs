//! Named slots of the built-in interface a plugin can wrap or replace.

use mlua::{Function, Lua, Table};
use std::rc::Rc;

use super::Registry;

/// Offsets and sizes a wrapping plugin returns are limited to this much.
const MAX_OFFSET: f64 = 4_000.0;
const MAX_SCALE: f64 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Slot {
    Cover,
    NowPlaying,
    /// The lyrics view and the full screen lyrics backdrop (`info.part`
    /// tells `"panel"`, `"fullscreen"` and `"backdrop"` apart).
    Lyrics,
    /// Everything under the heading of full screen lyrics, when the window
    /// is wide enough for the cover beside the words: the cover, the song
    /// and the lyrics. Only replacing it does anything.
    LyricsPage,
    Playbar,
}

impl Slot {
    pub const ALL: [Self; 5] = [
        Self::Cover,
        Self::NowPlaying,
        Self::Lyrics,
        Self::LyricsPage,
        Self::Playbar,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Cover => "cover",
            Self::NowPlaying => "now_playing",
            Self::Lyrics => "lyrics",
            Self::LyricsPage => "lyrics_page",
            Self::Playbar => "playbar",
        }
    }

    pub fn bit(self) -> u8 {
        match self {
            Self::Cover => 1,
            Self::NowPlaying => 2,
            Self::Lyrics => 4,
            Self::LyricsPage => 16,
            Self::Playbar => 8,
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|slot| slot.name() == name)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Mode {
    /// The plugin moves, scales and fades what the app draws.
    Wrap,
    /// The plugin draws the slot instead of the app.
    Replace,
}

/// What a wrapping plugin asks for: the slot is drawn as usual, then moved by
/// `offset`, scaled about its centre by `scale` and faded by `opacity`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placement {
    pub offset: egui::Vec2,
    pub scale: f32,
    pub opacity: f32,
}

impl Placement {
    pub const IDENTITY: Self = Self {
        offset: egui::Vec2::ZERO,
        scale: 1.0,
        opacity: 1.0,
    };

    pub fn is_identity(&self) -> bool {
        *self == Self::IDENTITY
    }

    /// Several wrapping plugins stack: offsets add, scales and opacities
    /// multiply.
    pub fn then(self, other: Self) -> Self {
        Self {
            offset: self.offset + other.offset,
            scale: self.scale * other.scale,
            opacity: self.opacity * other.opacity,
        }
    }

    /// Reads a wrap callback's result: nil, or a table with any of `x`,
    /// `y`, `scale` and `opacity`.
    pub fn from_lua(result: Option<Table>) -> mlua::Result<Self> {
        let Some(table) = result else {
            return Ok(Self::IDENTITY);
        };
        let field = |name: &str, default: f64, low: f64, high: f64| -> mlua::Result<f32> {
            let value: Option<f64> = table.get(name)?;
            let value = value.unwrap_or(default);
            if !value.is_finite() {
                return Err(mlua::Error::runtime(format!(
                    "slot: {name} must be a finite number"
                )));
            }
            Ok(value.clamp(low, high) as f32)
        };
        Ok(Self {
            offset: egui::vec2(
                field("x", 0.0, -MAX_OFFSET, MAX_OFFSET)?,
                field("y", 0.0, -MAX_OFFSET, MAX_OFFSET)?,
            ),
            scale: field("scale", 1.0, 0.0, MAX_SCALE)?,
            opacity: field("opacity", 1.0, 0.0, 1.0)?,
        })
    }
}

fn register(lua: &Lua, registry: &Rc<Registry>, mode: Mode) -> mlua::Result<Function> {
    let store = Rc::clone(registry);
    lua.create_function(move |_, (name, function): (String, Function)| {
        let Some(slot) = Slot::parse(&name) else {
            return Err(mlua::Error::runtime(format!(
                "slot: unknown slot {name:?}; use \"cover\", \"now_playing\", \"lyrics\", \"lyrics_page\" or \"playbar\""
            )));
        };
        store.set_slot(slot, mode, function);
        Ok(())
    })
}

/// Adds `spotifast.slot.wrap` and `spotifast.slot.replace`.
pub fn install(lua: &Lua, registry: &Rc<Registry>) -> mlua::Result<()> {
    let api: Table = lua.globals().get("spotifast")?;
    let slot = lua.create_table()?;
    slot.set("wrap", register(lua, registry, Mode::Wrap)?)?;
    slot.set("replace", register(lua, registry, Mode::Replace)?)?;
    api.set("slot", slot)
}
