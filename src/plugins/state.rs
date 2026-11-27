use serde_json::{Map, Value};

/// The contents of `plugins.json`. Only the keys this build knows are read;
/// everything else is kept as found so a newer or hand-edited file survives a
/// rewrite.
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
