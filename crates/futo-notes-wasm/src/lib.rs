//! WebAssembly projection of the canonical note rules.
//!
//! This crate holds NO rules. Every function here forwards to
//! `futo-notes-model` (which in turn reuses `futo-notes-core`) and does only
//! the three things a language boundary has to do:
//!
//!   1. shape conversion — Rust values ↔ the flat encoding described in
//!      [`arena`], which `packages/editor/src/wasm/flat.ts` decodes;
//!   2. **offset conversion** — the rules compute byte offsets because that is
//!      how Rust holds a string, while JavaScript string indices (and hence
//!      CodeMirror document positions) are UTF-16 code units. See
//!      [`Utf16Offsets`].
//!
//! The rule CONSTANTS — including the fast-path guard patterns JavaScript is
//! allowed to act on without calling in at all — are compile-time values, so
//! they never enter the module: `examples/rule_constants.rs` writes them
//! straight to `packages/editor/src/wasm/generated/constants.ts` on the host.
//!
//! It exists so `packages/editor` can stop carrying a hand-maintained second
//! implementation of the per-keystroke rules. Everything is synchronous once
//! the module is instantiated, which AGENTS.md M5 requires: per-keystroke work
//! must not go async.
//!
//! NOTHING HERE RETURNS A `JsValue`. Results that are pure numbers (offsets,
//! counts, issue kinds, a resolution index) never become strings at all, and
//! results that are genuinely text move as one UTF-8 block JavaScript decodes
//! in a single `TextDecoder` call. That is worth roughly 8× on the 10 KB-note
//! tag scan, and dropping `serde-wasm-bindgen` with it is most of why the
//! module fits in a few tens of kilobytes.

mod arena;

use futo_notes_model as model;
use wasm_bindgen::prelude::*;

// ── Boundary helpers ────────────────────────────────────────────────────────

/// Maps byte offsets in a `&str` to UTF-16 code-unit offsets.
///
/// Every scanner in the model produces matches in document order, so offsets
/// arrive non-decreasing and one forward walk of the string serves them all.
/// Pure-ASCII input — the overwhelmingly common case — skips the walk
/// entirely, since there the two offsets are equal by definition.
struct Utf16Offsets<'a> {
    /// The not-yet-walked tail. Empty when `ascii` is true.
    rest: &'a str,
    /// Byte offset of the start of `rest`.
    byte: usize,
    /// UTF-16 offset of the start of `rest`.
    utf16: usize,
    ascii: bool,
}

impl<'a> Utf16Offsets<'a> {
    fn new(source: &'a str) -> Self {
        let ascii = source.is_ascii();
        Self {
            rest: if ascii { "" } else { source },
            byte: 0,
            utf16: 0,
            ascii,
        }
    }

    /// UTF-16 offset equivalent to `byte_offset`. Must be called with
    /// non-decreasing `byte_offset`s that land on char boundaries.
    fn at(&mut self, byte_offset: usize) -> i32 {
        if self.ascii {
            return byte_offset as i32;
        }
        debug_assert!(
            byte_offset >= self.byte,
            "offsets must arrive in document order"
        );
        let advance = byte_offset.saturating_sub(self.byte).min(self.rest.len());
        let (walked, tail) = self.rest.split_at(advance);
        self.utf16 += walked.chars().map(char::len_utf16).sum::<usize>();
        self.byte += walked.len();
        self.rest = tail;
        self.utf16 as i32
    }
}

/// Index of `kind` in `model::FILENAME_ISSUE_KINDS` — the wire form of a
/// folder issue, and the order `filenameIssueKinds` publishes to JavaScript.
fn issue_kind_index(kind: &model::FilenameIssueKind) -> i32 {
    model::FILENAME_ISSUE_KINDS
        .iter()
        .position(|candidate| candidate == kind)
        .map_or(-1, |index| index as i32)
}

/// Index of `kind` in `model::TITLE_ISSUE_KINDS` — the wire form of a title
/// issue. JavaScript rebuilds `{ kind, message }` from the catalog the module
/// publishes at init, so the English messages never cross per call.
fn title_issue_index(kind: &model::FilenameIssueKind) -> i32 {
    model::TITLE_ISSUE_KINDS
        .iter()
        .position(|candidate| candidate == kind)
        .map_or(-1, |index| index as i32)
}

/// The folder validators carry context-dependent messages (the offending name,
/// the depth limit), so unlike `validateTitle` they cannot be rebuilt from a
/// catalog: each issue crosses as its kind plus its own message. Messages go
/// out concatenated with a byte length each, because a folder name — and
/// therefore a message quoting one — can contain any character.
fn put_issues(issues: &[model::FilenameIssue]) -> i32 {
    arena::put_text_concat(issues.iter().map(|issue| issue.message.as_str()));
    arena::put_i32(issues.len() * 2, |out| {
        for issue in issues {
            out.push(issue_kind_index(&issue.kind));
            out.push(issue.message.len() as i32);
        }
    });
    issues.len() as i32
}

// ── Arena plumbing ──────────────────────────────────────────────────────────

/// Address of the arena header. Fixed; JavaScript reads it once at init.
#[wasm_bindgen(js_name = arenaHeader)]
pub fn arena_header() -> u32 {
    arena::header_ptr()
}

/// Grow the input buffers to hold `bytes` of UTF-8 and `strings` entries in
/// the split table, and republish their pointers in the header.
#[wasm_bindgen(js_name = arenaReserve)]
pub fn arena_reserve(bytes: u32, strings: u32) {
    arena::reserve(bytes, strings);
}

// ── One-line rule wrappers ──────────────────────────────────────────────────
//
// Two thirds of this surface is a rule that takes the input string and answers
// with a number or with text, so those are spelled as tables rather than as
// thirty near-identical four-line functions. Anything that converts offsets,
// splits an argument list, or shapes a result by hand is written out below.

/// Rules whose answer is a plain number: a boolean as 0/1, or a count.
macro_rules! number_rules {
    ($($(#[$doc:meta])* $js:literal $name:ident = $rule:path;)*) => { $(
        $(#[$doc])*
        #[wasm_bindgen(js_name = $js)]
        pub fn $name(len: u32) -> i32 {
            $rule(arena::input(len)) as i32
        }
    )* };
}

/// Rules whose answer is text, published in the arena's text buffer.
macro_rules! text_rules {
    ($($js:literal $name:ident = $rule:path;)*) => { $(
        #[wasm_bindgen(js_name = $js)]
        pub fn $name(len: u32) -> i32 {
            arena::put_text(&$rule(arena::input(len)))
        }
    )* };
}

/// Rules that answer with a list of [`model::FilenameIssue`]s.
macro_rules! issue_rules {
    ($($(#[$doc:meta])* $js:literal $name:ident = $rule:path;)*) => { $(
        $(#[$doc])*
        #[wasm_bindgen(js_name = $js)]
        pub fn $name(len: u32) -> i32 {
            put_issues(&$rule(arena::input(len)))
        }
    )* };
}

number_rules! {
    "isValidTitle" is_valid_title = model::is_valid_title;
    /// The Rust statement of the editor's identity fast-path guard. Not on any
    /// hot path — it is here so `guards.test.ts` can hold the published
    /// JavaScript pattern to the predicate the Rust soundness tests prove
    /// things about.
    "identitySafeTitle" identity_safe_title = model::identity_safe_title;
    "isWindowsReservedName" is_windows_reserved_name = model::is_windows_reserved_name;
    "isValidFolderName" is_valid_folder_name = model::is_valid_folder_name;
    "isValidFolderPath" is_valid_folder_path = model::is_valid_folder_path;
    "pathDepth" path_depth = model::path_depth;
    "isValidTagName" is_valid_tag_name = model::is_valid_tag_name;
    "isImageFilename" is_image_filename = model::is_image_filename;
}

text_rules! {
    "normalizeTagName" normalize_tag_name = model::normalize_tag_name;
    "makePreview" make_preview = model::make_preview;
    "noteIdLeaf" note_id_leaf = model::note_id_leaf;
}

issue_rules! {
    /// Validate a single folder name. Layered on the title rules, plus the
    /// Windows-reserved-name rejection they do not do.
    "validateFolderName" validate_folder_name = model::validate_folder_name;
    /// Validate a relative folder path, component by component, plus depth.
    "validateFolderPath" validate_folder_path = model::validate_folder_path;
}

// ── Filename / title rules ──────────────────────────────────────────────────

/// `sanitizeTitle`. Returns -1 when the rule leaves the title ALONE, so the
/// caller hands back the JavaScript string it already holds instead of
/// decoding an identical copy out of linear memory; otherwise the byte length
/// of the rewritten title in the arena's text buffer.
#[wasm_bindgen(js_name = sanitizeTitle)]
pub fn sanitize_title(len: u32) -> i32 {
    let title = arena::input(len);
    // The identity case is the common one and `sanitize_title` would allocate
    // twice to discover it, so ask the allocation-free predicate first
    // (`sanitize_identity_titles_survive_the_rule` proves the implication).
    if model::sanitize_title_is_identity(title) {
        return -1;
    }
    let sanitized = model::sanitize_title(title);
    if sanitized == title {
        return -1;
    }
    arena::put_text(&sanitized)
}

/// `validateTitle`. Writes one index into `TITLE_ISSUE_KINDS` per issue and
/// returns how many; JavaScript rebuilds the `{ kind, message }` objects from
/// the catalog in `generated/constants.ts`.
#[wasm_bindgen(js_name = validateTitle)]
pub fn validate_title(len: u32) -> i32 {
    let issues = model::validate_title(arena::input(len));
    arena::put_i32(issues.len(), |out| {
        for issue in &issues {
            out.push(title_issue_index(&issue.kind));
        }
    });
    issues.len() as i32
}

#[wasm_bindgen(js_name = hasCaseInsensitiveSiblingCollision)]
pub fn has_case_insensitive_sibling_collision(len: u32, count: u32) -> i32 {
    let list = arena::input_list(len, count);
    let Some((name, siblings)) = list.split_first() else {
        return 0;
    };
    model::has_case_insensitive_sibling_collision(name, siblings) as i32
}

// ── Tag rules ───────────────────────────────────────────────────────────────

/// `scanTags`. Writes `[start, end]` per match in UTF-16 code units and
/// returns the match count. The NAME never crosses: it is exactly the text
/// between `start + 1` and `end`, so JavaScript slices it out of the document
/// it already holds — `tag_names_are_the_slice_between_their_offsets` in
/// `futo-notes-model` pins that.
#[wasm_bindgen(js_name = scanTags)]
pub fn scan_tags(len: u32) -> i32 {
    let content = arena::input(len);
    let spans = model::scan_tag_spans(content);
    let mut offsets = Utf16Offsets::new(content);
    arena::put_i32(spans.len() * 2, |out| {
        for &(start, end) in &spans {
            out.push(offsets.at(start));
            out.push(offsets.at(end));
        }
    });
    spans.len() as i32
}

#[wasm_bindgen(js_name = tagRegexMatches)]
pub fn tag_regex_matches(len: u32) -> i32 {
    arena::put_text_parts(&model::tag_regex_matches(arena::input(len)))
}

/// `extractTags`, as one newline-joined block: a canonical tag is `#` plus
/// `[a-z0-9_-]`, so a newline can never appear inside one
/// (`extracted_tags_never_contain_a_newline` in `futo-notes-model`).
#[wasm_bindgen(js_name = extractTags)]
pub fn extract_tags(len: u32) -> i32 {
    arena::put_text(&model::extract_tags(arena::input(len)).join("\n"))
}

/// `extractHeaderTagBlock`. The tags go out as one newline-joined block (same
/// invariant as `extractTags`), the end offset as the single integer.
#[wasm_bindgen(js_name = extractHeaderTagBlock)]
pub fn extract_header_tag_block(len: u32) -> i32 {
    let content = arena::input(len);
    let block = model::extract_header_tag_block(content);
    let end = Utf16Offsets::new(content).at(block.end_offset);
    arena::put_i32(1, |out| out.push(end));
    arena::put_text(&block.tags.join("\n"))
}

// ── Wikilink rules ──────────────────────────────────────────────────────────

#[wasm_bindgen(js_name = shortestUniqueSuffix)]
pub fn shortest_unique_suffix(len: u32, count: u32) -> i32 {
    let list = arena::input_list(len, count);
    let Some((target, all_ids)) = list.split_first() else {
        return arena::put_text("");
    };
    arena::put_text(&model::shortest_unique_suffix(target, all_ids))
}

/// `resolveWikilink` as a POSITION in the id list (-1 for "unresolved"), so a
/// resolution costs one integer instead of a string copy. The rule always
/// resolves to one of the ids it was handed — `resolve_by_index_matches_by_value`
/// in `futo-notes-model` pins that — so JavaScript reads the answer out of the
/// array it already holds.
#[wasm_bindgen(js_name = resolveWikilink)]
pub fn resolve_wikilink(len: u32, count: u32) -> i32 {
    let list = arena::input_list(len, count);
    let Some((target, all_ids)) = list.split_first() else {
        return -1;
    };
    model::resolve_wikilink_index(target, all_ids).map_or(-1, |index| index as i32)
}

/// `findWikilinks`. Writes `[start, end]` per occurrence in UTF-16 code units
/// and returns the count; the target is exactly the text between `start + 2`
/// and `end - 2` (`wikilink_targets_are_the_slice_between_their_offsets`), so
/// JavaScript slices it out of the string it already holds.
#[wasm_bindgen(js_name = findWikilinks)]
pub fn find_wikilinks(len: u32) -> i32 {
    let text = arena::input(len);
    let occurrences = model::find_wikilinks(text);
    let mut offsets = Utf16Offsets::new(text);
    arena::put_i32(occurrences.len() * 2, |out| {
        for occurrence in &occurrences {
            out.push(offsets.at(occurrence.start));
            out.push(offsets.at(occurrence.end));
        }
    });
    occurrences.len() as i32
}

/// `rewriteWikilinks`. The rewritten text goes out as the text block; the
/// return value is the rewrite count.
#[wasm_bindgen(js_name = rewriteWikilinks)]
pub fn rewrite_wikilinks(len: u32, count: u32) -> i32 {
    let list = arena::input_list(len, count);
    let [text, old_id, new_id] = list[..3] else {
        return 0;
    };
    let (rewritten, rewrites) = model::rewrite_wikilinks(text, old_id, new_id, &list[3..]);
    arena::put_text(&rewritten);
    rewrites as i32
}

// ── Tests ───────────────────────────────────────────────────────────────────
//
// Only the offset mapping and the kind tables are testable on the host
// (everything else either forwards in one line to a crate with its own tests,
// or needs the arena, which only JavaScript writes); the boundary itself is
// covered end-to-end by the TypeScript conformance suite.
#[cfg(test)]
mod tests {
    use super::*;

    fn map(source: &str, byte_offsets: &[usize]) -> Vec<i32> {
        let mut offsets = Utf16Offsets::new(source);
        byte_offsets.iter().map(|&b| offsets.at(b)).collect()
    }

    #[test]
    fn ascii_offsets_pass_through() {
        assert_eq!(map("hello #tag", &[0, 6, 10]), vec![0, 6, 10]);
    }

    #[test]
    fn bmp_and_astral_chars_shift_offsets() {
        // "é" is 2 UTF-8 bytes / 1 UTF-16 unit; "🎉" is 4 bytes / 2 units.
        let source = "é🎉 #tag";
        assert_eq!(source.len(), 11);
        assert_eq!(map(source, &[0, 2, 6, 7, 11]), vec![0, 1, 3, 4, 8]);
        // Independently confirmed against how JS would index the same string.
        assert_eq!(source.encode_utf16().count(), 8);
    }

    #[test]
    fn scan_offsets_land_on_the_hash_in_a_unicode_document() {
        let content = "🎉 note body #alpha and 🎊 #beta";
        let mut offsets = Utf16Offsets::new(content);
        let utf16: Vec<u16> = content.encode_utf16().collect();
        for m in model::scan_tags(content) {
            let start = offsets.at(m.start) as usize;
            let end = offsets.at(m.end) as usize;
            assert_eq!(utf16[start], u16::from(b'#'));
            assert_eq!(String::from_utf16_lossy(&utf16[start + 1..end]), m.name);
        }
    }

    #[test]
    fn offsets_past_the_end_clamp_to_the_length() {
        let source = "é";
        assert_eq!(map(source, &[99]), vec![1]);
    }

    /// An issue crosses the boundary as an index, so every kind the rules can
    /// produce needs one, and the title catalog must sit inside the full order.
    #[test]
    fn issue_kind_indices_are_total() {
        for kind in &model::FILENAME_ISSUE_KINDS {
            assert!(issue_kind_index(kind) >= 0, "{kind:?}");
        }
        for kind in &model::TITLE_ISSUE_KINDS {
            assert!(title_issue_index(kind) >= 0, "{kind:?}");
            assert!(model::FILENAME_ISSUE_KINDS.contains(kind), "{kind:?}");
        }
    }
}
