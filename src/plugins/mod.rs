//! The plugin host: loads sandboxed Lua plugins from the plugins folder and
//! feeds them playback events.
//!
//! The core (manifest, runtime, host, events) is plain Rust with no egui
//! types, so it runs headless in tests. Upstream code reaches it through the
//! hooks at the bottom of this file only.

mod api;
mod draw;
mod events;
mod host;
mod location;
mod manifest;
mod player;
mod runtime;
mod section;
mod state;
mod theme;

#[cfg(test)]
mod tests;

pub use draw::{mini_windows, overlay, page, panel};
pub use events::{Event, Snapshot};
pub use host::{Notice, PluginHost, PluginInfo, Status};
pub use location::{plugins_dir, state_file};
pub use manifest::{API_VERSION, Manifest};
pub use player::{Control, LyricLine, LyricsView, Observation, QueueItem, Repeat, Theme, Window};
pub use section::settings_section;

use crate::api::models::PlayableItem;
use crate::app::{App, NowPlaying};
use crate::model::{Action, Loadable};
use crate::paths::AppDirs;
use crate::player::RepeatMode;
use crate::theme::Palette;
use fastframe_theme::Palette as _;

impl PluginHost {
    /// Loads every plugin found in the plugins folder of `dirs`.
    pub fn load(dirs: &AppDirs) -> Self {
        let mut host = Self::default();
        if let Ok(text) = std::fs::read_to_string(state_file(dirs)) {
            host.set_state(state::State::parse(&text));
        }
        host.load_dir(&plugins_dir(dirs));
        host
    }
}

impl PluginHost {
    /// `palette` with the running plugins' colour overrides applied. The
    /// light/dark flag and every colour a plugin left alone stay the user's.
    pub fn map_palette(&self, mut palette: Palette) -> Palette {
        for (name, [r, g, b]) in self.theme_overrides() {
            Palette::set(&mut palette, name, egui::Color32::from_rgb(r, g, b));
        }
        palette
    }
}

impl From<RepeatMode> for Repeat {
    fn from(mode: RepeatMode) -> Self {
        match mode {
            RepeatMode::Off => Self::Off,
            RepeatMode::Context => Self::Context,
            RepeatMode::Track => Self::Track,
        }
    }
}

impl From<Repeat> for RepeatMode {
    fn from(repeat: Repeat) -> Self {
        match repeat {
            Repeat::Off => Self::Off,
            Repeat::Context => Self::Context,
            Repeat::Track => Self::Track,
        }
    }
}

impl From<&NowPlaying> for Snapshot {
    fn from(now: &NowPlaying) -> Self {
        Self {
            uri: now.uri.clone(),
            title: now.title.clone(),
            artists: now
                .artists
                .iter()
                .map(|artist| artist.name.clone())
                .collect(),
            album: now.album_name.clone(),
            art_url: now.art_url.clone(),
            duration_ms: now.duration_ms,
            position_ms: now.position_ms,
            playing: now.playing,
            is_episode: now.is_episode,
            shuffle: now.shuffle,
            repeat: now.repeat.into(),
            volume_percent: now.volume_percent,
            device: now.device_name.clone(),
        }
    }
}

impl From<&PlayableItem> for QueueItem {
    fn from(item: &PlayableItem) -> Self {
        Self {
            uri: item.uri().to_owned(),
            title: item.name().to_owned(),
            subtitle: item.subtitle(),
            duration_ms: item.duration_ms(),
            is_episode: matches!(item, PlayableItem::Episode(_)),
        }
    }
}

/// The existing app action a plugin's request stands for.
pub fn control_action(control: Control) -> Action {
    match control {
        Control::TogglePlay => Action::TogglePlay,
        Control::Next => Action::Next,
        Control::Previous => Action::Previous,
        Control::Seek(position_ms) => Action::Seek(position_ms),
        Control::SetVolume(percent) => Action::SetVolume(percent),
        Control::SetShuffle(on) => Action::SetShuffle(on),
        Control::SetRepeat(repeat) => Action::SetRepeat(repeat.into()),
        Control::AddToQueue { uri, label } => Action::AddToQueue { uri, label },
        Control::PlayUri(uri) if uri.contains(":track:") || uri.contains(":episode:") => {
            Action::PlayUris {
                uris: vec![uri],
                index: 0,
            }
        }
        Control::PlayUri(uri) => Action::PlayContext {
            uri,
            offset_uri: None,
            offset_index: None,
        },
    }
}

/// Whether a restored page can still be shown: a plugin page needs its
/// plugin to run and to register that page.
pub fn page_exists(host: &PluginHost, page: &crate::model::Page) -> bool {
    match page {
        crate::model::Page::Plugin(id) => host.has_page(id),
        _ => true,
    }
}

/// How tall the open plugin windows make the mini player, in skin pixels.
pub fn mini_height(app: &App) -> u32 {
    app.plugins.mini_windows().iter().map(|(_, height)| height).sum()
}

fn observe(app: &mut App) -> Observation {
    let playing = app.now_playing().filter(|now| !now.resuming);
    let cover_url = playing
        .as_ref()
        .and_then(|now| now.art_small.clone().or_else(|| now.art_url.clone()));
    let cover_palette =
        cover_url.and_then(|url| app.art_palette_for(&url).map(<[[u8; 3]]>::to_vec));
    let queue = match &app.queue {
        Loadable::Loaded(queue) => queue.queue.iter().map(QueueItem::from).collect(),
        _ => Vec::new(),
    };
    let playing_uri = playing.as_ref().map(|now| now.uri.as_str());
    let lyrics = app
        .lyrics_uri
        .as_ref()
        .filter(|uri| Some(uri.as_str()) == playing_uri)
        .zip(app.lyrics.get().and_then(Option::as_ref))
        .map(|(uri, lyrics)| LyricsView {
            uri: uri.clone(),
            synced: lyrics.synced,
            instrumental: lyrics.instrumental,
            lines: lyrics
                .lines
                .iter()
                .map(|line| LyricLine {
                    at_ms: line.at_ms,
                    text: line.text.clone(),
                })
                .collect(),
        });
    let palette = &app.palette;
    let colors = [
        ("window", palette.window),
        ("panel", palette.panel),
        ("surface", palette.surface),
        ("outline", palette.outline),
        ("text", palette.text),
        ("secondary", palette.secondary),
        ("dim", palette.dim),
        ("accent", palette.accent),
        ("on_accent", palette.on_accent),
        ("danger", palette.danger),
        ("warning", palette.warning),
    ]
    .into_iter()
    .map(|(name, color)| (name, color.to_array()))
    .collect();
    Observation {
        now: playing.as_ref().map(Snapshot::from),
        queue,
        lyrics,
        cover_palette,
        theme: Theme {
            dark: palette.dark,
            colors,
        },
        window: if app.settings.winamp_window {
            Window::Mini
        } else {
            Window::Main
        },
    }
}

/// Per-tick hook: derives events from what the app shows, runs the plugins
/// and applies what they asked for.
pub fn tick(app: &mut App) {
    if app.plugins.take_close_others() {
        app.show_queue_panel = false;
        app.show_lyrics_panel = false;
        app.show_friends_panel = false;
    }
    for plugin in app.plugins.take_page_requests() {
        app.actions.push(Action::Open(crate::model::Page::Plugin(plugin)));
    }
    if !app.plugins.due(std::time::Instant::now()) {
        return;
    }
    let observation = observe(app);
    let notices = app.plugins.tick(observation);
    for notice in notices {
        match notice {
            Notice::Toast { message, .. } => app.toast(message),
            Notice::Disabled { plugin, error } => {
                app.toast_error(format!("Plugin {plugin} disabled: {error}"));
            }
        }
    }
    for control in app.plugins.take_controls() {
        app.actions.push(control_action(control));
    }
}

/// Hands a changed `plugins.json` to the background file writer.
pub fn save_state(app: &mut App) {
    if app.offline {
        return;
    }
    if let Some(text) = app.plugins.take_unsaved_state() {
        app.files.write(
            &state_file(&app.dirs),
            text,
            fastframe_file::Access::Default,
        );
    }
}
