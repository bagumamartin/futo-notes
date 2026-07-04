//! `gpui-session.json` — the new per-vault desktop session store in the app
//! data dir. Keyed by vault path string so switching vaults (Settings "Change
//! directory") keeps each vault's tabs/geometry separate. Shaped after the
//! Tauri `.app-config.json` `openTabs` (the [`PersistedTabs`] tab shape) plus
//! sidebar geometry and the expanded-folder set.
//!
//! Writes are atomic (`futo_notes_core::files::write_atomic_text`) and
//! read-modify-write so unrelated vault entries survive. Unknown fields
//! round-trip via `#[serde(flatten)]`.

use crate::store::tabs::{PersistedTab, PersistedTabs};
use crate::ui::sidebar::SidebarTab;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

const SESSION_FILE: &str = "gpui-session.json";
const SESSION_VERSION: u32 = 1;

/// One vault's session. `tabs` + `active_tab_id` mirror [`PersistedTabs`]
/// flattened alongside the sidebar geometry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SessionEntry {
    #[serde(default)]
    pub tabs: Vec<PersistedTab>,
    #[serde(default)]
    pub active_tab_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sidebar_width: Option<f32>,
    #[serde(default)]
    pub sidebar_collapsed: bool,
    /// The selected sidebar tab (files/tags/images), restored on hydrate.
    #[serde(default)]
    pub sidebar_tab: SidebarTab,
    #[serde(default)]
    pub open_folders: Vec<String>,
    /// Forward-compat: unknown keys round-trip untouched.
    #[serde(flatten)]
    pub extra: BTreeMap<String, serde_json::Value>,
}

impl SessionEntry {
    /// The tabs portion as a [`PersistedTabs`] for [`TabsState::hydrate`], or
    /// `None` when there are no persisted tabs (nothing to restore).
    pub fn tabs_snapshot(&self) -> Option<PersistedTabs> {
        if self.tabs.is_empty() {
            return None;
        }
        Some(PersistedTabs {
            tabs: self.tabs.clone(),
            active_tab_id: self.active_tab_id.clone(),
        })
    }

    /// Overwrite the tabs portion from a live [`PersistedTabs`] snapshot.
    pub fn set_tabs(&mut self, snap: Option<PersistedTabs>) {
        match snap {
            Some(s) => {
                self.tabs = s.tabs;
                self.active_tab_id = s.active_tab_id;
            }
            None => {
                self.tabs.clear();
                self.active_tab_id = None;
            }
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct SessionFile {
    #[serde(default)]
    version: u32,
    #[serde(default)]
    vaults: BTreeMap<String, SessionEntry>,
}

fn session_path(app_data_dir: &Path) -> PathBuf {
    app_data_dir.join(SESSION_FILE)
}

fn load_file(app_data_dir: &Path) -> SessionFile {
    let path = session_path(app_data_dir);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default()
}

/// Load the session entry for `vault_key`, or `None` if absent.
pub fn load_entry(app_data_dir: &Path, vault_key: &str) -> Option<SessionEntry> {
    load_file(app_data_dir).vaults.remove(vault_key)
}

/// Upsert `vault_key`'s entry and write the whole file atomically. Other
/// vaults' entries (and unknown fields) are preserved by read-modify-write.
pub fn save_entry(
    app_data_dir: &Path,
    vault_key: &str,
    entry: &SessionEntry,
) -> Result<(), String> {
    let mut file = load_file(app_data_dir);
    file.version = SESSION_VERSION;
    file.vaults.insert(vault_key.to_string(), entry.clone());
    std::fs::create_dir_all(app_data_dir).map_err(|e| e.to_string())?;
    let serialized = serde_json::to_string_pretty(&file).map_err(|e| e.to_string())?;
    futo_notes_core::files::write_atomic_text(&session_path(app_data_dir), &serialized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::tabs::TabViewState;

    fn tab(id: &str, note: Option<&str>) -> PersistedTab {
        PersistedTab {
            id: id.into(),
            note_id: note.map(String::from),
            pending_folder: None,
            state: None,
        }
    }

    #[test]
    fn round_trip_entry_and_isolation() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        let entry_a = SessionEntry {
            tabs: vec![
                tab("t1", Some("a.md")),
                PersistedTab {
                    id: "t2".into(),
                    note_id: Some("b.md".into()),
                    pending_folder: None,
                    state: Some(TabViewState { scroll: 42., sel_from: 1, sel_to: 5 }),
                },
            ],
            active_tab_id: Some("t2".into()),
            sidebar_width: Some(260.0),
            sidebar_collapsed: true,
            sidebar_tab: SidebarTab::Tags,
            open_folders: vec!["Work".into(), "Work/2026".into()],
            extra: Default::default(),
        };
        save_entry(dir, "/vault/a", &entry_a).unwrap();

        // A second vault must not clobber the first.
        let entry_b = SessionEntry {
            tabs: vec![tab("z", Some("z.md"))],
            active_tab_id: Some("z".into()),
            ..Default::default()
        };
        save_entry(dir, "/vault/b", &entry_b).unwrap();

        let back_a = load_entry(dir, "/vault/a").unwrap();
        assert_eq!(back_a, entry_a);
        let back_b = load_entry(dir, "/vault/b").unwrap();
        assert_eq!(back_b.tabs[0].note_id.as_deref(), Some("z.md"));
        assert!(load_entry(dir, "/vault/missing").is_none());
    }

    #[test]
    fn sidebar_tab_round_trips_and_defaults_to_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // Default (never persisted) is Files.
        assert_eq!(SessionEntry::default().sidebar_tab, SidebarTab::Files);

        // A chosen tab survives save → load.
        let entry = SessionEntry {
            sidebar_tab: SidebarTab::Images,
            ..Default::default()
        };
        save_entry(dir, "/vault/a", &entry).unwrap();
        let back = load_entry(dir, "/vault/a").unwrap();
        assert_eq!(back.sidebar_tab, SidebarTab::Images);

        // On-disk name is the lowercase discriminant.
        let raw = std::fs::read_to_string(session_path(dir)).unwrap();
        assert!(raw.contains("\"sidebarTab\": \"images\""), "got {raw}");

        // An entry with no sidebarTab key loads as Files (forward/back compat).
        let legacy = r#"{"version":1,"vaults":{"/vault/b":{"tabs":[],"activeTabId":null}}}"#;
        std::fs::write(session_path(dir), legacy).unwrap();
        assert_eq!(
            load_entry(dir, "/vault/b").unwrap().sidebar_tab,
            SidebarTab::Files
        );
    }

    #[test]
    fn tabs_snapshot_helpers() {
        let mut e = SessionEntry::default();
        assert!(e.tabs_snapshot().is_none());
        e.set_tabs(Some(PersistedTabs {
            tabs: vec![tab("t1", Some("a.md"))],
            active_tab_id: Some("t1".into()),
        }));
        let snap = e.tabs_snapshot().unwrap();
        assert_eq!(snap.tabs.len(), 1);
        assert_eq!(snap.active_tab_id.as_deref(), Some("t1"));
        e.set_tabs(None);
        assert!(e.tabs_snapshot().is_none());
    }

    #[test]
    fn tolerates_unknown_fields_and_round_trips_them() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // Hand-write a file with an unknown per-entry field + top-level noise.
        let raw = r#"{
            "version": 1,
            "vaults": {
                "/vault/a": {
                    "tabs": [{"id":"t1","noteId":"a.md","futureTabKey":7}],
                    "activeTabId": "t1",
                    "sidebarWidth": 300.0,
                    "someFutureField": {"nested": true}
                }
            }
        }"#;
        std::fs::write(session_path(dir), raw).unwrap();

        let entry = load_entry(dir, "/vault/a").unwrap();
        assert_eq!(entry.active_tab_id.as_deref(), Some("t1"));
        assert!(entry.extra.contains_key("someFutureField"));

        // Re-save and confirm the unknown field survives.
        save_entry(dir, "/vault/a", &entry).unwrap();
        let reread = std::fs::read_to_string(session_path(dir)).unwrap();
        assert!(reread.contains("someFutureField"));
    }
}
