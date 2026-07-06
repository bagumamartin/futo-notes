//! The desktop note tag bar (port of `src/components/NoteTagBar.svelte`).
//!
//! Chips come from `futo_notes_model::extract_header_tag_block` over the
//! editor buffer; "+ Tag" opens an inline input with suggestions (the
//! vault's tag names minus the note's own, case-insensitive contains
//! filter) plus a "Create #name" row for a new valid name. Enter / comma
//! commit; committing writes the leading header tag block through a
//! `Command` edit on the editor (creating the block when absent; removing
//! the last chip removes the whole block).
//!
//! The buffer-edit planning (`insert_tag_edit` / `remove_tag_edit`) and the
//! suggestion filters are PURE and unit-tested; only the [`TagBar`]
//! component at the bottom touches gpui.

use futo_notes_model::{extract_header_tag_block, is_valid_tag_name, normalize_tag_name};

use crate::buffer::{Bias, Buffer, ChangeSet};
#[cfg(feature = "gpui")]
use crate::commands::Command;
use crate::commands::CommandEdit;

// ── Pure edit planning ──

/// Port of `NoteTagBar.addTag`: append `#name` to the header tag block,
/// creating the block (plus its blank-line separator) when absent. `None`
/// when the name is invalid or already attached.
pub fn insert_tag_edit(buffer: &Buffer, sel: (usize, usize), name: &str) -> Option<CommandEdit> {
    let name = normalize_tag_name(name);
    if !is_valid_tag_name(&name) {
        return None;
    }
    let doc = buffer.text();
    let block = extract_header_tag_block(&doc);

    // Duplicate check (case-insensitive).
    let lower = name.to_lowercase();
    if block
        .tags
        .iter()
        .any(|t| t.trim_start_matches('#').to_lowercase() == lower)
    {
        return None;
    }

    let (pos, insert) = if block.tags.is_empty() {
        // No header block yet — prepend tag + blank line.
        (0, format!("#{name}\n\n"))
    } else {
        // Find the end of the last non-empty tag line (before the trailing
        // blank separator).
        let mut offset = 0usize;
        let mut last_tag_line_end = 0usize;
        for line in doc.split('\n') {
            let line_end = offset + line.len();
            if offset >= block.end_offset {
                break;
            }
            if !line.trim().is_empty() {
                last_tag_line_end = line_end;
            }
            offset = line_end + 1;
        }
        (last_tag_line_end, format!(" #{name}"))
    };

    let changes = ChangeSet::single(pos..pos, "", insert);
    let sel_after = (
        changes.map_offset(sel.0, Bias::Before),
        changes.map_offset(sel.1, Bias::Before),
    );
    Some(CommandEdit { changes, sel_after })
}

/// Port of `NoteTagBar.removeTag`: remove the FIRST `(\s*)#name` occurrence
/// (case-insensitive) inside the header block; when that leaves the block
/// with no tags, the whole block (incl. its blank separator) is removed.
pub fn remove_tag_edit(buffer: &Buffer, sel: (usize, usize), tag: &str) -> Option<CommandEdit> {
    let doc = buffer.text();
    let block = extract_header_tag_block(&doc);
    let end_offset = block.end_offset;
    let header = &doc[..end_offset];
    let name = tag.trim_start_matches('#');
    if name.is_empty() {
        return None;
    }

    // First occurrence of `(\s*)#name` (case-insensitive), whitespace run
    // included — mirrors the TS regex scan.
    let mut found: Option<(usize, usize)> = None;
    let bytes = header.as_bytes();
    for idx in 0..header.len() {
        if bytes[idx] != b'#' {
            continue;
        }
        let after = &header[idx + 1..];
        if after.len() < name.len() || !after[..name.len()].eq_ignore_ascii_case(name) {
            continue;
        }
        let mut ws_start = idx;
        while ws_start > 0 && (bytes[ws_start - 1] as char).is_whitespace() {
            ws_start -= 1;
        }
        found = Some((ws_start, idx + 1 + name.len()));
        break;
    }
    let (remove_from, remove_to) = found?;

    // Does removing this tag leave the header block empty?
    let remaining = format!("{}{}", &header[..remove_from], &header[remove_to..]);
    let remaining = remaining.trim();
    let has_tags_left = remaining
        .split('\n')
        .find(|l| !l.trim().is_empty())
        .map(|l| {
            let t = l.trim();
            t.starts_with('#')
                && t.len() > 1
                && t.as_bytes()[1].is_ascii_alphabetic()
        })
        .unwrap_or(false);

    let range = if !has_tags_left {
        // Remove the entire header block.
        0..end_offset
    } else {
        let from = remove_from;
        let mut to = remove_to;
        // If the tag sits at the start of a line, also consume the space
        // after it so the next tag doesn't inherit a stray leading space
        // (a mid-line tag already carries its leading whitespace in the
        // matched range).
        if (from == 0 || doc.as_bytes().get(from - 1) == Some(&b'\n'))
            && doc.as_bytes().get(to) == Some(&b' ')
        {
            to += 1;
        }
        from..to
    };

    let old = buffer.slice(range.clone());
    let changes = ChangeSet::single(range, old, "");
    let sel_after = (
        changes.map_offset(sel.0, Bias::Before),
        changes.map_offset(sel.1, Bias::Before),
    );
    Some(CommandEdit { changes, sel_after })
}

// ── Pure suggestion filters ──

/// Suggestion rows for the inline input: the vault's tag names (no `#`)
/// containing the normalized input, minus tags already on the note, max 8.
pub fn tag_suggestions(all_tags: &[String], current_tags: &[String], input: &str) -> Vec<String> {
    if input.trim().is_empty() {
        return Vec::new();
    }
    let lower = normalize_tag_name(input);
    let current: std::collections::HashSet<String> = current_tags
        .iter()
        .map(|t| t.trim_start_matches('#').to_lowercase())
        .collect();
    all_tags
        .iter()
        .filter(|t| t.to_lowercase().contains(&lower) && !current.contains(&t.to_lowercase()))
        .take(8)
        .cloned()
        .collect()
}

/// Whether the "Create #name" row shows: the normalized input is a valid
/// tag name that isn't attached and isn't an exact existing tag.
pub fn is_creatable(all_tags: &[String], current_tags: &[String], input: &str) -> bool {
    let name = normalize_tag_name(input);
    if name.is_empty() || !is_valid_tag_name(&name) {
        return false;
    }
    let lower = name.to_lowercase();
    if current_tags
        .iter()
        .any(|t| t.trim_start_matches('#').to_lowercase() == lower)
    {
        return false;
    }
    if all_tags.iter().any(|t| t.to_lowercase() == lower) {
        return false;
    }
    true
}

// ── The gpui component (gpui feature only; the fns above stay pure) ──

#[cfg(feature = "gpui")]
use gpui::{
    div, prelude::*, px, App, Context, FocusHandle, Focusable, KeyDownEvent, MouseButton, Window,
};

#[cfg(feature = "gpui")]
use crate::editor::MarkdownEditor;

/// The tag bar entity. The shell mounts it above the editor:
/// `cx.new(|cx| TagBar::new(editor.clone(), cx))`.
#[cfg(feature = "gpui")]
pub struct TagBar {
    editor: gpui::Entity<MarkdownEditor>,
    adding: bool,
    input: String,
    /// -1 = free-typed input; 0..suggestions = suggestion; == suggestions
    /// (when creatable) = the "Create #name" row.
    selected: isize,
    focus_handle: FocusHandle,
}

#[cfg(feature = "gpui")]
const MAX_TAG_INPUT: usize = 50;

#[cfg(feature = "gpui")]
impl TagBar {
    pub fn new(editor: gpui::Entity<MarkdownEditor>, cx: &mut Context<Self>) -> Self {
        TagBar {
            editor,
            adding: false,
            input: String::new(),
            selected: -1,
            focus_handle: cx.focus_handle(),
        }
    }

    fn current_tags(&self, cx: &App) -> Vec<String> {
        extract_header_tag_block(&self.editor.read(cx).buffer.text()).tags
    }

    fn all_tags(&self, cx: &App) -> Vec<String> {
        self.editor.read(cx).notes.all_tag_names()
    }

    fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.adding = true;
        self.input.clear();
        self.selected = -1;
        window.focus(&self.focus_handle);
        cx.notify();
    }

    fn cancel_adding(&mut self, cx: &mut Context<Self>) {
        self.adding = false;
        self.input.clear();
        self.selected = -1;
        cx.notify();
    }

    fn add_tag(&mut self, name: &str, cx: &mut Context<Self>) {
        let name = normalize_tag_name(name);
        if is_valid_tag_name(&name) {
            self.editor.update(cx, |editor, cx| {
                editor.exec(Command::InsertHeaderTag(name), cx);
            });
        }
        self.cancel_adding(cx);
    }

    fn remove_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        let tag = tag.to_string();
        self.editor.update(cx, |editor, cx| {
            editor.exec(Command::RemoveHeaderTag(tag), cx);
        });
        cx.notify();
    }

    fn commit_input(&mut self, cx: &mut Context<Self>) {
        let current = self.current_tags(cx);
        let all = self.all_tags(cx);
        let suggestions = tag_suggestions(&all, &current, &self.input);
        let creatable = is_creatable(&all, &current, &self.input);
        if self.selected >= 0 && (self.selected as usize) < suggestions.len() {
            let pick = suggestions[self.selected as usize].clone();
            self.add_tag(&pick, cx);
        } else if creatable && self.selected == suggestions.len() as isize {
            let name = normalize_tag_name(&self.input);
            self.add_tag(&name, cx);
        } else if !self.input.trim().is_empty() {
            let input = self.input.clone();
            self.add_tag(&input, cx);
        } else {
            self.cancel_adding(cx);
        }
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.adding {
            return;
        }
        let current = self.current_tags(cx);
        let all = self.all_tags(cx);
        let option_count = tag_suggestions(&all, &current, &self.input).len() as isize
            + is_creatable(&all, &current, &self.input) as isize;
        match event.keystroke.key.as_str() {
            "enter" => self.commit_input(cx),
            "escape" => self.cancel_adding(cx),
            "down" => {
                self.selected = (self.selected + 1).min(option_count - 1);
                cx.notify();
            }
            "up" => {
                self.selected = (self.selected - 1).max(-1);
                cx.notify();
            }
            "backspace" => {
                self.input.pop();
                self.selected = -1;
                cx.notify();
            }
            _ => {
                let ks = &event.keystroke;
                if ks.modifiers.control || ks.modifiers.platform || ks.modifiers.alt {
                    return;
                }
                if let Some(ch) = ks.key_char.clone() {
                    if ch == "," {
                        self.commit_input(cx);
                    } else if self.input.chars().count() < MAX_TAG_INPUT {
                        self.input.push_str(&ch);
                        self.selected = -1;
                        cx.notify();
                    }
                }
            }
        }
    }
}

#[cfg(feature = "gpui")]
impl Focusable for TagBar {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

#[cfg(feature = "gpui")]
impl Render for TagBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let style = self.editor.read(cx).style.clone();
        let tags = self.current_tags(cx);
        let all = self.all_tags(cx);
        let suggestions = tag_suggestions(&all, &tags, &self.input);
        let creatable = is_creatable(&all, &tags, &self.input);
        let create_name = normalize_tag_name(&self.input);

        let chip_bg = style.code_background();
        let text_color = style.text_color;
        let muted = style.marker_color();

        let mut bar = div()
            .key_context("TagBarInput")
            .track_focus(&self.focus_handle)
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.))
            .py(px(4.))
            .text_size(px(12.))
            .text_color(text_color);

        for tag in &tags {
            let name = tag.trim_start_matches('#').to_string();
            let tag_for_remove = tag.clone();
            bar = bar.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(4.))
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(9.))
                    .bg(chip_bg)
                    .child(name)
                    .child(
                        div()
                            .id(gpui::ElementId::Name(format!("remove-{tag}").into()))
                            .cursor_pointer()
                            .text_color(muted)
                            .child("×")
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |bar, _, _, cx| {
                                    bar.remove_tag(&tag_for_remove, cx);
                                }),
                            ),
                    ),
            );
        }

        if self.adding {
            let mut input_wrap = div().flex().flex_col().gap(px(2.));
            let shown = if self.input.is_empty() {
                "tag name".to_string()
            } else {
                self.input.clone()
            };
            input_wrap = input_wrap.child(
                div()
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(9.))
                    .bg(style.popup_background())
                    .border_1()
                    .border_color(muted)
                    .when(self.input.is_empty(), |d| d.text_color(muted))
                    .child(shown),
            );
            if !suggestions.is_empty() || creatable {
                let mut list = div()
                    .flex()
                    .flex_col()
                    .bg(style.popup_background())
                    .border_1()
                    .border_color(muted)
                    .rounded(px(6.));
                for (i, suggestion) in suggestions.iter().enumerate() {
                    let pick = suggestion.clone();
                    let selected = self.selected == i as isize;
                    list = list.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .when(selected, |d| d.bg(chip_bg))
                            .child(pick.clone())
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |bar, _, _, cx| {
                                    bar.add_tag(&pick, cx);
                                }),
                            ),
                    );
                }
                if creatable {
                    let name = create_name.clone();
                    let selected = self.selected == suggestions.len() as isize;
                    list = list.child(
                        div()
                            .px(px(8.))
                            .py(px(2.))
                            .when(selected, |d| d.bg(chip_bg))
                            .child(format!("+ Create #{create_name}"))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |bar, _, _, cx| {
                                    bar.add_tag(&name, cx);
                                }),
                            ),
                    );
                }
                input_wrap = input_wrap.child(list);
            }
            bar = bar.child(input_wrap);
        } else {
            bar = bar.child(
                div()
                    .id("tag-add")
                    .px(px(8.))
                    .py(px(2.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .text_color(muted)
                    .child("+ Tag")
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|bar, _, window, cx| bar.start_adding(window, cx)),
                    ),
            );
        }

        bar
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(doc: &str, edit: Option<CommandEdit>) -> String {
        let mut buf = Buffer::new(doc);
        let edit = edit.expect("edit expected");
        buf.apply(&edit.changes);
        buf.text()
    }

    // ── insert_tag_edit ──

    #[test]
    fn first_tag_creates_header_block_with_separator() {
        let buf = Buffer::new("# Title\nbody");
        let text = apply("# Title\nbody", insert_tag_edit(&buf, (0, 0), "work"));
        assert_eq!(text, "#work\n\n# Title\nbody");
    }

    #[test]
    fn additional_tag_appends_to_last_tag_line() {
        let doc = "#work\n\nbody";
        let buf = Buffer::new(doc);
        let text = apply(doc, insert_tag_edit(&buf, (0, 0), "todo"));
        assert_eq!(text, "#work #todo\n\nbody");
    }

    #[test]
    fn tag_name_is_normalized_before_insert() {
        let doc = "body";
        let buf = Buffer::new(doc);
        let text = apply(doc, insert_tag_edit(&buf, (0, 0), "  #My Tag  "));
        assert_eq!(text, "#my_tag\n\nbody");
    }

    #[test]
    fn duplicate_tag_is_rejected_case_insensitively() {
        let buf = Buffer::new("#work\n\nbody");
        assert!(insert_tag_edit(&buf, (0, 0), "WORK").is_none());
    }

    #[test]
    fn invalid_tag_name_is_rejected() {
        let buf = Buffer::new("body");
        assert!(insert_tag_edit(&buf, (0, 0), "9lives").is_none());
        assert!(insert_tag_edit(&buf, (0, 0), "").is_none());
    }

    #[test]
    fn multiline_header_block_appends_to_last_tag_line() {
        let doc = "#a\n#b\n\nbody";
        let buf = Buffer::new(doc);
        let text = apply(doc, insert_tag_edit(&buf, (0, 0), "c"));
        assert_eq!(text, "#a\n#b #c\n\nbody");
    }

    #[test]
    fn insert_maps_selection_past_the_block() {
        let doc = "#work\n\nbody";
        let buf = Buffer::new(doc);
        let edit = insert_tag_edit(&buf, (8, 8), "todo").unwrap();
        // " #todo" inserted at offset 5 → caret shifts by 6.
        assert_eq!(edit.sel_after, (14, 14));
    }

    // ── remove_tag_edit ──

    #[test]
    fn removing_one_of_many_keeps_the_block() {
        let doc = "#work #todo\n\nbody";
        let buf = Buffer::new(doc);
        let text = apply(doc, remove_tag_edit(&buf, (0, 0), "#todo"));
        assert_eq!(text, "#work\n\nbody");
    }

    #[test]
    fn removing_leading_tag_cleans_following_space() {
        let doc = "#work #todo\n\nbody";
        let buf = Buffer::new(doc);
        let text = apply(doc, remove_tag_edit(&buf, (0, 0), "#work"));
        assert_eq!(text, "#todo\n\nbody");
    }

    #[test]
    fn removing_the_last_tag_removes_the_whole_block() {
        let doc = "#work\n\nbody";
        let buf = Buffer::new(doc);
        let text = apply(doc, remove_tag_edit(&buf, (0, 0), "#work"));
        assert_eq!(text, "body");
    }

    #[test]
    fn remove_is_case_insensitive() {
        let doc = "#Work #todo\n\nbody";
        let buf = Buffer::new(doc);
        // extract normalizes chips to lowercase; removal must still find the
        // original-cased occurrence in the source.
        let text = apply(doc, remove_tag_edit(&buf, (0, 0), "#work"));
        assert_eq!(text, "#todo\n\nbody");
    }

    #[test]
    fn remove_missing_tag_is_none() {
        let buf = Buffer::new("#work\n\nbody");
        assert!(remove_tag_edit(&buf, (0, 0), "#nope").is_none());
    }

    #[test]
    fn remove_maps_selection_before_the_removed_range() {
        let doc = "#work\n\nbody";
        let buf = Buffer::new(doc);
        let edit = remove_tag_edit(&buf, (8, 10), "#work").unwrap();
        // Whole block (0..7) removed → selection shifts left by 7.
        assert_eq!(edit.sel_after, (1, 3));
    }

    // ── suggestions / creatable ──

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn suggestions_filter_contains_case_insensitive() {
        let all = strings(&["work", "workshop", "play"]);
        let current = strings(&["#play"]);
        assert_eq!(tag_suggestions(&all, &current, "WORK"), strings(&["work", "workshop"]));
    }

    #[test]
    fn suggestions_exclude_current_tags() {
        let all = strings(&["work", "workshop"]);
        let current = strings(&["#work"]);
        assert_eq!(tag_suggestions(&all, &current, "work"), strings(&["workshop"]));
    }

    #[test]
    fn suggestions_empty_for_blank_input() {
        let all = strings(&["work"]);
        assert!(tag_suggestions(&all, &[], "  ").is_empty());
    }

    #[test]
    fn suggestions_cap_at_eight() {
        let all: Vec<String> = (0..12).map(|i| format!("tag{i}")).collect();
        assert_eq!(tag_suggestions(&all, &[], "tag").len(), 8);
    }

    #[test]
    fn creatable_for_new_valid_name_only() {
        let all = strings(&["work"]);
        assert!(is_creatable(&all, &[], "newtag"));
        assert!(!is_creatable(&all, &[], "work")); // exact existing tag
        assert!(!is_creatable(&all, &strings(&["#held"]), "held")); // attached
        assert!(!is_creatable(&all, &[], "9bad")); // invalid name
        assert!(!is_creatable(&all, &[], "")); // empty
    }

    #[test]
    fn creatable_normalizes_input_first() {
        let all = strings(&["my_tag"]);
        assert!(!is_creatable(&all, &[], "  My Tag ")); // normalizes to my_tag
    }
}
