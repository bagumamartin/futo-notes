//! Persistence for the GPUI desktop shell.
//!
//! - [`session`] — the new per-vault `gpui-session.json` (tabs + sidebar
//!   geometry + expanded folders).
//! - [`migrate`] — one-shot read-only import of the legacy Tauri
//!   `<vault>/.app-config.json` for upgrading users.

pub mod app_state;
pub mod migrate;
pub mod session;

use session::SessionEntry;
use std::path::Path;

/// Resolve the session entry for a vault on launch: the stored entry if one
/// exists, otherwise a one-shot import from the vault's `.app-config.json`.
/// Returns `None` when neither source has anything to restore.
pub fn load_or_migrate(
    app_data_dir: &Path,
    vault_root: &Path,
    vault_key: &str,
) -> Option<SessionEntry> {
    session::load_entry(app_data_dir, vault_key)
        .or_else(|| migrate::import_from_app_config(vault_root))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_session_entry_over_app_config() {
        let tmp = tempfile::tempdir().unwrap();
        let app_data = tmp.path().join("app-data");
        let vault = tmp.path().join("vault");
        std::fs::create_dir_all(&app_data).unwrap();
        std::fs::create_dir_all(&vault).unwrap();

        // Legacy app-config present…
        std::fs::write(
            vault.join(".app-config.json"),
            r#"{"sidebarWidth": 111.0}"#,
        )
        .unwrap();
        // …but a session entry exists → it wins.
        let entry = SessionEntry {
            sidebar_width: Some(222.0),
            ..Default::default()
        };
        session::save_entry(&app_data, "/vault", &entry).unwrap();

        let got = load_or_migrate(&app_data, &vault, "/vault").unwrap();
        assert_eq!(got.sidebar_width, Some(222.0));
    }

    #[test]
    fn migrates_when_no_session_entry() {
        let tmp = tempfile::tempdir().unwrap();
        let app_data = tmp.path().join("app-data");
        let vault = tmp.path().join("vault");
        std::fs::create_dir_all(&app_data).unwrap();
        std::fs::create_dir_all(&vault).unwrap();
        std::fs::write(
            vault.join(".app-config.json"),
            r#"{"sidebarWidth": 333.0, "openFolders": ["A"]}"#,
        )
        .unwrap();

        let got = load_or_migrate(&app_data, &vault, "/vault").unwrap();
        assert_eq!(got.sidebar_width, Some(333.0));
        assert_eq!(got.open_folders, vec!["A".to_string()]);
    }
}
