//! List continuation: the native port of `src/lib/listContinuation.ts`.
//!
//! - Enter continues bullet / ordered / task / quote items; an EMPTY item
//!   clears the line; nested quotes step down one level; a level-1 quote
//!   exits with a leading blank line; inside a fence an empty line before
//!   the closing fence escapes past it; prose lines with leading whitespace
//!   strip spaces (keep tabs) on the new line.
//! - Backspace at content start dedents (`dedentOne`: tab, else two spaces,
//!   else one); Backspace in an empty item deletes the item.
//! - Tab / Shift-Tab change blockquote depth (`changeQuoteDepth`).
//! - `compute_ordered_renumber_changes` renumbers contiguous ordered blocks
//!   after an edit; applied as `EditSource::Renumber` so it JOINS the undo
//!   group of the edit that triggered it.
//!
//! All pure `(buffer, selection) -> Option<CommandEdit>` — no gpui.

use std::collections::BTreeSet;
use std::ops::Range;

use crate::buffer::{Bias, Buffer, ChangeSet, Edit};
use crate::commands::{dedent_one, CommandEdit};
use crate::parse::block::BlockMap;

fn ordered_sel(sel: (usize, usize)) -> (usize, usize) {
    (sel.0.min(sel.1), sel.0.max(sel.1))
}

// ── Line matchers (ports of the TS regexes) ──

/// `^(\s*)([-*+])\s+\[([ xX])\]\s*(.*)` → (indent, bullet, content_start).
fn match_task_line(text: &str) -> Option<(&str, char, usize)> {
    let b = text.as_bytes();
    let indent_len = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let bullet = *b.get(indent_len)?;
    if !matches!(bullet, b'-' | b'*' | b'+') {
        return None;
    }
    let mut i = indent_len + 1;
    let ws = b[i..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    if ws == 0 {
        return None; // \s+ requires at least one
    }
    i += ws;
    if b.get(i) != Some(&b'[') {
        return None;
    }
    if !matches!(b.get(i + 1), Some(b' ' | b'x' | b'X')) {
        return None;
    }
    if b.get(i + 2) != Some(&b']') {
        return None;
    }
    i += 3;
    i += b[i..].iter().take_while(|c| c.is_ascii_whitespace()).count(); // \s*
    Some((&text[..indent_len], bullet as char, i))
}

/// `^(\s*)(\d+)\.\s+(.*)` → (indent, number, content_start).
fn match_ordered_line(text: &str) -> Option<(&str, u64, usize)> {
    let b = text.as_bytes();
    let indent_len = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let digits = b[indent_len..].iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let mut i = indent_len + digits;
    if b.get(i) != Some(&b'.') {
        return None;
    }
    i += 1;
    let ws = b[i..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    if ws == 0 {
        return None;
    }
    i += ws;
    let num: u64 = text[indent_len..indent_len + digits].parse().ok()?;
    Some((&text[..indent_len], num, i))
}

/// `^(\s*)([-*+])\s+(.*)` → (indent, bullet, content_start).
fn match_bullet_line(text: &str) -> Option<(&str, char, usize)> {
    let b = text.as_bytes();
    let indent_len = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let bullet = *b.get(indent_len)?;
    if !matches!(bullet, b'-' | b'*' | b'+') {
        return None;
    }
    let ws = b[indent_len + 1..]
        .iter()
        .take_while(|c| c.is_ascii_whitespace())
        .count();
    if ws == 0 {
        return None;
    }
    Some((&text[..indent_len], bullet as char, indent_len + 1 + ws))
}

/// `^((?:>\s*)+)(.*)$` — the FIRST char must be `>`; each `>` may be
/// followed by a whitespace run, greedy. Returns (markers_len, level).
fn match_quote_run(text: &str) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    if b.first() != Some(&b'>') {
        return None;
    }
    let mut pos = 0;
    let mut level = 0;
    while b.get(pos) == Some(&b'>') {
        level += 1;
        pos += 1;
        pos += b[pos..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    }
    Some((pos, level))
}

/// `^\s*`{3,}\s*$` — the fence-escape-hatch closing line.
fn is_closing_fence_line(text: &str) -> bool {
    let t = text.trim();
    t.len() >= 3 && t.bytes().all(|b| b == b'`')
}

// ── Enter ──

/// Replace-the-selection continuation insert (the TS `replaceSelection`).
fn continue_with(buffer: &Buffer, sel: (usize, usize), insert: String) -> CommandEdit {
    let (from, to) = ordered_sel(sel);
    let old = buffer.slice(from..to);
    let caret = from + insert.len();
    CommandEdit {
        changes: ChangeSet::single(from..to, old, insert),
        sel_after: (caret, caret),
    }
}

/// Clear the whole line (empty-item Enter/Backspace), caret at line start.
fn clear_line(buffer: &Buffer, line: usize) -> CommandEdit {
    let from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);
    CommandEdit {
        changes: ChangeSet::single(from..from + text.len(), text, ""),
        sel_after: (from, from),
    }
}

/// Port of `handleEnter`. `None` = not handled (insert a plain newline).
pub fn handle_enter(buffer: &Buffer, blocks: &BlockMap, sel: (usize, usize)) -> Option<CommandEdit> {
    let (pos, _) = ordered_sel(sel);
    let line = buffer.byte_to_line(pos);

    // Inside a fenced code block: escape hatch when the current line is
    // empty and the next line is the closing fence — collapse the empty
    // line and land past the fence. Otherwise plain newline.
    if blocks.line(line).fence_role.is_some() {
        let text = buffer.line_text(line);
        if text.trim().is_empty() && line + 1 < buffer.len_lines() {
            let next = buffer.line_text(line + 1);
            if is_closing_fence_line(&next) {
                let from = buffer.line_start_byte(line);
                let to = buffer.line_end_byte(line + 1);
                let old = buffer.slice(from..to);
                let caret = from + next.len();
                return Some(CommandEdit {
                    changes: ChangeSet::single(from..to, old, next),
                    sel_after: (caret, caret),
                });
            }
        }
        return None;
    }

    let text = buffer.line_text(line);

    // Task list: `- [ ]` / `- [x]`.
    if let Some((indent, bullet, content_start)) = match_task_line(&text) {
        if text[content_start..].trim().is_empty() {
            return Some(clear_line(buffer, line));
        }
        return Some(continue_with(buffer, sel, format!("\n{indent}{bullet} [ ] ")));
    }

    // Ordered list.
    if let Some((indent, num, content_start)) = match_ordered_line(&text) {
        if text[content_start..].trim().is_empty() {
            return Some(clear_line(buffer, line));
        }
        return Some(continue_with(buffer, sel, format!("\n{indent}{}. ", num + 1)));
    }

    // Unordered list.
    if let Some((indent, bullet, content_start)) = match_bullet_line(&text) {
        if text[content_start..].trim().is_empty() {
            return Some(clear_line(buffer, line));
        }
        return Some(continue_with(buffer, sel, format!("\n{indent}{bullet} ")));
    }

    // Blockquote continuation.
    if let Some((markers_len, level)) = match_quote_run(&text) {
        let content = &text[markers_len..];

        // Quote-wrapped list item: the TS delegates to CM6's built-in
        // markdown continuation. Natively we continue both layers here.
        let content_is_list = match_bullet_line(content)
            .map(|(_, _, cs)| cs)
            .or_else(|| match_ordered_line(content).map(|(_, _, cs)| cs))
            .is_some();
        if content_is_list {
            let markers = "> ".repeat(level);
            if let Some((indent, bullet, cs)) = match_task_line(content) {
                if content[cs..].trim().is_empty() {
                    return Some(quote_only_line(buffer, line, level));
                }
                return Some(continue_with(buffer, sel, format!("\n{markers}{indent}{bullet} [ ] ")));
            }
            if let Some((indent, num, cs)) = match_ordered_line(content) {
                if content[cs..].trim().is_empty() {
                    return Some(quote_only_line(buffer, line, level));
                }
                return Some(continue_with(buffer, sel, format!("\n{markers}{indent}{}. ", num + 1)));
            }
            if let Some((indent, bullet, cs)) = match_bullet_line(content) {
                if content[cs..].trim().is_empty() {
                    return Some(quote_only_line(buffer, line, level));
                }
                return Some(continue_with(buffer, sel, format!("\n{markers}{indent}{bullet} ")));
            }
        }

        if content.trim().is_empty() {
            if level > 1 {
                // Nested quote — step down one level.
                let new_markers = "> ".repeat(level - 1);
                let from = buffer.line_start_byte(line);
                let caret = from + new_markers.len();
                return Some(CommandEdit {
                    changes: ChangeSet::single(from..from + text.len(), text, new_markers),
                    sel_after: (caret, caret),
                });
            }
            // Level 1 — exit the blockquote with a leading blank line so the
            // parser can't lazy-continue the quote onto the new paragraph.
            let from = buffer.line_start_byte(line);
            return Some(CommandEdit {
                changes: ChangeSet::single(from..from + text.len(), text, "\n"),
                sel_after: (from + 1, from + 1),
            });
        }
        // Continue, normalized to `> ` per level.
        return Some(continue_with(buffer, sel, format!("\n{}", "> ".repeat(level))));
    }

    // Prose line with leading whitespace: strip spaces, keep tabs.
    let lead_len = text
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    if lead_len > 0 {
        let tabs_only: String = text[..lead_len].chars().filter(|&c| c == '\t').collect();
        return Some(continue_with(buffer, sel, format!("\n{tabs_only}")));
    }

    None
}

/// Replace `line` with just its (normalized) quote markers — the empty
/// quote-wrapped list item case.
fn quote_only_line(buffer: &Buffer, line: usize, level: usize) -> CommandEdit {
    let from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);
    let markers = "> ".repeat(level);
    let caret = from + markers.len();
    CommandEdit {
        changes: ChangeSet::single(from..from + text.len(), text, markers),
        sel_after: (caret, caret),
    }
}

// ── Backspace ──

/// Port of `handleBackspace`: dedent at content start, delete empty items.
/// `None` = not handled (plain char delete).
pub fn handle_backspace(buffer: &Buffer, sel: (usize, usize)) -> Option<CommandEdit> {
    if sel.0 != sel.1 {
        return None; // backspace over a selection is a plain delete
    }
    let pos = sel.0;
    let line = buffer.byte_to_line(pos);
    let line_from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);

    // Task is the most specific bullet, so try it first. NOTE the task
    // regex here is the Backspace one: `\[[ xX]\]\s?` (at most ONE space).
    let m = match_task_line_backspace(&text)
        .or_else(|| match_ordered_line(&text).map(|(indent, _, cs)| (indent, cs)))
        .or_else(|| match_bullet_line(&text).map(|(indent, _, cs)| (indent, cs)));
    let (indent, prefix_len) = m?;
    let content_start = line_from + prefix_len;
    let content = &text[prefix_len..];

    // Empty item → delete the item (clear the line to blank).
    if content.trim().is_empty() {
        if pos < content_start {
            return None; // caret sits within the marker — leave it
        }
        return Some(clear_line(buffer, line));
    }

    // Non-empty item: only act when the caret is exactly at content start.
    if pos != content_start {
        return None;
    }

    if !indent.is_empty() {
        let new_indent = dedent_one(indent);
        let removed = indent.len() - new_indent.len();
        if removed == 0 {
            return None;
        }
        let caret = content_start - removed;
        return Some(CommandEdit {
            changes: ChangeSet::single(
                line_from..line_from + indent.len(),
                indent.to_string(),
                new_indent.to_string(),
            ),
            sel_after: (caret, caret),
        });
    }

    // Top-level item, caret at content start → strip the marker.
    Some(CommandEdit {
        changes: ChangeSet::single(
            line_from..content_start,
            text[..prefix_len].to_string(),
            "",
        ),
        sel_after: (line_from, line_from),
    })
}

/// The Backspace task matcher `^(\s*)([-*+])\s+\[[ xX]\]\s?` → (indent, len).
fn match_task_line_backspace(text: &str) -> Option<(&str, usize)> {
    let b = text.as_bytes();
    let indent_len = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    if !matches!(b.get(indent_len), Some(b'-' | b'*' | b'+')) {
        return None;
    }
    let mut i = indent_len + 1;
    let ws = b[i..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    if ws == 0 {
        return None;
    }
    i += ws;
    if b.get(i) != Some(&b'[') || !matches!(b.get(i + 1), Some(b' ' | b'x' | b'X')) || b.get(i + 2) != Some(&b']') {
        return None;
    }
    i += 3;
    if b.get(i) == Some(&b' ') {
        i += 1; // \s? — at most one
    }
    Some((&text[..indent_len], i))
}

// ── Tab / Shift-Tab quote depth ──

/// Port of `changeQuoteDepth`: adjust the `>` run on every selected line
/// that starts with `>`. `None` when no line matched.
pub fn change_quote_depth(buffer: &Buffer, sel: (usize, usize), delta: i32) -> Option<CommandEdit> {
    let (from, to) = ordered_sel(sel);
    let from_line = buffer.byte_to_line(from);
    let to_pos = if from == to { to } else { to.saturating_sub(1).max(from) };
    let to_line = buffer.byte_to_line(to_pos);

    let mut edits = Vec::new();
    for line in from_line..=to_line {
        let text = buffer.line_text(line);
        let Some((markers_len, level)) = match_quote_run(&text) else {
            continue;
        };
        let next_level = level as i32 + delta;
        let next_markers = if next_level > 0 {
            "> ".repeat(next_level as usize)
        } else {
            String::new()
        };
        let line_from = buffer.line_start_byte(line);
        edits.push(Edit {
            range: line_from..line_from + markers_len,
            old: text[..markers_len].to_string(),
            new: next_markers,
        });
    }
    if edits.is_empty() {
        return None;
    }
    let changes = ChangeSet::from_edits(edits);
    let sel_after = (
        changes.map_offset(sel.0, Bias::Before),
        changes.map_offset(sel.1, Bias::Before),
    );
    Some(CommandEdit { changes, sel_after })
}

// ── Ordered-list renumbering ──

/// `^(\s*)(\d+)\.\s` → (indent, number-digits range). ONE whitespace char
/// required after the dot (the TS `\s`, not `\s+`).
fn match_ordered_renumber(text: &str) -> Option<(&str, Range<usize>)> {
    let b = text.as_bytes();
    let indent_len = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let digits = b[indent_len..].iter().take_while(|c| c.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    let dot = indent_len + digits;
    if b.get(dot) != Some(&b'.') {
        return None;
    }
    if !b.get(dot + 1).is_some_and(|c| c.is_ascii_whitespace()) {
        return None;
    }
    Some((&text[..indent_len], indent_len..dot))
}

/// Walk up to the first line of the contiguous same-indent ordered block.
fn find_ordered_block_start(buffer: &Buffer, line: usize, indent: &str) -> usize {
    let mut start = line;
    while start > 0 {
        let prev = buffer.line_text(start - 1);
        match match_ordered_renumber(&prev) {
            Some((prev_indent, _)) if prev_indent == indent => start -= 1,
            _ => break,
        }
    }
    start
}

/// Port of `computeOrderedRenumberChanges` (0-based lines). Discovers the
/// block start for every affected line and renumbers each block contiguously
/// from its first number.
pub fn compute_ordered_renumber_changes(
    buffer: &Buffer,
    affected_lines: impl IntoIterator<Item = usize>,
) -> Vec<Edit> {
    let mut block_starts: BTreeSet<usize> = BTreeSet::new();
    let line_count = buffer.len_lines();
    for ln in affected_lines {
        if ln >= line_count {
            continue;
        }
        let mut probe = ln;
        let mut m = match_ordered_renumber(&buffer.line_text(probe)).map(|(i, r)| (i.to_string(), r));
        if m.is_none() && probe > 0 {
            // The line itself isn't ordered (e.g. it was just deleted into) —
            // probe the previous line so a list above still gets fixed.
            probe -= 1;
            m = match_ordered_renumber(&buffer.line_text(probe)).map(|(i, r)| (i.to_string(), r));
        }
        let Some((indent, _)) = m else {
            continue;
        };
        block_starts.insert(find_ordered_block_start(buffer, probe, &indent));
    }

    let mut changes: Vec<Edit> = Vec::new();
    for start_ln in block_starts {
        let start_text = buffer.line_text(start_ln);
        let Some((indent, num_range)) = match_ordered_renumber(&start_text) else {
            continue;
        };
        let indent = indent.to_string();
        let start_num: u64 = match start_text[num_range].parse() {
            Ok(n) => n,
            Err(_) => continue,
        };

        let mut offset: u64 = 0;
        let mut line_num = start_ln;
        while line_num < line_count {
            let text = buffer.line_text(line_num);
            let Some((line_indent, num_range)) = match_ordered_renumber(&text) else {
                break;
            };
            if line_indent != indent {
                break;
            }
            let expected = (start_num + offset).to_string();
            let actual = &text[num_range.clone()];
            if actual != expected {
                let num_start = buffer.line_start_byte(line_num) + indent.len();
                changes.push(Edit {
                    range: num_start..num_start + actual.len(),
                    old: actual.to_string(),
                    new: expected,
                });
            }
            offset += 1;
            line_num += 1;
        }
    }
    changes.sort_by_key(|e| e.range.start);
    changes
}

/// The affected NEW-doc lines of an applied change set (the TS renumber
/// listener's `iterChanges` walk): every line the inserted text spans, plus
/// the line above (a join wants the merged block fixed too).
pub fn affected_lines_after(buffer: &Buffer, changes: &ChangeSet) -> BTreeSet<usize> {
    let mut affected = BTreeSet::new();
    let mut delta: isize = 0;
    for e in changes.edits() {
        let from_b = (e.range.start as isize + delta) as usize;
        let to_b = from_b + e.new.len();
        let start_ln = buffer.byte_to_line(from_b.min(buffer.len_bytes()));
        let end_ln = buffer.byte_to_line(to_b.min(buffer.len_bytes()));
        for l in start_ln..=end_ln {
            affected.insert(l);
        }
        if start_ln > 0 {
            affected.insert(start_ln - 1);
        }
        delta += e.delta();
    }
    affected
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(buffer: &Buffer) -> BlockMap {
        BlockMap::build(buffer)
    }

    fn enter(doc: &str, at: usize) -> Option<(String, usize)> {
        let mut buf = Buffer::new(doc);
        let b = blocks(&buf);
        let edit = handle_enter(&buf, &b, (at, at))?;
        buf.apply(&edit.changes);
        Some((buf.text(), edit.sel_after.0))
    }

    fn backspace(doc: &str, at: usize) -> Option<(String, usize)> {
        let mut buf = Buffer::new(doc);
        let edit = handle_backspace(&buf, (at, at))?;
        buf.apply(&edit.changes);
        Some((buf.text(), edit.sel_after.0))
    }

    // ── Enter: continuation ──

    #[test]
    fn enter_continues_bullet_item() {
        let (text, caret) = enter("- item", 6).unwrap();
        assert_eq!(text, "- item\n- ");
        assert_eq!(caret, 9);
    }

    #[test]
    fn enter_continues_star_and_plus_bullets_verbatim() {
        assert_eq!(enter("* item", 6).unwrap().0, "* item\n* ");
        assert_eq!(enter("+ item", 6).unwrap().0, "+ item\n+ ");
    }

    #[test]
    fn enter_continues_ordered_item_with_incremented_number() {
        let (text, _) = enter("1. one", 6).unwrap();
        assert_eq!(text, "1. one\n2. ");
    }

    #[test]
    fn enter_continues_task_item_unchecked() {
        let (text, _) = enter("- [x] done", 10).unwrap();
        assert_eq!(text, "- [x] done\n- [ ] ");
    }

    #[test]
    fn enter_preserves_indent() {
        let (text, _) = enter("  - nested", 10).unwrap();
        assert_eq!(text, "  - nested\n  - ");
    }

    #[test]
    fn enter_on_empty_bullet_clears_the_line() {
        let (text, caret) = enter("- ", 2).unwrap();
        assert_eq!(text, "");
        assert_eq!(caret, 0);
    }

    #[test]
    fn enter_on_empty_ordered_clears_the_line() {
        let (text, _) = enter("3. ", 3).unwrap();
        assert_eq!(text, "");
    }

    #[test]
    fn enter_on_empty_task_clears_the_line() {
        let (text, _) = enter("- [ ] ", 6).unwrap();
        assert_eq!(text, "");
    }

    // ── Enter: quotes ──

    #[test]
    fn enter_continues_quote_normalized() {
        let (text, _) = enter("> quote", 7).unwrap();
        assert_eq!(text, "> quote\n> ");
    }

    #[test]
    fn enter_continues_nested_quote_normalized() {
        // `>> deep` normalizes continuation markers to `> ` per level.
        let (text, _) = enter(">> deep", 7).unwrap();
        assert_eq!(text, ">> deep\n> > ");
    }

    #[test]
    fn enter_on_empty_nested_quote_steps_down_one_level() {
        let (text, caret) = enter("> > ", 4).unwrap();
        assert_eq!(text, "> ");
        assert_eq!(caret, 2);
    }

    #[test]
    fn enter_on_empty_level1_quote_exits_with_blank_line() {
        let doc = "> quote\n> ";
        let at = doc.len();
        let (text, caret) = enter(doc, at).unwrap();
        // The `> ` line becomes a blank separator line + the caret's line.
        assert_eq!(text, "> quote\n\n");
        assert_eq!(caret, 9);
    }

    #[test]
    fn enter_on_quote_wrapped_list_continues_both_layers() {
        let (text, _) = enter("> - item", 8).unwrap();
        assert_eq!(text, "> - item\n> - ");
    }

    #[test]
    fn enter_on_empty_quote_wrapped_list_item_drops_the_list_marker() {
        let (text, _) = enter("> - ", 4).unwrap();
        assert_eq!(text, "> ");
    }

    // ── Enter: fences ──

    #[test]
    fn enter_inside_fence_is_not_handled() {
        // Plain newline: content lines of a fence never continue lists.
        assert!(enter("```\n- item\n```", 10).is_none());
    }

    #[test]
    fn enter_escape_hatch_jumps_past_closing_fence() {
        let doc = "```\ncode\n\n```";
        // Caret on the empty line (offset 9).
        let (text, caret) = enter(doc, 9).unwrap();
        assert_eq!(text, "```\ncode\n```");
        assert_eq!(caret, text.len());
    }

    #[test]
    fn enter_on_nonempty_fence_line_before_close_is_plain() {
        assert!(enter("```\ncode\n```", 8).is_none());
    }

    // ── Enter: leading whitespace ──

    #[test]
    fn enter_strips_leading_spaces_keeps_tabs() {
        let (text, _) = enter("\t  indented prose", 17).unwrap();
        assert_eq!(text, "\t  indented prose\n\t");
    }

    #[test]
    fn enter_plain_line_not_handled() {
        assert!(enter("plain", 5).is_none());
    }

    // ── Enter replaces a non-empty selection ──

    #[test]
    fn enter_replaces_selection_with_continuation() {
        let mut buf = Buffer::new("- hello world");
        let b = blocks(&buf);
        // Select "world" then Enter: selection replaced by "\n- ".
        let edit = handle_enter(&buf, &b, (8, 13)).unwrap();
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "- hello \n- ");
    }

    // ── Backspace ──

    #[test]
    fn backspace_at_top_level_content_start_strips_marker() {
        let (text, caret) = backspace("- item", 2).unwrap();
        assert_eq!(text, "item");
        assert_eq!(caret, 0);
    }

    #[test]
    fn backspace_dedents_one_level_two_spaces() {
        let (text, caret) = backspace("  - item", 4).unwrap();
        assert_eq!(text, "- item");
        assert_eq!(caret, 2);
    }

    #[test]
    fn backspace_dedents_tab_indent() {
        let (text, _) = backspace("\t- item", 3).unwrap();
        assert_eq!(text, "- item");
    }

    #[test]
    fn backspace_dedents_single_space() {
        let (text, _) = backspace(" - item", 3).unwrap();
        assert_eq!(text, "- item");
    }

    #[test]
    fn backspace_on_empty_item_deletes_it() {
        let (text, caret) = backspace("- ", 2).unwrap();
        assert_eq!(text, "");
        assert_eq!(caret, 0);
    }

    #[test]
    fn backspace_on_empty_task_deletes_it() {
        let (text, _) = backspace("- [ ] ", 6).unwrap();
        assert_eq!(text, "");
    }

    #[test]
    fn backspace_mid_content_is_not_handled() {
        assert!(backspace("- item", 4).is_none());
    }

    #[test]
    fn backspace_within_marker_of_empty_item_is_not_handled() {
        assert!(backspace("- ", 1).is_none());
    }

    #[test]
    fn backspace_with_selection_is_not_handled() {
        let buf = Buffer::new("- item");
        assert!(handle_backspace(&buf, (2, 4)).is_none());
    }

    #[test]
    fn backspace_ordered_at_content_start_strips_marker() {
        let (text, _) = backspace("1. item", 3).unwrap();
        assert_eq!(text, "item");
    }

    // ── Tab / Shift-Tab quote depth ──

    #[test]
    fn tab_increases_quote_depth() {
        let mut buf = Buffer::new("> quote");
        let edit = change_quote_depth(&buf, (4, 4), 1).unwrap();
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "> > quote");
        assert_eq!(edit.sel_after, (6, 6)); // caret shifted by the marker growth
    }

    #[test]
    fn shift_tab_decreases_quote_depth_to_zero() {
        let mut buf = Buffer::new("> quote");
        let edit = change_quote_depth(&buf, (4, 4), -1).unwrap();
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "quote");
    }

    #[test]
    fn quote_depth_applies_to_every_selected_quote_line() {
        let mut buf = Buffer::new("> a\nplain\n> b");
        let edit = change_quote_depth(&buf, (0, buf.len_bytes()), 1).unwrap();
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "> > a\nplain\n> > b");
    }

    #[test]
    fn quote_depth_none_when_no_quote_lines() {
        let buf = Buffer::new("plain");
        assert!(change_quote_depth(&buf, (0, 0), 1).is_none());
    }

    // ── Ordered renumbering ──

    fn renumber(doc: &str, affected: &[usize]) -> String {
        let mut buf = Buffer::new(doc);
        let edits = compute_ordered_renumber_changes(&buf, affected.iter().copied());
        if edits.is_empty() {
            return buf.text();
        }
        buf.apply(&ChangeSet::from_edits(edits));
        buf.text()
    }

    #[test]
    fn renumber_fixes_contiguous_block_from_start() {
        assert_eq!(
            renumber("1. a\n2. x\n2. b", &[1]),
            "1. a\n2. x\n3. b"
        );
    }

    #[test]
    fn renumber_respects_block_start_number() {
        // A block starting at 5 renumbers 5, 6, 7…
        assert_eq!(renumber("5. a\n9. b\n1. c", &[1]), "5. a\n6. b\n7. c");
    }

    #[test]
    fn renumber_probes_previous_line_after_deletion() {
        // Affected line 1 is not ordered (deleted into) — the block above
        // still gets fixed via the previous-line probe.
        assert_eq!(renumber("1. a\nplain\n1. c", &[1]), "1. a\nplain\n1. c");
        assert_eq!(renumber("2. a\nplain", &[1]), "2. a\nplain");
        // Block above the deletion point:
        assert_eq!(renumber("1. a\n3. b\nplain", &[2]), "1. a\n2. b\nplain");
    }

    #[test]
    fn renumber_stops_at_indent_change() {
        // The walk from a block start stops at an indent change (TS parity):
        // the differently-indented run below is its OWN block that starts at
        // its own first number, so nothing changes here.
        assert_eq!(renumber("1. a\n   1. n\n3. b", &[0]), "1. a\n   1. n\n3. b");
        // A nested block renumbers contiguously within its indent.
        assert_eq!(
            renumber("1. a\n   1. n\n   3. m", &[1]),
            "1. a\n   1. n\n   2. m"
        );
    }

    #[test]
    fn renumber_ignores_non_list_lines() {
        assert_eq!(renumber("plain\ntext", &[0, 1]), "plain\ntext");
    }

    #[test]
    fn renumber_handles_multiple_blocks() {
        assert_eq!(
            renumber("1. a\n3. b\n\n1. x\n5. y", &[1, 4]),
            "1. a\n2. b\n\n1. x\n2. y"
        );
    }

    #[test]
    fn affected_lines_include_span_and_line_above() {
        let mut buf = Buffer::new("1. a\n2. b");
        let cs = ChangeSet::single(4..4, "", "\n2. new");
        buf.apply(&cs);
        let affected = affected_lines_after(&buf, &cs);
        assert!(affected.contains(&0));
        assert!(affected.contains(&1));
    }
}
