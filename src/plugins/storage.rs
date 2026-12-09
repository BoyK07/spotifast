//! Persistent key/value storage of one plugin.
//!
//! The values live in memory; the host writes them to the plugin's JSON file
//! through the app's background writer, a moment after the first unsaved change.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

/// Everything one plugin may store, as encoded JSON.
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_KEY_BYTES: usize = 128;
/// How long the first unsaved change waits, collecting more, before it is written.
pub const WRITE_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct StorageData {
    map: Map<String, Value>,
    /// Encoded size of all entries.
    bytes: usize,
    /// Encoded size per key, so a write does not encode the old value again.
    sizes: HashMap<String, usize>,
    changed_at: Option<Instant>,
}

/// Shared between the host and the plugin's Lua state.
pub type Storage = Rc<RefCell<StorageData>>;

fn entry_bytes(key: &str, value: &Value) -> usize {
    key.len() + value.to_string().len()
}

impl StorageData {
    /// Unreadable or malformed text means empty storage.
    pub fn parse(text: &str) -> Self {
        let map = match serde_json::from_str(text) {
            Ok(Value::Object(map)) => map,
            _ => Map::new(),
        };
        let sizes: HashMap<String, usize> = map
            .iter()
            .map(|(key, value)| (key.clone(), entry_bytes(key, value)))
            .collect();
        Self {
            map,
            bytes: sizes.values().sum(),
            sizes,
            changed_at: None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.map.get(key)
    }

    pub fn keys(&self) -> Vec<String> {
        self.map.keys().cloned().collect()
    }

    /// Stores `value`. Returns `false` and changes nothing when the plugin
    /// would hold more than [`MAX_BYTES`].
    pub fn set(&mut self, key: &str, value: Value, at: Instant) -> bool {
        let old = self.sizes.get(key).copied().unwrap_or(0);
        let new = entry_bytes(key, &value);
        if self.bytes - old + new > MAX_BYTES {
            return false;
        }
        self.bytes = self.bytes - old + new;
        self.sizes.insert(key.to_owned(), new);
        self.map.insert(key.to_owned(), value);
        self.changed_at.get_or_insert(at);
        true
    }

    pub fn delete(&mut self, key: &str, at: Instant) {
        if self.map.remove(key).is_some() {
            self.bytes -= self.sizes.remove(key).unwrap_or(0);
            self.changed_at.get_or_insert(at);
        }
    }

    /// The text to write when something changed at least `delay` ago.
    pub fn take_unsaved(&mut self, now: Instant, delay: Duration) -> Option<String> {
        let changed = self.changed_at?;
        if now.saturating_duration_since(changed) < delay {
            return None;
        }
        self.changed_at = None;
        serde_json::to_string(&self.map).ok()
    }
}
