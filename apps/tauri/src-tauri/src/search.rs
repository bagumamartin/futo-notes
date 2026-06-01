//! `search_notes` — full-text note search backed by `futo-notes-index` (the
//! shared Rust search backend, plan D4). Builds an in-memory BM25 index from
//! the vault and returns ranked hits.
//!
//! On desktop this coexists with the TS MiniSearch index (`src/lib/searchIndex.ts`);
//! MiniSearch retires once parity is proven. Native iOS/Android reach the same
//! index through `futo-notes-ffi` (future). The per-call build is fine for a
//! command — the live desktop index stays MiniSearch for now.

use futo_notes_index::SearchIndex;
use futo_notes_model as model;
use serde::{Deserialize, Serialize};
use tauri::AppHandle;

use crate::core::notes_root;

/// One ranked search result.
#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub id: String,
    pub title: String,
    pub score: f32,
}

#[tauri::command]
#[specta::specta]
pub async fn search_notes(app: AppHandle, query: String, limit: u32) -> Result<Vec<SearchHit>, String> {
    let root = notes_root(&app)?;
    tauri::async_runtime::spawn_blocking(move || {
        let metas = model::scan_notes(&root);
        let mut idx = SearchIndex::new();
        // title -> id map so we can return the title with each hit.
        let mut titles: std::collections::HashMap<String, String> =
            std::collections::HashMap::with_capacity(metas.len());
        for m in &metas {
            let body = model::read_note(&root, &m.id);
            idx.add(&m.id, &m.title, &body);
            titles.insert(m.id.clone(), m.title.clone());
        }
        idx.finalize();
        let hits = idx
            .search(&query, limit.max(1) as usize)
            .into_iter()
            .map(|h| SearchHit {
                title: titles.get(&h.id).cloned().unwrap_or_default(),
                id: h.id,
                score: h.score,
            })
            .collect();
        Ok(hits)
    })
    .await
    .map_err(|e| format!("search task join: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_root() -> std::path::PathBuf {
        static C: AtomicU32 = AtomicU32::new(0);
        let n = C.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("futo-search-cmd-{}-{n}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    // The command itself needs an AppHandle, so test the underlying index path
    // (scan → index → search) directly to keep it headless.
    #[test]
    fn scan_index_search_pipeline() {
        let root = temp_root();
        model::write_note(&root, "Grocery list", "milk eggs bread").unwrap();
        model::write_note(&root, "Pancakes", "milk eggs flour").unwrap();
        model::write_note(&root, "Bank", "call the bank").unwrap();

        let metas = model::scan_notes(&root);
        let mut idx = SearchIndex::new();
        for m in &metas {
            idx.add(&m.id, &m.title, &model::read_note(&root, &m.id));
        }
        idx.finalize();
        let hits = idx.search("milk", 10);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert!(ids.contains(&"Grocery list") && ids.contains(&"Pancakes"));
        assert!(!ids.contains(&"Bank"));
        fs::remove_dir_all(&root).ok();
    }
}
