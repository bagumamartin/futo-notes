//! WebAssembly projection of the canonical note rules.
//!
//! This crate holds NO rules. Every function here forwards to
//! `futo-notes-model` (which in turn reuses `futo-notes-core`) and does only
//! the two things a language boundary has to do:
//!
//!   1. shape conversion — `Vec<String>` ↔ `string[]`, structs ↔ plain
//!      objects, `Option<String>` ↔ `string | null`;
//!   2. **offset conversion** — the rules compute byte offsets because that is
//!      how Rust holds a string, while JavaScript string indices (and hence
//!      CodeMirror document positions) are UTF-16 code units. See
//!      [`Utf16Offsets`].
//!
//! It exists so `packages/editor` can stop carrying a hand-maintained second
//! implementation of the per-keystroke rules. Everything is synchronous once
//! the module is instantiated, which AGENTS.md M5 requires: per-keystroke work
//! must not go async.

use futo_notes_model as model;
use serde::Serialize;
use wasm_bindgen::prelude::*;

// ── Boundary helpers ────────────────────────────────────────────────────────

/// Serialize plain rule output to a JavaScript value.
///
/// Rule results are plain data (strings, numbers, bools, and structs of
/// those), so serialization is infallible; a failure here would mean a struct
/// in this file grew a type serde-wasm-bindgen cannot represent, which is a
/// programming error rather than a runtime condition.
fn to_js<T: Serialize + ?Sized>(value: &T) -> JsValue {
    value
        .serialize(&serde_wasm_bindgen::Serializer::new())
        .expect("rule results are plain data and always serialize")
}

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
    fn at(&mut self, byte_offset: usize) -> u32 {
        if self.ascii {
            return byte_offset as u32;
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
        self.utf16 as u32
    }
}

// ── Constants ───────────────────────────────────────────────────────────────

/// Every rule constant the TypeScript surface re-exports, fetched once at
/// init. One call beats a getter per constant, and it keeps the values
/// derived from Rust rather than retyped in TypeScript.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuleConstants {
    fallback_title: &'static str,
    max_title_length: u32,
    max_folder_depth: u32,
    max_tag_length: u32,
    preview_max_chars: u32,
    forbidden_title_chars_visible: &'static str,
    forbidden_title_chars_display: &'static str,
    forbidden_title_chars_pattern: &'static str,
    forbidden_title_chars_flags: &'static str,
    tag_regex_pattern: &'static str,
    tag_regex_flags: &'static str,
    wikilink_regex_pattern: &'static str,
    wikilink_regex_flags: &'static str,
    image_extensions: &'static [&'static str],
}

#[wasm_bindgen(js_name = ruleConstants)]
pub fn rule_constants() -> JsValue {
    to_js(&RuleConstants {
        fallback_title: model::FALLBACK_TITLE,
        max_title_length: model::MAX_TITLE_LENGTH as u32,
        max_folder_depth: model::MAX_FOLDER_DEPTH as u32,
        max_tag_length: model::MAX_TAG_LENGTH as u32,
        preview_max_chars: model::PREVIEW_MAX_CHARS as u32,
        forbidden_title_chars_visible: model::FORBIDDEN_TITLE_CHARS_VISIBLE,
        forbidden_title_chars_display: model::FORBIDDEN_TITLE_CHARS_DISPLAY,
        forbidden_title_chars_pattern: model::FORBIDDEN_TITLE_CHARS_PATTERN,
        forbidden_title_chars_flags: model::FORBIDDEN_TITLE_CHARS_FLAGS,
        tag_regex_pattern: model::TAG_REGEX_PATTERN,
        tag_regex_flags: model::TAG_REGEX_FLAGS,
        wikilink_regex_pattern: model::WIKILINK_REGEX_PATTERN,
        wikilink_regex_flags: model::WIKILINK_REGEX_FLAGS,
        image_extensions: &model::IMAGE_EXTENSIONS,
    })
}

// ── Filename / title rules ──────────────────────────────────────────────────

#[wasm_bindgen(js_name = sanitizeTitle)]
pub fn sanitize_title(title: &str) -> String {
    model::sanitize_title(title)
}

/// `FilenameIssue[]`. `FilenameIssueKind` already serializes to the
/// snake_case strings the TypeScript union uses.
#[wasm_bindgen(js_name = validateTitle)]
pub fn validate_title(title: &str) -> JsValue {
    to_js(&model::validate_title(title))
}

#[wasm_bindgen(js_name = isValidTitle)]
pub fn is_valid_title(title: &str) -> bool {
    model::is_valid_title(title)
}

#[wasm_bindgen(js_name = isWindowsReservedName)]
pub fn is_windows_reserved_name(name: &str) -> bool {
    model::is_windows_reserved_name(name)
}

#[wasm_bindgen(js_name = validateFolderName)]
pub fn validate_folder_name(name: &str) -> JsValue {
    to_js(&model::validate_folder_name(name))
}

#[wasm_bindgen(js_name = isValidFolderName)]
pub fn is_valid_folder_name(name: &str) -> bool {
    model::is_valid_folder_name(name)
}

#[wasm_bindgen(js_name = hasCaseInsensitiveSiblingCollision)]
pub fn has_case_insensitive_sibling_collision(name: &str, siblings: Vec<String>) -> bool {
    model::has_case_insensitive_sibling_collision(name, &siblings)
}

#[wasm_bindgen(js_name = validateFolderPath)]
pub fn validate_folder_path(rel_path: &str) -> JsValue {
    to_js(&model::validate_folder_path(rel_path))
}

#[wasm_bindgen(js_name = isValidFolderPath)]
pub fn is_valid_folder_path(rel_path: &str) -> bool {
    model::is_valid_folder_path(rel_path)
}

#[wasm_bindgen(js_name = pathDepth)]
pub fn path_depth(rel_path: &str) -> u32 {
    model::path_depth(rel_path) as u32
}

// ── Tag rules ───────────────────────────────────────────────────────────────

#[wasm_bindgen(js_name = isValidTagName)]
pub fn is_valid_tag_name(name: &str) -> bool {
    model::is_valid_tag_name(name)
}

#[wasm_bindgen(js_name = normalizeTagName)]
pub fn normalize_tag_name(name: &str) -> String {
    model::normalize_tag_name(name)
}

/// One `scanTags` result. Field names match the TypeScript `TagMatch`
/// interface; offsets are UTF-16, which is what CodeMirror ranges need.
#[derive(Serialize)]
struct JsTagMatch {
    start: u32,
    end: u32,
    name: String,
}

#[wasm_bindgen(js_name = scanTags)]
pub fn scan_tags(content: &str) -> JsValue {
    let mut offsets = Utf16Offsets::new(content);
    let matches: Vec<JsTagMatch> = model::scan_tags(content)
        .into_iter()
        .map(|m| JsTagMatch {
            start: offsets.at(m.start),
            end: offsets.at(m.end),
            name: m.name,
        })
        .collect();
    to_js(&matches)
}

#[wasm_bindgen(js_name = tagRegexMatches)]
pub fn tag_regex_matches(content: &str) -> Vec<String> {
    model::tag_regex_matches(content)
}

#[wasm_bindgen(js_name = extractTags)]
pub fn extract_tags(content: &str) -> Vec<String> {
    model::extract_tags(content)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct JsHeaderTagBlock {
    tags: Vec<String>,
    end_offset: u32,
}

#[wasm_bindgen(js_name = extractHeaderTagBlock)]
pub fn extract_header_tag_block(content: &str) -> JsValue {
    let block = model::extract_header_tag_block(content);
    to_js(&JsHeaderTagBlock {
        tags: block.tags,
        end_offset: Utf16Offsets::new(content).at(block.end_offset),
    })
}

// ── Preview + image rules ───────────────────────────────────────────────────

#[wasm_bindgen(js_name = makePreview)]
pub fn make_preview(content: &str) -> String {
    model::make_preview(content)
}

#[wasm_bindgen(js_name = isImageFilename)]
pub fn is_image_filename(filename: &str) -> bool {
    model::is_image_filename(filename)
}

// ── Wikilink rules ──────────────────────────────────────────────────────────

#[wasm_bindgen(js_name = noteIdLeaf)]
pub fn note_id_leaf(id: &str) -> String {
    model::note_id_leaf(id).to_string()
}

#[wasm_bindgen(js_name = shortestUniqueSuffix)]
pub fn shortest_unique_suffix(target_id: &str, all_ids: Vec<String>) -> String {
    model::shortest_unique_suffix(target_id, &all_ids)
}

/// `string | undefined` on the JS side; the TypeScript wrapper narrows the
/// absent case to `null`, which is what callers have always seen.
#[wasm_bindgen(js_name = resolveWikilink)]
pub fn resolve_wikilink(target: &str, all_ids: Vec<String>) -> Option<String> {
    model::resolve_wikilink(target, &all_ids)
}

#[derive(Serialize)]
struct JsWikilinkOccurrence {
    start: u32,
    end: u32,
    target: String,
}

#[wasm_bindgen(js_name = findWikilinks)]
pub fn find_wikilinks(text: &str) -> JsValue {
    let mut offsets = Utf16Offsets::new(text);
    let occurrences: Vec<JsWikilinkOccurrence> = model::find_wikilinks(text)
        .into_iter()
        .map(|o| JsWikilinkOccurrence {
            start: offsets.at(o.start),
            end: offsets.at(o.end),
            target: o.target,
        })
        .collect();
    to_js(&occurrences)
}

#[derive(Serialize)]
struct JsRewriteResult {
    text: String,
    rewrites: u32,
}

#[wasm_bindgen(js_name = rewriteWikilinks)]
pub fn rewrite_wikilinks(
    text: &str,
    old_id: &str,
    new_id: &str,
    all_ids: Vec<String>,
) -> JsValue {
    let (text, rewrites) = model::rewrite_wikilinks(text, old_id, new_id, &all_ids);
    to_js(&JsRewriteResult { text, rewrites })
}

// ── Tests ───────────────────────────────────────────────────────────────────
//
// Only the offset mapping is testable on the host (everything else is a
// one-line forward to a crate with its own tests); the boundary itself is
// covered end-to-end by the TypeScript conformance suite.
#[cfg(test)]
mod tests {
    use super::*;

    fn map(source: &str, byte_offsets: &[usize]) -> Vec<u32> {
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
}
