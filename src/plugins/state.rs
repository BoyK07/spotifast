use serde_json::{Map, Value};

use super::gpu_driver::Undo;

/// The contents of `plugins.json`. Only the keys this build knows are read;
/// everything else is kept as found so a newer or hand-edited file survives a
/// rewrite.
/// The origin recorded for plugins copied from the starter set.
pub const STARTER_ORIGIN: &str = "starter";

#[derive(Debug, Default)]
pub struct State {
    root: Map<String, Value>,
}

impl State {
    /// Unreadable or malformed text means the defaults.
    pub fn parse(text: &str) -> Self {
        match serde_json::from_str(text) {
            Ok(Value::Object(root)) => Self { root },
            _ => Self::default(),
        }
    }

    /// A plugin with no entry, or an entry without a usable flag, is enabled.
    pub fn enabled(&self, id: &str) -> bool {
        self.root
            .get("plugins")
            .and_then(Value::as_object)
            .and_then(|plugins| plugins.get(id))
            .and_then(Value::as_object)
            .and_then(|entry| entry.get("enabled"))
            .and_then(Value::as_bool)
            .unwrap_or(true)
    }

    /// Where the plugin's code came from: the URL of the catalog it was
    /// installed from, or [`STARTER_ORIGIN`]. `None` for anything the owner
    /// put there themselves.
    pub fn origin(&self, id: &str) -> Option<&str> {
        self.root.get("plugins")?.get(id)?.get("origin")?.as_str()
    }

    /// Returns whether the stored origin changed.
    pub fn set_origin(&mut self, id: &str, origin: &str) -> bool {
        let changed = self.origin(id) != Some(origin);
        with_object(&mut self.root, "plugins", |plugins| {
            with_object(plugins, id, |entry| {
                entry.insert("origin".to_owned(), Value::String(origin.to_owned()));
            });
        });
        changed
    }

    /// Ids that have a recorded origin.
    pub fn origin_ids(&self) -> Vec<String> {
        self.root
            .get("plugins")
            .and_then(Value::as_object)
            .map(|plugins| {
                plugins
                    .iter()
                    .filter(|(_, entry)| entry.get("origin").is_some())
                    .map(|(id, _)| id.clone())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Forgets everything stored for the plugin: enabled flag, grants,
    /// settings, origin. Returns whether there was anything.
    pub fn forget(&mut self, id: &str) -> bool {
        self.root
            .get_mut("plugins")
            .and_then(Value::as_object_mut)
            .is_some_and(|plugins| plugins.remove(id).is_some())
    }

    /// Forgets where the plugin came from (its folder is gone). Returns
    /// whether there was an origin.
    pub fn clear_origin(&mut self, id: &str) -> bool {
        self.root
            .get_mut("plugins")
            .and_then(|plugins| plugins.get_mut(id))
            .and_then(Value::as_object_mut)
            .is_some_and(|entry| entry.remove("origin").is_some())
    }

    /// Forgets the network decision, so the plugin asks again. Returns
    /// whether there was one.
    pub fn clear_network_grant(&mut self, id: &str) -> bool {
        let Some(permissions) = self
            .root
            .get_mut("plugins")
            .and_then(|plugins| plugins.get_mut(id))
            .and_then(|entry| entry.get_mut("permissions"))
            .and_then(Value::as_object_mut)
        else {
            return false;
        };
        permissions.remove("network").is_some()
    }

    /// Whether the starter set was already copied into the plugins folder.
    pub fn starter_seeded(&self) -> bool {
        self.root
            .get("starter_seeded")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Returns whether the stored flag changed.
    pub fn set_starter_seeded(&mut self) -> bool {
        let changed = !self.starter_seeded();
        self.root
            .insert("starter_seeded".to_owned(), Value::Bool(true));
        changed
    }

    /// Returns whether the stored choice changed.
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> bool {
        let changed = self.enabled(id) != enabled;
        with_object(&mut self.root, "plugins", |plugins| {
            with_object(plugins, id, |entry| {
                entry.insert("enabled".to_owned(), Value::Bool(enabled));
            });
        });
        changed
    }

    /// The width the person gave the plugin panel; 0 until they drag it.
    pub fn panel_width(&self) -> f32 {
        let width = self.root.get("panel_width").and_then(Value::as_f64);
        width
            .filter(|width| width.is_finite() && *width > 0.0)
            .unwrap_or(0.0) as f32
    }

    /// Returns whether the stored width changed.
    pub fn set_panel_width(&mut self, width: f32) -> bool {
        if !width.is_finite() || (width - self.panel_width()).abs() < 0.5 {
            return false;
        }
        self.root
            .insert("panel_width".to_owned(), Value::from(f64::from(width)));
        true
    }

    /// The layout the Plugins page was left in.
    pub fn grid_view(&self) -> bool {
        self.root.get("view").and_then(Value::as_str) != Some("list")
    }

    /// Returns whether the stored layout changed.
    pub fn set_grid_view(&mut self, grid: bool) -> bool {
        let changed = self.grid_view() != grid;
        if changed {
            let name = if grid { "grid" } else { "list" };
            self.root
                .insert("view".to_owned(), Value::String(name.to_owned()));
        }
        changed
    }

    /// Whether the plugin's mini-player window was left open; `None` while
    /// the owner or the plugin never chose.
    pub fn mini_open(&self, id: &str) -> Option<bool> {
        self.root
            .get("plugins")
            .and_then(Value::as_object)
            .and_then(|plugins| plugins.get(id))
            .and_then(Value::as_object)
            .and_then(|entry| entry.get("mini_open"))
            .and_then(Value::as_bool)
    }

    /// Returns whether the stored choice changed.
    pub fn set_mini_open(&mut self, id: &str, open: bool) -> bool {
        let changed = self.mini_open(id) != Some(open);
        if changed {
            with_object(&mut self.root, "plugins", |plugins| {
                with_object(plugins, id, |entry| {
                    entry.insert("mini_open".to_owned(), Value::Bool(open));
                });
            });
        }
        changed
    }

    /// The owner's decision about `id` changing the graphics driver setting.
    pub fn gpu_driver_grant(&self, id: &str) -> Option<bool> {
        self.root
            .get("plugins")?
            .get(id)?
            .get("permissions")?
            .get("gpu_driver")?
            .as_bool()
    }

    /// Returns whether the stored decision changed.
    pub fn set_gpu_driver_grant(&mut self, id: &str, granted: bool) -> bool {
        let changed = self.gpu_driver_grant(id) != Some(granted);
        with_object(&mut self.root, "plugins", |plugins| {
            with_object(plugins, id, |entry| {
                with_object(entry, "permissions", |permissions| {
                    permissions.insert("gpu_driver".to_owned(), Value::Bool(granted));
                });
            });
        });
        changed
    }

    /// Forgets the graphics driver decision, so the plugin asks again.
    pub fn clear_gpu_driver_grant(&mut self, id: &str) -> bool {
        self.root
            .get_mut("plugins")
            .and_then(|plugins| plugins.get_mut(id))
            .and_then(|entry| entry.get_mut("permissions"))
            .and_then(Value::as_object_mut)
            .is_some_and(|permissions| permissions.remove("gpu_driver").is_some())
    }

    /// How to put back the graphics driver setting a plugin changed.
    pub fn gpu_driver_undo(&self) -> Option<Undo> {
        Undo::from_json(self.root.get("gpu_driver_undo")?)
    }

    /// Returns whether the stored record changed.
    pub fn set_gpu_driver_undo(&mut self, undo: Option<&Undo>) -> bool {
        let changed = self.gpu_driver_undo().as_ref() != undo;
        match undo {
            Some(undo) => {
                self.root
                    .insert("gpu_driver_undo".to_owned(), undo.to_json());
            }
            None => {
                self.root.remove("gpu_driver_undo");
            }
        }
        changed
    }

    /// The hosts the owner approved for `id`: `None` before any decision,
    /// empty once denied.
    pub fn network_grant(&self, id: &str) -> Option<Vec<String>> {
        self.root
            .get("plugins")?
            .get(id)?
            .get("permissions")?
            .get("network")?
            .as_array()
            .map(|hosts| {
                hosts
                    .iter()
                    .filter_map(|host| host.as_str().map(str::to_owned))
                    .collect()
            })
    }

    /// Returns whether the stored decision changed.
    pub fn set_network_grant(&mut self, id: &str, hosts: &[String]) -> bool {
        let changed = self.network_grant(id).as_deref() != Some(hosts);
        with_object(&mut self.root, "plugins", |plugins| {
            with_object(plugins, id, |entry| {
                with_object(entry, "permissions", |permissions| {
                    let hosts = hosts.iter().cloned().map(Value::String).collect();
                    permissions.insert("network".to_owned(), Value::Array(hosts));
                });
            });
        });
        changed
    }

    /// What `plugins.json` holds for one setting of a plugin.
    pub fn setting(&self, id: &str, key: &str) -> Option<&Value> {
        self.root
            .get("plugins")?
            .as_object()?
            .get(id)?
            .as_object()?
            .get("settings")?
            .as_object()?
            .get(key)
    }

    /// Returns whether the stored value changed.
    pub fn set_setting(&mut self, id: &str, key: &str, value: Value) -> bool {
        let changed = self.setting(id, key) != Some(&value);
        with_object(&mut self.root, "plugins", |plugins| {
            with_object(plugins, id, |entry| {
                with_object(entry, "settings", |settings| {
                    settings.insert(key.to_owned(), value);
                });
            });
        });
        changed
    }

    pub fn encode(&self) -> Option<String> {
        serde_json::to_string_pretty(&self.root).ok()
    }
}

/// Runs `edit` on the object under `key`, replacing whatever else sits there.
fn with_object(
    parent: &mut Map<String, Value>,
    key: &str,
    edit: impl FnOnce(&mut Map<String, Value>),
) {
    let slot = parent.entry(key.to_owned()).or_insert(Value::Null);
    if !slot.is_object() {
        *slot = Value::Object(Map::new());
    }
    if let Value::Object(map) = slot {
        edit(map);
    }
}
