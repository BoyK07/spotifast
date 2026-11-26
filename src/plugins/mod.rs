//! The plugin host: loads sandboxed Lua plugins from the plugins folder and
//! feeds them playback events.
//!
//! The core (manifest, runtime, host, events) is plain Rust with no egui
//! types, so it runs headless in tests. Upstream code reaches it through the
//! hooks at the bottom of this file only.

mod api;
mod events;
mod host;
mod location;
mod manifest;
mod runtime;

#[cfg(test)]
mod tests;

pub use events::{Event, Snapshot};
pub use host::{Notice, PluginHost, PluginInfo, Status};
pub use location::plugins_dir;
pub use manifest::{API_VERSION, Manifest};

use crate::app::{App, NowPlaying};
use crate::paths::AppDirs;

impl PluginHost {
    /// Loads every plugin found in the plugins folder of `dirs`.
    pub fn load(dirs: &AppDirs) -> Self {
        let mut host = Self::default();
        host.load_dir(&plugins_dir(dirs));
        host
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
        }
    }
}

/// Per-tick hook: derives events from the now-playing snapshot, runs the
/// plugins and applies what they asked for.
pub fn tick(app: &mut App) {
    let snapshot = app
        .now_playing()
        .filter(|now| !now.resuming)
        .map(|now| Snapshot::from(&now));
    for notice in app.plugins.tick(snapshot.as_ref()) {
        match notice {
            Notice::Toast { message, .. } => app.toast(message),
            Notice::Disabled { plugin, error } => {
                log::warn!("plugin {plugin} disabled: {error}");
                app.toast_error(format!("Plugin {plugin} disabled: {error}"));
            }
        }
    }
}
