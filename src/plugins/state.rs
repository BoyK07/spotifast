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

    /// The width the person gave the plugin panel; 0 until they drag it.
    pub fn panel_width(&self) -> f32 {
        let width = self.root.get("panel_width").and_then(Value::as_f64);
        width.filter(|width| width.is_finite() && *width > 0.0).unwrap_or(0.0) as f32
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

    /// Whether the plugin's mini-player window was left open.
    pub fn mini_open(&self, id: &str) -> bool {
        self.root
            .get("plugins")
            .and_then(Value::as_object)
            .and_then(|plugins| plugins.get(id))
            .and_then(Value::as_object)
            .and_then(|entry| entry.get("mini_open"))
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }

    /// Returns whether the stored choice changed.
    pub fn set_mini_open(&mut self, id: &str, open: bool) -> bool {
        let changed = self.mini_open(id) != open;
        if changed {
            with_object(&mut self.root, "plugins", |plugins| {
                with_object(plugins, id, |entry| {
                    entry.insert("mini_open".to_owned(), Value::Bool(open));
                });
            });
        }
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
