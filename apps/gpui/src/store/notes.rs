//! `NotesStore` — the in-memory vault index (the GPUI port of the Svelte
//! `notesCache`). Single source of truth for the sidebar, For-You feed, and
//! (later) search/tabs. Sorted most-recently-modified first, id ascending —
//! matching the Rust scan order (docs/spec/list.md). Desktop resorts LIVE on
//! change; opening a note never counts as modifying.

use futo_notes_model::NoteMetadata;
use gpui::{Context, EventEmitter};
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesEvent {
    /// Initial scan (or a full rescan) landed.
    Loaded,
    /// Incremental change (add/update/remove/rename) applied.
    Changed,
}

#[derive(Default)]
pub struct NotesStore {
    notes: Vec<NoteMetadata>,
    folders: Vec<String>,
    loaded: bool,
}

impl EventEmitter<NotesEvent> for NotesStore {}

fn sort_key(n: &NoteMetadata) -> (i64, String) {
    (-n.modified_ms, n.id.clone())
}

impl NotesStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// True once the first scan has landed (distinguishes "empty vault"
    /// from "still loading" in empty states).
    pub fn loaded(&self) -> bool {
        self.loaded
    }

    pub fn set_all(
        &mut self,
        mut notes: Vec<NoteMetadata>,
        folders: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        notes.sort_by_key(sort_key);
        self.notes = notes;
        self.folders = folders;
        self.folders.sort();
        self.loaded = true;
        cx.emit(NotesEvent::Loaded);
        cx.notify();
    }

    /// All notes, most-recently-modified first.
    pub fn notes(&self) -> &[NoteMetadata] {
        &self.notes
    }

    /// All folder paths (relative, sorted).
    pub fn folders(&self) -> &[String] {
        &self.folders
    }

    pub fn get(&self, id: &str) -> Option<&NoteMetadata> {
        self.notes.iter().find(|n| n.id == id)
    }

    pub fn recent(&self, count: usize) -> &[NoteMetadata] {
        &self.notes[..count.min(self.notes.len())]
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    /// Upsert one note's metadata (watcher/save paths — M4 wires callers).
    pub fn upsert(&mut self, meta: NoteMetadata, cx: &mut Context<Self>) {
        if let Some(existing) = self.notes.iter_mut().find(|n| n.id == meta.id) {
            *existing = meta;
        } else {
            self.notes.push(meta);
        }
        self.notes.sort_by_key(sort_key);
        cx.emit(NotesEvent::Changed);
        cx.notify();
    }

    pub fn remove(&mut self, id: &str, cx: &mut Context<Self>) {
        let before = self.notes.len();
        self.notes.retain(|n| n.id != id);
        if self.notes.len() != before {
            cx.emit(NotesEvent::Changed);
            cx.notify();
        }
    }

    /// Apply a note rename/move in one shot: drop the old id, insert the new
    /// metadata, resort — a single `Changed`. Used by the watcher drain
    /// (Rename events) and after a UI-driven rename/move.
    pub fn rename(&mut self, from: &str, meta: NoteMetadata, cx: &mut Context<Self>) {
        self.notes.retain(|n| n.id != from);
        if let Some(existing) = self.notes.iter_mut().find(|n| n.id == meta.id) {
            *existing = meta;
        } else {
            self.notes.push(meta);
        }
        self.notes.sort_by_key(sort_key);
        cx.emit(NotesEvent::Changed);
        cx.notify();
    }

    /// Insert a folder path (+ ancestors) into the derived folder list — the
    /// optimistic update after a folder create (an empty folder has no note to
    /// imply it, so `scan_folders` wouldn't surface it until a rescan).
    pub fn add_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        let mut acc = String::new();
        let mut changed = false;
        for part in path.split('/').filter(|p| !p.is_empty()) {
            if acc.is_empty() {
                acc = part.to_string();
            } else {
                acc.push('/');
                acc.push_str(part);
            }
            if !self.folders.iter().any(|f| f == &acc) {
                self.folders.push(acc.clone());
                changed = true;
            }
        }
        if changed {
            self.folders.sort();
            cx.emit(NotesEvent::Changed);
            cx.notify();
        }
    }

    /// Case-insensitively deduped tag → live note count, lowercased
    /// (docs/spec/list.md sidebar tags tab).
    pub fn tag_counts(&self) -> BTreeMap<String, usize> {
        let mut counts = BTreeMap::new();
        for note in &self.notes {
            let mut seen_in_note = std::collections::HashSet::new();
            for tag in &note.tags {
                let key = tag.to_lowercase();
                if seen_in_note.insert(key.clone()) {
                    *counts.entry(key).or_insert(0) += 1;
                }
            }
        }
        counts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn meta(id: &str, modified_ms: i64) -> NoteMetadata {
        NoteMetadata {
            id: id.into(),
            title: id.trim_end_matches(".md").into(),
            folder: id.rsplit_once('/').map(|(f, _)| f.to_string()).unwrap_or_default(),
            modified_ms,
            preview: String::new(),
            rich_preview: String::new(),
            tags: vec![],
        }
    }

    #[test]
    fn sorts_modified_desc_then_id_asc() {
        let mut store = NotesStore::new();
        let notes = vec![meta("b.md", 10), meta("a.md", 10), meta("c.md", 99)];
        // set_all is only callable with a Context in-app; test the key.
        let mut sorted = notes;
        sorted.sort_by_key(sort_key);
        let ids: Vec<_> = sorted.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["c.md", "a.md", "b.md"]);
        assert!(store.notes().is_empty() && !store.loaded());
    }

    #[test]
    fn tag_counts_dedupe_case_insensitively_per_note() {
        let mut store = NotesStore::default();
        let mut n1 = meta("a.md", 1);
        n1.tags = vec!["Work".into(), "work".into()];
        let mut n2 = meta("b.md", 2);
        n2.tags = vec!["work".into()];
        store.notes = vec![n1, n2];
        let counts = store.tag_counts();
        assert_eq!(counts.get("work"), Some(&2));
        assert_eq!(counts.len(), 1);
    }
}
