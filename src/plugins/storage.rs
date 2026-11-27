//! Persistent key/value storage of one plugin.
//!
//! The values live in memory; the host writes them to the plugin's JSON file
//! through the app's background writer, a moment after the last change.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use serde_json::{Map, Value};

/// Everything one plugin may store, as encoded JSON.
pub const MAX_BYTES: usize = 1024 * 1024;
pub const MAX_KEY_BYTES: usize = 128;
/// How long a change waits for further changes before it is written.
pub const WRITE_DELAY: Duration = Duration::from_secs(1);

#[derive(Debug, Default)]
pub struct StorageData {
    map: Map<String, Value>,
    /// Encoded size of all entries.
    bytes: usize,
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
        let bytes = map.iter().map(|(key, value)| entry_bytes(key, value)).sum();
        Self {
            map,
            bytes,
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
        let old = self.map.get(key).map_or(0, |old| entry_bytes(key, old));
        let new = entry_bytes(key, &value);
        if self.bytes - old + new > MAX_BYTES {
            return false;
        }
        self.bytes = self.bytes - old + new;
        self.map.insert(key.to_owned(), value);
        self.changed_at.get_or_insert(at);
        true
    }

    pub fn delete(&mut self, key: &str, at: Instant) {
        if let Some(old) = self.map.remove(key) {
            self.bytes -= entry_bytes(key, &old);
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
