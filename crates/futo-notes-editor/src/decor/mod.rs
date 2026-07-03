//! The decoration layer: per-line conceal ranges, style spans, widgets, and
//! line styles, computed as pure functions over `(buffer, block map, line,
//! reveal state)` — the native replacement for the `cm-md-*` decoration
//! emission in `src/lib/liveMarkdownTransform.ts`.
//!
//! Port fidelity notes (fixtures count DOM elements, so shapes matter):
//! - `clip_marks` ports `clipMark`: a style span splits around inner
//!   concealed marker ranges, then spans are cut into atomic intervals at
//!   every boundary — one interval == one rendered DOM span in CM6.
//! - A revealed fenced-code block emits NO decorations at all (the TS
//!   early-returns before `processCode` for reveal-touched blocks).
//! - Wikilinks resolve against an empty note set for now (always broken,
//!   display == title, no substitution widget); the notes provider arrives
//!   with M-E3.
//! - The header tag block is recognized by `BlockMap` but not yet concealed
//!   (M-E3); inline tags are also M-E3.

pub mod reveal;

use std::ops::Range;

use crate::buffer::Buffer;
use crate::parse::block::{BlockKind, BlockMap, FenceRole};
use crate::parse::inline::{parse_inline, InlineKind};
use reveal::{selection_touches_range, RevealState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StyleKind {
    HeadingText(u8),
    HeadingMarker(u8),
    Emphasis,
    EmphasisMarker,
    Strong,
    StrongMarker,
    Strikethrough,
    StrikethroughMarker,
    InlineCode,
    CodeMarker,
    Wikilink { broken: bool },
}

impl StyleKind {
    /// Whether this style is a dimmed syntax-marker style (revealed `#`,
    /// `**`, backticks, …) — the element layer renders these muted.
    pub fn is_marker(&self) -> bool {
        matches!(
            self,
            StyleKind::HeadingMarker(_)
                | StyleKind::EmphasisMarker
                | StyleKind::StrongMarker
                | StyleKind::StrikethroughMarker
                | StyleKind::CodeMarker
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WidgetKind {
    /// Replaces a hideable opening fence line that carries a language word
    /// (`cm-md-code-lang-label`); payload is the display label ("Ruby").
    CodeLangLabel(String),
}

impl WidgetKind {
    pub fn display_text(&self) -> &str {
        match self {
            WidgetKind::CodeLangLabel(label) => label,
        }
    }
}

/// Position class of a code-block line (`cm-md-code-block-*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CodePos {
    Single,
    First,
    Middle,
    Last,
    OpeningFence,
    ClosingFence,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineStyle {
    Heading(u8),
    CodeBlock(CodePos),
}

/// One atomic styled interval (post clip + split): renders as exactly one
/// span in the DOM model the fixtures count. Ranges are line-local bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    pub range: Range<usize>,
    pub styles: Vec<StyleKind>,
    pub attrs: Vec<(String, String)>,
}

/// All decorations for one document line, in line-local byte offsets.
#[derive(Debug, Clone, Default)]
pub struct LineDecor {
    pub line_style: Option<LineStyle>,
    /// Concealed ranges (removed from display). Non-overlapping, sorted.
    pub conceals: Vec<Range<usize>>,
    /// Ranges replaced by widget display text.
    pub widgets: Vec<(Range<usize>, WidgetKind)>,
    pub spans: Vec<StyleSpan>,
}

/// A style mark before clipping/splitting (may overlap other marks).
struct Mark {
    range: Range<usize>,
    style: StyleKind,
    attrs: Vec<(String, String)>,
}

// Capitalizes known fenced-code language slugs the way the TS
// `formatCodeLang` does ("javascript" → "JavaScript"); ASCII-titlecase
// fallback for unknown slugs.
const CODE_LANG_LABELS: &[(&str, &str)] = &[
    ("javascript", "JavaScript"),
    ("typescript", "TypeScript"),
    ("tsx", "TypeScript JSX"),
    ("jsx", "JavaScript JSX"),
    ("python", "Python"),
    ("ruby", "Ruby"),
    ("rust", "Rust"),
    ("go", "Go"),
    ("java", "Java"),
    ("kotlin", "Kotlin"),
    ("swift", "Swift"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("json", "JSON"),
    ("yaml", "YAML"),
    ("xml", "XML"),
    ("sql", "SQL"),
    ("bash", "Bash"),
    ("sh", "Bash"),
    ("zsh", "Zsh"),
    ("shell", "Shell"),
    ("md", "Markdown"),
    ("markdown", "Markdown"),
];

pub fn format_code_lang(slug: &str) -> String {
    let key = slug.to_ascii_lowercase();
    if let Some((_, label)) = CODE_LANG_LABELS.iter().find(|(k, _)| *k == key) {
        return (*label).to_string();
    }
    let mut chars = slug.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

/// Decorations for `line`. Pure over its inputs; absolute selection offsets
/// in `reveal` are compared against absolute construct ranges.
pub fn line_decorations(
    buffer: &Buffer,
    blocks: &BlockMap,
    line: usize,
    reveal: &RevealState,
) -> LineDecor {
    let text = buffer.line_text(line);
    let line_start = buffer.line_start_byte(line);
    let line_end = line_start + text.len();
    let info = blocks.line(line);

    if info.fence_role.is_some() {
        return fence_line_decorations(buffer, blocks, line, &text, reveal);
    }

    let mut conceals: Vec<Range<usize>> = Vec::new();
    let mut marks: Vec<Mark> = Vec::new();
    let mut line_style = None;

    if let BlockKind::AtxHeading { level } = info.kind {
        let (_, marker) = crate::parse::block::atx_heading(&text)
            .expect("BlockMap classified an ATX heading");
        let revealed = selection_touches_range(
            reveal,
            line_start + marker.start,
            line_end,
        );
        if !revealed {
            conceals.push(marker.clone());
        } else {
            marks.push(Mark {
                range: marker.clone(),
                style: StyleKind::HeadingMarker(level),
                attrs: vec![],
            });
            // Revealed `#` markers also carry the heading text class so
            // styling continues across them (Obsidian parity).
            marks.push(Mark {
                range: marker.clone(),
                style: StyleKind::HeadingText(level),
                attrs: vec![],
            });
        }
        marks.push(Mark {
            range: marker.end..text.len(),
            style: StyleKind::HeadingText(level),
            attrs: vec![("data-heading-level".into(), level.to_string())],
        });
        line_style = Some(LineStyle::Heading(level));
    }

    inline_decorations(&text, line_start, reveal, &mut conceals, &mut marks);

    conceals.sort_by_key(|r| r.start);
    let spans = clip_marks(marks, &conceals);
    LineDecor {
        line_style,
        conceals,
        widgets: vec![],
        spans,
    }
}

fn fence_line_decorations(
    buffer: &Buffer,
    blocks: &BlockMap,
    line: usize,
    text: &str,
    reveal: &RevealState,
) -> LineDecor {
    let region = blocks
        .code_block_at(line)
        .expect("line has a fence role");
    let block_from = buffer.line_start_byte(region.open_line);
    let block_to = buffer.line_end_byte(region.last_line);

    // Reveal-touched fenced blocks emit NO decorations at all — the TS
    // early-returns before processCode (`blockSyntaxRevealed`).
    if selection_touches_range(reveal, block_from, block_to) {
        return LineDecor::default();
    }

    let is_opening = line == region.open_line && region.hideable_open;
    let is_closing = region.closed
        && line == region.last_line
        && blocks.line(line).fence_role == Some(FenceRole::Close);

    let mut conceals = Vec::new();
    let mut widgets = Vec::new();
    let pos = if is_opening || is_closing {
        if !text.is_empty() {
            match (&region.lang, is_opening) {
                (Some(lang), true) => widgets.push((
                    0..text.len(),
                    WidgetKind::CodeLangLabel(format_code_lang(lang)),
                )),
                _ => conceals.push(0..text.len()),
            }
        }
        if is_opening {
            CodePos::OpeningFence
        } else {
            CodePos::ClosingFence
        }
    } else {
        // Content-position classes; a non-hideable opener line and the
        // lines of an unclosed fence fall through here too (TS parity).
        let content_start = region.open_line + 1;
        let content_end = if region.closed {
            region.last_line.saturating_sub(1)
        } else {
            region.last_line
        };
        let content_count = (content_end + 1).saturating_sub(content_start);
        if content_count <= 1 {
            CodePos::Single
        } else if line == content_start {
            CodePos::First
        } else if line == content_end {
            CodePos::Last
        } else {
            CodePos::Middle
        }
    };

    LineDecor {
        line_style: Some(LineStyle::CodeBlock(pos)),
        conceals,
        widgets,
        spans: Vec::new(),
    }
}

fn inline_decorations(
    text: &str,
    line_start: usize,
    reveal: &RevealState,
    conceals: &mut Vec<Range<usize>>,
    marks: &mut Vec<Mark>,
) {
    let spans = parse_inline(text);
    let code_ranges: Vec<Range<usize>> = spans
        .iter()
        .filter(|s| s.kind == InlineKind::Code)
        .map(|s| s.range.clone())
        .collect();

    // Wikilinks win over inline syntax that falls inside them (Obsidian
    // folds inner constructs into the title), but lose to code spans that
    // contain their opening `[[`.
    let wikilinks: Vec<_> = futo_notes_model::find_wikilinks(text)
        .into_iter()
        .filter(|w| !code_ranges.iter().any(|c| c.contains(&w.start)))
        .collect();
    let inside_wikilink =
        |r: &Range<usize>| wikilinks.iter().any(|w| w.start <= r.start && r.end <= w.end);

    for span in &spans {
        if inside_wikilink(&span.range) {
            continue;
        }
        let revealed = selection_touches_range(
            reveal,
            line_start + span.range.start,
            line_start + span.range.end,
        );
        let (content_style, marker_style) = match span.kind {
            InlineKind::Emphasis => (StyleKind::Emphasis, StyleKind::EmphasisMarker),
            InlineKind::Strong => (StyleKind::Strong, StyleKind::StrongMarker),
            InlineKind::Strikethrough => {
                (StyleKind::Strikethrough, StyleKind::StrikethroughMarker)
            }
            InlineKind::Code => (StyleKind::InlineCode, StyleKind::CodeMarker),
        };
        if !revealed {
            conceals.push(span.open_marker.clone());
            conceals.push(span.close_marker.clone());
        } else {
            for marker in [&span.open_marker, &span.close_marker] {
                marks.push(Mark {
                    range: marker.clone(),
                    style: marker_style.clone(),
                    attrs: vec![],
                });
                // Revealed markers also carry the content class so the
                // styling spans them (Obsidian parity). Inline code does
                // not (the TS styles only its content).
                if span.kind != InlineKind::Code {
                    marks.push(Mark {
                        range: marker.clone(),
                        style: content_style.clone(),
                        attrs: vec![],
                    });
                }
            }
        }
        marks.push(Mark {
            range: span.content(),
            style: content_style,
            attrs: vec![],
        });
    }

    for w in &wikilinks {
        let revealed =
            selection_touches_range(reveal, line_start + w.start, line_start + w.end);
        if !revealed {
            conceals.push(w.start..w.start + 2);
            conceals.push(w.end - 2..w.end);
        }
        // No notes provider yet: every wikilink resolves as broken and the
        // shortest-unique-suffix display equals the raw title (M-E3).
        marks.push(Mark {
            range: w.start + 2..w.end - 2,
            style: StyleKind::Wikilink { broken: true },
            attrs: vec![("data-wikilink".into(), w.target.clone())],
        });
    }
}

/// Port of `clipMark` + CM6 span building: split every mark around the
/// concealed ranges, then cut the results into atomic intervals at every
/// boundary. Each interval carries the styles (in emission order) and the
/// merged attrs of the marks covering it.
fn clip_marks(marks: Vec<Mark>, conceals: &[Range<usize>]) -> Vec<StyleSpan> {
    let mut pieces: Vec<Mark> = Vec::new();
    for mark in marks {
        if mark.range.start >= mark.range.end {
            continue;
        }
        let mut parts = vec![mark.range.clone()];
        for r in conceals {
            if r.end <= mark.range.start || r.start >= mark.range.end {
                continue;
            }
            let mut next = Vec::with_capacity(parts.len() + 1);
            for p in parts {
                if r.end <= p.start || r.start >= p.end {
                    next.push(p);
                    continue;
                }
                if r.start > p.start {
                    next.push(p.start..r.start);
                }
                if r.end < p.end {
                    next.push(r.end..p.end);
                }
            }
            parts = next;
        }
        for p in parts {
            if p.start < p.end {
                pieces.push(Mark {
                    range: p,
                    style: mark.style.clone(),
                    attrs: mark.attrs.clone(),
                });
            }
        }
    }

    let mut bounds: Vec<usize> = pieces
        .iter()
        .flat_map(|p| [p.range.start, p.range.end])
        .collect();
    bounds.sort_unstable();
    bounds.dedup();

    let mut spans = Vec::new();
    for pair in bounds.windows(2) {
        let (start, end) = (pair[0], pair[1]);
        let mut styles = Vec::new();
        let mut attrs = Vec::new();
        for p in &pieces {
            if p.range.start <= start && p.range.end >= end {
                styles.push(p.style.clone());
                attrs.extend(p.attrs.iter().cloned());
            }
        }
        if !styles.is_empty() {
            spans.push(StyleSpan {
                range: start..end,
                styles,
                attrs,
            });
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decor(text: &str, reveal: RevealState, line: usize) -> LineDecor {
        let buf = Buffer::new(text);
        let blocks = BlockMap::build(&buf);
        line_decorations(&buf, &blocks, line, &reveal)
    }

    fn has_style(d: &LineDecor, style: &StyleKind) -> usize {
        d.spans.iter().filter(|s| s.styles.contains(style)).count()
    }

    #[test]
    fn blurred_heading_conceals_marker_and_styles_text() {
        let d = decor("# Hello World", RevealState::blurred(), 0);
        assert_eq!(d.conceals, vec![0..2]);
        assert_eq!(d.line_style, Some(LineStyle::Heading(1)));
        assert_eq!(has_style(&d, &StyleKind::HeadingText(1)), 1);
        assert_eq!(d.spans[0].range, 2..13);
        assert!(d.spans[0]
            .attrs
            .contains(&("data-heading-level".into(), "1".into())));
    }

    #[test]
    fn caret_on_heading_line_reveals_marker() {
        let d = decor("# Hello", RevealState::caret(3), 0);
        assert!(d.conceals.is_empty());
        assert_eq!(has_style(&d, &StyleKind::HeadingMarker(1)), 1);
        assert_eq!(has_style(&d, &StyleKind::HeadingText(1)), 2); // marker + content
    }

    #[test]
    fn clip_mark_splits_outer_emphasis_around_inner_markers() {
        let d = decor(
            "*italic **bold-italic** italic*",
            RevealState::blurred(),
            0,
        );
        assert_eq!(has_style(&d, &StyleKind::Emphasis), 3);
        assert_eq!(has_style(&d, &StyleKind::Strong), 1);
    }

    #[test]
    fn revealed_fence_emits_no_decorations() {
        let text = "```\ncode here\n```";
        for line in 0..3 {
            let d = decor(text, RevealState::caret(1), line);
            assert!(d.line_style.is_none(), "line {line}");
            assert!(d.conceals.is_empty());
        }
    }

    #[test]
    fn blurred_fence_conceals_fences_and_classifies_lines() {
        let text = "```\nhello world\n```";
        let blurred = RevealState::blurred();
        let open = decor(text, blurred.clone(), 0);
        assert_eq!(
            open.line_style,
            Some(LineStyle::CodeBlock(CodePos::OpeningFence))
        );
        assert_eq!(open.conceals, vec![0..3]);
        let content = decor(text, blurred.clone(), 1);
        assert_eq!(content.line_style, Some(LineStyle::CodeBlock(CodePos::Single)));
        assert!(content.conceals.is_empty());
        let close = decor(text, blurred, 2);
        assert_eq!(
            close.line_style,
            Some(LineStyle::CodeBlock(CodePos::ClosingFence))
        );
        assert_eq!(close.conceals, vec![0..3]);
    }

    #[test]
    fn lang_fence_substitutes_label_widget() {
        let d = decor("```ruby\nx = 1\n```", RevealState::blurred(), 0);
        assert_eq!(
            d.widgets,
            vec![(0..7, WidgetKind::CodeLangLabel("Ruby".into()))]
        );
        assert!(d.conceals.is_empty());
    }

    #[test]
    fn no_inline_decorations_inside_fences() {
        let d = decor("```\n[[x]] *em* #tag\n```", RevealState::blurred(), 1);
        assert!(d.spans.is_empty());
        assert!(d.conceals.is_empty());
    }

    #[test]
    fn wikilink_brackets_conceal_and_title_styles() {
        let d = decor("see [[my note]] now", RevealState::blurred(), 0);
        assert_eq!(d.conceals, vec![4..6, 13..15]);
        assert_eq!(has_style(&d, &StyleKind::Wikilink { broken: true }), 1);
        assert!(d.spans[0]
            .attrs
            .contains(&("data-wikilink".into(), "my note".into())));
    }

    #[test]
    fn wikilink_reveals_by_range_touch_not_line() {
        // Caret on the same line but outside the [[..]] range: stays hidden.
        let d = decor("see [[my note]] now", RevealState::caret(0), 0);
        assert_eq!(d.conceals.len(), 2);
        // Caret inside: brackets visible.
        let d = decor("see [[my note]] now", RevealState::caret(8), 0);
        assert!(d.conceals.is_empty());
    }

    #[test]
    fn emphasis_inside_wikilink_is_folded_into_the_title() {
        let d = decor("[[note *x* y]]", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Emphasis), 0);
        assert_eq!(has_style(&d, &StyleKind::Wikilink { broken: true }), 1);
    }

    #[test]
    fn format_code_lang_labels() {
        assert_eq!(format_code_lang("ruby"), "Ruby");
        assert_eq!(format_code_lang("javascript"), "JavaScript");
        assert_eq!(format_code_lang("zig"), "Zig");
    }
}
