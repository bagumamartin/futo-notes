//! Vault-root and app-data path resolution.
//!
//! Ports the semantics of `apps/tauri/src-tauri/src/core.rs` exactly —
//! precedence: `FUTO_NOTES_DATA_DIR` env override → `notes-dir-override.json`
//! (Settings "Change directory") → build-profile default. Debug builds MUST
//! NEVER default to the production vault (`~/Documents/futo-notes`); they use
//! `~/Documents/fake-notes`.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const NOTES_DIR_OVERRIDE_FILE: &str = "notes-dir-override.json";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct NotesDirOverride {
    notes_dir: Option<String>,
}

/// The custom data directory set via `FUTO_NOTES_DATA_DIR`, if present. Used
/// by the dev launcher and cross-platform tests for per-worktree isolation.
pub fn env_data_dir() -> Option<PathBuf> {
    std::env::var("FUTO_NOTES_DATA_DIR").ok().map(PathBuf::from)
}

/// App-data directory (session file, search index, override file). Distinct
/// per build profile so a dev build never touches release state.
pub fn app_data_dir() -> PathBuf {
    if let Some(dir) = env_data_dir() {
        return dir;
    }
    let base = dirs::data_dir().unwrap_or_else(|| PathBuf::from("."));
    #[cfg(debug_assertions)]
    {
        base.join("futo-notes-gpui-dev")
    }
    #[cfg(not(debug_assertions))]
    {
        base.join("futo-notes-gpui")
    }
}

fn override_file_path() -> PathBuf {
    app_data_dir().join(NOTES_DIR_OVERRIDE_FILE)
}

pub fn load_notes_dir_override() -> Option<PathBuf> {
    let raw = fs::read_to_string(override_file_path()).ok()?;
    let over: NotesDirOverride = serde_json::from_str(&raw).ok()?;
    over.notes_dir.map(PathBuf::from)
}

pub fn save_notes_dir_override(dir: Option<&str>) -> Result<(), String> {
    let path = override_file_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let over = NotesDirOverride {
        notes_dir: dir.map(String::from),
    };
    let serialized = serde_json::to_string_pretty(&over).map_err(|e| e.to_string())?;
    futo_notes_core::files::write_atomic_text(&path, &serialized)
}

/// Default vault root for this build, ignoring any user override.
pub fn default_notes_root() -> PathBuf {
    // 1. Explicit env override (per-worktree isolation): {data_dir}/notes.
    if let Some(dir) = env_data_dir() {
        return dir.join("notes");
    }
    let docs = dirs::document_dir().unwrap_or_else(app_data_dir);
    // 2. Debug builds NEVER touch the user's production notes folder.
    #[cfg(debug_assertions)]
    {
        docs.join("fake-notes")
    }
    // 3. Release default.
    #[cfg(not(debug_assertions))]
    {
        docs.join("futo-notes")
    }
}

/// The vault root: user override when set, else the build default. Creates
/// the directory. Call sites should treat failure as fatal-with-dialog, not
/// panic.
pub fn notes_root() -> Result<PathBuf, String> {
    let root = load_notes_dir_override().unwrap_or_else(default_notes_root);
    fs::create_dir_all(&root).map_err(|e| e.to_string())?;
    Ok(root)
}

/// Where the Tantivy index lives (the engine rebuilds it on demand).
pub fn search_index_dir() -> PathBuf {
    app_data_dir().join("search-index")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    // Env-var mutation is process-global; serialize the tests that touch it.
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn env_override_wins_for_notes_root() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("FUTO_NOTES_DATA_DIR", "/tmp/wt-test-data");
        let root = default_notes_root();
        std::env::remove_var("FUTO_NOTES_DATA_DIR");
        assert_eq!(root, PathBuf::from("/tmp/wt-test-data/notes"));
    }

    #[test]
    fn env_override_wins_for_app_data() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var("FUTO_NOTES_DATA_DIR", "/tmp/wt-test-data");
        let dir = app_data_dir();
        std::env::remove_var("FUTO_NOTES_DATA_DIR");
        assert_eq!(dir, PathBuf::from("/tmp/wt-test-data"));
    }

    #[test]
    fn debug_default_is_fake_notes_never_prod() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::remove_var("FUTO_NOTES_DATA_DIR");
        let root = default_notes_root();
        // Tests compile with debug_assertions: the default must be the dev
        // vault and must never be the production folder name.
        assert!(root.ends_with("fake-notes"), "got {root:?}");
        assert!(!root.to_string_lossy().contains("futo-notes"), "got {root:?}");
    }

    #[test]
    fn override_file_roundtrip() {
        let _guard = ENV_LOCK.lock().unwrap();
        let tmp = tempfile::tempdir().unwrap();
        std::env::set_var("FUTO_NOTES_DATA_DIR", tmp.path());
        save_notes_dir_override(Some("/tmp/custom-vault")).unwrap();
        let loaded = load_notes_dir_override();
        save_notes_dir_override(None).unwrap();
        let cleared = load_notes_dir_override();
        std::env::remove_var("FUTO_NOTES_DATA_DIR");
        assert_eq!(loaded, Some(PathBuf::from("/tmp/custom-vault")));
        assert_eq!(cleared, None);
    }
}
