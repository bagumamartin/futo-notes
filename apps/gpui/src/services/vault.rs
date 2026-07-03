//! Vault filesystem access. All functions here do blocking I/O — call them
//! from the background executor only (never on the UI thread; see the
//! never-gate-render rule in docs/spec/app.md).

use crate::paths;
use futo_notes_model::NoteMetadata;

pub struct VaultSnapshot {
    pub notes: Vec<NoteMetadata>,
    pub folders: Vec<String>,
}

/// Full scan for startup / rescans. Seeds the welcome note into an empty
/// vault first (same behavior as the Tauri + native shells).
pub fn load_snapshot() -> Result<VaultSnapshot, String> {
    let root = paths::notes_root()?;
    if let Err(err) = futo_notes_model::seed_if_empty(&root) {
        // Non-fatal: an unseeded empty vault still renders the empty state.
        eprintln!("welcome-note seed failed: {err}");
    }
    Ok(VaultSnapshot {
        notes: futo_notes_model::scan_notes(&root),
        folders: futo_notes_model::scan_folders(&root),
    })
}

pub fn read_note(id: &str) -> Result<String, String> {
    let root = paths::notes_root()?;
    Ok(futo_notes_model::read_note(&root, id))
}

/// Full reset (Settings → Danger zone): remove EVERYTHING under the vault root
/// — notes, images, folders, and the dotfiles (`.app-state.json`,
/// `.e2ee-state.json`, `.crashlogs`, …). Ports the Tauri `deleteAllContent`
/// (which `deleteAllNotes` calls): it wipes every top-level entry rather than
/// walking note ids, so orphaned blobs and app-data files go too. The caller
/// reseeds by re-running [`load_snapshot`] (its `seed_if_empty`).
pub fn delete_all_content() -> Result<(), String> {
    let root = paths::notes_root()?;
    for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        result.map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}
