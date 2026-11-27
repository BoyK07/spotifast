//! What the Plugins page reads and does: one list of installed and catalog
//! plugins, their icons, and removing a plugin.

use super::{Notice, PluginHost, Status, valid_folder_name};
use crate::plugins::catalog::{CatalogEntry, plain_text};
use crate::plugins::icons::{Shown, Source};
use crate::plugins::state::STARTER_ORIGIN;

const MAX_NAME_CHARS: usize = 100;
const MAX_TEXT_CHARS: usize = 400;

/// Where an installed plugin came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// Installed from the plugin catalog.
    Catalog,
    /// Copied from the set that ships with Spotifast.
    Starter,
    /// Put in the plugins folder by the owner.
    Local,
}

/// The state chip a plugin shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chip {
    On,
    Off,
    Error,
    Update,
    NotInstalled,
}

/// One row or card of the Plugins page.
#[derive(Clone, Debug)]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub author: String,
    /// The installed version, or the catalog's for a plugin not installed.
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub in_catalog: bool,
    /// What the switch shows: on only while the plugin runs.
    pub enabled: bool,
    pub error: Option<String>,
    pub update: Option<CatalogEntry>,
    pub installing: bool,
    pub origin: Option<Origin>,
    /// The icon file the manifest names.
    pub icon_file: Option<String>,
    /// The icon URL the catalog names.
    pub icon_url: Option<String>,
}

impl Listed {
    pub fn chip(&self) -> Chip {
        if !self.installed {
            Chip::NotInstalled
        } else if self.error.is_some() {
            Chip::Error
        } else if self.update.is_some() {
            Chip::Update
        } else if self.enabled {
            Chip::On
        } else {
            Chip::Off
        }
    }
}

impl PluginHost {
    /// Installed plugins by name, then the catalog's plugins that are not
    /// installed, by name.
    pub fn listing(&self) -> Vec<Listed> {
        let mut installed: Vec<Listed> = self
            .plugins
            .iter()
            .map(|plugin| {
                let info = &plugin.info;
                let id = info.id.as_str();
                let manifest = info.manifest.as_ref();
                let offered = self.market.entries().iter().find(|entry| entry.id == id);
                let error = match &info.status {
                    Status::Failed(error) => Some(error.clone()),
                    _ => None,
                };
                Listed {
                    id: id.to_owned(),
                    name: manifest.map_or_else(
                        || id.to_owned(),
                        |manifest| plain_text(&manifest.name, MAX_NAME_CHARS),
                    ),
                    author: manifest.map_or_else(String::new, |manifest| {
                        plain_text(&manifest.author, MAX_TEXT_CHARS)
                    }),
                    version: manifest.map_or_else(String::new, |manifest| {
                        plain_text(&manifest.version, MAX_NAME_CHARS)
                    }),
                    description: manifest.map_or_else(String::new, |manifest| {
                        plain_text(&manifest.description, MAX_TEXT_CHARS)
                    }),
                    installed: true,
                    in_catalog: offered.is_some(),
                    enabled: self.state.enabled(id) && error.is_none(),
                    error,
                    update: self.update_for(id),
                    installing: self.market.is_installing(id),
                    origin: self.origin_of(id),
                    icon_file: manifest.and_then(|manifest| manifest.icon.clone()),
                    icon_url: offered.and_then(|entry| entry.icon.clone()),
                }
            })
            .collect();
        let mut offered: Vec<Listed> = self
            .installable()
            .into_iter()
            .map(|entry| Listed {
                installing: self.market.is_installing(&entry.id),
                id: entry.id,
                name: entry.name,
                author: entry.author,
                version: entry.version,
                description: entry.description,
                installed: false,
                in_catalog: true,
                enabled: false,
                error: None,
                update: None,
                origin: None,
                icon_file: None,
                icon_url: entry.icon,
            })
            .collect();
        for list in [&mut installed, &mut offered] {
            list.sort_by_key(|item| (item.name.to_lowercase(), item.id.clone()));
        }
        installed.append(&mut offered);
        installed
    }

    /// Where the installed plugin `id` came from.
    pub fn origin_of(&self, id: &str) -> Option<Origin> {
        if !self.plugins.iter().any(|plugin| plugin.info.id == id) {
            return None;
        }
        Some(match self.state.origin(id) {
            Some(STARTER_ORIGIN) => Origin::Starter,
            Some(url) if url == self.market.index_url() => Origin::Catalog,
            _ => Origin::Local,
        })
    }

    /// Whether the Plugins page shows cards (otherwise rows).
    pub fn grid_view(&self) -> bool {
        self.state.grid_view()
    }

    pub fn set_grid_view(&mut self, grid: bool) {
        let changed = self.state.set_grid_view(grid);
        self.state_changed(changed);
    }

    /// The icon of `item`: the file its manifest names, else the catalog's.
    pub fn icon(&mut self, item: &Listed) -> Shown {
        let mut pending = false;
        if let Some(file) = &item.icon_file {
            let dir = self.dir.join(&item.id);
            let key = format!("local:{}:{file}", item.id);
            let file = file.clone();
            let source = || Some(Source::Local { dir, file });
            match self.icons.get(&key, source, self.net.transport()) {
                shown @ Shown::Ready(..) => return shown,
                Shown::Pending => pending = true,
                Shown::Missing => {}
            }
        }
        if let Some(url) = &item.icon_url {
            let host = reqwest::Url::parse(self.market.index_url())
                .ok()
                .and_then(|index| index.host_str().map(str::to_owned));
            let key = format!("remote:{url}");
            let source = || {
                host.map(|host| Source::Remote {
                    url: url.clone(),
                    host,
                })
            };
            match self.icons.get(&key, source, self.net.transport()) {
                shown @ Shown::Ready(..) => return shown,
                Shown::Pending => pending = true,
                Shown::Missing => {}
            }
        }
        if pending {
            Shown::Pending
        } else {
            Shown::Missing
        }
    }

    /// Deletes the folder of installed plugin `id` and nothing else, and
    /// forgets the plugin's choices in `plugins.json`. A folder that is a
    /// link, or a name that is not a plain folder name, is left alone.
    pub fn uninstall(&mut self, id: &str) {
        let Some(at) = self.plugins.iter().position(|plugin| plugin.info.id == id) else {
            return;
        };
        let name = self
            .listing()
            .into_iter()
            .find(|item| item.id == id)
            .map_or_else(|| id.to_owned(), |item| item.name);
        let path = self.dir.join(id);
        let plain_folder = valid_folder_name(id)
            && !id.contains(['/', '\\', ':'])
            && id != ".."
            && path.parent() == Some(self.dir.as_path());
        let is_real_folder = std::fs::symlink_metadata(&path)
            .is_ok_and(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink());
        let refusal = if plain_folder && is_real_folder {
            // Stop the plugin before its files go: Windows will not delete
            // what is open.
            drop(self.plugins.remove(at));
            self.started.retain(|started| started != id);
            std::fs::remove_dir_all(&path)
                .err()
                .map(|error| error.to_string())
        } else {
            Some("its folder is not a plain folder in the plugins folder".to_owned())
        };
        let message = match refusal {
            None => {
                let changed = self.state.forget(id);
                self.state_changed(changed);
                format!("Uninstalled {name}")
            }
            Some(error) => format!("Couldn't uninstall {name}: {error}"),
        };
        // A folder that is still there (the delete failed part way) comes
        // back as it is; one that is gone leaves the list.
        self.reload(id);
        self.notices.push(Notice::Toast {
            plugin: id.to_owned(),
            message,
        });
    }
}
