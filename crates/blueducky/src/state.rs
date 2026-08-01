//! Persistent state: success counter + last action, shared by the e-ink
//! panel and the WebUI. Single JSON file, read/written by the CLI only.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};

const HISTORY_LIMIT: usize = 20;

/// One past injection attempt, oldest evicted first once `HISTORY_LIMIT` is
/// reached. Added so the web UI can show a real timeline instead of only
/// the single latest result `BlueduckyState`'s other fields already
/// tracked.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AttemptRecord {
    pub target_mac: String,
    pub target_name: String,
    /// "rickroll" | "failed" | "scan-empty" -- same vocabulary as the
    /// existing `last_action` field.
    pub action: String,
    pub error: Option<String>,
    pub unix_time: u64,
}

/// Blueducky persistent state.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct BlueduckyState {
    /// Total successful rickrolls (L2CAP connect + full payload written).
    pub success_count: u64,
    /// Last action code: "rickroll" | "failed" | "scan-empty" | "injecting".
    pub last_action: Option<String>,
    pub last_target_mac: Option<String>,
    pub last_target_name: Option<String>,
    /// Unix seconds of the last attempt (cooldown anchor + freshness for e-ink).
    pub last_attempt_unix: Option<u64>,
    pub cycle_index: usize,
    pub last_error: Option<String>,
    /// `#[serde(default)]` so an existing state.json written before this
    /// field existed still loads cleanly (missing key = empty history, not
    /// a parse error).
    #[serde(default)]
    pub history: VecDeque<AttemptRecord>,
}

impl BlueduckyState {
    pub fn record_attempt(&mut self, record: AttemptRecord) {
        if self.history.len() >= HISTORY_LIMIT {
            self.history.pop_front();
        }
        self.history.push_back(record);
    }
}

/// Loads/saves [`BlueduckyState`] to a JSON file.
pub struct StateStore {
    path: PathBuf,
}

impl StateStore {
    pub fn new<P: AsRef<Path>>(path: P) -> Self {
        Self {
            path: path.as_ref().to_path_buf(),
        }
    }

    /// Load state; `Ok(None)` when the file doesn't exist yet.
    pub fn load(&self) -> Result<Option<BlueduckyState>> {
        let raw = match std::fs::read_to_string(&self.path) {
            Ok(r) => r,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e).context("read state"),
        };
        let st: BlueduckyState = serde_json::from_str(&raw).context("parse state")?;
        Ok(Some(st))
    }

    /// Save state, creating parent dirs as needed.
    pub fn save(&self, st: &BlueduckyState) -> Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent).context("create state dir")?;
        }
        let raw = serde_json::to_string_pretty(st).context("serialize state")?;
        std::fs::write(&self.path, raw).context("write state")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_load_missing_is_none() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path().join("nope.json"));
        assert!(store.load().unwrap().is_none());
    }

    #[test]
    fn test_save_load_roundtrip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("blueducky.json");
        let store = StateStore::new(&path);
        let st = BlueduckyState {
            success_count: 3,
            last_action: Some("rickroll".into()),
            last_target_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            last_target_name: Some("Pixel".into()),
            last_attempt_unix: Some(1234),
            cycle_index: 2,
            last_error: None,
            history: Default::default(),
        };
        store.save(&st).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded, st);
        assert_eq!(loaded.success_count, 3);
    }

    #[test]
    fn test_increment_persists() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path().join("bd.json"));
        let mut st = store.load().unwrap().unwrap_or_default();
        st.success_count += 1;
        store.save(&st).unwrap();
        let st2 = store.load().unwrap().unwrap();
        assert_eq!(st2.success_count, 1);
    }

    #[test]
    fn record_attempt_caps_history_length() {
        let mut st = BlueduckyState::default();
        for i in 0..25u64 {
            st.record_attempt(AttemptRecord {
                target_mac: format!("AA:BB:CC:DD:EE:{:02X}", i),
                target_name: "x".into(),
                action: "rickroll".into(),
                error: None,
                unix_time: i,
            });
        }
        assert_eq!(st.history.len(), 20);
        // Oldest 5 evicted -- the remaining oldest entry is #5.
        assert_eq!(st.history.front().unwrap().unix_time, 5);
    }

    #[test]
    fn history_round_trips_through_json() {
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path().join("bd.json"));
        let mut st = BlueduckyState::default();
        st.record_attempt(AttemptRecord {
            target_mac: "AA:BB:CC:DD:EE:FF".into(),
            target_name: "Pixel".into(),
            action: "rickroll".into(),
            error: None,
            unix_time: 100,
        });
        store.save(&st).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded.history.len(), 1);
        assert_eq!(loaded.history[0].target_name, "Pixel");
    }

    #[test]
    fn existing_fields_still_round_trip_unchanged() {
        // Guards against a regression in this plan's own change: the pre-existing
        // save/load test already covers this, but this makes the "history is
        // purely additive" claim explicit and independently checkable.
        let dir = tempfile::tempdir().unwrap();
        let store = StateStore::new(dir.path().join("bd2.json"));
        let st = BlueduckyState {
            success_count: 7,
            last_action: Some("rickroll".into()),
            last_target_mac: Some("AA:BB:CC:DD:EE:FF".into()),
            last_target_name: Some("Pixel".into()),
            last_attempt_unix: Some(1234),
            cycle_index: 3,
            last_error: None,
            history: Default::default(),
        };
        store.save(&st).unwrap();
        let loaded = store.load().unwrap().unwrap();
        assert_eq!(loaded, st);
    }
}
