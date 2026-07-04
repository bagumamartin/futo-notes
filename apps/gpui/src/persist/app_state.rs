//! `.app-state.json` — the shared, byte-compatible app state file that lives in
//! the VAULT ROOT (not app-data), exactly where the Tauri/Svelte shell writes
//! it (`readAppData`/`writeAppData` resolve against the notes root; see
//! `src/lib/appState.ts`). All three shells read/write the same file, so:
//!
//! - field names are camelCase and match `appState.ts`'s `AppState`,
//! - unknown fields written by another build round-trip untouched
//!   (`#[serde(flatten)] extra` at every level),
//! - writes are atomic (`futo_notes_core::files::write_atomic_text`).
//!
//! Defaults mirror `appState.ts::defaultState`: theme `auto`, sortOrder
//! `modified`, `crashReporting.enabled = true`, `alwaysSend = false`,
//! `lastSyncedAt = null`, `lastSyncError = ""`. `deviceId` is generated (a
//! uuid-shaped 32-hex string, dependency-free) on the FIRST write when absent.

use crate::theme::ThemeMode;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

const APP_STATE_FILE: &str = ".app-state.json";
const LEGACY_PREFS_FILE: &str = ".preferences.json";

// ── Structs (camelCase, unknown-field-preserving) ────────────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    #[serde(default = "ThemeMode::default")]
    pub theme: ThemeMode,
    /// Unused by the desktop rewrite, but preserved verbatim (the Svelte shell
    /// and mobile write it).
    #[serde(default = "default_sort_order")]
    pub sort_order: String,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for Preferences {
    fn default() -> Self {
        Preferences {
            theme: ThemeMode::Auto,
            sort_order: default_sort_order(),
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashReporting {
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default)]
    pub always_send: bool,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for CrashReporting {
    fn default() -> Self {
        CrashReporting {
            enabled: true,
            always_send: false,
            extra: Map::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppState {
    #[serde(default)]
    pub device_id: String,
    #[serde(default)]
    pub preferences: Preferences,
    #[serde(default)]
    pub crash_reporting: CrashReporting,
    /// Milliseconds since epoch, or null (never synced).
    #[serde(default)]
    pub last_synced_at: Option<i64>,
    #[serde(default)]
    pub last_sync_error: String,
    // E2EE sync state — omitted entirely when absent (matches the JS spread).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee_server_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee_auth_token: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee_user_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee_collection_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee_salt: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub e2ee_password: Option<String>,
    /// Forward-compat: top-level keys we don't model round-trip untouched.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

impl Default for AppState {
    fn default() -> Self {
        AppState {
            device_id: String::new(),
            preferences: Preferences::default(),
            crash_reporting: CrashReporting::default(),
            last_synced_at: None,
            last_sync_error: String::new(),
            e2ee_server_url: None,
            e2ee_auth_token: None,
            e2ee_user_id: None,
            e2ee_collection_id: None,
            e2ee_salt: None,
            e2ee_password: None,
            extra: Map::new(),
        }
    }
}

fn default_sort_order() -> String {
    "modified".to_string()
}
fn default_true() -> bool {
    true
}

// ── Device id ────────────────────────────────────────────────────────────

/// A uuid-shaped identity: 16 random bytes as 32 lowercase hex chars, matching
/// the JS `generateDeviceId` output shape. Dependency-free — seeds from the
/// OS-randomized `RandomState` (cross-platform, unlike `/dev/urandom`) mixed
/// with time + pid; not security-critical.
pub fn generate_device_id() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    use std::time::{SystemTime, UNIX_EPOCH};

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let pid = std::process::id();
    let mut bytes = [0u8; 16];
    for (i, chunk) in bytes.chunks_mut(8).enumerate() {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(nanos.wrapping_add(i as u128));
        h.write_u32(pid);
        chunk.copy_from_slice(&h.finish().to_le_bytes());
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

impl AppState {
    /// Generate a `deviceId` iff one is not already set (first-write policy).
    pub fn ensure_device_id(&mut self) {
        if self.device_id.is_empty() {
            self.device_id = generate_device_id();
        }
    }
}

// ── Paths / load / save ────────────────────────────────────────────────────

pub fn app_state_path(vault_root: &Path) -> PathBuf {
    vault_root.join(APP_STATE_FILE)
}

/// Load the app state for a vault: the file if present + parseable, else a
/// migration from a legacy `.preferences.json`, else defaults. Never generates
/// a `deviceId` (that happens on first save).
pub fn load(vault_root: &Path) -> AppState {
    let path = app_state_path(vault_root);
    if let Ok(raw) = std::fs::read_to_string(&path) {
        if let Ok(state) = serde_json::from_str::<AppState>(&raw) {
            return state;
        }
    }
    migrate_legacy(vault_root).unwrap_or_default()
}

/// Atomically write the app state. The parent (vault root) is created if
/// missing.
pub fn save(vault_root: &Path, state: &AppState) -> Result<(), String> {
    std::fs::create_dir_all(vault_root).map_err(|e| e.to_string())?;
    let serialized = serde_json::to_string_pretty(state).map_err(|e| e.to_string())?;
    futo_notes_core::files::write_atomic_text(&app_state_path(vault_root), &serialized)
}

/// Port of `appState.ts::migrateFromLegacy`: pull theme, crash prefs, and
/// last-sync bookkeeping out of a legacy `.preferences.json`. The legacy file
/// is left in place (safety). Returns `None` when there is nothing to migrate.
fn migrate_legacy(vault_root: &Path) -> Option<AppState> {
    let raw = std::fs::read_to_string(vault_root.join(LEGACY_PREFS_FILE)).ok()?;
    let legacy: Value = serde_json::from_str(&raw).ok()?;
    let mut state = AppState::default();

    if let Some(theme) = legacy
        .get("appearance")
        .and_then(|a| a.get("theme"))
        .and_then(Value::as_str)
    {
        if let Ok(mode) = serde_json::from_value::<ThemeMode>(Value::String(theme.to_string())) {
            state.preferences.theme = mode;
        }
    }
    if let Some(crash) = legacy.get("crashReporting") {
        if let Some(enabled) = crash.get("enabled").and_then(Value::as_bool) {
            state.crash_reporting.enabled = enabled;
        }
        if let Some(always) = crash.get("alwaysSend").and_then(Value::as_bool) {
            state.crash_reporting.always_send = always;
        }
    }
    if let Some(sync) = legacy.get("sync") {
        if let Some(at) = sync.get("lastSyncedAt").and_then(Value::as_i64) {
            state.last_synced_at = Some(at);
        }
        if let Some(err) = sync.get("lastError").and_then(Value::as_str) {
            state.last_sync_error = err.to_string();
        }
    }
    Some(state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_app_state_ts() {
        let s = AppState::default();
        assert_eq!(s.preferences.theme, ThemeMode::Auto);
        assert_eq!(s.preferences.sort_order, "modified");
        assert!(s.crash_reporting.enabled, "crash reporting defaults ON");
        assert!(!s.crash_reporting.always_send);
        assert_eq!(s.last_synced_at, None);
        assert_eq!(s.last_sync_error, "");
        assert!(s.device_id.is_empty());
    }

    #[test]
    fn missing_file_yields_defaults() {
        let tmp = tempfile::tempdir().unwrap();
        let s = load(tmp.path());
        assert_eq!(s, AppState::default());
    }

    #[test]
    fn theme_and_crash_persist_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let mut s = AppState::default();
        s.preferences.theme = ThemeMode::Dark;
        s.crash_reporting.enabled = false;
        s.crash_reporting.always_send = true;
        s.e2ee_server_url = Some("https://notes.example.com".into());
        save(tmp.path(), &s).unwrap();

        let back = load(tmp.path());
        assert_eq!(back.preferences.theme, ThemeMode::Dark);
        assert!(!back.crash_reporting.enabled);
        assert!(back.crash_reporting.always_send);
        assert_eq!(back.e2ee_server_url.as_deref(), Some("https://notes.example.com"));
    }

    #[test]
    fn crash_opt_out_persists() {
        // "Don't Send" is a permanent opt-out: crashReporting.enabled=false
        // must survive a restart (save → load), matching the Tauri shell. This
        // mirrors the state SettingsState::set_crash_enabled(false) writes
        // (enabled cleared AND always_send cleared).
        let tmp = tempfile::tempdir().unwrap();
        let mut s = AppState::default();
        assert!(s.crash_reporting.enabled, "defaults ON before opt-out");
        s.crash_reporting.enabled = false;
        s.crash_reporting.always_send = false;
        save(tmp.path(), &s).unwrap();

        let back = load(tmp.path());
        assert!(
            !back.crash_reporting.enabled,
            "opt-out must persist across restart"
        );
        assert!(!back.crash_reporting.always_send);

        // The on-disk key is the Svelte-compatible camelCase name.
        let raw = std::fs::read_to_string(app_state_path(tmp.path())).unwrap();
        assert!(raw.contains("\"enabled\": false"), "got {raw}");
    }

    #[test]
    fn e2ee_credentials_and_last_sync_round_trip() {
        // The full sync identity + last-sync bookkeeping the SyncController
        // persists (via SettingsState::set_sync_credentials/set_last_synced)
        // must survive a save→load with byte-compatible camelCase field names.
        let tmp = tempfile::tempdir().unwrap();
        let mut s = AppState::default();
        s.e2ee_server_url = Some("https://sync.example.com".into());
        s.e2ee_auth_token = Some("tok-abc".into());
        s.e2ee_user_id = Some("user-1".into());
        s.e2ee_collection_id = Some("coll-9".into());
        s.e2ee_salt = Some("saltysalt".into());
        s.e2ee_password = Some("hunter2".into());
        s.last_synced_at = Some(1_700_000_000_000);
        s.last_sync_error = "prev boom".into();
        save(tmp.path(), &s).unwrap();

        let back = load(tmp.path());
        assert_eq!(
            back.e2ee_server_url.as_deref(),
            Some("https://sync.example.com")
        );
        assert_eq!(back.e2ee_auth_token.as_deref(), Some("tok-abc"));
        assert_eq!(back.e2ee_user_id.as_deref(), Some("user-1"));
        assert_eq!(back.e2ee_collection_id.as_deref(), Some("coll-9"));
        assert_eq!(back.e2ee_salt.as_deref(), Some("saltysalt"));
        assert_eq!(back.e2ee_password.as_deref(), Some("hunter2"));
        assert_eq!(back.last_synced_at, Some(1_700_000_000_000));
        assert_eq!(back.last_sync_error, "prev boom");

        // The on-disk key names must match the Svelte shell's `.app-state.json`.
        let raw = std::fs::read_to_string(app_state_path(tmp.path())).unwrap();
        for key in [
            "\"e2eeServerUrl\"",
            "\"e2eeAuthToken\"",
            "\"e2eeUserId\"",
            "\"e2eeCollectionId\"",
            "\"e2eeSalt\"",
            "\"e2eePassword\"",
            "\"lastSyncedAt\"",
            "\"lastSyncError\"",
        ] {
            assert!(raw.contains(key), "missing {key} in {raw}");
        }
    }

    #[test]
    fn absent_e2ee_fields_are_omitted_from_disk() {
        // A disconnected vault (all e2ee fields None) must not emit any e2ee*
        // keys — parity with the JS object-spread that omits absent credentials.
        let tmp = tempfile::tempdir().unwrap();
        save(tmp.path(), &AppState::default()).unwrap();
        let raw = std::fs::read_to_string(app_state_path(tmp.path())).unwrap();
        assert!(!raw.contains("e2ee"), "absent e2ee fields must be omitted: {raw}");
    }

    #[test]
    fn unknown_fields_round_trip_untouched() {
        let tmp = tempfile::tempdir().unwrap();
        // A file written by a future build with fields we don't model — at the
        // top level, inside preferences, and inside crashReporting.
        let raw = r#"{
            "deviceId": "abc123",
            "preferences": { "theme": "light", "sortOrder": "title", "futurePref": 42 },
            "crashReporting": { "enabled": true, "alwaysSend": false, "sampleRate": 0.5 },
            "lastSyncedAt": 1700000000000,
            "lastSyncError": "",
            "e2eeAuthToken": "tok",
            "someFutureTopLevel": { "nested": ["x"] }
        }"#;
        std::fs::write(app_state_path(tmp.path()), raw).unwrap();

        let state = load(tmp.path());
        assert_eq!(state.device_id, "abc123");
        assert_eq!(state.preferences.theme, ThemeMode::Light);
        assert_eq!(state.preferences.sort_order, "title");
        assert_eq!(state.e2ee_auth_token.as_deref(), Some("tok"));
        assert!(state.extra.contains_key("someFutureTopLevel"));
        assert!(state.preferences.extra.contains_key("futurePref"));
        assert!(state.crash_reporting.extra.contains_key("sampleRate"));

        // Re-save and confirm every unknown key survives.
        save(tmp.path(), &state).unwrap();
        let reread = std::fs::read_to_string(app_state_path(tmp.path())).unwrap();
        assert!(reread.contains("someFutureTopLevel"));
        assert!(reread.contains("futurePref"));
        assert!(reread.contains("sampleRate"));
        assert!(reread.contains("\"sortOrder\": \"title\""));
    }

    #[test]
    fn device_id_generated_only_on_first_write_and_is_stable() {
        let mut s = AppState::default();
        assert!(s.device_id.is_empty());
        s.ensure_device_id();
        let first = s.device_id.clone();
        assert_eq!(first.len(), 32, "16 bytes → 32 hex chars");
        assert!(first.chars().all(|c| c.is_ascii_hexdigit()));
        // Idempotent: a second call does not regenerate.
        s.ensure_device_id();
        assert_eq!(s.device_id, first);
    }

    #[test]
    fn generate_device_id_is_random_and_shaped() {
        let a = generate_device_id();
        let b = generate_device_id();
        assert_eq!(a.len(), 32);
        assert_eq!(b.len(), 32);
        assert_ne!(a, b, "two generated ids should differ");
    }

    #[test]
    fn migrates_from_legacy_preferences_json() {
        let tmp = tempfile::tempdir().unwrap();
        let legacy = r#"{
            "appearance": { "theme": "dark" },
            "crashReporting": { "enabled": false, "alwaysSend": true },
            "sync": { "lastSyncedAt": 123, "lastError": "boom" }
        }"#;
        std::fs::write(tmp.path().join(LEGACY_PREFS_FILE), legacy).unwrap();

        let s = load(tmp.path());
        assert_eq!(s.preferences.theme, ThemeMode::Dark);
        assert!(!s.crash_reporting.enabled);
        assert!(s.crash_reporting.always_send);
        assert_eq!(s.last_synced_at, Some(123));
        assert_eq!(s.last_sync_error, "boom");
    }

    #[test]
    fn app_state_file_lives_in_vault_root() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(
            app_state_path(tmp.path()),
            tmp.path().join(".app-state.json")
        );
    }
}
