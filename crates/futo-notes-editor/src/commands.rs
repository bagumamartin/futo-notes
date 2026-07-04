//! Formatting commands: the native port of `src/lib/markdownToolbar.ts`
//! (toggleBold/Italic/Strikethrough, line-prefix toggles, cycleHeading),
//! `src/lib/editorUX/commands.ts` (setLinePrefix / insertCodeBlock /
//! insertDivider / insertTable + the slash-menu command registry), and
//! `src/lib/editorUX/linkCommand.ts` (toggleCodeInline / toggleLink).
//!
//! Everything here is PURE: `(buffer, selection) -> Option<CommandEdit>`.
//! The gpui-facing [`crate::editor::MarkdownEditor::exec`] applies the result
//! as one `EditSource::Command` transaction. Offsets are doc byte offsets;
//! all marker strings are ASCII so byte arithmetic is safe (comparisons on
//! non-char-boundary ranges simply fail to match).

use std::ops::Range;

use crate::buffer::{Buffer, ChangeSet, Edit};
use crate::parse::inline::{parse_inline, InlineKind};

/// One command's outcome: a change set (possibly empty for selection-only
/// commands, e.g. "jump past closing markers") plus the selection after.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandEdit {
    pub changes: ChangeSet,
    pub sel_after: (usize, usize),
}

impl CommandEdit {
    fn selection_only(at: (usize, usize)) -> Self {
        CommandEdit {
            changes: ChangeSet::default(),
            sel_after: at,
        }
    }
}

/// The editor's command surface (`TOOLBAR_EXEC` ids + slash-menu commands +
/// the tag bar's header-block edits). Executed via `MarkdownEditor::exec`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Bold,
    Italic,
    Strikethrough,
    InlineCode,
    /// Toggle a `[text](url)` link. Wrapping a selection uses an empty URL
    /// and parks the caret in the URL slot (no prompt infra in the editor).
    Link,
    CycleHeading,
    /// Force a heading level (slash menu `heading-N`).
    Heading(u8),
    /// Strip any managed prefix (slash menu `paragraph`).
    Paragraph,
    BulletList,
    OrderedList,
    TaskList,
    Blockquote,
    CodeBlock,
    Divider,
    Table,
    /// Indent the selected LIST lines one step (two spaces).
    Indent,
    /// Outdent the selected LIST lines one step.
    Outdent,
    /// Add a tag chip to the leading header tag block (tag bar).
    InsertHeaderTag(String),
    /// Remove a tag chip from the leading header tag block (tag bar).
    RemoveHeaderTag(String),
}

/// Dispatch a command to its pure implementation. `sel` is `(anchor, head)`.
pub fn command_edit(buffer: &Buffer, sel: (usize, usize), command: &Command) -> Option<CommandEdit> {
    match command {
        Command::Bold => toggle_syntax(buffer, sel, &BOLD),
        Command::Italic => toggle_syntax(buffer, sel, &ITALIC),
        Command::Strikethrough => toggle_syntax(buffer, sel, &STRIKETHROUGH),
        Command::InlineCode => Some(toggle_code_inline(buffer, sel)),
        Command::Link => toggle_link(buffer, sel, Some("")),
        Command::CycleHeading => Some(cycle_heading(buffer, sel)),
        Command::Heading(level) => Some(set_line_prefix(
            buffer,
            ordered(sel).0,
            &format!("{} ", "#".repeat((*level).clamp(1, 6) as usize)),
        )),
        Command::Paragraph => Some(set_line_prefix(buffer, ordered(sel).0, "")),
        Command::BulletList => Some(toggle_line_prefix(buffer, sel, "- ", match_bullet)),
        Command::OrderedList => Some(toggle_line_prefix(buffer, sel, "1. ", match_ordered)),
        Command::TaskList => Some(toggle_line_prefix(buffer, sel, "- [ ] ", match_task)),
        Command::Blockquote => Some(toggle_line_prefix(buffer, sel, "> ", match_quote)),
        Command::CodeBlock => Some(insert_code_block(buffer, ordered(sel).0)),
        Command::Divider => Some(insert_divider(buffer, ordered(sel).0)),
        Command::Table => Some(insert_table(buffer, ordered(sel).0)),
        Command::Indent => indent_list_lines(buffer, sel),
        Command::Outdent => outdent_list_lines(buffer, sel),
        Command::InsertHeaderTag(name) => crate::tag_bar::insert_tag_edit(buffer, sel, name),
        Command::RemoveHeaderTag(name) => crate::tag_bar::remove_tag_edit(buffer, sel, name),
    }
}

fn ordered(sel: (usize, usize)) -> (usize, usize) {
    (sel.0.min(sel.1), sel.0.max(sel.1))
}

/// `buffer.slice(range) == s`, with out-of-bounds treated as no-match.
fn slice_eq(buffer: &Buffer, range: Range<usize>, s: &str) -> bool {
    range.end <= buffer.len_bytes() && buffer.slice(range) == s
}

// ── Inline wrap toggles (toggleBold / toggleItalic / toggleStrikethrough) ──

struct Syntax {
    prefix: &'static str,
    suffix: &'static str,
    kind: InlineKind,
}

const BOLD: Syntax = Syntax {
    prefix: "**",
    suffix: "**",
    kind: InlineKind::Strong,
};
const ITALIC: Syntax = Syntax {
    prefix: "*",
    suffix: "*",
    kind: InlineKind::Emphasis,
};
const STRIKETHROUGH: Syntax = Syntax {
    prefix: "~~",
    suffix: "~~",
    kind: InlineKind::Strikethrough,
};

struct WrappedRange {
    outer_from: usize,
    outer_to: usize,
    inner_from: usize,
    inner_to: usize,
}

/// Leading/trailing whitespace lengths of `text` (bytes; `\s` port).
fn split_selection_whitespace(text: &str) -> (usize, usize) {
    let leading = text.len() - text.trim_start().len();
    let trailing = text.len() - text.trim_end().len();
    (leading, trailing)
}

/// `findOpeningMarkerOnLine`: last occurrence of `prefix` on the cursor's
/// line BEFORE the cursor. Returns a doc offset.
fn find_opening_marker_on_line(buffer: &Buffer, cursor: usize, prefix: &str) -> Option<usize> {
    let line = buffer.byte_to_line(cursor);
    let line_start = buffer.line_start_byte(line);
    let before = buffer.slice(line_start..cursor);
    before.rfind(prefix).map(|idx| line_start + idx)
}

/// `findWrappedSyntaxRange`: the parse-tree lookup. Searches inline spans of
/// the matching kind on the lines the selection touches and checks the same
/// four inner/outer selection combinations as the TS.
fn find_wrapped_syntax_range(
    buffer: &Buffer,
    from: usize,
    to: usize,
    syntax: &Syntax,
) -> Option<WrappedRange> {
    let start_line = buffer.byte_to_line(from.saturating_sub(syntax.prefix.len()));
    let end_line = buffer.byte_to_line((to + syntax.suffix.len()).min(buffer.len_bytes()));
    for line in start_line..=end_line.min(buffer.len_lines().saturating_sub(1)) {
        let line_start = buffer.line_start_byte(line);
        let text = buffer.line_text(line);
        for span in parse_inline(&text) {
            if span.kind != syntax.kind {
                continue;
            }
            let outer_from = line_start + span.range.start;
            let outer_to = line_start + span.range.end;
            let inner_from = outer_from + syntax.prefix.len();
            let inner_to = outer_to - syntax.suffix.len();
            if inner_from >= inner_to {
                continue;
            }
            // The four TS selection combinations, kept explicit for port
            // fidelity (clippy would fold them into an opaque boolean).
            #[allow(clippy::nonminimal_bool)]
            let matches = (from == inner_from && to == inner_to)
                || (from == outer_from && to == outer_to)
                || (from == outer_from && to == inner_to)
                || (from == inner_from && to == outer_to);
            if matches {
                return Some(WrappedRange {
                    outer_from,
                    outer_to,
                    inner_from,
                    inner_to,
                });
            }
        }
    }
    None
}

/// `isStandaloneMarker`: `range` is exactly `marker`, and a single-char
/// marker is not one half of a doubled marker.
fn is_standalone_marker(buffer: &Buffer, from: usize, to: usize, marker: &str) -> bool {
    if !slice_eq(buffer, from..to, marker) {
        return false;
    }
    if marker.len() == 1 {
        let before = if from > 0 {
            buffer.slice(from - 1..from)
        } else {
            String::new()
        };
        let after = if to < buffer.len_bytes() {
            buffer.slice(to..to + 1)
        } else {
            String::new()
        };
        if before == marker || after == marker {
            return false;
        }
    }
    true
}

/// `findMarkerWrappedSelectionFallback`.
fn find_marker_wrapped_fallback(
    buffer: &Buffer,
    from: usize,
    to: usize,
    syntax: &Syntax,
) -> Option<WrappedRange> {
    let (p, s) = (syntax.prefix, syntax.suffix);
    if to >= s.len()
        && from + p.len() < to - s.len()
        && is_standalone_marker(buffer, from, from + p.len(), p)
        && is_standalone_marker(buffer, to - s.len(), to, s)
    {
        return Some(WrappedRange {
            outer_from: from,
            outer_to: to,
            inner_from: from + p.len(),
            inner_to: to - s.len(),
        });
    }
    if from >= p.len() {
        let prefix_start = from - p.len();
        let suffix_end = to + s.len();
        if suffix_end <= buffer.len_bytes()
            && is_standalone_marker(buffer, prefix_start, from, p)
            && is_standalone_marker(buffer, to, suffix_end, s)
        {
            return Some(WrappedRange {
                outer_from: prefix_start,
                outer_to: suffix_end,
                inner_from: from,
                inner_to: to,
            });
        }
    }
    None
}

/// `unwrapSyntaxRange`: delete both marker runs, mapping the ORIGINAL
/// anchor/head through the deletions with the TS `mapPos`.
fn unwrap_syntax_range(buffer: &Buffer, sel: (usize, usize), range: &WrappedRange) -> CommandEdit {
    let open_len = range.inner_from - range.outer_from;
    let close_len = range.outer_to - range.inner_to;
    let map_pos = |pos: usize| -> usize {
        if pos <= range.outer_from {
            pos
        } else if pos <= range.inner_from {
            range.outer_from
        } else if pos <= range.inner_to {
            pos - open_len
        } else if pos <= range.outer_to {
            range.inner_to - open_len
        } else {
            pos - open_len - close_len
        }
    };
    let changes = ChangeSet::from_edits(vec![
        Edit {
            range: range.outer_from..range.inner_from,
            old: buffer.slice(range.outer_from..range.inner_from),
            new: String::new(),
        },
        Edit {
            range: range.inner_to..range.outer_to,
            old: buffer.slice(range.inner_to..range.outer_to),
            new: String::new(),
        },
    ]);
    CommandEdit {
        changes,
        sel_after: (map_pos(sel.0), map_pos(sel.1)),
    }
}

/// Port of `toggleSyntax` — the shared body of Bold/Italic/Strikethrough.
fn toggle_syntax(buffer: &Buffer, sel: (usize, usize), syntax: &Syntax) -> Option<CommandEdit> {
    let (p, s) = (syntax.prefix, syntax.suffix);
    let (from, to) = ordered(sel);

    if from == to {
        // No selection — check if we're inside markers for this syntax.
        if slice_eq(buffer, from..from + s.len(), s) {
            if from >= p.len() && slice_eq(buffer, from - p.len()..from, p) {
                // Empty markers (e.g. `**|**`) — remove them.
                let range = from - p.len()..from + s.len();
                let old = buffer.slice(range.clone());
                return Some(CommandEdit {
                    changes: ChangeSet::single(range, old, ""),
                    sel_after: (from - p.len(), from - p.len()),
                });
            }
            // Has content (`**word |**`) — move trailing whitespace outside
            // the markers so the markdown stays valid.
            if let Some(open_pos) = find_opening_marker_on_line(buffer, from, p) {
                let content_start = open_pos + p.len();
                let inner = buffer.slice(content_start..from);
                let trailing_ws = inner.len() - inner.trim_end().len();
                if trailing_ws > 0 {
                    let trimmed = &inner[..inner.len() - trailing_ws];
                    let ws = &inner[inner.len() - trailing_ws..];
                    let replacement = format!("{p}{trimmed}{s}{ws}");
                    let range = open_pos..from + s.len();
                    let old = buffer.slice(range.clone());
                    let caret = open_pos + p.len() + trimmed.len() + s.len() + trailing_ws;
                    return Some(CommandEdit {
                        changes: ChangeSet::single(range, old, replacement),
                        sel_after: (caret, caret),
                    });
                }
            }
            // No trailing whitespace — just jump past the closing markers.
            return Some(CommandEdit::selection_only((from + s.len(), from + s.len())));
        }
        // Not inside markers — insert a new pair with the cursor in between.
        return Some(CommandEdit {
            changes: ChangeSet::single(from..from, "", format!("{p}{s}")),
            sel_after: (from + p.len(), from + p.len()),
        });
    }

    let selected = buffer.slice(from..to);
    let (leading, trailing) = split_selection_whitespace(&selected);
    let core_from = from + leading;
    let core_to = to - trailing;

    // Whitespace-only selection: wrap as-is.
    if core_from >= core_to {
        let changes = ChangeSet::from_edits(vec![
            Edit {
                range: from..from,
                old: String::new(),
                new: p.to_string(),
            },
            Edit {
                range: to..to,
                old: String::new(),
                new: s.to_string(),
            },
        ]);
        return Some(CommandEdit {
            changes,
            sel_after: (from + p.len(), to + p.len()),
        });
    }

    let wrapped = find_wrapped_syntax_range(buffer, core_from, core_to, syntax)
        .or_else(|| find_marker_wrapped_fallback(buffer, core_from, core_to, syntax));
    if let Some(range) = wrapped {
        return Some(unwrap_syntax_range(buffer, sel, &range));
    }

    // Wrap the non-whitespace core; outer whitespace stays outside markers.
    let changes = ChangeSet::from_edits(vec![
        Edit {
            range: core_from..core_from,
            old: String::new(),
            new: p.to_string(),
        },
        Edit {
            range: core_to..core_to,
            old: String::new(),
            new: s.to_string(),
        },
    ]);
    Some(CommandEdit {
        changes,
        sel_after: (core_from + p.len(), core_to + p.len()),
    })
}

// ── Inline code + link (linkCommand.ts) ──

/// Port of `toggleCodeInline`.
pub fn toggle_code_inline(buffer: &Buffer, sel: (usize, usize)) -> CommandEdit {
    let (from, to) = ordered(sel);

    if from == to {
        let after_tick = slice_eq(buffer, from..from + 1, "`");
        let before_tick = from >= 1 && slice_eq(buffer, from - 1..from, "`");
        if after_tick && before_tick {
            // Already an empty pair — just advance past the closing tick.
            return CommandEdit::selection_only((from + 1, from + 1));
        }
        return CommandEdit {
            changes: ChangeSet::single(from..from, "", "``"),
            sel_after: (from + 1, from + 1),
        };
    }

    let selected = buffer.slice(from..to);
    // Selection already wrapped in single backticks — unwrap.
    if selected.len() >= 2
        && selected.starts_with('`')
        && selected.ends_with('`')
        && !selected[1..selected.len() - 1].contains('`')
    {
        let inner = selected[1..selected.len() - 1].to_string();
        let inner_len = inner.len();
        return CommandEdit {
            changes: ChangeSet::single(from..to, selected, inner),
            sel_after: (from, from + inner_len),
        };
    }

    // Backticks just outside the selection — unwrap those.
    let before = from >= 1 && slice_eq(buffer, from - 1..from, "`");
    let after = slice_eq(buffer, to..to + 1, "`");
    if before && after {
        let changes = ChangeSet::from_edits(vec![
            Edit {
                range: from - 1..from,
                old: "`".into(),
                new: String::new(),
            },
            Edit {
                range: to..to + 1,
                old: "`".into(),
                new: String::new(),
            },
        ]);
        return CommandEdit {
            changes,
            sel_after: (from - 1, to - 1),
        };
    }

    // Wrap the selection.
    let changes = ChangeSet::from_edits(vec![
        Edit {
            range: from..from,
            old: String::new(),
            new: "`".into(),
        },
        Edit {
            range: to..to,
            old: String::new(),
            new: "`".into(),
        },
    ]);
    CommandEdit {
        changes,
        sel_after: (from + 1, to + 1),
    }
}

/// `^\[([^\]]*)\]\(([^)]*)\)$` — returns the link text when `s` is exactly
/// one markdown link.
fn match_md_link(s: &str) -> Option<&str> {
    let rest = s.strip_prefix('[')?;
    let close = rest.find(']')?;
    let text = &rest[..close];
    let tail = rest[close + 1..].strip_prefix('(')?;
    let url = tail.strip_suffix(')')?;
    if url.contains(')') {
        return None;
    }
    Some(text)
}

/// Port of `toggleLink`. `url` is the value the URL prompt would return
/// (`None` aborts a wrap, exactly like the TS `getUrl` returning null).
pub fn toggle_link(buffer: &Buffer, sel: (usize, usize), url: Option<&str>) -> Option<CommandEdit> {
    let (from, to) = ordered(sel);

    if from != to {
        let selected = buffer.slice(from..to);
        if let Some(text) = match_md_link(&selected) {
            // Already a link — unwrap to the link text.
            let text = text.to_string();
            let text_len = text.len();
            return Some(CommandEdit {
                changes: ChangeSet::single(from..to, selected, text),
                sel_after: (from, from + text_len),
            });
        }
        let url = url?;
        let insert = format!("[{selected}]({url})");
        let insert_len = insert.len();
        return Some(CommandEdit {
            changes: ChangeSet::single(from..to, selected.clone(), insert),
            sel_after: (from + 1 + selected.len() + 2, from + insert_len - 1),
        });
    }

    // No selection — insert an empty scaffold, cursor between the brackets.
    Some(CommandEdit {
        changes: ChangeSet::single(from..from, "", "[]()"),
        sel_after: (from + 1, from + 1),
    })
}

// ── Line-prefix toggles (markdownToolbar.ts) ──

/// `^- ` (the toggle regex is dash-only, unlike list PARSING).
pub fn match_bullet(text: &str) -> Option<usize> {
    text.starts_with("- ").then_some(2)
}

/// `^\d+\. `
pub fn match_ordered(text: &str) -> Option<usize> {
    let digits = text.bytes().take_while(u8::is_ascii_digit).count();
    if digits == 0 {
        return None;
    }
    text[digits..].starts_with(". ").then_some(digits + 2)
}

/// `^- \[([ x])\] `
pub fn match_task(text: &str) -> Option<usize> {
    let rest = text.strip_prefix("- [")?;
    let mark = rest.chars().next()?;
    if mark != ' ' && mark != 'x' {
        return None;
    }
    rest[1..].starts_with("] ").then_some(6)
}

/// `^(#{1,3}) ` — returns (match_len, level).
pub fn match_heading(text: &str) -> Option<(usize, usize)> {
    let hashes = text.bytes().take_while(|&b| b == b'#').count();
    if !(1..=3).contains(&hashes) {
        return None;
    }
    text[hashes..].starts_with(' ').then_some((hashes + 1, hashes))
}

/// `^> `
pub fn match_quote(text: &str) -> Option<usize> {
    text.starts_with("> ").then_some(2)
}

/// Any managed prefix (`ALL_LINE_PREFIXES` order: bullet, ordered, task,
/// heading, quote). NOTE: order matters — `- [ ] x` matches BULLET first,
/// exactly like the TS array.
fn match_any_prefix(text: &str) -> Option<usize> {
    match_bullet(text)
        .or_else(|| match_ordered(text))
        .or_else(|| match_task(text))
        .or_else(|| match_heading(text).map(|(len, _)| len))
        .or_else(|| match_quote(text))
}

/// `isListLine` (markdownToolbar.ts): after stripping leading whitespace the
/// line is a bullet / ordered / task item.
pub fn is_list_line(text: &str) -> bool {
    let trimmed = text.trim_start();
    match_bullet(trimmed).is_some()
        || match_ordered(trimmed).is_some()
        || match_task(trimmed).is_some()
}

/// Port of `toggleLinePrefix`: toggle `prefix` on every line the selection
/// touches, replacing a different managed prefix when present.
fn toggle_line_prefix(
    buffer: &Buffer,
    sel: (usize, usize),
    prefix: &str,
    is_match: impl Fn(&str) -> Option<usize>,
) -> CommandEdit {
    let (from, to) = ordered(sel);
    let start_line = buffer.byte_to_line(from);
    let end_line = buffer.byte_to_line(to);
    let start_line_from = buffer.line_start_byte(start_line);

    let mut edits: Vec<Edit> = Vec::new();
    let mut sel_delta: isize = 0;

    for line_num in start_line..=end_line {
        let line_from = buffer.line_start_byte(line_num);
        let text = buffer.line_text(line_num);

        if let Some(len) = is_match(&text) {
            // Already has this prefix — remove it.
            edits.push(Edit {
                range: line_from..line_from + len,
                old: text[..len].to_string(),
                new: String::new(),
            });
            if line_num == start_line {
                sel_delta = -(len as isize);
            }
        } else if let Some(other_len) = match_any_prefix(&text) {
            // A different managed prefix — replace it.
            edits.push(Edit {
                range: line_from..line_from + other_len,
                old: text[..other_len].to_string(),
                new: prefix.to_string(),
            });
            if line_num == start_line {
                sel_delta = prefix.len() as isize - other_len as isize;
            }
        } else {
            edits.push(Edit {
                range: line_from..line_from,
                old: String::new(),
                new: prefix.to_string(),
            });
            if line_num == start_line {
                sel_delta = prefix.len() as isize;
            }
        }
    }

    // Clamp to the start line's beginning, not 0 (a cursor inside a removed
    // prefix must not escape into the previous line).
    let new_anchor = ((from as isize + sel_delta).max(start_line_from as isize)) as usize;
    CommandEdit {
        changes: ChangeSet::from_edits(edits),
        sel_after: (new_anchor, new_anchor),
    }
}

/// Port of `cycleHeading`: `#` → `##` → `###` → (none); other managed
/// prefixes convert to `# `.
fn cycle_heading(buffer: &Buffer, sel: (usize, usize)) -> CommandEdit {
    let (from, _) = ordered(sel);
    let line = buffer.byte_to_line(from);
    let line_from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);

    if let Some((old_len, level)) = match_heading(&text) {
        if level < 3 {
            let new_prefix = format!("{} ", "#".repeat(level + 1));
            let caret = (from as isize + (new_prefix.len() as isize - old_len as isize)) as usize;
            return CommandEdit {
                changes: ChangeSet::single(
                    line_from..line_from + old_len,
                    text[..old_len].to_string(),
                    new_prefix,
                ),
                sel_after: (caret, caret),
            };
        }
        // At ###, remove the heading; clamp the caret to the line start.
        let caret = (from.saturating_sub(old_len)).max(line_from);
        return CommandEdit {
            changes: ChangeSet::single(
                line_from..line_from + old_len,
                text[..old_len].to_string(),
                "",
            ),
            sel_after: (caret, caret),
        };
    }
    if let Some(len) = match_any_prefix(&text) {
        // Same clamp: the replaced prefix can be longer than "# " with the
        // cursor inside it.
        let caret = ((from as isize + (2 - len as isize)).max(line_from as isize)) as usize;
        return CommandEdit {
            changes: ChangeSet::single(line_from..line_from + len, text[..len].to_string(), "# "),
            sel_after: (caret, caret),
        };
    }
    CommandEdit {
        changes: ChangeSet::single(line_from..line_from, "", "# "),
        sel_after: (from + 2, from + 2),
    }
}

// ── Slash-menu block commands (editorUX/commands.ts) ──

/// The strip regex of `setLinePrefix`:
/// `^(\s*)(#{1,6}\s+|[-*+]\s+\[[ xX]\]\s+|[-*+]\s+|\d+\.\s+|>\s+)`.
/// Returns the length of group 2 (the prefix after the leading whitespace).
fn strip_prefix_len(after_ws: &str) -> usize {
    let b = after_ws.as_bytes();
    let ws_run = |from: usize| -> Option<usize> {
        let n = b[from..]
            .iter()
            .take_while(|c| c.is_ascii_whitespace())
            .count();
        (n > 0).then_some(from + n)
    };
    // `#{1,6}\s+`
    let hashes = b.iter().take_while(|&&c| c == b'#').count();
    if (1..=6).contains(&hashes) {
        if let Some(end) = ws_run(hashes) {
            return end;
        }
    }
    if matches!(b.first(), Some(b'-' | b'*' | b'+')) {
        // `[-*+]\s+\[[ xX]\]\s+`
        if let Some(ws_end) = ws_run(1) {
            let rest = &after_ws[ws_end..];
            if rest.len() >= 3
                && rest.starts_with('[')
                && matches!(rest.as_bytes()[1], b' ' | b'x' | b'X')
                && rest.as_bytes()[2] == b']'
            {
                if let Some(end) = ws_run(ws_end + 3) {
                    return end;
                }
            }
            // `[-*+]\s+`
            return ws_end;
        }
    }
    // `\d+\.\s+`
    let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
    if digits > 0 && b.get(digits) == Some(&b'.') {
        if let Some(end) = ws_run(digits + 1) {
            return end;
        }
    }
    // `>\s+`
    if b.first() == Some(&b'>') {
        if let Some(end) = ws_run(1) {
            return end;
        }
    }
    0
}

/// Port of `setLinePrefix`: force `prefix` on the line at `at`, stripping
/// any existing managed prefix (heading/list/task/quote).
pub fn set_line_prefix(buffer: &Buffer, at: usize, prefix: &str) -> CommandEdit {
    let line = buffer.byte_to_line(at);
    let line_from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);

    let leading_len = text.len() - text.trim_start().len();
    let (leading, rest) = text.split_at(leading_len);
    let body = &rest[strip_prefix_len(rest)..];
    let new_text = format!("{leading}{prefix}{body}");
    let caret = line_from + leading.len() + prefix.len();
    CommandEdit {
        changes: ChangeSet::single(line_from..line_from + text.len(), text.clone(), new_text),
        sel_after: (caret, caret),
    }
}

/// Port of `insertCodeBlock`: wrap the current line in fences; the cursor
/// lands at the end of the (former) content line.
pub fn insert_code_block(buffer: &Buffer, at: usize) -> CommandEdit {
    let line = buffer.byte_to_line(at);
    let line_from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);
    let leading_len = text.len() - text.trim_start().len();
    let (leading, content) = text.split_at(leading_len);
    let block = format!("{leading}```\n{content}\n{leading}```");
    let content_line_start = line_from + leading.len() + 4; // "```\n"
    let caret = content_line_start + content.len();
    CommandEdit {
        changes: ChangeSet::single(line_from..line_from + text.len(), text.clone(), block),
        sel_after: (caret, caret),
    }
}

/// Port of `insertDivider`: replace the line with `---\n\n`, cursor BELOW
/// the rule (the HR widget suppresses itself when the caret is on its line).
pub fn insert_divider(buffer: &Buffer, at: usize) -> CommandEdit {
    let line = buffer.byte_to_line(at);
    let line_from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);
    let insert = "---\n\n";
    CommandEdit {
        changes: ChangeSet::single(line_from..line_from + text.len(), text, insert),
        sel_after: (line_from + insert.len(), line_from + insert.len()),
    }
}

/// Port of `insertTable`: minimal 2-column table, cursor in the first
/// header cell.
pub fn insert_table(buffer: &Buffer, at: usize) -> CommandEdit {
    let line = buffer.byte_to_line(at);
    let line_from = buffer.line_start_byte(line);
    let text = buffer.line_text(line);
    let table = "| Column 1 | Column 2 |\n| --- | --- |\n|  |  |";
    CommandEdit {
        changes: ChangeSet::single(line_from..line_from + text.len(), text, table),
        sel_after: (line_from + 2, line_from + 2),
    }
}

// ── List indent / outdent (Tab on list lines; toolbar indent/outdent) ──

fn selected_line_range(buffer: &Buffer, sel: (usize, usize)) -> (usize, usize) {
    let (from, to) = ordered(sel);
    let start = buffer.byte_to_line(from);
    // A selection ending exactly at a line start does not include that line.
    let to_pos = if from == to { to } else { to.saturating_sub(1).max(from) };
    (start, buffer.byte_to_line(to_pos))
}

/// Indent every selected LIST line one step (two spaces). `None` when no
/// selected line is a list item (Tab then does nothing special).
pub fn indent_list_lines(buffer: &Buffer, sel: (usize, usize)) -> Option<CommandEdit> {
    let (start, end) = selected_line_range(buffer, sel);
    let mut edits = Vec::new();
    for line in start..=end {
        let text = buffer.line_text(line);
        if !is_list_line(&text) {
            continue;
        }
        let line_from = buffer.line_start_byte(line);
        edits.push(Edit {
            range: line_from..line_from,
            old: String::new(),
            new: "  ".into(),
        });
    }
    if edits.is_empty() {
        return None;
    }
    let changes = ChangeSet::from_edits(edits);
    let sel_after = (
        changes.map_offset(sel.0, crate::buffer::Bias::After),
        changes.map_offset(sel.1, crate::buffer::Bias::After),
    );
    Some(CommandEdit { changes, sel_after })
}

/// Remove one indent step from a leading-whitespace string: one tab, else
/// up to two spaces, else one char (port of `dedentOne`).
pub fn dedent_one(indent: &str) -> &str {
    if let Some(rest) = indent.strip_suffix('\t') {
        rest
    } else if let Some(rest) = indent.strip_suffix("  ") {
        rest
    } else if !indent.is_empty() {
        &indent[..indent.len() - 1]
    } else {
        indent
    }
}

/// Outdent every selected LIST line one step. `None` when nothing changed.
pub fn outdent_list_lines(buffer: &Buffer, sel: (usize, usize)) -> Option<CommandEdit> {
    let (start, end) = selected_line_range(buffer, sel);
    let mut edits = Vec::new();
    for line in start..=end {
        let text = buffer.line_text(line);
        if !is_list_line(&text) {
            continue;
        }
        let indent_len = text.len() - text.trim_start().len();
        if indent_len == 0 {
            continue;
        }
        let indent = &text[..indent_len];
        let removed = indent.len() - dedent_one(indent).len();
        if removed == 0 {
            continue;
        }
        let line_from = buffer.line_start_byte(line);
        edits.push(Edit {
            range: line_from + indent_len - removed..line_from + indent_len,
            old: indent[indent_len - removed..].to_string(),
            new: String::new(),
        });
    }
    if edits.is_empty() {
        return None;
    }
    let changes = ChangeSet::from_edits(edits);
    let sel_after = (
        changes.map_offset(sel.0, crate::buffer::Bias::Before),
        changes.map_offset(sel.1, crate::buffer::Bias::Before),
    );
    Some(CommandEdit { changes, sel_after })
}

// ── Slash-menu command registry (EDITOR_COMMANDS) ──

/// What committing a slash command does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SlashAction {
    Exec(Command),
    /// The shell owns the file picker; the editor emits
    /// `EditorEvent::PickImageRequested` and the shell calls
    /// `insert_image_markdown` with the saved filename.
    PickImage,
}

/// One slash-menu entry (port of the TS `EditorCommand` shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlashCommand {
    pub id: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub keywords: &'static [&'static str],
    /// Icon name (lucide) — the shell/render layer resolves these.
    pub icon: &'static str,
    pub action: SlashAction,
}

/// Port of `EDITOR_COMMANDS` — same ids, labels, hints, keywords, order.
pub const EDITOR_COMMANDS: &[SlashCommand] = &[
    SlashCommand {
        id: "paragraph",
        label: "Paragraph",
        hint: "Plain text",
        keywords: &["text", "body", "p"],
        icon: "Pilcrow",
        action: SlashAction::Exec(Command::Paragraph),
    },
    SlashCommand {
        id: "heading-1",
        label: "Heading 1",
        hint: "Large section heading",
        keywords: &["h1", "title"],
        icon: "Heading1",
        action: SlashAction::Exec(Command::Heading(1)),
    },
    SlashCommand {
        id: "heading-2",
        label: "Heading 2",
        hint: "Medium section heading",
        keywords: &["h2"],
        icon: "Heading2",
        action: SlashAction::Exec(Command::Heading(2)),
    },
    SlashCommand {
        id: "heading-3",
        label: "Heading 3",
        hint: "Small section heading",
        keywords: &["h3"],
        icon: "Heading3",
        action: SlashAction::Exec(Command::Heading(3)),
    },
    SlashCommand {
        id: "bullet-list",
        label: "Bullet list",
        hint: "Unordered list",
        keywords: &["ul", "unordered", "list"],
        icon: "List",
        action: SlashAction::Exec(Command::BulletList),
    },
    SlashCommand {
        id: "ordered-list",
        label: "Numbered list",
        hint: "Ordered list",
        keywords: &["ol", "ordered", "number", "list"],
        icon: "ListOrdered",
        action: SlashAction::Exec(Command::OrderedList),
    },
    SlashCommand {
        id: "task-list",
        label: "Task list",
        hint: "Checkbox list",
        keywords: &["todo", "checklist", "checkbox"],
        icon: "ListChecks",
        action: SlashAction::Exec(Command::TaskList),
    },
    SlashCommand {
        id: "quote",
        label: "Blockquote",
        hint: "Quote block",
        keywords: &["quote", "blockquote"],
        icon: "TextQuote",
        action: SlashAction::Exec(Command::Blockquote),
    },
    SlashCommand {
        id: "code-block",
        label: "Code block",
        hint: "Fenced code",
        keywords: &["code", "pre", "fence"],
        icon: "Code",
        action: SlashAction::Exec(Command::CodeBlock),
    },
    SlashCommand {
        id: "divider",
        label: "Divider",
        hint: "Horizontal rule",
        keywords: &["hr", "horizontal", "rule", "separator"],
        icon: "Minus",
        action: SlashAction::Exec(Command::Divider),
    },
    SlashCommand {
        id: "table",
        label: "Table",
        hint: "Markdown table",
        keywords: &["grid", "cells"],
        icon: "Table",
        action: SlashAction::Exec(Command::Table),
    },
    SlashCommand {
        id: "image",
        label: "Image",
        hint: "Insert image from file",
        keywords: &["img", "picture", "photo"],
        icon: "Image",
        action: SlashAction::PickImage,
    },
];

/// Port of `filterCommands`: prefix matches on label rank highest, then id
/// prefix, label substring, keyword prefix, keyword substring. Stable sort.
pub fn filter_commands<'a>(query: &str, commands: &'a [SlashCommand]) -> Vec<&'a SlashCommand> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return commands.iter().collect();
    }
    let mut scored: Vec<(&SlashCommand, i32)> = Vec::new();
    for cmd in commands {
        let label = cmd.label.to_lowercase();
        let id = cmd.id.to_lowercase();
        let score = if label.starts_with(&q) {
            100
        } else if id.starts_with(&q) {
            90
        } else if label.contains(&q) {
            60
        } else if cmd.keywords.iter().any(|k| k.to_lowercase().starts_with(&q)) {
            50
        } else if cmd.keywords.iter().any(|k| k.to_lowercase().contains(&q)) {
            30
        } else {
            0
        };
        if score > 0 {
            scored.push((cmd, score));
        }
    }
    scored.sort_by_key(|(_, score)| -score); // stable — preserves list order
    scored.into_iter().map(|(cmd, _)| cmd).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(buffer: &mut Buffer, edit: &CommandEdit) {
        buffer.apply(&edit.changes);
    }

    fn run(doc: &str, sel: (usize, usize), command: Command) -> (String, (usize, usize)) {
        let mut buf = Buffer::new(doc);
        let edit = command_edit(&buf, sel, &command).expect("command produced an edit");
        apply(&mut buf, &edit);
        (buf.text(), edit.sel_after)
    }

    // ── filterCommands (commands.test.ts) ──

    #[test]
    fn filter_returns_all_commands_for_empty_query() {
        assert_eq!(filter_commands("", EDITOR_COMMANDS).len(), EDITOR_COMMANDS.len());
    }

    #[test]
    fn filter_ranks_prefix_label_matches_highest() {
        let r = filter_commands("head", EDITOR_COMMANDS);
        assert_eq!(r[0].id, "heading-1");
        assert_eq!(
            r.iter().take(3).map(|c| c.id).collect::<Vec<_>>(),
            vec!["heading-1", "heading-2", "heading-3"]
        );
    }

    #[test]
    fn filter_matches_by_keyword() {
        assert_eq!(filter_commands("todo", EDITOR_COMMANDS)[0].id, "task-list");
    }

    #[test]
    fn filter_matches_shorthand_like_h1() {
        assert_eq!(filter_commands("h1", EDITOR_COMMANDS)[0].id, "heading-1");
    }

    #[test]
    fn filter_matches_table() {
        assert_eq!(filter_commands("table", EDITOR_COMMANDS)[0].id, "table");
    }

    #[test]
    fn filter_is_case_insensitive() {
        assert_eq!(filter_commands("TABLE", EDITOR_COMMANDS)[0].id, "table");
    }

    #[test]
    fn filter_returns_empty_for_no_match() {
        assert!(filter_commands("nonexistent-command-xyz", EDITOR_COMMANDS).is_empty());
    }

    // ── EDITOR_COMMANDS.run (commands.test.ts) ──

    #[test]
    fn heading_1_prepends_hash_to_current_line() {
        let (text, _) = run("hello world", (0, 0), Command::Heading(1));
        assert_eq!(text, "# hello world");
    }

    #[test]
    fn heading_2_replaces_existing_heading_1() {
        let (text, _) = run("# hello", (3, 3), Command::Heading(2));
        assert_eq!(text, "## hello");
    }

    #[test]
    fn paragraph_strips_heading_prefix() {
        let (text, _) = run("## hello", (4, 4), Command::Paragraph);
        assert_eq!(text, "hello");
    }

    #[test]
    fn paragraph_strips_list_prefix() {
        let (text, _) = run("- item", (3, 3), Command::Paragraph);
        assert_eq!(text, "item");
    }

    #[test]
    fn bullet_list_adds_dash_prefix() {
        let (text, _) = run("item", (0, 0), Command::BulletList);
        assert_eq!(text, "- item");
    }

    #[test]
    fn quote_adds_gt_prefix() {
        let (text, _) = run("note", (0, 0), Command::Blockquote);
        assert_eq!(text, "> note");
    }

    #[test]
    fn divider_replaces_line_and_lands_cursor_past_the_blank_line() {
        let (text, sel) = run("scratch", (0, 0), Command::Divider);
        assert_eq!(text, "---\n\n");
        assert_eq!(sel, (5, 5)); // after the second \n — NOT on the HR line
    }

    #[test]
    fn table_inserts_minimal_two_column_table() {
        let (text, _) = run("", (0, 0), Command::Table);
        assert!(text.contains("| Column 1 | Column 2 |"));
        assert!(text.contains("| --- | --- |"));
    }

    #[test]
    fn code_block_wraps_current_line_in_fences() {
        let (text, _) = run("example", (0, 0), Command::CodeBlock);
        assert_eq!(text, "```\nexample\n```");
    }

    #[test]
    fn code_block_on_empty_line_produces_empty_fence() {
        let (text, _) = run("", (0, 0), Command::CodeBlock);
        assert_eq!(text, "```\n\n```");
    }

    // ── toggleCodeInline (linkCommand.test.ts) ──

    #[test]
    fn code_wraps_selected_text_in_backticks() {
        let (text, sel) = run("hello world", (0, 5), Command::InlineCode);
        assert_eq!(text, "`hello` world");
        assert_eq!(sel, (1, 6));
    }

    #[test]
    fn code_unwraps_a_backtick_wrapped_selection() {
        let (text, _) = run("`hello` world", (0, 7), Command::InlineCode);
        assert_eq!(text, "hello world");
    }

    #[test]
    fn code_unwraps_when_backticks_are_just_outside_selection() {
        let (text, _) = run("`hello` world", (1, 6), Command::InlineCode);
        assert_eq!(text, "hello world");
    }

    #[test]
    fn code_inserts_empty_pair_with_cursor_in_middle() {
        let (text, sel) = run("ab", (1, 1), Command::InlineCode);
        assert_eq!(text, "a``b");
        assert_eq!(sel, (2, 2));
    }

    // ── toggleLink (linkCommand.test.ts) ──

    #[test]
    fn link_wraps_selection_with_provided_url() {
        let buf = Buffer::new("hello world");
        let edit = toggle_link(&buf, (0, 5), Some("https://x.test")).unwrap();
        let mut buf = buf;
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "[hello](https://x.test) world");
    }

    #[test]
    fn link_unwraps_existing_markdown_link() {
        let buf = Buffer::new("pre [foo](http://x) post");
        // getUrl must not be called on unwrap — None would abort a wrap, so a
        // successful unwrap with None proves it wasn't consulted.
        let edit = toggle_link(&buf, (4, 19), None).unwrap();
        let mut buf = buf;
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "pre foo post");
    }

    #[test]
    fn link_inserts_empty_scaffold_when_no_selection() {
        let buf = Buffer::new("abc");
        let edit = toggle_link(&buf, (1, 1), None).unwrap();
        let mut buf = buf;
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "a[]()bc");
        assert_eq!(edit.sel_after, (2, 2)); // between the brackets
    }

    #[test]
    fn link_aborts_cleanly_when_url_is_none() {
        let buf = Buffer::new("hello");
        assert_eq!(toggle_link(&buf, (0, 5), None), None);
    }

    // ── toggleSyntax (markdownToolbar.ts semantics) ──

    #[test]
    fn bold_wraps_selection() {
        let (text, sel) = run("hello world", (0, 5), Command::Bold);
        assert_eq!(text, "**hello** world");
        assert_eq!(sel, (2, 7));
    }

    #[test]
    fn bold_unwraps_inner_selection() {
        // Selection = inner text of **hello**.
        let (text, _) = run("**hello** world", (2, 7), Command::Bold);
        assert_eq!(text, "hello world");
    }

    #[test]
    fn bold_unwraps_outer_selection() {
        let (text, _) = run("**hello** world", (0, 9), Command::Bold);
        assert_eq!(text, "hello world");
    }

    #[test]
    fn bold_empty_selection_inserts_marker_pair() {
        let (text, sel) = run("ab", (1, 1), Command::Bold);
        assert_eq!(text, "a****b");
        assert_eq!(sel, (3, 3));
    }

    #[test]
    fn bold_empty_pair_at_cursor_is_removed() {
        // Cursor between **|** — the empty pair is deleted.
        let (text, sel) = run("a****b", (3, 3), Command::Bold);
        assert_eq!(text, "ab");
        assert_eq!(sel, (1, 1));
    }

    #[test]
    fn bold_caret_before_closing_markers_jumps_past_them() {
        // "**word |**" — no trailing-ws case: "**word**" cursor at 6 (before **).
        let buf = Buffer::new("**word**");
        let edit = command_edit(&buf, (6, 6), &Command::Bold).unwrap();
        assert!(edit.changes.is_empty());
        assert_eq!(edit.sel_after, (8, 8));
    }

    #[test]
    fn bold_moves_trailing_whitespace_outside_markers() {
        // "**word |**" with a trailing space before the closing markers.
        let (text, sel) = run("**word **", (7, 7), Command::Bold);
        assert_eq!(text, "**word** ");
        assert_eq!(sel, (9, 9));
    }

    #[test]
    fn bold_selection_with_outer_whitespace_wraps_core_only() {
        let (text, sel) = run("hello world", (0, 6), Command::Bold); // "hello "
        assert_eq!(text, "**hello** world");
        assert_eq!(sel, (2, 7));
    }

    #[test]
    fn italic_wrap_and_unwrap_roundtrip() {
        let (text, sel) = run("word", (0, 4), Command::Italic);
        assert_eq!(text, "*word*");
        let (text, _) = run(&text, sel, Command::Italic);
        assert_eq!(text, "word");
    }

    #[test]
    fn strikethrough_wraps_selection() {
        let (text, _) = run("gone", (0, 4), Command::Strikethrough);
        assert_eq!(text, "~~gone~~");
    }

    #[test]
    fn italic_marker_not_confused_with_bold_half() {
        // Selecting "word" inside **word** must NOT unwrap as italic —
        // the single `*` fallback rejects a marker that is half of `**`.
        let (text, _) = run("**word**", (2, 6), Command::Italic);
        assert_eq!(text, "***word***");
    }

    // ── cycleHeading ──

    #[test]
    fn cycle_heading_steps_up_then_removes() {
        let (text, _) = run("plain", (0, 0), Command::CycleHeading);
        assert_eq!(text, "# plain");
        let (text, _) = run("# plain", (4, 4), Command::CycleHeading);
        assert_eq!(text, "## plain");
        let (text, _) = run("## plain", (4, 4), Command::CycleHeading);
        assert_eq!(text, "### plain");
        let (text, _) = run("### plain", (5, 5), Command::CycleHeading);
        assert_eq!(text, "plain");
    }

    #[test]
    fn cycle_heading_converts_other_prefix() {
        let (text, _) = run("- item", (3, 3), Command::CycleHeading);
        assert_eq!(text, "# item");
    }

    #[test]
    fn cycle_heading_clamps_cursor_inside_removed_prefix() {
        // Cursor at ch 1 (inside "### ") — removal must clamp to line start.
        let (text, sel) = run("### h", (1, 1), Command::CycleHeading);
        assert_eq!(text, "h");
        assert_eq!(sel, (0, 0));
    }

    // ── line-prefix toggles ──

    #[test]
    fn bullet_toggle_removes_existing_prefix() {
        let (text, _) = run("- item", (3, 3), Command::BulletList);
        assert_eq!(text, "item");
    }

    #[test]
    fn task_replaces_bullet_prefix() {
        let (text, _) = run("- item", (3, 3), Command::TaskList);
        assert_eq!(text, "- [ ] item");
    }

    #[test]
    fn ordered_toggle_over_multiline_selection() {
        let (text, _) = run("a\nb", (0, 3), Command::OrderedList);
        assert_eq!(text, "1. a\n1. b");
    }

    #[test]
    fn toggle_clamps_cursor_to_start_line_when_inside_removed_prefix() {
        // Cursor inside the "- [ ] " prefix; removing it must not escape
        // into the previous line.
        let (text, sel) = run("x\n- [ ] item", (4, 4), Command::TaskList);
        assert_eq!(text, "x\nitem");
        assert_eq!(sel, (2, 2));
    }

    // ── indent / outdent ──

    #[test]
    fn indent_adds_two_spaces_to_list_lines_only() {
        let buf = Buffer::new("- a\nplain\n- b");
        let edit = indent_list_lines(&buf, (0, buf.len_bytes())).unwrap();
        let mut buf = buf;
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "  - a\nplain\n  - b");
    }

    #[test]
    fn indent_returns_none_off_list_lines() {
        let buf = Buffer::new("plain text");
        assert!(indent_list_lines(&buf, (2, 2)).is_none());
    }

    #[test]
    fn outdent_removes_one_step() {
        let buf = Buffer::new("  - a");
        let edit = outdent_list_lines(&buf, (4, 4)).unwrap();
        let mut buf = buf;
        buf.apply(&edit.changes);
        assert_eq!(buf.text(), "- a");
    }

    #[test]
    fn dedent_one_prefers_tab_then_two_spaces_then_one() {
        assert_eq!(dedent_one("\t"), "");
        assert_eq!(dedent_one("  "), "");
        assert_eq!(dedent_one("   "), " ");
        assert_eq!(dedent_one(" "), "");
        assert_eq!(dedent_one(""), "");
    }

    #[test]
    fn is_list_line_matches_all_three_kinds() {
        assert!(is_list_line("- a"));
        assert!(is_list_line("  1. a"));
        assert!(is_list_line("- [x] a"));
        assert!(!is_list_line("plain"));
        assert!(!is_list_line("> quote"));
    }
}
