use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::Value;

use super::catalog::{CatalogEntry, Installed, Market, is_newer};
use super::events::{Event, EventTracker, replay};
use super::gpu_driver::{Answer, Applied, DriverError, Finished, Undo, Worker};
use super::icons;
use super::install;
use super::local::Local;
use super::manifest::{Manifest, Setting};
use super::net::{Dispatcher, Done};
use super::permissions::{self, Approval};
use super::player::{Control, Link, Observation};
use super::runtime::{Runtime, resolve_inside};
use super::state::{STARTER_ORIGIN, State};
use super::storage::{Storage, StorageData, WRITE_DELAY};

mod browse;
pub use browse::{Chip, Listed, Origin};
mod extend;
mod slots;

/// Plugins see the player at this pace; the app redraws far more often.
const MIN_TICK_SPACING: Duration = Duration::from_millis(100);
/// How long `plugins.json` waits after its last quick-repeating change.
const STATE_SETTLE: Duration = Duration::from_secs(1);
const MANIFEST_FILE: &str = "plugin.toml";

/// A folder name `reload` may adopt as a new plugin: not hidden (those are
/// installs in progress).
fn valid_folder_name(id: &str) -> bool {
    !id.starts_with('.')
}

/// Whether a folder is meant as a plugin: it has a manifest or some Lua. A
/// folder with neither (documentation, assets) is not reported as broken.
fn looks_like_plugin(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return true;
    };
    entries.filter_map(Result::ok).any(|entry| {
        let name = entry.file_name();
        name == MANIFEST_FILE || Path::new(&name).extension().is_some_and(|e| e == "lua")
    })
}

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

/// Something the owner asked for from the Plugins page. The view
/// only queues it; the app applies it in the plugins tick.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    Enable(String, bool),
    Reload(String),
    ReloadAll,
    /// Allow (true) or deny (false) the network access a plugin asks for.
    Network(String, bool),
    /// Allow (true) or deny (false) the graphics driver setting a plugin
    /// asks to change.
    GpuDriver(String, bool),
    Setting {
        id: String,
        key: String,
        value: Value,
    },
    /// Handled by the app, which owns the folder location.
    OpenFolder,
    /// Fetch the plugin catalog (again).
    RefreshCatalog,
    /// Install or update the catalog's plugin with this id.
    Install(String),
    /// Delete the installed plugin's folder.
    Uninstall(String),
}

struct Plugin {
    info: PluginInfo,
    runtime: Option<Runtime>,
    local: Local,
    /// Events for this plugin alone, delivered on the next tick.
    inbox: Vec<Event>,
}

/// Owns every loaded plugin. Lives in `App`.
#[derive(Default)]
pub struct PluginHost {
    dir: PathBuf,
    state: State,
    /// When a choice last changed and `plugins.json` was not written since.
    state_changed_at: Option<Instant>,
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
    /// Which slots a plugin drew in place of the app's, as [`Slot::bit`]s.
    replaced_slots: std::cell::Cell<u8>,
    /// Plugin code the person's last frame asked to run.
    queued: Vec<crate::plugins::Call>,
    requests: Vec<Request>,
    /// Where plugin storage files live; `None` keeps storage in memory.
    storage_dir: Option<PathBuf>,
    storages: HashMap<String, Storage>,
    pub(super) net: Dispatcher,
    /// Changes the graphics driver setting, off the UI thread.
    pub(super) gpu: Worker,
    /// A failed restore was reported this run; later ones stay quiet.
    gpu_restore_reported: bool,
    pub(super) market: Market,
    pub(super) icons: icons::Store,
    /// The Plugins page wants the catalog; the next tick fetches it when
    /// it is out of date.
    catalog_wanted: bool,
    /// The picture-in-picture window the app shows, if any.
    pub(super) pip: crate::plugins::draw::PipShown,
}

impl PluginHost {
    /// Loads every plugin folder in `dir`. A missing folder means no plugins.
    pub fn load_dir(&mut self, dir: &Path) {
        dir.clone_into(&mut self.dir);
        self.reload_all();
    }

    /// Keeps each plugin's stored values in `<dir>/<id>.json`.
    pub fn set_storage_dir(&mut self, dir: PathBuf) {
        self.storage_dir = Some(dir);
    }

    /// Replaces the stored choices (which plugins are enabled, their
    /// settings).
    pub fn set_state(&mut self, state: State) {
        self.link.panel().set_width(state.panel_width());
        self.state = state;
    }

    fn state_changed(&mut self, changed: bool) {
        if changed {
            self.state_changed_at = Some(Instant::now());
        }
    }

    /// Copies the plugins of the starter set that are missing, once, switched
    /// off until the owner enables them: later runs leave the plugins folder
    /// alone, so a plugin the owner removed stays removed.
    pub fn seed_starter(&mut self, starter: &Path, plugins: &Path) {
        if self.state.starter_seeded() || !starter.is_dir() {
            return;
        }
        let (copied, complete) = install::seed_starter(starter, plugins);
        let mut changed = false;
        for id in copied {
            changed |= self.state.set_origin(&id, STARTER_ORIGIN);
            changed |= self.state.set_enabled(&id, false);
        }
        if complete {
            changed |= self.state.set_starter_seeded();
        }
        self.state_changed(changed);
    }

    /// Whether the owner wants `id` running.
    pub fn is_enabled(&self, id: &str) -> bool {
        self.state.enabled(id)
    }

    /// What the owner decided about the network access `id` asks for.
    pub fn network_approval(&self, id: &str) -> Approval {
        permissions::approval(
            &self.declared_hosts(id),
            self.state.network_grant(id).as_deref(),
        )
    }

    /// The hosts `id` asks to reach.
    pub fn declared_hosts(&self, id: &str) -> Vec<String> {
        self.plugins
            .iter()
            .find(|plugin| plugin.info.id == id)
            .and_then(|plugin| plugin.info.manifest.as_ref())
            .map(|manifest| manifest.permissions.network.clone())
            .unwrap_or_default()
    }

    /// Records the owner's decision. Revoking restarts the plugin, which
    /// drops its pending requests.
    pub fn set_network_approval(&mut self, id: &str, granted: bool) {
        let hosts = if granted {
            self.declared_hosts(id)
        } else {
            Vec::new()
        };
        let changed = self.state.set_network_grant(id, &hosts);
        self.state_changed(changed);
        if changed && !granted {
            self.reload(id);
        }
    }

    /// What the owner decided about `id` changing the graphics driver
    /// setting.
    pub fn gpu_driver_approval(&self, id: &str) -> Approval {
        permissions::flag_approval(
            self.declares_gpu_driver(id),
            self.state.gpu_driver_grant(id),
        )
    }

    fn declares_gpu_driver(&self, id: &str) -> bool {
        self.plugins
            .iter()
            .find(|plugin| plugin.info.id == id)
            .and_then(|plugin| plugin.info.manifest.as_ref())
            .is_some_and(|manifest| manifest.permissions.gpu_driver)
    }

    /// Records the owner's decision and restarts the plugin, so it can ask
    /// again with it; a revoked change is put back.
    pub fn set_gpu_driver_approval(&mut self, id: &str, granted: bool) {
        if !self.declares_gpu_driver(id) {
            return;
        }
        let changed = self.state.set_gpu_driver_grant(id, granted);
        self.state_changed(changed);
        if changed {
            self.reload(id);
        }
    }

    /// Puts the graphics driver setting back once no plugin that is switched
    /// on and allowed to may keep it changed.
    fn reconcile_gpu_driver(&mut self) {
        if self.gpu.restoring() {
            return;
        }
        let Some(undo) = self.state.gpu_driver_undo() else {
            return;
        };
        let wanted = self.plugins.iter().any(|plugin| {
            let id = plugin.info.id.as_str();
            plugin
                .info
                .manifest
                .as_ref()
                .is_some_and(|manifest| manifest.permissions.gpu_driver)
                && self.state.enabled(id)
                && self.state.gpu_driver_grant(id) == Some(true)
        });
        if !wanted {
            self.gpu.restore(undo);
        }
    }

    /// Whether a graphics driver change runs in the background.
    pub fn gpu_busy(&self) -> bool {
        self.gpu.busy()
    }

    #[cfg(test)]
    pub(super) fn gpu_driver_undo(&self) -> Option<super::gpu_driver::Undo> {
        self.state.gpu_driver_undo()
    }

    #[cfg(test)]
    pub(super) fn set_gpu_driver(&mut self, driver: std::sync::Arc<dyn super::gpu_driver::Driver>) {
        self.gpu = Worker::new(driver);
    }

    /// Plugin requests follow the app's proxy settings.
    pub fn set_proxy(&mut self, proxy: &crate::settings::ProxyConfig) {
        self.net.set_proxy(proxy);
    }

    /// Plugin requests and catalog downloads run on the backend's runtime.
    pub fn set_runtime(&mut self, handle: &tokio::runtime::Handle) {
        self.net.transport().set_runtime(handle);
    }

    /// Whether plugin requests or catalog downloads are still running.
    pub fn net_busy(&self) -> bool {
        self.net.busy() || self.market.busy() || self.icons.busy()
    }

    /// The plugin catalog and where its fetch stands.
    pub fn catalog(&self) -> &Market {
        &self.market
    }

    /// The catalog's plugins that are not installed.
    pub fn installable(&self) -> Vec<CatalogEntry> {
        self.market
            .entries()
            .iter()
            .filter(|entry| !self.plugins.iter().any(|plugin| plugin.info.id == entry.id))
            .cloned()
            .collect()
    }

    /// The catalog entry that would update installed plugin `id`. Only a
    /// plugin that came from this catalog is offered one: a plugin the owner
    /// made or added by hand is never replaced by catalog code.
    pub fn update_for(&self, id: &str) -> Option<CatalogEntry> {
        if self.state.origin(id) != Some(self.market.index_url()) {
            return None;
        }
        let installed = self
            .plugins
            .iter()
            .find(|plugin| plugin.info.id == id)?
            .info
            .manifest
            .as_ref()
            .map(|manifest| manifest.version.as_str());
        self.market
            .entries()
            .iter()
            .find(|entry| {
                entry.id == id && installed.is_none_or(|version| is_newer(&entry.version, version))
            })
            .cloned()
    }

    #[cfg(feature = "demo")]
    pub fn demo_catalog(&mut self, offline: bool) {
        self.market.demo(offline);
    }

    /// Whether the page should ask for the catalog.
    pub fn catalog_stale(&self) -> bool {
        self.market.stale(Instant::now())
    }

    /// Called while the Plugins page is on screen.
    pub fn want_catalog(&mut self) {
        self.catalog_wanted = true;
    }

    /// Fetches the catalog when the page wants it and it is out of date.
    pub fn fetch_wanted_catalog(&mut self) {
        if std::mem::take(&mut self.catalog_wanted) && self.catalog_stale() {
            self.refresh_catalog();
        }
    }

    fn refresh_catalog(&mut self) {
        self.market.refresh(self.net.transport());
    }

    fn install_from_catalog(&mut self, id: &str) {
        let Some(entry) = self
            .market
            .entries()
            .iter()
            .find(|entry| entry.id == id)
            .cloned()
        else {
            return;
        };
        let installed = self.plugins.iter().any(|plugin| plugin.info.id == id);
        if installed && self.update_for(id).is_none() {
            self.notices.push(Notice::Toast {
                plugin: entry.id,
                message: format!("{} was not installed from the catalog", entry.name),
            });
            return;
        }
        let started =
            self.market
                .install(self.net.transport(), self.dir.clone(), &entry, installed);
        if let Err(error) = started {
            self.notices.push(Notice::Toast {
                plugin: entry.id.clone(),
                message: format!("Couldn't install {}: {error}", entry.name),
            });
        }
    }

    /// A starter plugin that matches the catalog's entry (same version) is
    /// from that catalog and gets its updates; any other stays local.
    fn adopt_starter_origins(&mut self) {
        let mut changed = false;
        for plugin in &self.plugins {
            let id = plugin.info.id.as_str();
            let same = plugin.info.manifest.as_ref().is_some_and(|manifest| {
                self.market
                    .entries()
                    .iter()
                    .any(|entry| entry.id == id && entry.version == manifest.version)
            });
            if same && self.state.origin(id) == Some(STARTER_ORIGIN) {
                changed |= self.state.set_origin(id, self.market.index_url());
            }
        }
        self.state_changed(changed);
    }

    /// Records that `id` came from the catalog, as an install would.
    #[cfg(test)]
    pub(super) fn trust_catalog_origin(&mut self, id: &str) {
        let url = self.market.index_url().to_owned();
        self.state.set_origin(id, &url);
    }

    /// Takes in a finished install: a new or updated plugin starts, a failed
    /// one leaves what was installed as it was.
    fn finish_install(&mut self, done: Installed) {
        let message = match done.result {
            Ok(manifest) => {
                let mut changed = false;
                if !done.replaced {
                    // Nothing an earlier plugin of this id left behind
                    // carries over to a new one.
                    changed |= self.state.forget(&done.id);
                    self.forget_storage(&done.id);
                }
                // New code asks for its permissions afresh.
                changed |= self.state.clear_network_grant(&done.id);
                changed |= self.state.clear_gpu_driver_grant(&done.id);
                changed |= self.state.set_origin(&done.id, self.market.index_url());
                self.state_changed(changed);
                self.reload(&done.id);
                format!("Installed {} {}", done.name, manifest.version)
            }
            Err(error) => format!("Couldn't install {}: {error}", done.name),
        };
        self.notices.push(Notice::Toast {
            plugin: done.id,
            message,
        });
    }

    fn forget_storage(&mut self, id: &str) {
        self.storages.remove(id);
        if let Some(dir) = &self.storage_dir {
            let _ = std::fs::remove_file(dir.join(format!("{id}.json")));
        }
    }

    /// Switches a plugin on or off and applies it at once. Switching a
    /// failed plugin on retries it.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) {
        let changed = self.state.set_enabled(id, enabled);
        self.state_changed(changed);
        self.reload(id);
    }

    /// The text to write to `plugins.json` when a choice changed since the
    /// last call, at once (at exit).
    pub fn take_unsaved_state(&mut self) -> Option<String> {
        self.take_unsaved_state_at(Instant::now(), Duration::ZERO)
    }

    /// Like [`PluginHost::take_unsaved_state`], but waits until the state
    /// stopped changing for [`STATE_SETTLE`], so dragging a slider or the
    /// panel edge does not write a file per frame.
    pub fn take_settled_state(&mut self, at: Instant) -> Option<String> {
        self.take_unsaved_state_at(at, STATE_SETTLE)
    }

    pub(super) fn take_unsaved_state_at(
        &mut self,
        now: Instant,
        delay: Duration,
    ) -> Option<String> {
        self.sync_mini_state();
        let changed = self.state_changed_at?;
        if now.saturating_duration_since(changed) < delay {
            return None;
        }
        self.state_changed_at = None;
        self.state.encode()
    }

    /// Whether a change waits to be written.
    pub fn state_pending(&self) -> bool {
        self.state_changed_at.is_some()
    }

    /// Queues a request from the settings view for the next tick.
    pub fn request(&mut self, request: Request) {
        if let Request::Setting { id, key, .. } = &request {
            self.requests.retain(|queued| {
                !matches!(queued, Request::Setting { id: queued_id, key: queued_key, .. }
                    if queued_id == id && queued_key == key)
            });
        }
        self.requests.push(request);
    }

    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// Carries out a request. `OpenFolder` is the app's to carry out.
    pub fn apply(&mut self, request: Request) {
        match request {
            Request::Enable(id, enabled) => self.set_enabled(&id, enabled),
            Request::Reload(id) => self.reload(&id),
            Request::ReloadAll => self.reload_all(),
            Request::Network(id, granted) => self.set_network_approval(&id, granted),
            Request::GpuDriver(id, granted) => self.set_gpu_driver_approval(&id, granted),
            Request::Setting { id, key, value } => self.set_setting(&id, &key, &value),
            Request::RefreshCatalog => self.refresh_catalog(),
            Request::Install(id) => self.install_from_catalog(&id),
            Request::Uninstall(id) => self.uninstall(&id),
            Request::OpenFolder => {}
        }
    }

    /// The settings a plugin declares with their current values.
    pub fn setting_values(&self, id: &str) -> Vec<(Setting, Value)> {
        let Some(manifest) = self
            .plugins
            .iter()
            .find(|plugin| plugin.info.id == id)
            .and_then(|plugin| plugin.info.manifest.as_ref())
        else {
            return Vec::new();
        };
        manifest
            .settings
            .iter()
            .map(|setting| {
                let value = setting.resolve(self.state.setting(id, &setting.key));
                (setting.clone(), value)
            })
            .collect()
    }

    /// Stores a new value for one of the plugin's settings (anything that
    /// does not fit the schema is ignored) and tells the running plugin.
    pub fn set_setting(&mut self, id: &str, key: &str, value: &Value) {
        let Some(plugin) = self.plugins.iter_mut().find(|plugin| plugin.info.id == id) else {
            return;
        };
        let Some(setting) = plugin
            .info
            .manifest
            .as_ref()
            .and_then(|manifest| manifest.settings.iter().find(|setting| setting.key == key))
        else {
            return;
        };
        let Some(value) = setting.kind.coerce(value) else {
            return;
        };
        if value == setting.resolve(self.state.setting(id, key)) {
            return;
        }
        if self.state.set_setting(id, key, value.clone()) {
            self.state_changed_at = Some(Instant::now());
        }
        plugin
            .local
            .values
            .borrow_mut()
            .insert(key.to_owned(), value.clone());
        if plugin.runtime.is_some() {
            plugin.inbox.push(Event::SettingChanged {
                key: key.to_owned(),
                value,
            });
        }
    }

    /// The files to write for storage that changed a moment ago, or at all
    /// when `all` is set (at exit).
    pub fn take_unsaved_storage(&mut self, all: bool) -> Vec<(PathBuf, String)> {
        let delay = if all { Duration::ZERO } else { WRITE_DELAY };
        self.take_unsaved_storage_at(Instant::now(), delay)
    }

    pub(super) fn take_unsaved_storage_at(
        &mut self,
        now: Instant,
        delay: Duration,
    ) -> Vec<(PathBuf, String)> {
        let Some(dir) = &self.storage_dir else {
            return Vec::new();
        };
        self.storages
            .iter()
            .filter_map(|(id, storage)| {
                let text = storage.borrow_mut().take_unsaved(now, delay)?;
                Some((dir.join(format!("{id}.json")), text))
            })
            .collect()
    }

    /// The storage of plugin `id`, read from disk the first time.
    fn storage_for(&mut self, id: &str) -> Storage {
        if let Some(storage) = self.storages.get(id) {
            return Rc::clone(storage);
        }
        let data = self
            .storage_dir
            .as_ref()
            .and_then(|dir| std::fs::read_to_string(dir.join(format!("{id}.json"))).ok())
            .map(|text| StorageData::parse(&text))
            .unwrap_or_default();
        let storage = Storage::new(std::cell::RefCell::new(data));
        self.storages.insert(id.to_owned(), Rc::clone(&storage));
        storage
    }

    /// Rescans the plugins folder and starts every enabled plugin afresh.
    pub fn reload_all(&mut self) {
        self.sync_mini_state();
        self.icons.forget_all();
        self.plugins.clear();
        self.started.clear();
        let mut folders: Vec<_> = std::fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter(|entry| entry.path().is_dir())
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| !name.starts_with('.'))
            .filter(|name| looks_like_plugin(&self.dir.join(name)))
            .collect();
        folders.sort();
        // A plugin whose folder is gone takes its origin with it, so a new
        // plugin with the same id is not taken for the catalog's.
        let mut changed = false;
        for id in self.state.origin_ids() {
            if !folders.contains(&id) {
                changed |= self.state.clear_origin(&id);
            }
        }
        self.state_changed(changed);
        let mut seen = HashSet::new();
        for folder in folders {
            let enabled = self.state.enabled(&folder);
            let dir = self.dir.join(&folder);
            let plugin = self.load_plugin(&dir, &folder, enabled, &mut seen);
            self.adopt(plugin);
        }
        self.reconcile_gpu_driver();
    }

    /// Reads one plugin's files from disk again. A plugin whose folder is
    /// gone drops off the list; a folder that appeared (an install) joins it.
    pub fn reload(&mut self, id: &str) {
        self.reload_one(id);
        self.reconcile_gpu_driver();
    }

    fn reload_one(&mut self, id: &str) {
        self.sync_mini_state();
        self.icons.forget(&format!("local:{id}:"));
        let at = self.plugins.iter().position(|plugin| plugin.info.id == id);
        let dir = self.dir.join(id);
        if !dir.is_dir() {
            if let Some(at) = at {
                self.plugins.remove(at);
                self.started.retain(|started| started != id);
            }
            let changed = self.state.clear_origin(id);
            self.state_changed(changed);
            return;
        }
        if at.is_none() && !valid_folder_name(id) {
            return;
        }
        let mut seen = HashSet::new();
        let enabled = self.state.enabled(id);
        let mut plugin = self.load_plugin(&dir, id, enabled, &mut seen);
        self.announce(&plugin);
        self.started.retain(|started| started != id);
        self.started.push(id.to_owned());
        self.catch_up(&mut plugin);
        match at {
            Some(at) => self.plugins[at] = plugin,
            None => {
                let place = self
                    .plugins
                    .partition_point(|other| other.info.id.as_str() < id);
                self.plugins.insert(place, plugin);
            }
        }
    }

    /// Moves a mini-player window choice a plugin made into the stored state.
    fn sync_mini_state(&mut self) {
        for (id, open) in self.link.nav().take_mini_changes() {
            if self.state.set_mini_open(&id, open) {
                self.state_changed_at = Some(Instant::now());
            }
        }
    }

    /// Makes the plugins forget the textures of the window's egui context,
    /// for a new window with a context of its own.
    pub fn forget_textures(&self) {
        for runtime in self
            .plugins
            .iter()
            .filter_map(|plugin| plugin.runtime.as_ref())
        {
            runtime.forget_textures();
        }
    }

    pub fn plugins(&self) -> impl Iterator<Item = &PluginInfo> {
        self.plugins.iter().map(|plugin| &plugin.info)
    }

    /// Whether a tick has anything to do: a running plugin, or notices from
    /// loading that still wait for delivery. Lets the app skip building
    /// observations nobody reads.
    pub fn needs_tick(&self) -> bool {
        !self.notices.is_empty()
            || self.net_busy()
            || self.gpu_busy()
            || self.plugins.iter().any(|plugin| plugin.runtime.is_some())
    }

    /// Whether the app should build an observation now: pending notices or events for a plugin are
    /// always due, otherwise at most once per [`MIN_TICK_SPACING`].
    pub fn due(&self, at: Instant) -> bool {
        !self.notices.is_empty()
            || self.plugins.iter().any(|plugin| !plugin.inbox.is_empty())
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
        self.sync_mini_state();
        self.deliver_net_results();
        self.deliver_gpu_results();
        let events = self.tracker.update(&observation, at);
        self.link.observe(observation);
        for plugin in &mut self.plugins {
            let inbox = std::mem::take(&mut plugin.inbox);
            Self::deliver(plugin, events.iter().chain(&inbox), &mut self.notices);
        }
        self.start_net_requests();
        self.start_gpu_requests();
        std::mem::take(&mut self.notices)
    }

    /// Hands finished graphics driver changes to their plugins and keeps the
    /// record of how to undo them.
    fn deliver_gpu_results(&mut self) {
        let mut changed = false;
        for finished in self.gpu.finished() {
            match finished {
                Finished::Applied {
                    plugin,
                    call,
                    result,
                } => {
                    let answer = match result {
                        Ok(Applied::Active(ours)) => {
                            changed |= self.remember_gpu_driver_undo(ours.as_ref());
                            Answer::Active
                        }
                        Ok(Applied::Changed(undo)) => {
                            changed |= self.remember_gpu_driver_undo(Some(&undo));
                            Answer::Applied
                        }
                        Err(error) => Answer::Unsupported(error.message().to_owned()),
                    };
                    let Some(target) = self.plugins.iter_mut().find(|p| p.info.id == plugin) else {
                        continue;
                    };
                    Self::run_on(target, &mut self.notices, |runtime| {
                        runtime.deliver_gpu(call, &answer)
                    });
                }
                Finished::Restored { undo, result } => match result {
                    // Without an NVIDIA driver there is nothing left to put
                    // back.
                    Ok(()) | Err(DriverError::Missing(_)) => {
                        if self.state.gpu_driver_undo().as_ref() == Some(&undo) {
                            changed |= self.state.set_gpu_driver_undo(None);
                        }
                    }
                    Err(DriverError::Failed(error)) => {
                        if !std::mem::replace(&mut self.gpu_restore_reported, true) {
                            self.notices.push(Notice::Toast {
                                plugin: String::new(),
                                message: format!("Couldn't put the NVIDIA setting back: {error}"),
                            });
                        }
                    }
                },
            }
        }
        self.state_changed(changed);
        if changed {
            self.reconcile_gpu_driver();
        }
    }

    /// Keeps `undo` unless a record exists: the first one holds how it was
    /// before any change, a later one would only undo to native.
    fn remember_gpu_driver_undo(&mut self, undo: Option<&Undo>) -> bool {
        match undo {
            Some(undo) if self.state.gpu_driver_undo().is_none() => {
                self.state.set_gpu_driver_undo(Some(undo))
            }
            _ => false,
        }
    }

    /// Starts the graphics driver calls plugins queued, or answers them with
    /// a refusal when the owner has not allowed them.
    fn start_gpu_requests(&mut self) {
        for index in 0..self.plugins.len() {
            let id = self.plugins[index].info.id.clone();
            let Some(runtime) = &self.plugins[index].runtime else {
                continue;
            };
            let calls = runtime.take_gpu_requests();
            if self.gpu_driver_approval(&id) == Approval::Granted {
                for call in calls {
                    self.gpu.apply(&id, call);
                }
                continue;
            }
            for call in calls {
                Self::run_on(&mut self.plugins[index], &mut self.notices, |runtime| {
                    runtime.deliver_gpu(call, &Answer::Denied)
                });
            }
        }
    }

    /// Hands the results of finished requests to their plugins and takes in
    /// what the catalog fetched or installed.
    fn deliver_net_results(&mut self) {
        self.icons.poll();
        for done in self.market.finished() {
            self.finish_install(done);
        }
        self.adopt_starter_origins();
        for Done {
            plugin,
            id,
            outcome,
        } in self.net.finished()
        {
            let Some(target) = self.plugins.iter_mut().find(|p| p.info.id == plugin) else {
                continue;
            };
            Self::run_on(target, &mut self.notices, |runtime| {
                runtime.deliver_http(id, &outcome)
            });
        }
    }

    /// Starts the requests plugins queued, or answers them with an error
    /// when their URL or number is not allowed.
    fn start_net_requests(&mut self) {
        for index in 0..self.plugins.len() {
            let id = self.plugins[index].info.id.clone();
            let allowed = permissions::allowed_hosts(
                &self.declared_hosts(&id),
                self.state.network_grant(&id).as_deref(),
            );
            let Some(runtime) = &self.plugins[index].runtime else {
                continue;
            };
            let refused: Vec<_> = runtime
                .take_requests()
                .into_iter()
                .filter_map(|request| {
                    let request_id = request.id;
                    self.net
                        .start(&id, request, &allowed)
                        .err()
                        .map(|error| (request_id, Err(error)))
                })
                .collect();
            for (request_id, outcome) in refused {
                Self::run_on(&mut self.plugins[index], &mut self.notices, |runtime| {
                    runtime.deliver_http(request_id, &outcome)
                });
            }
        }
    }

    /// Runs `call` on the plugin's runtime; an error stops the plugin.
    fn run_on(
        plugin: &mut Plugin,
        notices: &mut Vec<Notice>,
        call: impl FnOnce(&Runtime) -> Result<(), String>,
    ) {
        let Some(runtime) = &plugin.runtime else {
            return;
        };
        let failure = call(runtime).err();
        Self::collect_toasts(&plugin.info.id, runtime, notices);
        if let Some(error) = failure {
            Self::disable(plugin, error, notices);
        }
    }

    fn deliver<'a>(
        plugin: &mut Plugin,
        events: impl Iterator<Item = &'a Event>,
        notices: &mut Vec<Notice>,
    ) {
        let Some(runtime) = &plugin.runtime else {
            return;
        };
        let mut events = events;
        let failure = events.find_map(|event| runtime.emit(event).err());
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

    fn adopt(&mut self, mut plugin: Plugin) {
        self.announce(&plugin);
        self.started.push(plugin.info.id.clone());
        self.catch_up(&mut plugin);
        self.plugins.push(plugin);
    }

    /// Gives a plugin that just started the current track and lyrics, which
    /// it would otherwise only learn about at the next change.
    fn catch_up(&mut self, plugin: &mut Plugin) {
        if plugin.runtime.is_none() {
            return;
        }
        let events = replay(&self.link.observed());
        Self::deliver(plugin, events.iter(), &mut self.notices);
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

    /// Starts the plugin in `dir` when `enabled`. A plugin the owner has
    /// switched off stays quietly disabled even when its files are broken;
    /// the problem shows once the owner switches it on.
    fn load_plugin(
        &mut self,
        dir: &Path,
        folder: &str,
        enabled: bool,
        seen: &mut HashSet<String>,
    ) -> Plugin {
        let mut local = Local {
            storage: self.storage_for(folder),
            ..Local::default()
        };
        let plugin = |manifest: Option<Manifest>, status: Status, local: Local| Plugin {
            info: PluginInfo {
                id: folder.to_owned(),
                manifest,
                status,
            },
            runtime: None,
            local,
            inbox: Vec::new(),
        };
        let broken = |manifest: Option<Manifest>, error: String, local: Local| {
            let status = if enabled {
                Status::Failed(error)
            } else {
                Status::Disabled
            };
            plugin(manifest, status, local)
        };
        let manifest = match Self::read_manifest(dir) {
            Ok(manifest) => manifest,
            Err(error) => return broken(None, error, local),
        };
        if manifest.id != folder {
            let error = format!("folder name must match the plugin id {:?}", manifest.id);
            return broken(Some(manifest), error, local);
        }
        if !seen.insert(manifest.id.clone()) {
            return broken(Some(manifest), "duplicate plugin id".to_owned(), local);
        }
        self.link.nav().seed_mini(
            &manifest.id,
            self.state.mini_open(&manifest.id).unwrap_or(true),
        );
        local.values = Rc::new(std::cell::RefCell::new(self.current_values(&manifest)));
        if !enabled {
            return plugin(Some(manifest), Status::Disabled, local);
        }
        match Runtime::start(&manifest.id, dir, &manifest.entry, &self.link, &local) {
            Ok(runtime) => Plugin {
                runtime: Some(runtime),
                ..plugin(Some(manifest), Status::Running, local)
            },
            Err(error) => broken(Some(manifest), error, local),
        }
    }

    fn current_values(&self, manifest: &Manifest) -> BTreeMap<String, Value> {
        manifest
            .settings
            .iter()
            .map(|setting| {
                let value = setting.resolve(self.state.setting(&manifest.id, &setting.key));
                (setting.key.clone(), value)
            })
            .collect()
    }

    fn read_manifest(dir: &Path) -> Result<Manifest, String> {
        let root = dir.canonicalize().map_err(|error| error.to_string())?;
        let path = resolve_inside(&root, Path::new(MANIFEST_FILE))
            .map_err(|_| format!("{MANIFEST_FILE} not found"))?;
        let text = std::fs::read_to_string(path).map_err(|error| error.to_string())?;
        Manifest::parse(&text).map_err(|error| format!("{MANIFEST_FILE}: {error}"))
    }
}
