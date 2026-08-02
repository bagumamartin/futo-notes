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
//!      [`Utf16Offsets`];
//!   3. publishing rule DATA — the constants, and the fast-path guard patterns
//!      JavaScript is allowed to act on without calling in at all.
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

/// The `FilenameIssueKind` order the TypeScript union is indexed by. Published
/// as `filenameIssueKinds`, so the names are spelled once (in Rust) and an
/// issue crosses the boundary as an integer.
const ALL_ISSUE_KINDS: [model::FilenameIssueKind; 8] = [
    model::FilenameIssueKind::ForbiddenChars,
    model::FilenameIssueKind::LeadingDots,
    model::FilenameIssueKind::TrailingDots,
    model::FilenameIssueKind::TooLong,
    model::FilenameIssueKind::Empty,
    model::FilenameIssueKind::ReservedName,
    model::FilenameIssueKind::CaseCollision,
    model::FilenameIssueKind::DepthExceeded,
];

fn issue_kind_index(kind: &model::FilenameIssueKind) -> i32 {
    ALL_ISSUE_KINDS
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

// ── Constants ───────────────────────────────────────────────────────────────

/// Every rule constant the TypeScript surface re-exports, as JSON.
///
/// Read ONCE at build time by `scripts/emit-wasm-artifacts.mjs`, which freezes
/// the result into `generated/constants.ts`. Because it is not a runtime path,
/// writing the JSON by hand costs nothing and keeps `serde` +
/// `serde-wasm-bindgen` — and the ~15 KB of externref shims they need — out of
/// the module entirely. The field names live here, in Rust, exactly as they
/// did when this was a `#[derive(Serialize)]` struct.
#[wasm_bindgen(js_name = ruleConstantsJson)]
pub fn rule_constants_json() -> i32 {
    arena::put_text(&build_rule_constants_json())
}

fn build_rule_constants_json() -> String {
    let mut out = String::with_capacity(2048);
    out.push('{');
    json_str(&mut out, "fallbackTitle", model::FALLBACK_TITLE);
    json_num(&mut out, "maxTitleLength", model::MAX_TITLE_LENGTH);
    json_num(&mut out, "maxFolderDepth", model::MAX_FOLDER_DEPTH);
    json_num(&mut out, "maxTagLength", model::MAX_TAG_LENGTH);
    json_num(&mut out, "previewMaxChars", model::PREVIEW_MAX_CHARS);
    json_str(
        &mut out,
        "forbiddenTitleCharsVisible",
        model::FORBIDDEN_TITLE_CHARS_VISIBLE,
    );
    json_str(
        &mut out,
        "forbiddenTitleCharsDisplay",
        model::FORBIDDEN_TITLE_CHARS_DISPLAY,
    );
    json_str(
        &mut out,
        "forbiddenTitleCharsPattern",
        model::FORBIDDEN_TITLE_CHARS_PATTERN,
    );
    json_str(
        &mut out,
        "forbiddenTitleCharsFlags",
        model::FORBIDDEN_TITLE_CHARS_FLAGS,
    );
    json_str(
        &mut out,
        "identitySafeTitlePattern",
        model::IDENTITY_SAFE_TITLE_PATTERN,
    );
    json_str(
        &mut out,
        "identitySafeTitleFlags",
        model::IDENTITY_SAFE_TITLE_FLAGS,
    );
    json_str(&mut out, "tagRegexPattern", model::TAG_REGEX_PATTERN);
    json_str(
        &mut out,
        "tagStart",
        model::TAG_START.encode_utf8(&mut [0u8; 4]),
    );
    json_str(&mut out, "tagRegexFlags", model::TAG_REGEX_FLAGS);
    json_str(
        &mut out,
        "wikilinkRegexPattern",
        model::WIKILINK_REGEX_PATTERN,
    );
    json_str(&mut out, "wikilinkRegexFlags", model::WIKILINK_REGEX_FLAGS);
    json_list(&mut out, "imageExtensions", &model::IMAGE_EXTENSIONS);
    // The issue-kind order an integer on the wire indexes into.
    let all_kinds: Vec<&str> = ALL_ISSUE_KINDS.iter().map(|k| k.as_str()).collect();
    json_list(&mut out, "filenameIssueKinds", &all_kinds);
    // The title-issue catalog: parallel kind/message arrays, so `validateTitle`
    // can answer with indices alone.
    let catalog: Vec<model::FilenameIssue> = model::TITLE_ISSUE_KINDS
        .iter()
        .map(|kind| model::title_issue(kind.clone()))
        .collect();
    let kinds: Vec<&str> = catalog.iter().map(|issue| issue.kind.as_str()).collect();
    let messages: Vec<&str> = catalog.iter().map(|issue| issue.message.as_str()).collect();
    json_list(&mut out, "titleIssueKinds", &kinds);
    json_list(&mut out, "titleIssueMessages", &messages);
    out.pop(); // the trailing comma every helper leaves
    out.push('}');
    out
}

fn json_key(out: &mut String, key: &str) {
    out.push('"');
    out.push_str(key);
    out.push_str("\":");
}

fn json_num(out: &mut String, key: &str, value: usize) {
    json_key(out, key);
    out.push_str(&value.to_string());
    out.push(',');
}

fn json_str(out: &mut String, key: &str, value: &str) {
    json_key(out, key);
    json_quoted(out, value);
    out.push(',');
}

fn json_list(out: &mut String, key: &str, values: &[&str]) {
    json_key(out, key);
    out.push('[');
    for value in values {
        json_quoted(out, value);
        out.push(',');
    }
    if !values.is_empty() {
        out.pop();
    }
    out.push_str("],");
}

/// JSON string escaping per RFC 8259 §7. The rule constants are regex sources
/// full of `\` and `"`, so this is load-bearing, not decorative.
fn json_quoted(out: &mut String, value: &str) {
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                out.push_str("\\u");
                for shift in [12, 8, 4, 0] {
                    let nibble = ((c as u32) >> shift) & 0xF;
                    out.push(char::from_digit(nibble, 16).unwrap_or('0'));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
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
/// the catalog in `ruleConstantsJson`.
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

#[wasm_bindgen(js_name = isValidTitle)]
pub fn is_valid_title(len: u32) -> i32 {
    model::is_valid_title(arena::input(len)) as i32
}

/// The Rust statement of the editor's identity fast-path guard. Not on any hot
/// path — it is here so `guards.test.ts` can hold the published JavaScript
/// pattern to the predicate the Rust soundness tests prove things about.
#[wasm_bindgen(js_name = identitySafeTitle)]
pub fn identity_safe_title(len: u32) -> i32 {
    model::identity_safe_title(arena::input(len)) as i32
}

#[wasm_bindgen(js_name = isWindowsReservedName)]
pub fn is_windows_reserved_name(len: u32) -> i32 {
    model::is_windows_reserved_name(arena::input(len)) as i32
}

#[wasm_bindgen(js_name = validateFolderName)]
pub fn validate_folder_name(len: u32) -> i32 {
    put_issues(&model::validate_folder_name(arena::input(len)))
}

#[wasm_bindgen(js_name = isValidFolderName)]
pub fn is_valid_folder_name(len: u32) -> i32 {
    model::is_valid_folder_name(arena::input(len)) as i32
}

#[wasm_bindgen(js_name = hasCaseInsensitiveSiblingCollision)]
pub fn has_case_insensitive_sibling_collision(len: u32, count: u32) -> i32 {
    let list = arena::input_list(len, count);
    let Some((name, siblings)) = list.split_first() else {
        return 0;
    };
    model::has_case_insensitive_sibling_collision(name, siblings) as i32
}

#[wasm_bindgen(js_name = validateFolderPath)]
pub fn validate_folder_path(len: u32) -> i32 {
    put_issues(&model::validate_folder_path(arena::input(len)))
}

#[wasm_bindgen(js_name = isValidFolderPath)]
pub fn is_valid_folder_path(len: u32) -> i32 {
    model::is_valid_folder_path(arena::input(len)) as i32
}

#[wasm_bindgen(js_name = pathDepth)]
pub fn path_depth(len: u32) -> i32 {
    model::path_depth(arena::input(len)) as i32
}

// ── Tag rules ───────────────────────────────────────────────────────────────

#[wasm_bindgen(js_name = isValidTagName)]
pub fn is_valid_tag_name(len: u32) -> i32 {
    model::is_valid_tag_name(arena::input(len)) as i32
}

#[wasm_bindgen(js_name = normalizeTagName)]
pub fn normalize_tag_name(len: u32) -> i32 {
    arena::put_text(&model::normalize_tag_name(arena::input(len)))
}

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

// ── Preview + image rules ───────────────────────────────────────────────────

#[wasm_bindgen(js_name = makePreview)]
pub fn make_preview(len: u32) -> i32 {
    arena::put_text(&model::make_preview(arena::input(len)))
}

#[wasm_bindgen(js_name = isImageFilename)]
pub fn is_image_filename(len: u32) -> i32 {
    model::is_image_filename(arena::input(len)) as i32
}

// ── Wikilink rules ──────────────────────────────────────────────────────────

#[wasm_bindgen(js_name = noteIdLeaf)]
pub fn note_id_leaf(len: u32) -> i32 {
    arena::put_text(model::note_id_leaf(arena::input(len)))
}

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
// Only the offset mapping, the kind tables, and the JSON writer are testable
// on the host (everything else either forwards in one line to a crate with its
// own tests, or needs the arena, which only JavaScript writes); the boundary
// itself is covered end-to-end by the TypeScript conformance suite.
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
        for kind in &ALL_ISSUE_KINDS {
            assert!(issue_kind_index(kind) >= 0, "{kind:?}");
        }
        for kind in &model::TITLE_ISSUE_KINDS {
            assert!(title_issue_index(kind) >= 0, "{kind:?}");
            assert!(ALL_ISSUE_KINDS.contains(kind), "{kind:?}");
        }
    }

    /// The constants blob is hand-written JSON over regex sources full of
    /// backslashes and quotes, so prove the escaping survives a round trip.
    #[test]
    fn rule_constants_json_escapes_regex_sources() {
        let mut out = String::new();
        json_quoted(&mut out, "a\"b\\c\nd\te\u{1}f");
        assert_eq!(out, r#""a\"b\\c\nd\te\u0001f""#);

        let json = build_rule_constants_json();
        assert!(json.starts_with('{') && json.ends_with('}'));
        // The two values most likely to break a naive writer.
        assert!(json.contains(r#""forbiddenTitleCharsVisible":"<>:\"/\\|?*""#));
        assert!(json.contains(r#""identitySafeTitleFlags":"i""#));
        // No trailing comma before either closer.
        assert!(!json.contains(",}"));
        assert!(!json.contains(",]"));
    }
}
