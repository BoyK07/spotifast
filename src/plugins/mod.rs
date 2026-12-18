//! The plugin host: loads sandboxed Lua plugins from the plugins folder and
//! feeds them playback events.
//!
//! The core (manifest, runtime, host, events) is plain Rust with no egui
//! types, so it runs headless in tests. Upstream code reaches it through the
//! hooks at the bottom of this file only.

#[cfg(not(panic = "unwind"))]
compile_error!("plugins need panic = \"unwind\": Lua errors unwind through host functions");

mod api;
mod catalog;
mod dj;
mod draw;
mod events;
mod extend;
mod gpu_driver;
mod host;
mod icons;
mod install;
mod local;
mod location;
mod manifest;
mod market;
mod net;
mod permissions;
mod player;
mod runtime;
mod state;
mod storage;
mod theme;
mod transport;

#[cfg(test)]
mod catalog_tests;
#[cfg(test)]
mod gpu_driver_tests;
#[cfg(test)]
mod market_tests;
#[cfg(test)]
mod net_tests;
#[cfg(test)]
mod tests;

pub use catalog::{CatalogEntry, Status as CatalogStatus};
pub use dj::View as DjView;
#[cfg(test)]
pub use draw::pretend_pip_window;
pub use draw::{
    MiniSkin, PipWindow, Slot, SlotOpen, backdrop, mini_window, mini_windows_drawn, overlay, page,
    panel, pip, pip_attached, pip_clear_color, pip_sync, pip_wanted, pip_window,
    remember_pip_geometry, slot_begin, slot_end, slot_replaced,
};
pub use events::{Event, Snapshot};
pub use extend::{
    Answer, BUTTON_EDGE, Builtin, ButtonView, Call, DialogKind, DialogView, Feature, MenuTarget,
    MenuView, Place, button, buttons_width, context_menu, dialogs, handle_keys, playbar_buttons,
    press_button, topbar_buttons,
};
pub use host::{Chip, Listed, Notice, Origin, PluginHost, PluginInfo, Request, Status};
pub use location::{plugins_dir, starter_dir, state_file, storage_dir};
pub use manifest::{API_VERSION, Manifest, Permissions, Setting, SettingKind};
pub use market::plugins_page;
pub use permissions::Approval;
pub use player::{
    Control, LyricLine, LyricsView, Observation, Provenance, QueueItem, Repeat, Theme, Window,
};

use crate::api::models::PlayableItem;
use crate::app::{App, NowPlaying};
use crate::model::{Action, Loadable};
use crate::paths::AppDirs;
use crate::player::RepeatMode;
use crate::theme::Palette;
use fastframe_theme::Palette as _;

impl PluginHost {
    /// Loads every plugin found in the plugins folder of `dirs`, after
    /// copying the starter set that ships beside the executable on the first
    /// run.
    pub fn load(dirs: &AppDirs) -> Self {
        Self::load_with_starter(dirs, starter_dir().as_deref())
    }

    pub(crate) fn load_with_starter(dirs: &AppDirs, starter: Option<&std::path::Path>) -> Self {
        let mut host = Self::default();
        if let Ok(text) = std::fs::read_to_string(state_file(dirs)) {
            host.set_state(state::State::parse(&text));
        }
        host.set_storage_dir(storage_dir(dirs));
        let plugins = plugins_dir(dirs);
        install::recover(&plugins);
        if let Some(starter) = starter {
            host.seed_starter(starter, &plugins);
        }
        host.load_dir(&plugins);
        host
    }
}

impl PluginHost {
    /// `palette` with the running plugins' colour overrides applied. The
    /// light/dark flag and every colour a plugin left alone stay the user's.
    /// The translucency a backdrop asks for is not part of it, since only the
    /// window that draws the backdrop can have it: see `backdrop_opacity`.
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
            art_url: now
                .art_url
                .clone()
                .filter(|url| url != crate::dj::COVER_URI),
            duration_ms: now.duration_ms,
            position_ms: now.position_ms,
            lyrics_shift_ms: 0,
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
        Control::DjPlay => Action::PlayDj,
        Control::DjNextSet => Action::DjNextSet,
        Control::PlayUri(uri) => Action::PlayContext {
            uri,
            offset_uri: None,
            offset_index: None,
        },
    }
}

pub use runtime::install_abort_hook;

/// Whether a restored page can still be shown: a plugin page needs its
/// plugin to run and to register that page, and a profile needs the plugin
/// that switches profiles on.
pub fn page_exists(host: &PluginHost, page: &crate::model::Page) -> bool {
    match page {
        crate::model::Page::Plugin(id) => host.has_page(id),
        crate::model::Page::User(_) => host.enabled(Feature::Profiles),
        _ => true,
    }
}

/// How tall the open plugin windows make the mini player, in skin pixels.
pub fn mini_height(app: &App) -> u32 {
    app.plugins
        .mini_windows()
        .iter()
        .map(|(_, height)| height)
        .sum()
}

/// The height the open plugin windows add to the mini player's first
/// window size, so the window opens at its final size instead of growing
/// after the first frame. Windows Media Player skins draw no plugin windows.
pub fn mini_first_height(app: &App) -> f32 {
    if app.winamp.skin.wmp.is_some() {
        return 0.0;
    }
    let unit = crate::winamp::WinampState::scale(&app.settings, 1.0, &app.winamp.skin);
    (mini_height(app) * unit) as f32
}

fn observe(app: &mut App) -> Observation {
    let playing = app.now_playing().filter(|now| !now.resuming);
    let cover_url = playing
        .as_ref()
        .and_then(|now| now.art_small.clone().or_else(|| now.art_url.clone()))
        .filter(|url| url != crate::dj::COVER_URI);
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
    .map(|(name, color)| (name, color.to_srgba_unmultiplied()))
    .collect();
    let now = playing.as_ref().map(|playing| Snapshot {
        lyrics_shift_ms: app.lyrics_shift_ms(playing),
        ..Snapshot::from(playing)
    });
    let engine = match &playing {
        Some(now) if now.local => "librespot",
        _ if app.targets_own_soloist() => "soloist",
        Some(_) => "device",
        None => "none",
    };
    Observation {
        now,
        queue,
        lyrics,
        cover_palette,
        theme: Theme {
            dark: palette.dark,
            colors,
        },
        dj: app.dj_view(),
        provenance: Provenance {
            last_local_control: app.backend.last_control(),
            on_this_device: matches!(engine, "librespot" | "soloist"),
            engine,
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
    if app.plugins.has_queued() {
        app.plugins.run_queued();
        let notices = app.plugins.take_notices();
        settle(app, notices);
    }
    app.sync_dj_switch();
    app.plugins.set_proxy(&app.applied_proxy);
    app.plugins.set_runtime(&app.backend.art().runtime());
    app.plugins.fetch_wanted_catalog();
    apply_requests(app);
    write_state(app, false);
    write_storage(app, false);
    drop_dead_pages(app);
    if app.plugins.take_close_others() {
        app.show_queue_panel = false;
        app.show_lyrics_panel = false;
        app.show_friends_panel = false;
    }
    for plugin in app.plugins.take_page_requests() {
        app.actions
            .push(Action::Open(crate::model::Page::Plugin(plugin)));
    }
    if !app.plugins.due(std::time::Instant::now()) {
        return;
    }
    let observation = observe(app);
    let notices = app.plugins.tick(observation);
    settle(app, notices);
}

/// Shows what plugins want shown and queues the player actions they asked
/// for.
fn settle(app: &mut App, notices: Vec<Notice>) {
    for notice in notices {
        match notice {
            Notice::Toast { message, .. } => app.toast(message),
            Notice::Disabled { plugin, error } => {
                app.toast_error(format!("Plugin {plugin} disabled: {error}"));
            }
        }
    }
    queue_controls(app);
}

/// Queues the player actions plugins asked for since the last call. The app
/// runs this after drawing too, so a control asked for in a draw callback is
/// carried out in the same frame, before the next tick observes the player
/// and would show the state from before it.
pub fn queue_controls(app: &mut App) {
    for control in app.plugins.take_controls() {
        app.actions.push(control_action(control));
    }
}

/// Carries out what the settings view queued while it was drawn.
fn apply_requests(app: &mut App) {
    let requests = app.plugins.take_requests();
    if requests.is_empty() {
        return;
    }
    for request in requests {
        match request {
            Request::OpenFolder => open_plugins_folder(app),
            other => app.plugins.apply(other),
        }
    }
}

fn open_plugins_folder(app: &mut App) {
    let folder = plugins_dir(&app.dirs);
    let opened = std::fs::create_dir_all(&folder).and_then(|()| crate::opener::open(&folder));
    if let Err(error) = opened {
        app.toast_error(format!("Couldn't open {}: {error}", folder.display()));
    }
}

/// Keeps frames coming while a plugin's request or a catalog download runs,
/// so its result is delivered without waiting for input, and while a changed
/// `plugins.json` waits for its delay.
pub fn wake_for_requests(app: &App, ctx: &egui::Context) {
    if app.plugins.net_busy() {
        ctx.request_repaint_after(std::time::Duration::from_millis(100));
    } else if app.plugins.state_pending() && !app.offline {
        ctx.request_repaint_after(std::time::Duration::from_millis(500));
    }
}

/// Hands a changed `plugins.json` to the background file writer: once it
/// stopped changing for a moment, or at once when `all` is set.
fn write_state(app: &mut App, all: bool) {
    if app.offline {
        return;
    }
    let text = if all {
        app.plugins.take_unsaved_state()
    } else {
        app.plugins.take_settled_state(std::time::Instant::now())
    };
    if let Some(text) = text {
        app.files.write(
            &state_file(&app.dirs),
            text,
            fastframe_file::Access::Default,
        );
    }
}

/// Hands `plugins.json` and every plugin's stored values to the background
/// file writer, at exit and whenever the window closes.
pub fn save_storage(app: &mut App) {
    write_state(app, true);
    write_storage(app, true);
}

/// Removes plugin pages whose plugin no longer shows them from the
/// navigation history, so Back and Forward skip them. When the page on
/// screen goes, the person lands on the entry before it.
fn drop_dead_pages(app: &mut App) {
    use crate::model::Page;
    let dead = |page: &Page, plugins: &PluginHost| matches!(page, Page::Plugin(id) if !plugins.has_page(id));
    if !app.history.iter().any(|page| dead(page, &app.plugins)) {
        return;
    }
    let shown = app.history.get(app.history_index).cloned();
    let before = app.history[..app.history_index.min(app.history.len())]
        .iter()
        .filter(|page| !dead(page, &app.plugins))
        .count();
    let current_survives = shown.as_ref().is_some_and(|page| !dead(page, &app.plugins));
    let plugins = &app.plugins;
    app.history.retain(|page| !dead(page, plugins));
    if app.history.is_empty() {
        app.history.push(Page::Home);
    }
    let index = if current_survives {
        before
    } else {
        before.saturating_sub(1)
    };
    app.history_index = index.min(app.history.len() - 1);
    if !current_survives {
        app.actions.push(Action::Open(app.page().clone()));
    }
}

/// Draws the sidebar row of the Plugins page with `row`, which draws one
/// navigation row for a title and whether that page is shown.
pub fn sidebar_entry(
    app: &mut App,
    ui: &mut egui::Ui,
    row: impl Fn(&mut egui::Ui, &str, bool) -> egui::Response,
) {
    let page = crate::model::Page::Plugins;
    if row(ui, "Plugins", *app.page() == page).clicked() {
        app.actions.push(Action::Open(page));
    }
}

/// Draws the sidebar rows of the plugin pages with `row`, which draws one
/// navigation row for a title and whether that page is shown.
pub fn sidebar_pages(
    app: &mut App,
    ui: &mut egui::Ui,
    row: impl Fn(&mut egui::Ui, &str, bool) -> egui::Response,
) {
    for (id, title) in app.plugins.page_entries() {
        let page = crate::model::Page::Plugin(id);
        if row(ui, &title, *app.page() == page).clicked() {
            app.actions.push(Action::Open(page));
        }
    }
}

fn write_storage(app: &mut App, all: bool) {
    if app.offline {
        return;
    }
    for (path, text) in app.plugins.take_unsaved_storage(all) {
        app.files
            .write(&path, text, fastframe_file::Access::Default);
    }
}
