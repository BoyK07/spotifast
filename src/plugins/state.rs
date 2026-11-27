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
