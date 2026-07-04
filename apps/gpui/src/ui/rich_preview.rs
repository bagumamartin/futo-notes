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

/// A styled preview element for a note row. Drops title-echo and pure-tag
/// lines (see [`is_noise`]) so the preview shows real body content.
pub fn rich_preview(preview: &str, title: &str, colors: &ThemeColors) -> gpui::AnyElement {
    let mut col = div().flex().flex_col().gap(px(1.));
    let title_trim = title.trim();
    let mut shown = 0;
    for line in preview.lines() {
        if shown >= MAX_LINES {
            break;
        }
        if is_noise(line, title_trim) {
            continue;
        }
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
    fn noise_lines_are_dropped() {
        assert!(is_noise("", "Title"));
        assert!(is_noise("Title", "Title")); // title echo
        assert!(is_noise("#demo #editor", "Title")); // pure tag line
        assert!(!is_noise("real body text", "Title"));
        assert!(!is_noise("has #tag and words", "Title")); // mixed -> keep
    }
}
