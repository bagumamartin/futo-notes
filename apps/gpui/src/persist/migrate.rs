//! One-shot import of the legacy Tauri `<vault>/.app-config.json` into a
//! [`SessionEntry`], so users upgrading from the Tauri desktop shell keep
//! their open tabs, sidebar width, and expanded folders on first launch of
//! the GPUI app for a vault with no session entry yet.
//!
//! This is strictly **read-only** on `.app-config.json` — that file belongs to
//! the Tauri shell and we never write it.

use crate::persist::session::SessionEntry;
use crate::store::tabs::PersistedTabs;
use serde::Deserialize;
use std::path::Path;

const APP_CONFIG_FILE: &str = ".app-config.json";

/// The subset of `.app-config.json` we care about. Unknown fields ignored.
#[derive(Debug, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct AppConfigFile {
    #[serde(default)]
    sidebar_width: Option<f32>,
    #[serde(default)]
    open_folders: Option<Vec<String>>,
    #[serde(default)]
    open_tabs: Option<PersistedTabs>,
}

/// Import a session entry from the vault's `.app-config.json`, or `None` when
/// the file is absent, unparseable, or carries nothing worth restoring.
pub fn import_from_app_config(vault_root: &Path) -> Option<SessionEntry> {
    let raw = std::fs::read_to_string(vault_root.join(APP_CONFIG_FILE)).ok()?;
    let cfg: AppConfigFile = serde_json::from_str(&raw).ok()?;

    let has_tabs = cfg.open_tabs.as_ref().is_some_and(|t| !t.tabs.is_empty());
    let has_geometry = cfg.sidebar_width.is_some()
        || cfg.open_folders.as_ref().is_some_and(|f| !f.is_empty());
    if !has_tabs && !has_geometry {
        return None;
    }

    let mut entry = SessionEntry {
        sidebar_width: cfg.sidebar_width,
        open_folders: cfg.open_folders.unwrap_or_default(),
        ..Default::default()
    };
    entry.set_tabs(cfg.open_tabs);
    Some(entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn imports_tabs_geometry_and_folders() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path();
        let raw = r#"{
            "sidebarWidth": 240.0,
            "openFolders": ["Work", "Work/2026"],
            "openTabs": {
                "tabs": [
                    {"id": "t1", "noteId": "a.md"},
                    {"id": "t2", "noteId": "Work/b.md", "state": {"scroll": 12, "selFrom": 0, "selTo": 3}}
                ],
                "activeTabId": "t2"
            }
        }"#;
        std::fs::write(vault.join(APP_CONFIG_FILE), raw).unwrap();

        let entry = import_from_app_config(vault).unwrap();
        assert_eq!(entry.sidebar_width, Some(240.0));
        assert_eq!(entry.open_folders, vec!["Work".to_string(), "Work/2026".to_string()]);
        assert_eq!(entry.tabs.len(), 2);
        assert_eq!(entry.active_tab_id.as_deref(), Some("t2"));
        assert_eq!(entry.tabs[1].state.as_ref().unwrap().sel_to, 3);
    }

    #[test]
    fn returns_none_when_absent() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(import_from_app_config(tmp.path()).is_none());
    }

    #[test]
    fn returns_none_when_empty_config() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join(APP_CONFIG_FILE), "{}").unwrap();
        assert!(import_from_app_config(tmp.path()).is_none());
    }

    #[test]
    fn does_not_write_app_config() {
        let tmp = tempfile::tempdir().unwrap();
        let vault = tmp.path();
        let path = vault.join(APP_CONFIG_FILE);
        std::fs::write(&path, r#"{"sidebarWidth": 200.0}"#).unwrap();
        let before = std::fs::metadata(&path).unwrap().modified().unwrap();
        let _ = import_from_app_config(vault);
        let after = std::fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(before, after, "migration must not touch .app-config.json");
    }
}
