//! Editor ↔ shell seam adapters (M4b). The `futo-notes-editor` crate exposes
//! two injection traits that the shell must back with real vault data:
//!
//!   - [`ShellNotesProvider`] implements [`NotesProvider`]: it drives `[[`
//!     wikilink autocomplete + broken-link styling. `all_note_ids` /
//!     `all_tag_names` are read on the editor's **decoration/render path**, and
//!     `NotesProvider` is `Send + Sync` — so we CANNOT hold gpui entity handles
//!     here (reading one needs a `&App`, and entities aren't `Send`). Instead
//!     the workspace maintains an [`Arc<Mutex<NotesSnapshot>>`] that it refreshes
//!     on every `NotesEvent`, and this provider reads the snapshot on demand.
//!     `search` additionally holds a cheap `Clone` [`SearchService`] handle
//!     (itself `Send + Sync`) so it can hit the BM25 engine when it is ready,
//!     falling back to a substring scan of the snapshot otherwise.
//!   - [`ShellImageStore`] implements [`ImageStore::save_image`]: it writes a
//!     pasted/picked image into the vault root (via [`vault::save_image`], which
//!     generates a collision-free, space-free `{ms}-{rand}.{ext}` name and
//!     registers watcher suppression) and returns the filename the editor
//!     references in `![](filename)`.
//!
//! The pure ranking helpers ([`recents`], [`substring_match`]) are unit-tested
//! headlessly; the `search` composition is exercised against a default
//! (engine-absent) [`SearchService`], which always takes the substring path.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use futo_notes_editor::{ImageStore, NotesProvider};
use futo_notes_search::DEFAULT_TOPK;

use crate::services::search::SearchService;
use crate::services::vault;
use crate::services::watcher::SuppressionMap;

/// Empty-query autocomplete size (the TS shows the 20 most-recent notes).
const RECENTS_LIMIT: usize = 20;
/// Cap on the substring fallback (the editor's `build_options` also caps at 20).
const RESULT_LIMIT: usize = 20;

/// The snapshot the workspace refreshes on each `NotesEvent` and the provider
/// reads on the editor's render path. `note_ids` are kept in `NotesStore`
/// order (most-recently-modified first), so a prefix is the recents list;
/// `tag_names` are the vault's tag names (no leading `#`, lowercased, sorted).
#[derive(Default, Debug, Clone)]
pub struct NotesSnapshot {
    pub note_ids: Vec<String>,
    pub tag_names: Vec<String>,
}

/// The `[[`-autocomplete / wikilink-resolution provider. Holds the shared
/// snapshot handle (refreshed by the workspace) + a BM25 search handle.
pub struct ShellNotesProvider {
    snapshot: Arc<Mutex<NotesSnapshot>>,
    search: SearchService,
}

impl ShellNotesProvider {
    pub fn new(snapshot: Arc<Mutex<NotesSnapshot>>, search: SearchService) -> Self {
        ShellNotesProvider { snapshot, search }
    }

    fn note_ids(&self) -> Vec<String> {
        self.snapshot
            .lock()
            .map(|s| s.note_ids.clone())
            .unwrap_or_default()
    }
}

impl NotesProvider for ShellNotesProvider {
    fn all_note_ids(&self) -> Vec<String> {
        self.note_ids()
    }

    fn all_tag_names(&self) -> Vec<String> {
        self.snapshot
            .lock()
            .map(|s| s.tag_names.clone())
            .unwrap_or_default()
    }

    fn search(&self, query: &str) -> Vec<String> {
        // Snapshot once, then release the lock before the (potentially slower)
        // BM25 query so we never hold it across the engine call.
        let ids = self.note_ids();

        if query.trim().is_empty() {
            return recents(&ids, RECENTS_LIMIT);
        }

        // BM25 when the index is ready. Filter to ids still in the snapshot so
        // the ranked set stays consistent with `all_note_ids` (which backs the
        // shortest-unique-suffix labels + broken-link styling).
        if self.search.is_ready() {
            let live: HashSet<&str> = ids.iter().map(String::as_str).collect();
            let ranked: Vec<String> = self
                .search
                .query(query, DEFAULT_TOPK)
                .into_iter()
                .map(|hit| hit.note_id)
                .filter(|id| live.contains(id.as_str()))
                .collect();
            if !ranked.is_empty() {
                return ranked;
            }
        }

        // Fallback: case-insensitive substring scan (recency order preserved).
        substring_match(&ids, query)
    }
}

/// The image store: pasted/picked bytes → a vault file → its filename.
pub struct ShellImageStore {
    suppressions: SuppressionMap,
}

impl ShellImageStore {
    pub fn new(suppressions: SuppressionMap) -> Self {
        ShellImageStore { suppressions }
    }
}

impl ImageStore for ShellImageStore {
    fn save_image(&self, bytes: &[u8], ext: &str) -> Result<String, String> {
        vault::save_image(&self.suppressions, bytes, ext)
    }
}

// ── Pure ranking helpers ─────────────────────────────────────────────────────

/// The first `limit` ids (the snapshot is already most-recent-first).
fn recents(ids: &[String], limit: usize) -> Vec<String> {
    ids.iter().take(limit).cloned().collect()
}

/// Case-insensitive substring filter over `ids`, preserving their (recency)
/// order, capped at [`RESULT_LIMIT`].
fn substring_match(ids: &[String], query: &str) -> Vec<String> {
    let lower = query.to_lowercase();
    ids.iter()
        .filter(|id| id.to_lowercase().contains(&lower))
        .take(RESULT_LIMIT)
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(ids: &[&str], tags: &[&str]) -> Arc<Mutex<NotesSnapshot>> {
        Arc::new(Mutex::new(NotesSnapshot {
            note_ids: ids.iter().map(|s| s.to_string()).collect(),
            tag_names: tags.iter().map(|s| s.to_string()).collect(),
        }))
    }

    fn provider(ids: &[&str], tags: &[&str]) -> ShellNotesProvider {
        // A default SearchService has no engine installed → `is_ready()` is
        // false, so `search` always exercises the recents / substring paths.
        ShellNotesProvider::new(snapshot(ids, tags), SearchService::new())
    }

    #[test]
    fn recents_takes_prefix_in_order() {
        let ids = vec!["c".into(), "b".into(), "a".into()];
        assert_eq!(recents(&ids, 2), vec!["c".to_string(), "b".to_string()]);
        assert_eq!(recents(&ids, 10), ids);
        assert!(recents(&[], 5).is_empty());
    }

    #[test]
    fn substring_match_is_case_insensitive_and_ordered() {
        let ids = vec![
            "Projects/Roadmap".into(),
            "Groceries".into(),
            "road-trip".into(),
        ];
        // Matches keep snapshot (recency) order; case is ignored.
        assert_eq!(
            substring_match(&ids, "ROAD"),
            vec!["Projects/Roadmap".to_string(), "road-trip".to_string()]
        );
        assert!(substring_match(&ids, "zzz").is_empty());
    }

    #[test]
    fn substring_match_respects_result_limit() {
        let ids: Vec<String> = (0..(RESULT_LIMIT + 5)).map(|i| format!("note-{i}")).collect();
        assert_eq!(substring_match(&ids, "note").len(), RESULT_LIMIT);
    }

    #[test]
    fn search_empty_query_returns_recents() {
        let p = provider(&["newest", "mid", "oldest"], &[]);
        assert_eq!(
            p.search(""),
            vec!["newest".to_string(), "mid".to_string(), "oldest".to_string()]
        );
        // Whitespace-only is treated as empty (recents), not a substring query.
        assert_eq!(p.search("   ").len(), 3);
    }

    #[test]
    fn search_falls_back_to_substring_when_engine_absent() {
        let p = provider(&["Bank", "Banana", "Cider"], &[]);
        // Engine not ready → substring scan over the snapshot.
        assert_eq!(
            p.search("ban"),
            vec!["Bank".to_string(), "Banana".to_string()]
        );
        assert!(p.search("nomatch").is_empty());
    }

    #[test]
    fn provider_exposes_snapshot_lists() {
        let p = provider(&["a", "b"], &["work", "todo"]);
        assert_eq!(p.all_note_ids(), vec!["a".to_string(), "b".to_string()]);
        assert_eq!(
            p.all_tag_names(),
            vec!["work".to_string(), "todo".to_string()]
        );
    }
}
