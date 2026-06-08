//! `#[tauri::command]` wrappers over the canonical note rules in
//! `futo-notes-model` — the same rules native iOS/Android reach through
//! `futo-notes-ffi`. Desktop consumes these for NON-hot-path rule evaluation
//! (e.g. one-shot validation, folder ops). The per-keystroke TS copy lives in
//! `@futo-notes/editor` / `src/lib/rules.ts` and is kept bit-for-bit identical
//! to these by the conformance harness — so there is one source of truth,
//! checked, even though typing-hot paths stay synchronous TS to avoid IPC.

use futo_notes_model as model;
use serde::{Deserialize, Serialize};

/// `(folder, title)` split of a note id.
#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RuleNoteIdParts {
    pub folder: String,
    pub title: String,
}

/// Header tag block result: canonical `#tags` + the byte offset where the
/// block ends.
#[derive(Debug, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct RuleHeaderTagBlock {
    pub tags: Vec<String>,
    pub end_offset: u32,
}

#[tauri::command]
#[specta::specta]
pub fn rules_sanitize_title(title: String) -> String {
    model::sanitize_title(&title)
}

/// Returns the ordered list of issue-kind strings (e.g. `["forbidden_chars"]`).
#[tauri::command]
#[specta::specta]
pub fn rules_validate_title(title: String) -> Vec<String> {
    model::validate_title(&title)
        .iter()
        .map(|i| i.kind.as_str().to_string())
        .collect()
}

#[tauri::command]
#[specta::specta]
pub fn rules_is_valid_title(title: String) -> bool {
    model::is_valid_title(&title)
}

#[tauri::command]
#[specta::specta]
pub fn rules_make_id(folder: String, title: String) -> String {
    model::make_id(&folder, &title)
}

#[tauri::command]
#[specta::specta]
pub fn rules_split_id(id: String) -> RuleNoteIdParts {
    let (folder, title) = model::split_id(&id);
    RuleNoteIdParts { folder, title }
}

#[tauri::command]
#[specta::specta]
pub fn rules_validate_folder_path(path: String) -> Vec<String> {
    model::validate_folder_path(&path)
        .iter()
        .map(|i| i.kind.as_str().to_string())
        .collect()
}

#[tauri::command]
#[specta::specta]
pub fn rules_is_valid_folder_path(path: String) -> bool {
    model::is_valid_folder_path(&path)
}

#[tauri::command]
#[specta::specta]
pub fn rules_path_depth(path: String) -> u32 {
    model::path_depth(&path) as u32
}

/// Canonical `#tags` (WITH the leading `#`) excluding code regions.
#[tauri::command]
#[specta::specta]
pub fn rules_extract_tags(content: String) -> Vec<String> {
    model::extract_tags(&content)
}

#[tauri::command]
#[specta::specta]
pub fn rules_extract_header_tag_block(content: String) -> RuleHeaderTagBlock {
    let block = model::extract_header_tag_block(&content);
    RuleHeaderTagBlock {
        tags: block.tags,
        end_offset: block.end_offset as u32,
    }
}

#[tauri::command]
#[specta::specta]
pub fn rules_is_image_filename(filename: String) -> bool {
    model::is_image_filename(&filename)
}

/// ~100-char list preview (CR/LF/TAB → single spaces, trimmed). The single
/// source of truth for the preview rule — the TS `makePreview()` mirrors this
/// and is held identical by the conformance harness
/// (`tests/conformance/preview.json`), so the synchronous hot path needs no IPC
/// round-trip. Routed through `rules.rs` (not `notes.rs`) because it is a pure
/// deterministic rule, not a CRUD command.
#[tauri::command]
#[specta::specta]
pub fn rules_make_preview(content: String) -> String {
    model::make_preview(&content)
}

/// Canonical wikilink targets (`[[...]]` excluding code regions). Exposed for
/// non-hot-path / cross-platform use; the per-keystroke TS copy stays in
/// `@futo-notes/editor`.
#[tauri::command]
#[specta::specta]
pub fn rules_extract_wikilinks(content: String) -> Vec<String> {
    model::extract_wikilinks(&content)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_commands_delegate_to_model() {
        assert_eq!(rules_sanitize_title("a<b>c".into()), "abc");
        assert_eq!(rules_validate_title(".x".into()), vec!["leading_dots"]);
        assert!(rules_is_valid_title("ok".into()));
        assert_eq!(rules_make_id("Specs".into(), "Note".into()), "Specs/Note");
        let parts = rules_split_id("A/B".into());
        assert_eq!((parts.folder.as_str(), parts.title.as_str()), ("A", "B"));
        assert_eq!(rules_path_depth("a/b/c".into()), 2);
        assert_eq!(rules_extract_tags("#Real and #real".into()), vec!["#real"]);
        let block = rules_extract_header_tag_block("#tag\n\nbody".into());
        assert_eq!(block.tags, vec!["#tag"]);
        assert_eq!(block.end_offset, 6);
        assert!(rules_is_image_filename("a.PNG".into()));
        assert!(!rules_is_image_filename("a.md".into()));
        assert_eq!(rules_make_preview("line one\nline two".into()), "line one line two");
        assert_eq!(rules_extract_wikilinks("see [[Other Note]]".into()), vec!["Other Note"]);
    }
}
