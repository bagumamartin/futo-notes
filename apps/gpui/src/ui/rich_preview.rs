//! Renders `NoteMetadata.rich_preview` (from the shared `make_rich_preview`
//! rule) as styled text for sidebar note rows — inline `**bold**` / `*italic*`
//! / `~~strike~~` / `` `code` `` become real styling instead of literal
//! markers (docs/spec/list.md: "inline ... render as real styling", the
//! desktop equivalent of iOS AttributedString / Android AnnotatedString).
//!
//! Reuses the editor crate's `parse_inline` so the preview's inline grammar
//! matches the editor exactly (one source for emphasis/code parsing).

use crate::theme::ThemeColors;
use futo_notes_editor::parse::inline::{parse_inline, InlineKind};
use gpui::{
    div, prelude::*, px, FontStyle, FontWeight, HighlightStyle, SharedString, StrikethroughStyle,
    StyledText,
};
use std::ops::Range;

/// Max preview lines shown in a sidebar row (matches `RICH_PREVIEW_MAX_LINES`).
const MAX_LINES: usize = 3;

fn style_for(kind: InlineKind, colors: &ThemeColors) -> HighlightStyle {
    match kind {
        InlineKind::Strong => HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..Default::default()
        },
        InlineKind::Emphasis => HighlightStyle {
            font_style: Some(FontStyle::Italic),
            ..Default::default()
        },
        InlineKind::Strikethrough => HighlightStyle {
            strikethrough: Some(StrikethroughStyle {
                thickness: px(1.),
                color: None,
            }),
            ..Default::default()
        },
        // HighlightStyle can't set a monospace family, so inline code reads as
        // a subtle tinted run — enough to distinguish it in a preview.
        InlineKind::Code => HighlightStyle {
            color: Some(colors.text),
            background_color: Some(gpui::Hsla {
                a: 0.06,
                ..colors.text
            }),
            ..Default::default()
        },
    }
}

/// Build the concealed display string (markers stripped) and per-range
/// highlight styles for one preview line. Overlapping/nested spans keep the
/// outermost only — sufficient for a preview.
fn line_display(line: &str, colors: &ThemeColors) -> (String, Vec<(Range<usize>, HighlightStyle)>) {
    let spans = parse_inline(line);
    let mut top = Vec::new();
    let mut cursor = 0usize;
    let mut sorted: Vec<_> = spans.iter().collect();
    sorted.sort_by_key(|s| s.range.start);
    for s in sorted {
        if s.range.start >= cursor {
            top.push(s);
            cursor = s.range.end;
        }
    }

    let mut display = String::new();
    let mut highlights = Vec::new();
    let mut pos = 0usize;
    for s in top {
        display.push_str(&line[pos..s.range.start]);
        let content = s.content();
        let start = display.len();
        display.push_str(&line[content.clone()]);
        let end = display.len();
        if end > start {
            highlights.push((start..end, style_for(s.kind, colors)));
        }
        pos = s.range.end;
    }
    display.push_str(&line[pos..]);
    (display, highlights)
}

/// A line worth showing in a preview: not blank, not a pure header-tag-block
/// line (`#a #b`), and not an echo of the row title (the note's own H1).
/// The desktop sidebar already shows the title and has a dedicated tags tab,
/// so echoing either into the preview is pure noise.
fn is_noise(line: &str, title_trim: &str) -> bool {
    let t = line.trim();
    if t.is_empty() || t == title_trim {
        return true;
    }
    // Pure tag line: every whitespace token is a #tag.
    t.split_whitespace().all(|tok| {
        tok.len() > 1 && tok.starts_with('#') && !tok[1..].contains('#')
    })
}

/// A `make_rich_preview` task line begins with `☐ ` (to-do) or `☑ ` (done)
/// — the raw ballot chars the model emits for `- [ ]` / `- [x]`. Returns
/// `(checked, rest_of_line)` so the row can paint a real checkbox instead of
/// rendering the ballot glyph (which the UI font shows as an unstyled box).
/// `None` for non-task lines.
fn split_task_marker(line: &str) -> Option<(bool, &str)> {
    line.strip_prefix("☐ ")
        .map(|rest| (false, rest))
        .or_else(|| line.strip_prefix("☑ ").map(|rest| (true, rest)))
}

/// A small painted checkbox affordance for a task-line preview. Rendered as a
/// bordered/filled rounded square (never a glyph), so it can't fall back to
/// the "hollow box" the raw `☐`/`☑` chars produce. Echoes the editor's
/// checkbox: accent-filled = done, muted outline = to-do.
fn task_checkbox(checked: bool, colors: &ThemeColors) -> gpui::AnyElement {
    let mut b = div().flex_none().size(px(11.)).rounded(px(3.));
    if checked {
        b = b.bg(colors.primary);
    } else {
        let mut outline = colors.muted;
        outline.a = 0.7;
        b = b.border_1().border_color(outline);
    }
    b.into_any_element()
}

/// A styled preview element for a note row. Drops title-echo and pure-tag
/// lines (see [`is_noise`]) so the preview shows real body content.
pub fn rich_preview(preview: &str, title: &str, colors: &ThemeColors) -> gpui::AnyElement {
    let mut col = div().flex().flex_col().gap(px(2.));
    let title_trim = title.trim();
    let mut shown = 0;
    for line in preview.lines() {
        if shown >= MAX_LINES {
            break;
        }
        if is_noise(line, title_trim) {
            continue;
        }
        if let Some((checked, rest)) = split_task_marker(line) {
            let (display, highlights) = line_display(rest, colors);
            col = col.child(
                div()
                    .w_full()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .child(task_checkbox(checked, colors))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(
                                StyledText::new(SharedString::from(display))
                                    .with_highlights(highlights),
                            ),
                    ),
            );
        } else {
            let (display, highlights) = line_display(line, colors);
            col = col.child(
                div()
                    .w_full()
                    .overflow_hidden()
                    .text_ellipsis()
                    .child(
                        StyledText::new(SharedString::from(display)).with_highlights(highlights),
                    ),
            );
        }
        shown += 1;
    }
    col.text_size(px(11.))
        .text_color(colors.muted)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::light_colors;

    #[test]
    fn strips_markers_into_display_text() {
        let (display, hl) = line_display("I don't give **a damn** ok", &light_colors());
        assert_eq!(display, "I don't give a damn ok");
        assert_eq!(hl.len(), 1);
        // the highlighted range covers "a damn" in the display string
        assert_eq!(&display[hl[0].0.clone()], "a damn");
    }

    #[test]
    fn mixed_inline_styles() {
        let (display, hl) = line_display("go *fast* and `hard` now", &light_colors());
        assert_eq!(display, "go fast and hard now");
        assert_eq!(hl.len(), 2);
    }

    #[test]
    fn plain_line_has_no_highlights() {
        let (display, hl) = line_display("just plain text", &light_colors());
        assert_eq!(display, "just plain text");
        assert!(hl.is_empty());
    }

    #[test]
    fn splits_task_marker() {
        assert_eq!(split_task_marker("☐ buy milk"), Some((false, "buy milk")));
        assert_eq!(split_task_marker("☑ done thing"), Some((true, "done thing")));
        assert_eq!(split_task_marker("• bullet"), None);
        assert_eq!(split_task_marker("plain text"), None);
        assert_eq!(split_task_marker("☐nospace"), None); // needs the trailing space
    }

    #[test]
    fn noise_lines_are_dropped() {
        assert!(is_noise("", "Title"));
        assert!(is_noise("Title", "Title")); // title echo
        assert!(is_noise("#demo #editor", "Title")); // pure tag line
        assert!(!is_noise("real body text", "Title"));
        assert!(!is_noise("has #tag and words", "Title")); // mixed -> keep
    }
}
