//! `SearchController` — the foreground gpui entity coordinating on-device
//! keyword search (docs/spec/search.md). It owns the [`SearchService`] handle
//! (the BM25 engine wrapper), tracks whether the Tantivy index is ready, and
//! runs debounced/generation-counted queries whose results are mapped onto the
//! live [`NotesStore`] metadata for the search popup to render.
//!
//! Query semantics (search.md, matching `SearchPopup.svelte`):
//!   - Empty query → the 8 most-recent notes (no engine call).
//!   - While the index is warming (`!ready`) → also fall back to the recent
//!     list (MiniSearch was dropped in the GPUI rewrite; there is no interim
//!     substring index), plus the popup shows an "indexing…" hint.
//!   - Otherwise → BM25 hits, debounced ~100 ms; a generation counter drops
//!     stale results when the user keeps typing.
//!
//! The engine `SearchHit` carries only `{note_id, score, source}` — there is no
//! snippet from Tantivy — so the preview snippet is sourced from the note's
//! `preview` field in `NotesStore` (exactly what `SearchPopup.svelte` falls
//! back to when it has no highlighted snippet).

use std::collections::HashMap;
use std::time::Duration;

use futo_notes_model::NoteMetadata;
use futo_notes_search::DEFAULT_TOPK;
use gpui::{prelude::*, Context, Entity, EventEmitter, Timer};

use crate::services::search::{SearchHit, SearchService};
use crate::store::notes::NotesStore;

/// Empty-query / index-warming fallback size (search.md: 8 most-recent notes).
pub const RECENT_COUNT: usize = 8;

/// Debounce window before a non-empty BM25 query dispatches (search.md ~100 ms).
const DEBOUNCE: Duration = Duration::from_millis(100);

/// A single, display-ready search result. `folder` is the note's immediate
/// parent folder name (the popup's folder badge), empty for root notes;
/// `snippet` is the note preview (the engine emits no snippet — see module
/// docs).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub note_id: String,
    /// Filename-leaf title (verbatim; the model's `NoteMetadata.title`).
    pub title: String,
    /// Immediate parent folder name for the badge; empty = root note.
    pub folder: String,
    /// Preview snippet (the note's `preview`; empty when the note has no body).
    pub snippet: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchControllerEvent {
    /// Results or readiness changed — the popup re-renders and resets its
    /// selection (mirrors the Svelte `$effect` that clears `selectedIndex`).
    Updated,
}

pub struct SearchController {
    service: SearchService,
    notes: Entity<NotesStore>,
    ready: bool,
    /// Bumped on every `set_query`; a debounced task proceeds only while its
    /// generation is still current, which both debounces and drops stale
    /// results from a slow query the user has already superseded.
    generation: u64,
    query_text: String,
    results: Vec<SearchResult>,
}

impl EventEmitter<SearchControllerEvent> for SearchController {}

impl SearchController {
    pub fn new(notes: Entity<NotesStore>) -> Self {
        SearchController {
            service: SearchService::new(),
            notes,
            ready: false,
            generation: 0,
            query_text: String::new(),
            results: Vec::new(),
        }
    }

    /// A clone of the engine handle — used by [`crate::services::search::start`]
    /// to install the engine once it has booted on the background executor.
    pub fn service(&self) -> SearchService {
        self.service.clone()
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    pub fn results(&self) -> &[SearchResult] {
        &self.results
    }

    /// Apply a fresh readiness snapshot from the engine status observer. When
    /// the index flips ready, the current query re-runs so a query typed while
    /// the fallback (recent) list was showing now hits BM25.
    pub fn set_ready(&mut self, ready: bool, cx: &mut Context<Self>) {
        if self.ready == ready {
            return;
        }
        self.ready = ready;
        let q = self.query_text.clone();
        self.set_query(q, cx);
    }

    /// Set the query text and (re)compute results. Empty or index-warming
    /// queries resolve immediately to the recent list; otherwise a debounced
    /// BM25 query dispatches on the background executor.
    pub fn set_query(&mut self, text: String, cx: &mut Context<Self>) {
        self.query_text = text;
        self.generation += 1;
        let generation = self.generation;
        let trimmed = self.query_text.trim().to_string();

        // Immediate path: empty query, or the index is still warming → the
        // recent list (search.md fallback). No engine call.
        if trimmed.is_empty() || !self.ready {
            self.results = recent_results(self.notes.read(cx).notes(), RECENT_COUNT);
            cx.emit(SearchControllerEvent::Updated);
            cx.notify();
            return;
        }

        // Debounced BM25 query. The engine query is synchronous but runs on the
        // background executor so it never risks a frame.
        let service = self.service.clone();
        cx.spawn(async move |this, cx| {
            Timer::after(DEBOUNCE).await;
            // Superseded during the debounce window? Skip the query entirely.
            let still_current = this
                .update(cx, |c, _| c.generation == generation)
                .unwrap_or(false);
            if !still_current {
                return;
            }
            let hits = cx
                .background_spawn(async move { service.query(&trimmed, DEFAULT_TOPK) })
                .await;
            this.update(cx, |c, cx| {
                // A newer query landed while this one ran → drop the stale set.
                if c.generation != generation {
                    return;
                }
                c.results = map_hits(&hits, c.notes.read(cx).notes());
                cx.emit(SearchControllerEvent::Updated);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

// ── Pure result-mapping helpers (unit-tested without a window) ──

/// The immediate parent folder name for the popup badge. Mirrors
/// `SearchPopup.svelte`'s `id.split('/').slice(-2, -1)[0]` — the last component
/// of the note's folder path. Empty for root notes.
pub fn folder_badge(folder: &str) -> &str {
    folder.rsplit('/').next().unwrap_or("")
}

fn result_from_meta(meta: &NoteMetadata) -> SearchResult {
    SearchResult {
        note_id: meta.id.clone(),
        title: meta.title.clone(),
        folder: folder_badge(&meta.folder).to_string(),
        snippet: meta.preview.clone(),
    }
}

/// Map BM25 hits (ranking order) onto live note metadata, dropping hits whose
/// note is no longer in the store. Preserves the engine's ranking.
pub fn map_hits(hits: &[SearchHit], notes: &[NoteMetadata]) -> Vec<SearchResult> {
    let index: HashMap<&str, &NoteMetadata> =
        notes.iter().map(|n| (n.id.as_str(), n)).collect();
    hits.iter()
        .filter_map(|h| index.get(h.note_id.as_str()).map(|m| result_from_meta(m)))
        .collect()
}

/// The `count` most-recent notes as results. `notes` is assumed already sorted
/// most-recent-first (the `NotesStore` invariant), so this is a prefix.
pub fn recent_results(notes: &[NoteMetadata], count: usize) -> Vec<SearchResult> {
    notes.iter().take(count).map(result_from_meta).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, preview: &str) -> NoteMetadata {
        let (folder, title) = futo_notes_model::split_id(id);
        NoteMetadata {
            id: id.into(),
            title,
            folder,
            modified_ms: 0,
            preview: preview.into(),
            rich_preview: String::new(),
            tags: vec![],
        }
    }

    fn hit(note_id: &str, score: f32) -> SearchHit {
        SearchHit {
            note_id: note_id.into(),
            score,
            source: "bm25".into(),
        }
    }

    #[test]
    fn folder_badge_is_immediate_parent() {
        assert_eq!(folder_badge(""), "");
        assert_eq!(folder_badge("Projects"), "Projects");
        assert_eq!(folder_badge("Projects/2026"), "2026");
        assert_eq!(folder_badge("a/b/c"), "c");
    }

    #[test]
    fn map_hits_preserves_ranking_and_maps_fields() {
        let notes = vec![
            meta("Bank", "call the bank"),
            meta("Projects/2026/plan", "milk eggs bread"),
        ];
        // Engine ranks the foldered note first.
        let hits = vec![hit("Projects/2026/plan", 3.0), hit("Bank", 1.0)];
        let mapped = map_hits(&hits, &notes);
        assert_eq!(mapped.len(), 2);
        // Ranking order preserved (not store order).
        assert_eq!(mapped[0].note_id, "Projects/2026/plan");
        assert_eq!(mapped[0].title, "plan");
        assert_eq!(mapped[0].folder, "2026");
        assert_eq!(mapped[0].snippet, "milk eggs bread");
        // Root note: no folder badge.
        assert_eq!(mapped[1].note_id, "Bank");
        assert_eq!(mapped[1].title, "Bank");
        assert_eq!(mapped[1].folder, "");
    }

    #[test]
    fn map_hits_drops_missing_notes() {
        let notes = vec![meta("Alive", "here")];
        let hits = vec![hit("Ghost", 5.0), hit("Alive", 1.0)];
        let mapped = map_hits(&hits, &notes);
        assert_eq!(mapped.len(), 1);
        assert_eq!(mapped[0].note_id, "Alive");
    }

    #[test]
    fn recent_results_takes_prefix() {
        // Store order (already most-recent-first).
        let notes = vec![
            meta("newest", ""),
            meta("mid", "m"),
            meta("oldest", "o"),
        ];
        let recent = recent_results(&notes, 2);
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].note_id, "newest");
        assert_eq!(recent[1].note_id, "mid");
        assert_eq!(recent[1].snippet, "m");
    }

    #[test]
    fn recent_results_clamps_to_available() {
        let notes = vec![meta("only", "x")];
        assert_eq!(recent_results(&notes, RECENT_COUNT).len(), 1);
        assert_eq!(recent_results(&[], RECENT_COUNT).len(), 0);
    }
}
