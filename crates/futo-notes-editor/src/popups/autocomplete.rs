//! Wikilink autocomplete (port of `src/lib/wikilinkAutocomplete.ts`).
//!
//! Trigger: typing `[[` (the second `[` right after a `[`). The query is
//! ALWAYS re-derived from the buffer — `matchBefore(/\[\[[^\]]*$/)` on the
//! cursor's line — so ordinary typing/deleting keys fall through to the
//! editor and the menu re-filters from whatever now sits between `[[` and
//! the caret. Rows are labeled with the shortest unique path suffix
//! (`futo_notes_model::shortest_unique_suffix`) with the full path as the
//! detail; committing inserts the FULL PATH plus `]]` so the on-disk link is
//! unambiguous.

use crate::buffer::Buffer;
use crate::editor::NotesProvider;

/// `matchBefore(/\[\[[^\]]*$/)`: the LEFTMOST `[[` on the line such that no
/// `]` sits between it and the cursor. Returns `(offset_of_open_in_line,
/// query)`.
pub fn wikilink_trigger(line_text: &str, cursor_in_line: usize) -> Option<(usize, &str)> {
    let before = &line_text[..cursor_in_line.min(line_text.len())];
    let mut search_from = 0;
    while let Some(rel) = before[search_from..].find("[[") {
        let open = search_from + rel;
        let query = &before[open + 2..];
        if !query.contains(']') {
            return Some((open, query));
        }
        search_from = open + 1;
    }
    None
}

/// One dropdown row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutocompleteOption {
    /// The note id committed into the document (full path).
    pub id: String,
    /// What the row shows: the shortest unique suffix of the id.
    pub display: String,
    /// The full path, shown next to the label when it differs from
    /// `display` (resolves suffix collisions visually).
    pub detail: Option<String>,
}

const MAX_OPTIONS: usize = 20;

fn build_option(id: &str, all_ids: &[String]) -> AutocompleteOption {
    let display = futo_notes_model::shortest_unique_suffix(id, all_ids);
    AutocompleteOption {
        id: id.to_string(),
        detail: (display != id).then(|| id.to_string()),
        display,
    }
}

/// Build the dropdown rows for `query`. Non-empty query: ranked results from
/// `NotesProvider::search`, falling back to a case-insensitive substring
/// filter over all ids (the TS MiniSearch fallback). Empty query: the
/// provider's `search("")` ordering (the shell returns recents there),
/// falling back to all ids.
pub fn build_options(query: &str, notes: &dyn NotesProvider) -> Vec<AutocompleteOption> {
    let all_ids = notes.all_note_ids();
    let ids: Vec<String> = if !query.trim().is_empty() {
        let hits = notes.search(query);
        if !hits.is_empty() {
            hits.into_iter().take(MAX_OPTIONS).collect()
        } else {
            let lower = query.to_lowercase();
            all_ids
                .iter()
                .filter(|id| id.to_lowercase().contains(&lower))
                .take(MAX_OPTIONS)
                .cloned()
                .collect()
        }
    } else {
        let hits = notes.search("");
        if !hits.is_empty() {
            hits.into_iter().take(MAX_OPTIONS).collect()
        } else {
            all_ids.iter().take(MAX_OPTIONS).cloned().collect()
        }
    };
    ids.iter().map(|id| build_option(id, &all_ids)).collect()
}

/// The commit edit: replace `[[`+query (from just after `[[` through the
/// cursor) with the full path plus `]]`. Returns `(range_start, range_end,
/// insert)` as doc offsets.
pub fn commit_edit(
    buffer: &Buffer,
    line: usize,
    open_in_line: usize,
    cursor: usize,
    full_path: &str,
) -> (usize, usize, String) {
    let start = buffer.line_start_byte(line) + open_in_line + 2;
    (start, cursor, format!("{full_path}]]"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    struct FakeNotes {
        ids: Vec<String>,
        search_results: Vec<String>,
        searched: Mutex<Vec<String>>,
    }

    impl FakeNotes {
        fn new(ids: &[&str], search_results: &[&str]) -> Self {
            FakeNotes {
                ids: ids.iter().map(|s| s.to_string()).collect(),
                search_results: search_results.iter().map(|s| s.to_string()).collect(),
                searched: Mutex::new(Vec::new()),
            }
        }
    }

    impl NotesProvider for FakeNotes {
        fn all_note_ids(&self) -> Vec<String> {
            self.ids.clone()
        }
        fn search(&self, query: &str) -> Vec<String> {
            self.searched.lock().unwrap().push(query.to_string());
            self.search_results.clone()
        }
    }

    // ── trigger (matchBefore semantics) ──

    #[test]
    fn triggers_right_after_double_bracket() {
        assert_eq!(wikilink_trigger("[[", 2), Some((0, "")));
    }

    #[test]
    fn query_is_text_after_double_bracket() {
        assert_eq!(wikilink_trigger("see [[road", 10), Some((4, "road")));
    }

    #[test]
    fn no_trigger_without_double_bracket() {
        assert_eq!(wikilink_trigger("see [road", 9), None);
        assert_eq!(wikilink_trigger("plain", 5), None);
    }

    #[test]
    fn closing_bracket_between_open_and_cursor_cancels() {
        assert_eq!(wikilink_trigger("[[done]] and", 12), None);
    }

    #[test]
    fn leftmost_open_wins_when_nested_brackets() {
        // /\[\[[^\]]*$/ matches from the FIRST `[[` — `[` is not `]`.
        assert_eq!(wikilink_trigger("a[[b[[c", 7), Some((1, "b[[c")));
    }

    #[test]
    fn later_open_after_a_closed_link_still_triggers() {
        assert_eq!(wikilink_trigger("[[done]] then [[ne", 18), Some((14, "ne")));
    }

    // ── options ──

    #[test]
    fn ranked_search_results_win_for_nonempty_query() {
        let notes = FakeNotes::new(&["A/Roadmap", "B/Other"], &["A/Roadmap"]);
        let opts = build_options("road", &notes);
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].id, "A/Roadmap");
        assert_eq!(opts[0].display, "Roadmap"); // shortest unique suffix
        assert_eq!(opts[0].detail.as_deref(), Some("A/Roadmap"));
    }

    #[test]
    fn substring_fallback_when_search_is_empty() {
        let notes = FakeNotes::new(&["Projects/Roadmap", "Notes/Trip"], &[]);
        let opts = build_options("ROAD", &notes);
        assert_eq!(opts.len(), 1);
        assert_eq!(opts[0].id, "Projects/Roadmap");
    }

    #[test]
    fn empty_query_lists_all_ids_when_provider_has_no_recents() {
        let notes = FakeNotes::new(&["a", "b", "c"], &[]);
        let opts = build_options("", &notes);
        assert_eq!(opts.len(), 3);
    }

    #[test]
    fn display_equals_id_has_no_detail() {
        let notes = FakeNotes::new(&["solo"], &[]);
        let opts = build_options("", &notes);
        assert_eq!(opts[0].display, "solo");
        assert_eq!(opts[0].detail, None);
    }

    #[test]
    fn colliding_suffixes_keep_full_path_display() {
        let notes = FakeNotes::new(&["A/Roadmap", "B/Roadmap"], &[]);
        let opts = build_options("", &notes);
        assert_eq!(opts[0].display, "A/Roadmap");
        assert_eq!(opts[0].detail, None);
        assert_eq!(opts[1].display, "B/Roadmap");
    }

    // ── commit ──

    #[test]
    fn commit_inserts_full_path_and_closing_brackets() {
        let buf = Buffer::new("see [[road");
        let (start, end, insert) = commit_edit(&buf, 0, 4, 10, "Projects/Roadmap");
        assert_eq!((start, end), (6, 10)); // replaces just the query
        assert_eq!(insert, "Projects/Roadmap]]");
        let mut buf = buf;
        buf.apply(&crate::buffer::ChangeSet::single(
            start..end,
            buf.slice(start..end),
            insert,
        ));
        assert_eq!(buf.text(), "see [[Projects/Roadmap]]");
    }
}
