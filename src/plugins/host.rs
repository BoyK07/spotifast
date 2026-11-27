use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::events::{Event, EventTracker};
use super::manifest::Manifest;
use super::player::{Control, Link, Observation};
use super::runtime::{Runtime, resolve_inside};
use super::state::State;

mod slots;

/// Plugins see the player at this pace; the app redraws far more often.
const MIN_TICK_SPACING: Duration = Duration::from_millis(100);
const MANIFEST_FILE: &str = "plugin.toml";

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Running,
    /// Switched off by the owner.
    Disabled,
    /// Stopped; the text says why.
    Failed(String),
}

#[derive(Clone, Debug)]
pub struct PluginInfo {
    /// Name of the plugin's folder (the manifest id when it parsed).
    pub id: String,
    pub manifest: Option<Manifest>,
    pub status: Status,
}

/// What the app should do on a plugin's behalf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Notice {
    Toast { plugin: String, message: String },
    Disabled { plugin: String, error: String },
}

struct Plugin {
    info: PluginInfo,
    runtime: Option<Runtime>,
}

/// Owns every loaded plugin. Lives in `App`.
#[derive(Default)]
pub struct PluginHost {
    dir: PathBuf,
    state: State,
    state_unsaved: bool,
    plugins: Vec<Plugin>,
    /// Plugin ids, the one started most recently last.
    started: Vec<String>,
    tracker: EventTracker,
    notices: Vec<Notice>,
    link: Link,
    /// The plugin panel took the right-hand slot while Queue, Lyrics or
    /// Activity was open: the app closes those before the panel shows.
    close_others: bool,
    last_tick: Option<Instant>,
}

impl PluginHost {
    /// Loads every plugin folder in `dir`. A missing folder means no plugins.
    pub fn load_dir(&mut self, dir: &Path) {
        dir.clone_into(&mut self.dir);
        self.reload_all();
    }

    /// Replaces the stored choices (which plugins are enabled).
    pub fn set_state(&mut self, state: State) {
        self.link.panel().set_width(state.panel_width());
        self.state = state;
    }

    /// Whether the owner wants `id` running.
    pub fn is_enabled(&self, id: &str) -> bool {
        self.state.enabled(id)
    }

    /// Switches a plugin on or off and applies it at once. Switching a
    /// failed plugin on retries it.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        self.state_unsaved |= self.state.set_enabled(id, enabled);
        self.reload(id);
    }

    /// The text to write to `plugins.json` when a choice changed since the
    /// last call.
    pub fn take_unsaved_state(&mut self) -> Option<String> {
        self.sync_mini_state();
        if !std::mem::take(&mut self.state_unsaved) {
            return None;
        }
        self.state.encode()
    }

    /// Rescans the plugins folder and starts every enabled plugin afresh.
    pub fn reload_all(&mut self) {
        self.sync_mini_state();
        self.plugins.clear();
        self.started.clear();
        let Ok(entries) = std::fs::read_dir(&self.dir) else {
            return;
        };
        let mut folders: Vec<_> = entries
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.'))
            .collect();
        folders.sort();
        let mut seen = HashSet::new();
        for folder in folders {
            let enabled = self.state.enabled(&folder);
            let plugin = self.load_plugin(&self.dir.join(&folder), &folder, enabled, &mut seen);
            self.adopt(plugin);
        }
    }

    /// Reads one plugin's files from disk again. A plugin whose folder is
    /// gone drops off the list.
    pub fn reload(&mut self, id: &str) {
        self.sync_mini_state();
        let Some(at) = self.plugins.iter().position(|plugin| plugin.info.id == id) else {
            return;
        };
        let dir = self.dir.join(id);
        if !dir.is_dir() {
            self.plugins.remove(at);
            self.started.retain(|started| started != id);
            return;
        }
        let mut seen = HashSet::new();
        let enabled = self.state.enabled(id);
        let plugin = self.load_plugin(&dir, id, enabled, &mut seen);
        self.announce(&plugin);
        self.started.retain(|started| started != id);
        self.started.push(id.to_owned());
        self.plugins[at] = plugin;
    }

    /// Moves a mini-player window choice a plugin made into the stored state.
    fn sync_mini_state(&mut self) {
        let Some(open) = self.link.nav().take_mini_change() else {
            return;
        };
        for plugin in &self.plugins {
            let id = &plugin.info.id;
            self.state_unsaved |= self.state.set_mini_open(id, open.contains(id));
        }
    }

    pub fn plugins(&self) -> impl Iterator<Item = &PluginInfo> {
        self.plugins.iter().map(|plugin| &plugin.info)
    }

    /// Whether a tick has anything to do: a running plugin, or notices from
    /// loading that still wait for delivery. Lets the app skip building
    /// observations nobody reads.
    pub fn needs_tick(&self) -> bool {
        !self.notices.is_empty() || self.plugins.iter().any(|plugin| plugin.runtime.is_some())
    }

    /// Whether the app should build an observation now: pending notices
    /// always, otherwise at most once per [`MIN_TICK_SPACING`].
    pub fn due(&self, at: Instant) -> bool {
        !self.notices.is_empty()
            || self.needs_tick()
                && self
                    .last_tick
                    .is_none_or(|last| at.saturating_duration_since(last) >= MIN_TICK_SPACING)
    }

    /// How often `position` events fire while playing.
    pub fn set_position_interval(&mut self, interval: Duration) {
        self.tracker.set_position_interval(interval);
    }

    /// Palette colours the running plugins override, one entry per colour.
    /// When several plugins set the same colour the one started last wins
    /// (switching a plugin on or reloading it counts as starting it).
    pub fn theme_overrides(&self) -> Vec<(&'static str, [u8; 3])> {
        let mut merged: Vec<(&'static str, [u8; 3])> = Vec::new();
        let layers = self
            .started
            .iter()
            .filter_map(|id| self.plugins.iter().find(|plugin| plugin.info.id == *id))
            .filter_map(|plugin| plugin.runtime.as_ref())
            .flat_map(Runtime::theme_overrides);
        for (name, color) in layers {
            match merged.iter_mut().find(|(known, _)| *known == name) {
                Some(entry) => entry.1 = color,
                None => merged.push((name, color)),
            }
        }
        merged
    }

    /// What plugins asked the player to do since the last call.
    pub fn take_controls(&mut self) -> Vec<Control> {
        self.link.take_controls()
    }

    /// Derives events from `observation`, delivers them, and returns what
    /// plugins asked for and which plugins got disabled.
    pub fn tick(&mut self, observation: Observation) -> Vec<Notice> {
        self.tick_at(observation, Instant::now())
    }

    pub(super) fn tick_at(&mut self, observation: Observation, at: Instant) -> Vec<Notice> {
        self.last_tick = Some(at);
        let events = self.tracker.update(&observation, at);
        self.link.observe(observation);
        for plugin in &mut self.plugins {
            Self::deliver(plugin, &events, &mut self.notices);
        }
        std::mem::take(&mut self.notices)
    }

    fn deliver(plugin: &mut Plugin, events: &[Event], notices: &mut Vec<Notice>) {
        let Some(runtime) = &plugin.runtime else {
            return;
        };
        let failure = events.iter().find_map(|event| runtime.emit(event).err());
        Self::collect_toasts(&plugin.info.id, runtime, notices);
        if let Some(error) = failure {
            Self::disable(plugin, error, notices);
        }
    }

    fn disable(plugin: &mut Plugin, error: String, notices: &mut Vec<Notice>) {
        plugin.runtime = None;
        plugin.info.status = Status::Failed(error.clone());
        notices.push(Notice::Disabled {
            plugin: plugin.info.id.clone(),
            error,
        });
    }

    fn collect_toasts(id: &str, runtime: &Runtime, notices: &mut Vec<Notice>) {
        notices.extend(
            runtime
                .take_toasts()
                .into_iter()
                .map(|message| Notice::Toast {
                    plugin: id.to_owned(),
                    message,
                }),
        );
    }

    fn adopt(&mut self, plugin: Plugin) {
        self.announce(&plugin);
        self.started.push(plugin.info.id.clone());
        self.plugins.push(plugin);
    }

    /// Queues what a freshly loaded plugin already asked for or failed with.
    fn announce(&mut self, plugin: &Plugin) {
        if let Some(runtime) = &plugin.runtime {
            Self::collect_toasts(&plugin.info.id, runtime, &mut self.notices);
        }
        if let Status::Failed(error) = &plugin.info.status {
            self.notices.push(Notice::Disabled {
                plugin: plugin.info.id.clone(),
                error: error.clone(),
            });
        }
    }

    fn load_plugin(
        &self,
        dir: &Path,
        folder: &str,
        enabled: bool,
        seen: &mut HashSet<String>,
    ) -> Plugin {
        let failed = |manifest: Option<Manifest>, error: String| Plugin {
            info: PluginInfo {
                id: folder.to_owned(),
                manifest,
                status: Status::Failed(error),
            },
            runtime: None,
        };
        let manifest = match Self::read_manifest(dir) {
            Ok(manifest) => manifest,
            Err(error) => return failed(None, error),
        };
        if manifest.id != folder {
            let error = format!("folder name must match the plugin id {:?}", manifest.id);
            return failed(Some(manifest), error);
        }
        if !seen.insert(manifest.id.clone()) {
            return failed(Some(manifest), "duplicate plugin id".to_owned());
        }
        if !enabled {
            return Plugin {
                info: PluginInfo {
                    id: manifest.id.clone(),
                    manifest: Some(manifest),
                    status: Status::Disabled,
                },
                runtime: None,
            };
        }
        self.link
            .nav()
            .seed_mini(&manifest.id, self.state.mini_open(&manifest.id));
        match Runtime::start(&manifest.id, dir, &manifest.entry, &self.link) {
            Ok(runtime) => Plugin {
                info: PluginInfo {
                    id: manifest.id.clone(),
                    manifest: Some(manifest),
                    status: Status::Running,
                },
                runtime: Some(runtime),
            },
            Err(error) => failed(Some(manifest), error),
        }
    }

    fn read_manifest(dir: &Path) -> Result<Manifest, String> {
        let root = dir.canonicalize().map_err(|error| error.to_string())?;
        let path = resolve_inside(&root, Path::new(MANIFEST_FILE))
            .map_err(|_| format!("{MANIFEST_FILE} not found"))?;
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        Manifest::parse(&text).map_err(|error| format!("{MANIFEST_FILE}: {error}"))
    }
}
