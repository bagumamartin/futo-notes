//! E2EE sync state — Tauri-free port of `sync_state.rs`.
//!
//! Owns the in-memory connection (URL, token, derived key, object map,
//! `change_seq` cursor) plus disk persistence for the bookkeeping that must
//! survive restarts: the object map and the highest `change_seq` we've seen.
//!
//! The persisted `.e2ee-state.json` lives inside the notes root the caller
//! passes to `SyncClient`. Format matches the Tauri app's `.e2ee-state.json`
//! byte-for-byte (same field names + camelCase object-map entries) so a
//! vault can round-trip between the native-iOS spike client and the Tauri
//! client.
//!
//! Legacy migration (Phase 5): on first load, if `.e2ee-state.json` is absent
//! but a pre-port `.app-state.json` carries an `e2eeObjectMap`, we import it so
//! the first sync does NOT treat every local file as new and re-upload
//! duplicates of what's already on the server. Mirrors the Tauri
//! `import_legacy_state`.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use futo_notes_core::files::write_atomic_text;
use serde::{Deserialize, Serialize};

const STATE_FILENAME: &str = ".e2ee-state.json";
const LEGACY_APP_STATE_FILENAME: &str = ".app-state.json";
const STATE_FORMAT_VERSION: u8 = 1;

// ── Object map entry ─────────────────────────────────────────────────────

/// Per-filename bookkeeping for E2EE sync. Mirrors the TS shape in
/// `src/lib/appState.ts` so the on-disk file is interchangeable with the
/// Tauri client's `.e2ee-state.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct E2eeObjectMapEntry {
    pub object_id: String,
    pub version: u64,
    /// Blob key of the last version we observed locally. Used as the common
    /// ancestor in 3-way merges; the server retains orphaned blobs for 1
    /// year specifically for this.
    pub blob_key: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// On-disk mtime at the last successful push — fast-path filter that lets
    /// push skip read+sha256 when both mtime and size still match.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mtime_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
}

// ── On-disk shape ────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    #[serde(default = "default_format_version")]
    version: u8,
    #[serde(default)]
    object_map: HashMap<String, E2eeObjectMapEntry>,
    #[serde(default)]
    max_version: u64,
}

fn default_format_version() -> u8 {
    STATE_FORMAT_VERSION
}

// ── In-memory connected state ────────────────────────────────────────────

/// Set once on connect / resume. The `SyncClient` holds an
/// `Arc<Mutex<Option<ConnectedState>>>`.
#[derive(Clone)]
pub struct ConnectedState {
    pub base_url: String,
    pub token: String,
    pub user_id: String,
    pub collection_id: String,
    pub vault_key: [u8; 32],
    pub object_map: HashMap<String, E2eeObjectMapEntry>,
    pub max_version: u64,
}

impl std::fmt::Debug for ConnectedState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Avoid leaking the vault key into logs / panics.
        f.debug_struct("ConnectedState")
            .field("base_url", &self.base_url)
            .field("user_id", &self.user_id)
            .field("collection_id", &self.collection_id)
            .field("object_map_size", &self.object_map.len())
            .field("max_version", &self.max_version)
            .field("token", &"<redacted>")
            .field("vault_key", &"<redacted>")
            .finish()
    }
}

// ── Disk paths and serialization helpers ─────────────────────────────────

pub fn state_file_path(notes_root: &Path) -> PathBuf {
    notes_root.join(STATE_FILENAME)
}

/// Loaded object-map state from disk (or empty if no file).
pub struct Loaded {
    pub object_map: HashMap<String, E2eeObjectMapEntry>,
    pub max_version: u64,
    /// True when the map came from a legacy `.app-state.json` migration rather
    /// than `.e2ee-state.json` (the caller persists it forward on connect).
    pub migrated_legacy: bool,
}

/// Load the persisted object map + max version. Prefers `.e2ee-state.json`;
/// falls back to a one-time legacy `.app-state.json` import; otherwise empty.
pub fn load(notes_root: &Path) -> Loaded {
    if let Some(state) = load_persisted_state(notes_root) {
        return Loaded {
            object_map: state.object_map,
            max_version: state.max_version,
            migrated_legacy: false,
        };
    }
    if let Some(state) = import_legacy_state(notes_root) {
        return Loaded {
            object_map: state.object_map,
            max_version: state.max_version,
            migrated_legacy: true,
        };
    }
    Loaded {
        object_map: HashMap::new(),
        max_version: 0,
        migrated_legacy: false,
    }
}

fn load_persisted_state(notes_root: &Path) -> Option<PersistedState> {
    let raw = std::fs::read_to_string(state_file_path(notes_root)).ok()?;
    serde_json::from_str(&raw).ok()
}

fn legacy_app_state_path(notes_root: &Path) -> PathBuf {
    notes_root.join(LEGACY_APP_STATE_FILENAME)
}

/// Read the legacy `.app-state.json`, extract just `e2eeObjectMap` +
/// `e2eeMaxVersion`. Per-entry resilient: a single malformed entry is dropped
/// rather than aborting the whole migration (an empty map would make the next
/// sync re-upload everything). Mirrors the Tauri `import_legacy_state`.
fn import_legacy_state(notes_root: &Path) -> Option<PersistedState> {
    let raw = std::fs::read_to_string(legacy_app_state_path(notes_root)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&raw).ok()?;
    let map_v = v.get("e2eeObjectMap")?;
    if map_v.is_null() {
        return None;
    }
    let raw_map: HashMap<String, serde_json::Value> = serde_json::from_value(map_v.clone()).ok()?;
    let mut object_map = HashMap::with_capacity(raw_map.len());
    let mut dropped = 0usize;
    for (filename, entry_v) in raw_map {
        match serde_json::from_value::<E2eeObjectMapEntry>(entry_v) {
            Ok(entry) => {
                object_map.insert(filename, entry);
            }
            Err(_) => dropped += 1,
        }
    }
    if dropped > 0 {
        eprintln!("[sync] legacy import: dropped {dropped} object_map entries with missing/invalid fields");
    }
    let max_version = v.get("e2eeMaxVersion").and_then(|x| x.as_u64()).unwrap_or(0);
    Some(PersistedState {
        version: STATE_FORMAT_VERSION,
        object_map,
        max_version,
    })
}

/// Persist the given object map + max version to `.e2ee-state.json` in
/// `notes_root` via an atomic write.
pub fn persist(
    notes_root: &Path,
    object_map: &HashMap<String, E2eeObjectMapEntry>,
    max_version: u64,
) -> Result<(), String> {
    let persisted = PersistedState {
        version: STATE_FORMAT_VERSION,
        object_map: object_map.clone(),
        max_version,
    };
    let json = serde_json::to_string_pretty(&persisted).map_err(|e| e.to_string())?;
    let path = state_file_path(notes_root);
    write_atomic_text(&path, &json)
}

/// Delete the persisted file. Missing-file is not an error.
pub fn delete_state_file(notes_root: &Path) -> Result<(), String> {
    let path = state_file_path(notes_root);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_root() -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let now = futo_notes_core::files::now_ms();
        let dir = std::env::temp_dir().join(format!("futo-sync-spike-state-test-{now}-{n}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn entry(object_id: &str, version: u64, blob_key: &str) -> E2eeObjectMapEntry {
        E2eeObjectMapEntry {
            object_id: object_id.into(),
            version,
            blob_key: blob_key.into(),
            hash: Some(format!("{object_id}-hash")),
            mtime_ms: Some(1_700_000_000_000),
            size_bytes: Some(42),
        }
    }

    #[test]
    fn persist_then_load_round_trip() {
        let root = temp_root();
        let mut map = HashMap::new();
        map.insert("note.md".to_owned(), entry("o1", 3, "bk1"));
        persist(&root, &map, 10).unwrap();

        let loaded = load(&root);
        assert_eq!(loaded.max_version, 10);
        assert_eq!(loaded.object_map.len(), 1);
        let e = loaded.object_map.get("note.md").unwrap();
        assert_eq!(e.object_id, "o1");
        assert_eq!(e.version, 3);
        assert_eq!(e.blob_key, "bk1");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn missing_file_loads_empty() {
        let root = temp_root();
        let loaded = load(&root);
        assert!(loaded.object_map.is_empty());
        assert_eq!(loaded.max_version, 0);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn json_field_names_match_ts_appstate() {
        // The wire shape MUST match the TS `e2eeObjectMap` entry exactly so a
        // vault that round-trips between Rust and TS clients deserializes
        // cleanly on both sides.
        let e = entry("o1", 3, "bk1");
        let j = serde_json::to_string(&e).unwrap();
        assert!(j.contains("\"objectId\""));
        assert!(j.contains("\"blobKey\""));
        assert!(j.contains("\"mtimeMs\""));
        assert!(j.contains("\"sizeBytes\""));
        assert!(!j.contains("\"object_id\""));
        assert!(!j.contains("\"blob_key\""));
    }

    #[test]
    fn entry_serde_round_trip_with_optional_absent() {
        let mut e = entry("o", 1, "bk");
        e.hash = None;
        e.mtime_ms = None;
        e.size_bytes = None;
        let j = serde_json::to_string(&e).unwrap();
        assert!(!j.contains("null"));
        let round: E2eeObjectMapEntry = serde_json::from_str(&j).unwrap();
        assert_eq!(round, e);
    }

    #[test]
    fn migrates_legacy_app_state_when_no_e2ee_state() {
        let root = temp_root();
        // A pre-port .app-state.json with an e2eeObjectMap (+ one malformed
        // entry that must be dropped, not abort the whole migration).
        let legacy = r#"{
            "someOtherField": 1,
            "e2eeMaxVersion": 7,
            "e2eeObjectMap": {
                "good.md": {"objectId":"o9","version":4,"blobKey":"bk9","hash":"h","mtimeMs":1700000000000,"sizeBytes":12},
                "broken.md": {"version":1}
            }
        }"#;
        std::fs::write(root.join(".app-state.json"), legacy).unwrap();

        let loaded = load(&root);
        assert!(loaded.migrated_legacy);
        assert_eq!(loaded.max_version, 7);
        assert_eq!(loaded.object_map.len(), 1); // broken.md dropped
        assert_eq!(loaded.object_map.get("good.md").unwrap().object_id, "o9");
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn prefers_e2ee_state_over_legacy() {
        let root = temp_root();
        let mut map = HashMap::new();
        map.insert("canonical.md".to_owned(), entry("oc", 1, "bkc"));
        persist(&root, &map, 3).unwrap();
        std::fs::write(
            root.join(".app-state.json"),
            r#"{"e2eeMaxVersion":99,"e2eeObjectMap":{"legacy.md":{"objectId":"ol","version":1,"blobKey":"bl"}}}"#,
        )
        .unwrap();

        let loaded = load(&root);
        assert!(!loaded.migrated_legacy);
        assert_eq!(loaded.max_version, 3);
        assert!(loaded.object_map.contains_key("canonical.md"));
        assert!(!loaded.object_map.contains_key("legacy.md"));
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn delete_state_file_is_idempotent() {
        let root = temp_root();
        delete_state_file(&root).unwrap();
        let map = HashMap::new();
        persist(&root, &map, 0).unwrap();
        assert!(state_file_path(&root).exists());
        delete_state_file(&root).unwrap();
        assert!(!state_file_path(&root).exists());
        delete_state_file(&root).unwrap();
        std::fs::remove_dir_all(&root).ok();
    }
}
