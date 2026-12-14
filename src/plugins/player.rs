//! What plugins can read about the player and the controls they can ask for.
//!
//! Everything here is plain data. The app builds an [`Observation`] each
//! tick; getters hand it to Lua as plain tables, and control calls only queue
//! a [`Control`] that the app turns into one of its existing actions.

use std::cell::{Cell, Ref, RefCell};
use std::rc::Rc;
use std::time::Instant;

use mlua::{Lua, Table};

use super::draw::{NavState, PanelState};
use super::events::Snapshot;

const MAX_PENDING_CONTROLS: usize = 32;
const MAX_URI_BYTES: usize = 256;
const MAX_LABEL_CHARS: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Repeat {
    #[default]
    Off,
    Context,
    Track,
}

impl Repeat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Context => "context",
            Self::Track => "track",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        match text {
            "off" => Some(Self::Off),
            "context" => Some(Self::Context),
            "track" => Some(Self::Track),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Window {
    #[default]
    Main,
    Mini,
}

impl Window {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Mini => "mini",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueItem {
    pub uri: String,
    pub title: String,
    pub subtitle: String,
    pub duration_ms: u32,
    pub is_episode: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricLine {
    pub at_ms: Option<u32>,
    pub text: String,
}

/// The lyrics of the track `uri`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LyricsView {
    pub uri: String,
    pub synced: bool,
    pub instrumental: bool,
    pub lines: Vec<LyricLine>,
}

/// The palette's colours as RGBA, by name.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Theme {
    pub dark: bool,
    pub colors: Vec<(&'static str, [u8; 4])>,
}

/// What the app knows about who is behind a change of playback.
#[derive(Clone, Debug, Default)]
pub struct Provenance {
    /// When the app itself last sent a command that starts, pauses or moves
    /// playback. A change shortly after that is its own doing.
    pub last_local_control: Option<Instant>,
    /// Whether playback is on this computer: the built-in player or the
    /// Soloist this app runs.
    pub on_this_device: bool,
    /// Which player carries playback: `librespot`, `soloist` or `device`
    /// for another Connect device.
    pub engine: &'static str,
}

/// Everything plugins can see, as of one tick.
#[derive(Clone, Debug, Default)]
pub struct Observation {
    pub now: Option<Snapshot>,
    pub queue: Vec<QueueItem>,
    pub lyrics: Option<LyricsView>,
    /// Colours of the current cover, the dominant one first.
    pub cover_palette: Option<Vec<[u8; 3]>>,
    pub theme: Theme,
    pub window: Window,
    pub dj: super::dj::View,
    pub provenance: Provenance,
}

/// A request to the player. The app maps each onto an existing action.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Control {
    TogglePlay,
    Next,
    Previous,
    Seek(u32),
    SetVolume(u8),
    SetShuffle(bool),
    SetRepeat(Repeat),
    AddToQueue { uri: String, label: String },
    PlayUri(String),
    DjPlay,
    DjNextSet,
}

/// State shared between the host and the plugins' Lua states.
#[derive(Clone, Default)]
pub struct Link {
    observed: Rc<RefCell<Observation>>,
    /// When the player's position in `observed` was read.
    observed_at: Rc<Cell<Option<Instant>>>,
    controls: Rc<RefCell<Vec<Control>>>,
    panel: PanelState,
    nav: NavState,
}

impl Link {
    pub fn observe(&self, observation: Observation) {
        *self.observed.borrow_mut() = observation;
        self.observed_at.set(Some(Instant::now()));
    }

    /// The current track with its position carried forward to `at` while it
    /// plays, so a plugin drawing between observations reads where the song
    /// is now rather than where it was at the last tick.
    fn now_at(&self, at: Instant) -> Option<Snapshot> {
        let mut now = self.observed.borrow().now.clone()?;
        if now.playing
            && let Some(since) = self.observed_at.get()
        {
            let elapsed =
                u32::try_from(at.saturating_duration_since(since).as_millis()).unwrap_or(u32::MAX);
            let end = now.duration_ms.max(now.position_ms);
            now.position_ms = now.position_ms.saturating_add(elapsed).min(end);
        }
        Some(now)
    }

    pub fn observed(&self) -> Ref<'_, Observation> {
        self.observed.borrow()
    }

    pub fn panel(&self) -> &PanelState {
        &self.panel
    }

    pub fn nav(&self) -> &NavState {
        &self.nav
    }

    pub fn take_controls(&self) -> Vec<Control> {
        std::mem::take(&mut self.controls.borrow_mut())
    }

    pub(super) fn push(&self, control: Control) {
        let mut controls = self.controls.borrow_mut();
        if controls.len() < MAX_PENDING_CONTROLS {
            controls.push(control);
        }
    }

    /// Fixes the playing position at where it is now, before a control
    /// changes whether it moves on.
    fn settle_position(&self) {
        let at = Instant::now();
        if let Some(position) = self.now_at(at).map(|now| now.position_ms)
            && let Some(now) = self.observed.borrow_mut().now.as_mut()
        {
            now.position_ms = position;
        }
        self.observed_at.set(Some(at));
    }

    /// Records the effect of a control on what getters report, so that two
    /// calls in one tick do not both act on stale state.
    fn assume(&self, change: impl FnOnce(&mut Snapshot)) {
        if let Some(now) = self.observed.borrow_mut().now.as_mut() {
            change(now);
        }
    }
}

pub fn snapshot_table(lua: &Lua, track: &Snapshot) -> mlua::Result<Table> {
    let table = lua.create_table()?;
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
    table.set(
        "lyrics_position_ms",
        crate::lyrics::shifted(track.position_ms, track.lyrics_shift_ms),
    )?;
    table.set("playing", track.playing)?;
    table.set("is_episode", track.is_episode)?;
    table.set("shuffle", track.shuffle)?;
    table.set("repeat_mode", track.repeat.as_str())?;
    table.set("volume", track.volume_percent)?;
    table.set("device", track.device.as_deref())?;
    Ok(table)
}

fn queue_table(lua: &Lua, items: &[QueueItem]) -> mlua::Result<Table> {
    let list = lua.create_table()?;
    for item in items {
        let entry = lua.create_table()?;
        entry.set("uri", item.uri.as_str())?;
        entry.set("title", item.title.as_str())?;
        entry.set("subtitle", item.subtitle.as_str())?;
        entry.set("duration_ms", item.duration_ms)?;
        entry.set("is_episode", item.is_episode)?;
        list.push(entry)?;
    }
    Ok(list)
}

fn lyrics_table(lua: &Lua, lyrics: &LyricsView) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("uri", lyrics.uri.as_str())?;
    table.set("synced", lyrics.synced)?;
    table.set("instrumental", lyrics.instrumental)?;
    let lines = lua.create_table()?;
    for line in &lyrics.lines {
        let entry = lua.create_table()?;
        entry.set("at_ms", line.at_ms)?;
        entry.set("text", line.text.as_str())?;
        lines.push(entry)?;
    }
    table.set("lines", lines)?;
    Ok(table)
}

fn hex(bytes: &[u8]) -> String {
    let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("#{digits}")
}

pub fn theme_table(lua: &Lua, theme: &Theme) -> mlua::Result<Table> {
    let table = lua.create_table()?;
    table.set("dark", theme.dark)?;
    for (name, color) in &theme.colors {
        table.set(*name, hex(color))?;
    }
    Ok(table)
}

fn check_uri(uri: &str) -> mlua::Result<()> {
    if uri.starts_with("spotify:") && uri.len() <= MAX_URI_BYTES {
        Ok(())
    } else {
        Err(mlua::Error::runtime(format!("not a Spotify URI: {uri:?}")))
    }
}

/// Adds the getters and control functions to the `spotifast` table.
pub fn install(lua: &Lua, api: &Table, link: &Link) -> mlua::Result<()> {
    let state = link.clone();
    api.set(
        "now_playing",
        lua.create_function(move |lua, ()| {
            state
                .now_at(Instant::now())
                .map(|track| snapshot_table(lua, &track))
                .transpose()
        })?,
    )?;

    let state = link.clone();
    api.set(
        "queue",
        lua.create_function(move |lua, ()| queue_table(lua, &state.observed().queue))?,
    )?;

    let state = link.clone();
    api.set(
        "lyrics",
        lua.create_function(move |lua, ()| {
            state
                .observed()
                .lyrics
                .as_ref()
                .map(|lyrics| lyrics_table(lua, lyrics))
                .transpose()
        })?,
    )?;

    let state = link.clone();
    api.set(
        "cover_palette",
        lua.create_function(move |lua, ()| {
            let observed = state.observed();
            let Some(colors) = observed.cover_palette.as_ref() else {
                return Ok(None);
            };
            let list = lua.create_table()?;
            for color in colors {
                list.push(hex(color))?;
            }
            Ok(Some(list))
        })?,
    )?;

    let state = link.clone();
    api.set(
        "theme",
        lua.create_function(move |lua, ()| theme_table(lua, &state.observed().theme))?,
    )?;

    let state = link.clone();
    api.set(
        "window",
        lua.create_function(move |_, ()| Ok(state.observed().window.as_str()))?,
    )?;

    install_controls(lua, api, link)
}

fn install_controls(lua: &Lua, api: &Table, link: &Link) -> mlua::Result<()> {
    let state = link.clone();
    api.set(
        "play",
        lua.create_function(move |_, ()| {
            let paused = state.observed().now.as_ref().is_some_and(|n| !n.playing);
            if paused {
                state.settle_position();
                state.assume(|now| now.playing = true);
                state.push(Control::TogglePlay);
            }
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "pause",
        lua.create_function(move |_, ()| {
            let playing = state.observed().now.as_ref().is_some_and(|n| n.playing);
            if playing {
                state.settle_position();
                state.assume(|now| now.playing = false);
                state.push(Control::TogglePlay);
            }
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "toggle_play",
        lua.create_function(move |_, ()| {
            state.settle_position();
            state.assume(|now| now.playing = !now.playing);
            state.push(Control::TogglePlay);
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "next",
        lua.create_function(move |_, ()| {
            state.push(Control::Next);
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "previous",
        lua.create_function(move |_, ()| {
            state.push(Control::Previous);
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "seek",
        lua.create_function(move |_, position_ms: f64| {
            let position = position_ms.clamp(0.0, f64::from(u32::MAX)) as u32;
            state.assume(|now| now.position_ms = position);
            state.observed_at.set(Some(Instant::now()));
            state.push(Control::Seek(position));
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "set_volume",
        lua.create_function(move |_, percent: f64| {
            let volume = percent.clamp(0.0, 100.0).round() as u8;
            state.assume(|now| now.volume_percent = volume);
            state.push(Control::SetVolume(volume));
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "set_shuffle",
        lua.create_function(move |_, on: bool| {
            state.assume(|now| now.shuffle = on);
            state.push(Control::SetShuffle(on));
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "set_repeat",
        lua.create_function(move |_, mode: String| {
            let repeat = Repeat::parse(&mode).ok_or_else(|| {
                mlua::Error::runtime(format!(
                    "set_repeat: expected \"off\", \"context\" or \"track\", got {mode:?}"
                ))
            })?;
            state.assume(|now| now.repeat = repeat);
            state.push(Control::SetRepeat(repeat));
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "add_to_queue",
        lua.create_function(move |_, (uri, label): (String, Option<String>)| {
            check_uri(&uri)?;
            let label = label
                .unwrap_or_else(|| uri.clone())
                .chars()
                .take(MAX_LABEL_CHARS)
                .collect();
            state.push(Control::AddToQueue { uri, label });
            Ok(())
        })?,
    )?;

    let state = link.clone();
    api.set(
        "play_uri",
        lua.create_function(move |_, uri: String| {
            check_uri(&uri)?;
            state.push(Control::PlayUri(uri));
            Ok(())
        })?,
    )?;
    Ok(())
}
