//! The decoration layer: per-line conceal ranges, style spans, widgets, and
//! line styles, computed as pure functions over `(buffer, block map, line,
//! reveal state)` — the native replacement for the `cm-md-*` decoration
//! emission in `src/lib/liveMarkdownTransform.ts`.
//!
//! Port fidelity notes (fixtures count DOM elements, so shapes matter):
//! - Two span outputs per line, for two consumers:
//!   [`LineDecor::spans`] are FLATTENED atomic intervals (`clip_marks`) — the
//!   element layer turns them into non-overlapping `TextRun`s.
//!   [`LineDecor::elements`] mirror the CM6 DOM: one entry per mark, split
//!   only around replaced ranges (conceals + widgets) — marks NEST in CM6
//!   (a `#tag` inside a task keeps ONE `.cm-md-task` element), so the
//!   fixture harness counts `elements`, never `spans`.
//! - A revealed fenced-code block emits NO decorations at all (the TS
//!   early-returns before `processCode` for reveal-touched blocks); a
//!   revealed HR likewise renders raw with no styling.
//! - Tables render as ONE `sf-table` block widget on the region's first
//!   line (continuation lines conceal fully); cursor/selection touching the
//!   region dissolves it to raw markdown lines — the spec's raw-reveal
//!   interim (in-place cell editing is M-E6).
//! - Wikilinks display the shortest unique path suffix (or the `|alias`)
//!   via a substitution widget when it differs from the on-disk title.

pub mod reveal;
pub mod syntax;

use std::ops::Range;

use crate::buffer::Buffer;
use crate::parse::block::{
    parse_list_line, parse_quote_line, BlockKind, BlockMap, FenceRole, ListMarker,
};
use crate::parse::inline::{parse_inline, InlineKind};
use crate::parse::table::{parse_markdown_table, ParsedTable};
use reveal::{selection_touches_range, selection_within_marker_range, RevealState};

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
    /// Inline `[text](url)` link text.
    Link,
    /// A bare/`<...>` autolink (`https://…`, `http://…`, `www.…`). Styled and
    /// clickable but NOT concealed — the URL stays its own visible text.
    Autolink,
    /// A generic revealed syntax marker (`cm-md-inline-marker`) — the dimmed
    /// raw source shown when the caret sits on a list marker.
    InlineMarker,
    /// A `#tag` token.
    Tag,
    /// A revealed (dimmed, not concealed) blockquote `>` marker at `level`.
    QuoteMarker { level: u8 },
    /// The content of an unordered / ordered / task list item.
    UlItem,
    OlItem,
    TaskContent,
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
                | StyleKind::InlineMarker
                | StyleKind::QuoteMarker { .. }
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WidgetKind {
    /// Replaces a hideable opening fence line that carries a language word
    /// (`cm-md-code-lang-label`); payload is the display label ("Ruby").
    CodeLangLabel(String),
    /// Bullet glyph replacing a `-`/`*`/`+` marker; `depth` picks the glyph.
    Bullet { depth: usize },
    /// Ordered-list number label (`N.`).
    Number { n: u32 },
    /// Task checkbox; renders as a square glyph in the element, contributes no
    /// display text so the task content class carries the visible text.
    Checkbox { checked: bool },
    /// Image (`cm-md-image-widget`). Zero-width in display text (an `<img>`
    /// contributes no innerText); the element paints it (placeholder box at
    /// the estimated/measured height via the shell's `ImageStore`).
    Image { alt: String, src: String },
    /// Horizontal rule (`cm-md-hr-widget`) replacing a thematic-break line.
    Hr,
    /// A whole table region rendered as one widget (`sf-table`) on the
    /// region's FIRST line. Display text is the cell text (the DOM widget's
    /// innerText), so `visible_text_contains` fixtures still see cell words.
    Table(ParsedTable),
    /// Wikilink title replaced by its display text — the shortest unique
    /// path suffix, or the `[[target|alias]]` alias. Carries the same
    /// classes/attr as the plain wikilink mark.
    WikilinkDisplay {
        display: String,
        target: String,
        broken: bool,
    },
}

impl WidgetKind {
    /// The text the widget occupies in the display string — what the DOM
    /// widget contributes to `.cm-content` innerText. Bullet/number glyphs
    /// and substituted wikilink titles are visible; checkbox/image/HR
    /// contribute nothing (painted separately); tables contribute their
    /// cell text.
    pub fn display_text(&self) -> String {
        match self {
            WidgetKind::CodeLangLabel(label) => label.clone(),
            WidgetKind::Bullet { depth } => {
                ["•", "◦", "▪"][depth % 3].to_string()
            }
            // Trailing space matters: the widget replaces the whole "N. "
            // marker run, so without it the number renders glued to the
            // item text ("1.Ordered").
            WidgetKind::Number { n } => format!("{n}. "),
            WidgetKind::Checkbox { .. } | WidgetKind::Image { .. } | WidgetKind::Hr => {
                String::new()
            }
            WidgetKind::Table(table) => {
                // Space-joined (never `\n` — a display LINE must stay
                // single-line); `visible_text_contains` still sees cell words.
                let mut rows: Vec<String> = Vec::with_capacity(table.rows.len() + 1);
                let join = |cells: &[crate::parse::table::TableCell]| {
                    cells
                        .iter()
                        .map(|c| c.content.as_str())
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                rows.push(join(&table.headers));
                for row in &table.rows {
                    rows.push(join(row));
                }
                rows.join(" ")
            }
            WidgetKind::WikilinkDisplay { display, .. } => display.clone(),
        }
    }

    /// Display text used when SHAPING FOR PAINT (`element.rs`). Identical to
    /// [`Self::display_text`] except the task checkbox, which reserves glyph
    /// space (spaces) for the painted square so the square doesn't overlap
    /// the task text. The headless/fixture path keeps the empty string — the
    /// DOM `<input type=checkbox>` contributes no innerText.
    pub fn paint_text(&self) -> String {
        match self {
            WidgetKind::Checkbox { .. } => "    ".to_string(),
            other => other.display_text(),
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
    /// A blockquote line at nesting `depth` (`cm-md-quote-level-N`).
    Quote { depth: u8 },
    /// A list-item line; `indent_level` drives the first-row text-indent (no
    /// hang-indent — continuation rows start at the left margin).
    List { indent_level: usize },
}

/// One styled interval. In [`LineDecor::spans`] these are atomic flattened
/// intervals (possibly several styles each); in [`LineDecor::elements`] each
/// carries exactly one mark's styles — one entry per rendered DOM element.
/// Ranges are line-local bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    pub range: Range<usize>,
    pub styles: Vec<StyleKind>,
    pub attrs: Vec<(String, String)>,
}

/// The atomic block-widget role of a line: vertical motion skips these and
/// the element gives them widget heights. `None` for ordinary text lines
/// and for block-widget SOURCES currently revealed to raw markdown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockRole {
    Hr,
    /// First line of a table region (carries the `sf-table` widget).
    TableFirst,
    /// Subsequent line of a table region (fully concealed, zero height).
    TableCont,
    /// A paragraph consisting solely of one `![alt](src)` image.
    Image,
}

/// All decorations for one document line, in line-local byte offsets.
#[derive(Debug, Clone, Default)]
pub struct LineDecor {
    pub line_style: Option<LineStyle>,
    /// Concealed ranges (removed from display). Non-overlapping, sorted.
    pub conceals: Vec<Range<usize>>,
    /// Ranges replaced by widget display text.
    pub widgets: Vec<(Range<usize>, WidgetKind)>,
    /// Flattened atomic intervals — the element layer's `TextRun` source.
    pub spans: Vec<StyleSpan>,
    /// CM6-DOM-shaped elements (marks split only around replaced ranges,
    /// nesting preserved) — what the fixture harness counts.
    pub elements: Vec<StyleSpan>,
    /// Set when the whole line renders as an atomic block widget.
    pub block: Option<BlockRole>,
    /// For an INTERIOR fenced-code content line: the fence language (empty
    /// string ⇒ default lexer). `None` for every non-code line and for the
    /// opening/closing fence marker lines. Drives paint-time syntax coloring
    /// in the element layer only — it never enters `spans`/`elements`, so the
    /// decoration-model fixtures are unaffected.
    pub code_lang: Option<String>,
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
/// in `reveal` are compared against absolute construct ranges. `note_ids`
/// resolves wikilink targets (empty → every link is "broken").
pub fn line_decorations(
    buffer: &Buffer,
    blocks: &BlockMap,
    line: usize,
    reveal: &RevealState,
    note_ids: &[String],
) -> LineDecor {
    let text = buffer.line_text(line);
    let line_start = buffer.line_start_byte(line);
    let line_end = line_start + text.len();
    let info = blocks.line(line);

    // Leading header-tag block: hidden as a unit unless the selection touches
    // it (`shouldRevealMarkdownSyntax(0, headerEndOffset)`). When hidden, the
    // whole line collapses (matching the TS `cm-header-tag-hidden` line class);
    // when revealed we fall through and render the raw tag line.
    let header_end = blocks.header_tag_end;
    if header_end > 0 && line_start < header_end && !selection_touches_range(reveal, 0, header_end)
    {
        let conceals = if text.is_empty() {
            vec![]
        } else {
            vec![0..text.len()]
        };
        return LineDecor {
            conceals,
            ..Default::default()
        };
    }

    if info.fence_role.is_some() {
        return fence_line_decorations(buffer, blocks, line, &text, reveal);
    }

    // Horizontal rule: an atomic block widget; a caret/selection touching the
    // line dissolves it to the raw `---` with NO styling (the TS skips all
    // processing for reveal-touched block-sensitive nodes). A dashes-only
    // `---` directly under paragraph text is a setext underline, not an HR
    // (divergence D1) — it falls through to plain paragraph rendering.
    if info.kind == BlockKind::Hr && !blocks.is_setext_underline(buffer, line) {
        if selection_touches_range(reveal, line_start, line_end) {
            return LineDecor::default();
        }
        return LineDecor {
            widgets: vec![(0..text.len(), WidgetKind::Hr)],
            block: Some(BlockRole::Hr),
            ..Default::default()
        };
    }

    // Table region: rendered as ONE widget on the first line; the rest of
    // the region conceals. Reveal is REGION-scoped (like fences): touching
    // any part shows every line as raw markdown (which then styles below as
    // ordinary paragraphs — pipes stay literal, inline constructs render).
    if let Some(region) = blocks.table_region_at(line) {
        let from = buffer.line_start_byte(region.header_line);
        let to = buffer.line_end_byte(region.last_line);
        if !selection_touches_range(reveal, from, to) {
            if line == region.header_line {
                let parsed = parse_markdown_table(&buffer.slice(from..to)).unwrap_or_default();
                return LineDecor {
                    widgets: vec![(0..text.len(), WidgetKind::Table(parsed))],
                    block: Some(BlockRole::TableFirst),
                    ..Default::default()
                };
            }
            let conceals = if text.is_empty() {
                vec![]
            } else {
                vec![0..text.len()]
            };
            return LineDecor {
                conceals,
                block: Some(BlockRole::TableCont),
                ..Default::default()
            };
        }
    }

    let mut conceals: Vec<Range<usize>> = Vec::new();
    let mut marks: Vec<Mark> = Vec::new();
    let mut widgets: Vec<(Range<usize>, WidgetKind)> = Vec::new();
    let mut line_style = None;
    // Byte offset (line-local) where inline content begins — after the block
    // marker (heading `#`, quote `>`, list `- `). Inline constructs are parsed
    // only over `text[content_start..]`.
    let mut content_start = 0usize;

    match &info.kind {
        BlockKind::AtxHeading { level } => {
            let level = *level;
            let (_, marker) = crate::parse::block::atx_heading(&text)
                .expect("BlockMap classified an ATX heading");
            let revealed = selection_touches_range(reveal, line_start + marker.start, line_end);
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
            content_start = marker.end;
        }
        BlockKind::Blockquote { .. } => {
            let q = parse_quote_line(&text).expect("BlockMap classified a blockquote");
            line_style = Some(LineStyle::Quote { depth: q.depth });
            content_start = q.content_start;
            // Markers reveal (dimmed) when the caret is on this line, else
            // conceal — per-line, like the TS `processBlockQuote`.
            let revealed = selection_touches_range(reveal, line_start, line_end);
            for (range, level) in &q.markers {
                if revealed {
                    marks.push(Mark {
                        range: range.clone(),
                        style: StyleKind::QuoteMarker { level: *level },
                        attrs: vec![],
                    });
                } else {
                    conceals.push(range.clone());
                }
            }
            // ATX heading nested inside the quote (`> # Heading`): conceal the
            // `#` marker and style the heading text (cm-md-h*), while keeping
            // the quote line styling (divergence D2). The `#` reveals dimmed
            // alongside the `>` markers when the caret is on the line. Inline
            // content is then parsed over the heading text only.
            if let Some((level, marker)) =
                crate::parse::block::atx_heading(&text[q.content_start..])
            {
                let m_start = q.content_start + marker.start;
                let m_end = q.content_start + marker.end;
                if revealed {
                    marks.push(Mark {
                        range: m_start..m_end,
                        style: StyleKind::HeadingMarker(level),
                        attrs: vec![],
                    });
                    marks.push(Mark {
                        range: m_start..m_end,
                        style: StyleKind::HeadingText(level),
                        attrs: vec![],
                    });
                } else {
                    conceals.push(m_start..m_end);
                }
                if m_end < text.len() {
                    marks.push(Mark {
                        range: m_end..text.len(),
                        style: StyleKind::HeadingText(level),
                        attrs: vec![("data-heading-level".into(), level.to_string())],
                    });
                }
                content_start = m_end;
            }
        }
        BlockKind::ListItem { marker, .. } => {
            let marker = *marker;
            let l = parse_list_line(&text).expect("BlockMap classified a list item");
            line_style = Some(LineStyle::List {
                indent_level: l.indent_level,
            });
            content_start = l.content_start;
            let content_style = match marker {
                ListMarker::Bullet => StyleKind::UlItem,
                ListMarker::Ordered(_) => StyleKind::OlItem,
                ListMarker::Task { .. } | ListMarker::OrderedTask { .. } => StyleKind::TaskContent,
            };
            if l.content_start < text.len() {
                marks.push(Mark {
                    range: l.content_start..text.len(),
                    style: content_style,
                    attrs: vec![],
                });
            }
            // The marker reveals its raw source (dimmed) while the caret sits
            // WITHIN it (half-open `[marker_start, content_start)`), and renders
            // the bullet/number/checkbox widget otherwise.
            let revealed = selection_within_marker_range(
                reveal,
                line_start + l.marker_start,
                line_start + l.content_start,
            );
            if revealed {
                // Bullet reveals only the marker char; the others reveal the
                // whole `N. `/`- [ ] ` run (TS parity).
                let reveal_end = match marker {
                    ListMarker::Bullet => l.marker_start + 1,
                    _ => l.content_start,
                };
                marks.push(Mark {
                    range: l.marker_start..reveal_end,
                    style: StyleKind::InlineMarker,
                    attrs: vec![],
                });
            } else {
                match marker {
                    ListMarker::Bullet => widgets.push((
                        l.marker_start..l.marker_start + 1,
                        WidgetKind::Bullet {
                            depth: l.indent_level,
                        },
                    )),
                    ListMarker::Ordered(n) => widgets.push((
                        l.marker_start..l.content_start,
                        WidgetKind::Number { n },
                    )),
                    ListMarker::Task { checked } => widgets.push((
                        l.marker_start..l.content_start,
                        WidgetKind::Checkbox { checked },
                    )),
                    ListMarker::OrderedTask { num, checked } => {
                        let number_end = l.number_end.expect("ordered task has a number run");
                        widgets.push((
                            l.marker_start..number_end,
                            WidgetKind::Number { n: num },
                        ));
                        widgets.push((
                            number_end..l.content_start,
                            WidgetKind::Checkbox { checked },
                        ));
                    }
                }
            }
        }
        _ => {}
    }

    process_inline_content(
        &text,
        content_start,
        line_start,
        reveal,
        note_ids,
        &mut conceals,
        &mut marks,
        &mut widgets,
    );

    // A paragraph that is solely one (unrevealed) image renders as a block
    // image widget — atomic for vertical motion, own height in the element.
    let block = if info.kind == BlockKind::Paragraph {
        sole_image_range(&text)
            .filter(|r| {
                !selection_touches_range(reveal, line_start + r.start, line_start + r.end)
            })
            .map(|_| BlockRole::Image)
    } else {
        None
    };

    conceals.sort_by_key(|r| r.start);
    let spans = clip_marks(&marks, &conceals);
    let elements = mark_elements(&marks, &conceals, &widgets);
    LineDecor {
        line_style,
        conceals,
        widgets,
        spans,
        elements,
        block,
        code_lang: None,
    }
}

/// The byte range of the single `![alt](src)` image when the line contains
/// nothing else (modulo whitespace) — the block-image widget case.
pub(crate) fn sole_image_range(text: &str) -> Option<Range<usize>> {
    if !text.trim_start().starts_with("![") {
        return None;
    }
    match find_images(text).as_slice() {
        [only]
            if text[..only.range.start].trim().is_empty()
                && text[only.range.end..].trim().is_empty() =>
        {
            Some(only.range.clone())
        }
        _ => None,
    }
}

/// The single-char edit that toggles the FIRST `[ ]`/`[x]`/`[X]` on the
/// line — a verbatim port of `TaskCheckboxWidget.toggleCheckbox` (the TS
/// matches `/\[([ xX])\]/` against the whole line text). Returns the
/// line-local byte offset of the state char and its replacement, or `None`
/// when the line has no checkbox.
pub fn checkbox_toggle_edit(line_text: &str) -> Option<(usize, char)> {
    let b = line_text.as_bytes();
    for i in 0..b.len().saturating_sub(2) {
        if b[i] == b'[' && b[i + 2] == b']' {
            match b[i + 1] {
                b' ' => return Some((i + 1, 'x')),
                b'x' | b'X' => return Some((i + 1, ' ')),
                _ => {}
            }
        }
    }
    None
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

    // Interior content lines carry the fence language for paint-time syntax
    // highlighting; the opener/closer marker lines do not (None => no coloring).
    let code_lang = if line == region.open_line || is_closing {
        None
    } else {
        Some(region.lang.clone().unwrap_or_default())
    };

    LineDecor {
        line_style: Some(LineStyle::CodeBlock(pos)),
        conceals,
        widgets,
        code_lang,
        ..Default::default()
    }
}

/// An inline `[text](url)` link or `![alt](url)` image, in line-local bytes.
struct BracketLink {
    /// Full span (`[`/`![` through the closing `)`).
    range: Range<usize>,
    /// The bracketed text/alt (between `[`/`![` and `]`).
    text: Range<usize>,
}

/// Match `[...]( ... )` starting at the `[` byte `lb`. Text allows nested
/// balanced `[]`; the URL allows nested balanced `()` (Colab/Wikipedia links).
/// Returns `(rbracket, rparen)` byte offsets, or `None` if it doesn't close.
fn match_bracket_pair(b: &[u8], lb: usize) -> Option<(usize, usize)> {
    let n = b.len();
    let mut depth = 1usize;
    let mut i = lb + 1;
    while i < n {
        match b[i] {
            b'\\' if i + 1 < n => i += 2,
            b'\n' => return None,
            b'[' => {
                depth += 1;
                i += 1;
            }
            b']' => {
                depth -= 1;
                if depth == 0 {
                    break;
                }
                i += 1;
            }
            _ => i += 1,
        }
    }
    if depth != 0 {
        return None;
    }
    let rbracket = i;
    if b.get(rbracket + 1) != Some(&b'(') {
        return None;
    }
    let mut pdepth = 1usize;
    let mut j = rbracket + 2;
    while j < n {
        match b[j] {
            b'\\' if j + 1 < n => j += 2,
            b'\n' => return None,
            b'(' => {
                pdepth += 1;
                j += 1;
            }
            b')' => {
                pdepth -= 1;
                if pdepth == 0 {
                    break;
                }
                j += 1;
            }
            _ => j += 1,
        }
    }
    if pdepth != 0 {
        return None;
    }
    Some((rbracket, j))
}

/// Find inline links `[text](url)` (not images, not wikilinks). Line-local.
fn find_links(text: &str) -> Vec<BracketLink> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if b[i] == b'[' {
            // `[[` is a wikilink; `![` is an image — both handled elsewhere.
            let is_wikilink = i + 1 < n && b[i + 1] == b'[';
            let is_image = i > 0 && b[i - 1] == b'!';
            if !is_wikilink && !is_image {
                if let Some((rbracket, rparen)) = match_bracket_pair(b, i) {
                    out.push(BracketLink {
                        range: i..rparen + 1,
                        text: i + 1..rbracket,
                    });
                    i = rparen + 1;
                    continue;
                }
            }
        }
        i += 1;
    }
    out
}

/// Find inline/block images `![alt](url)`. Line-local.
fn find_images(text: &str) -> Vec<BracketLink> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < n {
        if b[i] == b'!' && b[i + 1] == b'[' {
            if let Some((rbracket, rparen)) = match_bracket_pair(b, i + 1) {
                out.push(BracketLink {
                    range: i..rparen + 1,
                    text: i + 2..rbracket,
                });
                i = rparen + 1;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// Whether the char immediately before byte `i` is whitespace (`#`-tag left
/// boundary). `i >= 1`.
fn prev_char_is_ws(s: &str, i: usize) -> bool {
    let b = s.as_bytes();
    let mut k = i - 1;
    while k > 0 && (b[k] & 0xC0) == 0x80 {
        k -= 1;
    }
    s[k..i].chars().next().is_some_and(char::is_whitespace)
}

/// Positions of `#tag` tokens in `text` (line-local). Mirrors the boundary
/// rules of `futo_notes_model::tags::tag_regex_matches`; used only to POSITION
/// the `cm-md-tag` decoration. The authoritative tag LIST (dedup / normalize /
/// code-masking across the whole note) stays in the model crate — the harness
/// asserts that list via `extract_tags`, and code masking here comes from the
/// caller filtering out `#` inside code spans / fenced blocks.
fn scan_tag_positions(text: &str) -> Vec<Range<usize>> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if b[i] != b'#' {
            i += 1;
            continue;
        }
        if !(i == 0 || prev_char_is_ws(text, i)) {
            i += 1;
            continue;
        }
        let name_start = i + 1;
        if name_start >= n || !b[name_start].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let mut j = name_start + 1;
        while j < n && (b[j].is_ascii_alphanumeric() || b[j] == b'_' || b[j] == b'-') {
            j += 1;
        }
        let right_ok = match text[j..].chars().next() {
            None => true,
            Some(c) => {
                c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '}' | ']')
            }
        };
        if (j - name_start) <= futo_notes_model::tags::MAX_TAG_LENGTH && right_ok {
            out.push(i..j);
        }
        i = j;
    }
    out
}

/// Process inline constructs over `text[content_start..]`: code spans,
/// emphasis/strong/strike, links, images, wikilinks, tags. All emitted ranges
/// are LINE-LOCAL; reveal comparisons add `line_start`. Precedence: code masks
/// everything; a wikilink folds any inner construct into its title; images and
/// links suppress emphasis that falls inside them.
#[allow(clippy::too_many_arguments)]
fn process_inline_content(
    text: &str,
    content_start: usize,
    line_start: usize,
    reveal: &RevealState,
    note_ids: &[String],
    conceals: &mut Vec<Range<usize>>,
    marks: &mut Vec<Mark>,
    widgets: &mut Vec<(Range<usize>, WidgetKind)>,
) {
    if content_start >= text.len() {
        return;
    }
    let content = &text[content_start..];
    let shift = |r: &Range<usize>| (r.start + content_start)..(r.end + content_start);

    let spans = parse_inline(content);
    let code_ranges: Vec<Range<usize>> = spans
        .iter()
        .filter(|s| s.kind == InlineKind::Code)
        .map(|s| shift(&s.range))
        .collect();
    let in_code = |pos: usize| code_ranges.iter().any(|c| c.contains(&pos));

    // Wikilinks fold inner constructs into the title but lose to a code span
    // that contains their opening `[[`.
    let wikilinks: Vec<_> = futo_notes_model::find_wikilinks(content)
        .into_iter()
        .map(|w| futo_notes_model::wikilinks::WikilinkOccurrence {
            start: w.start + content_start,
            end: w.end + content_start,
            target: w.target,
        })
        .filter(|w| !in_code(w.start))
        .collect();
    let inside_wikilink =
        |r: &Range<usize>| wikilinks.iter().any(|w| w.start <= r.start && r.end <= w.end);

    let images: Vec<BracketLink> = find_images(content)
        .into_iter()
        .map(|im| BracketLink {
            range: shift(&im.range),
            text: shift(&im.text),
        })
        .filter(|im| !in_code(im.range.start) && !inside_wikilink(&im.range))
        .collect();
    let inside_image = |r: &Range<usize>| {
        images
            .iter()
            .any(|im| im.range.start <= r.start && r.end <= im.range.end)
    };

    let links: Vec<BracketLink> = find_links(content)
        .into_iter()
        .map(|lk| BracketLink {
            range: shift(&lk.range),
            text: shift(&lk.text),
        })
        .filter(|lk| {
            !in_code(lk.range.start) && !inside_wikilink(&lk.range) && !inside_image(&lk.range)
        })
        .collect();

    // ── Emphasis / strong / strike / code ──
    for span in &spans {
        let range = shift(&span.range);
        // Wikilinks and images fold inner emphasis into their content.
        if span.kind != InlineKind::Code && (inside_wikilink(&range) || inside_image(&range)) {
            continue;
        }
        let revealed = selection_touches_range(reveal, line_start + range.start, line_start + range.end);
        let (content_style, marker_style) = match span.kind {
            InlineKind::Emphasis => (StyleKind::Emphasis, StyleKind::EmphasisMarker),
            InlineKind::Strong => (StyleKind::Strong, StyleKind::StrongMarker),
            InlineKind::Strikethrough => (StyleKind::Strikethrough, StyleKind::StrikethroughMarker),
            InlineKind::Code => (StyleKind::InlineCode, StyleKind::CodeMarker),
        };
        let open = shift(&span.open_marker);
        let close = shift(&span.close_marker);
        if !revealed {
            conceals.push(open);
            conceals.push(close);
        } else {
            for marker in [open, close] {
                marks.push(Mark {
                    range: marker.clone(),
                    style: marker_style.clone(),
                    attrs: vec![],
                });
                if span.kind != InlineKind::Code {
                    marks.push(Mark {
                        range: marker,
                        style: content_style.clone(),
                        attrs: vec![],
                    });
                }
            }
        }
        marks.push(Mark {
            range: shift(&span.content()),
            style: content_style,
            attrs: vec![],
        });
    }

    // ── Links `[text](url)` ──
    for lk in &links {
        let revealed =
            selection_touches_range(reveal, line_start + lk.range.start, line_start + lk.range.end);
        if !revealed {
            // Hide the brackets and the URL; show only the link text.
            conceals.push(lk.range.start..lk.text.start); // `[`
            conceals.push(lk.text.end..lk.range.end); // `](url)`
        }
        // The URL rides along as an attr so the element layer can emit
        // `OpenUrl` on click without re-parsing (harness attr checks only
        // look at asserted keys, so the extra attr is inert there).
        let url = text[lk.text.end + 2..lk.range.end - 1]
            .split_whitespace()
            .next()
            .unwrap_or("")
            .to_string();
        marks.push(Mark {
            range: lk.text.clone(),
            style: StyleKind::Link,
            attrs: vec![("data-url".into(), url)],
        });
    }

    // ── Images `![alt](url)` ──
    for im in &images {
        let revealed = selection_touches_range(
            reveal,
            line_start + im.range.start,
            line_start + im.range.end,
        );
        if !revealed {
            let alt = text[im.text.clone()].to_string();
            let src = text[im.text.end + 2..im.range.end - 1]
                .split_whitespace()
                .next()
                .unwrap_or("")
                .to_string();
            widgets.push((im.range.clone(), WidgetKind::Image { alt, src }));
        }
        // When revealed the raw source shows through (no widget, no conceal).
    }

    // ── Wikilinks `[[target]]` ──
    for w in &wikilinks {
        let revealed = selection_touches_range(reveal, line_start + w.start, line_start + w.end);
        // TS parity (liveMarkdownTransform + spec editor.md): the WHOLE inner
        // text is the target — `[[target|alias]]` resolves on "target|alias"
        // verbatim (there is no alias splitting; the spec pins this via the
        // relink rules). Display is the shortest unique path suffix of the
        // resolved id; a broken link displays its raw title.
        let title = w.target.as_str();
        let resolved = futo_notes_model::resolve_wikilink(title, note_ids);
        let broken = resolved.is_none();
        let display = match &resolved {
            Some(id) => futo_notes_model::shortest_unique_suffix(id, note_ids),
            None => title.to_string(),
        };
        if !revealed {
            conceals.push(w.start..w.start + 2);
            conceals.push(w.end - 2..w.end);
            // When the display text differs from the on-disk title, swap the
            // title for a substitution widget (the TS WikilinkDisplayWidget);
            // revealing the link shows the raw text so editing stays
            // predictable.
            if display != title {
                widgets.push((
                    w.start + 2..w.end - 2,
                    WidgetKind::WikilinkDisplay {
                        display,
                        target: title.to_string(),
                        broken,
                    },
                ));
                continue;
            }
        }
        marks.push(Mark {
            range: w.start + 2..w.end - 2,
            style: StyleKind::Wikilink { broken },
            attrs: vec![("data-wikilink".into(), title.to_string())],
        });
    }

    // ── Tags `#tag` ──
    for raw in scan_tag_positions(content) {
        let range = shift(&raw);
        if in_code(range.start) || inside_wikilink(&range) {
            continue;
        }
        marks.push(Mark {
            range,
            style: StyleKind::Tag,
            attrs: vec![],
        });
    }

    // ── Autolinks: bare / `<…>` URLs (`https://…`, `http://…`, `www.…`) ──
    // Styled cm-md-link cm-md-autolink and clickable (the URL rides along as a
    // `data-url` attr, `www.`-normalized, so the element emits OpenUrl exactly
    // as it does for `[text](url)`). NOT concealed — the URL is its own visible
    // text. Skipped inside code spans, markdown-link URLs, images, and
    // wikilinks (fenced code is already excluded — those lines never reach
    // here). Port of the desktop `autoLinkHighlight` view plugin (divergence
    // D3).
    for al in crate::parse::inline::find_autolinks(content) {
        let range = shift(&al.range);
        let in_link = links
            .iter()
            .any(|lk| lk.range.start <= range.start && range.end <= lk.range.end);
        if in_code(range.start) || inside_wikilink(&range) || inside_image(&range) || in_link {
            continue;
        }
        marks.push(Mark {
            range,
            style: StyleKind::Autolink,
            attrs: vec![("data-url".into(), al.url)],
        });
    }
}

/// Split `range` around every intersecting range in `replaced`. Returns the
/// surviving sub-ranges, in order.
fn split_around(range: &Range<usize>, replaced: &[Range<usize>]) -> Vec<Range<usize>> {
    let mut parts = vec![range.clone()];
    for r in replaced {
        if r.end <= range.start || r.start >= range.end {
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
    parts.retain(|p| p.start < p.end);
    parts
}

/// The CM6 DOM shape: ONE element per mark piece, where a mark splits only
/// around REPLACED ranges (conceals + widget substitutions — a replacement
/// breaks the surrounding span into siblings in the DOM). Overlapping marks
/// NEST rather than split each other (a `#tag` inside a task item leaves one
/// `.cm-md-task` element with a `.cm-md-tag` child), so this is what the
/// fixture harness counts — never the flattened [`LineDecor::spans`].
fn mark_elements(
    marks: &[Mark],
    conceals: &[Range<usize>],
    widgets: &[(Range<usize>, WidgetKind)],
) -> Vec<StyleSpan> {
    let mut replaced: Vec<Range<usize>> = conceals.to_vec();
    replaced.extend(widgets.iter().map(|(r, _)| r.clone()));
    replaced.sort_by_key(|r| r.start);

    let mut out = Vec::new();
    for mark in marks {
        if mark.range.start >= mark.range.end {
            continue;
        }
        for piece in split_around(&mark.range, &replaced) {
            out.push(StyleSpan {
                range: piece,
                styles: vec![mark.style.clone()],
                attrs: mark.attrs.clone(),
            });
        }
    }
    // Document order (emission order preserved at equal starts).
    out.sort_by_key(|s| s.range.start);
    out
}

/// Port of `clipMark` + CM6 span building: split every mark around the
/// concealed ranges, then cut the results into atomic intervals at every
/// boundary. Each interval carries the styles (in emission order) and the
/// merged attrs of the marks covering it.
fn clip_marks(marks: &[Mark], conceals: &[Range<usize>]) -> Vec<StyleSpan> {
    let mut pieces: Vec<Mark> = Vec::new();
    for mark in marks {
        if mark.range.start >= mark.range.end {
            continue;
        }
        for p in split_around(&mark.range, conceals) {
            pieces.push(Mark {
                range: p,
                style: mark.style.clone(),
                attrs: mark.attrs.clone(),
            });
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
        decor_with_ids(text, reveal, line, &[])
    }

    fn decor_with_ids(text: &str, reveal: RevealState, line: usize, ids: &[String]) -> LineDecor {
        let buf = Buffer::new(text);
        let blocks = BlockMap::build(&buf);
        line_decorations(&buf, &blocks, line, &reveal, ids)
    }

    fn has_style(d: &LineDecor, style: &StyleKind) -> usize {
        d.spans.iter().filter(|s| s.styles.contains(style)).count()
    }

    fn widget_count(d: &LineDecor, want: &WidgetKind) -> usize {
        d.widgets
            .iter()
            .filter(|(_, w)| std::mem::discriminant(w) == std::mem::discriminant(want))
            .count()
    }

    #[test]
    fn link_conceals_url_and_brackets() {
        let d = decor("Check out [example](https://example.com) here.", RevealState::blurred(), 0);
        // `[` and `](url)` concealed; the text stays styled cm-md-link.
        assert_eq!(has_style(&d, &StyleKind::Link), 1);
        let link_span = d.spans.iter().find(|s| s.styles.contains(&StyleKind::Link)).unwrap();
        assert_eq!(&"Check out [example](https://example.com) here."[link_span.range.clone()], "example");
    }

    #[test]
    fn link_with_balanced_parens_in_url() {
        let md = "[nb](https://x.com/(4B)_v.ipynb)";
        let d = decor(md, RevealState::blurred(), 0);
        // The whole `](...)` incl. the inner `(4B)` is concealed; text = "nb".
        let link_span = d.spans.iter().find(|s| s.styles.contains(&StyleKind::Link)).unwrap();
        assert_eq!(&md[link_span.range.clone()], "nb");
    }

    #[test]
    fn link_reveals_raw_on_caret() {
        let d = decor("Click [here](https://example.com) now.", RevealState::caret(9), 0);
        assert!(d.conceals.is_empty(), "revealed link keeps its source");
    }

    #[test]
    fn reference_link_is_not_an_inline_link() {
        // `[text][ref]` has no `](` → not decorated as a link.
        let d = decor("See [Anthropic][anth] for more.", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Link), 0);
    }

    #[test]
    fn autolinks_styled_clickable_and_masked() {
        // Divergence D3. Bare URL: styled cm-md-link cm-md-autolink, carries a
        // data-url attr, and is NOT concealed (the URL is its own visible text).
        let md = "Visit https://example.com now";
        let d = decor(md, RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Autolink), 1);
        assert!(d.conceals.is_empty(), "autolink is styled, never concealed");
        let span = d
            .spans
            .iter()
            .find(|s| s.styles.contains(&StyleKind::Autolink))
            .unwrap();
        assert_eq!(&md[span.range.clone()], "https://example.com");
        assert_eq!(
            span.attrs.iter().find(|(k, _)| k == "data-url").map(|(_, v)| v.as_str()),
            Some("https://example.com")
        );

        // `www.` normalizes to `https://…` in the click target.
        let d = decor("try www.example.com", RevealState::blurred(), 0);
        let span = d
            .spans
            .iter()
            .find(|s| s.styles.contains(&StyleKind::Autolink))
            .unwrap();
        assert_eq!(
            span.attrs.iter().find(|(k, _)| k == "data-url").map(|(_, v)| v.as_str()),
            Some("https://www.example.com")
        );

        // A URL inside inline code is NOT an autolink.
        let d = decor("code `https://example.com` here", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Autolink), 0);

        // A `[text](url)` link's URL is not double-styled as an autolink.
        let d = decor("[home](https://example.com)", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Autolink), 0);
        assert_eq!(has_style(&d, &StyleKind::Link), 1);
    }

    #[test]
    fn image_hidden_as_widget_when_blurred() {
        let d = decor("![alt](https://example.com/x.png)", RevealState::blurred(), 0);
        let image = WidgetKind::Image {
            alt: String::new(),
            src: String::new(),
        };
        assert_eq!(widget_count(&d, &image), 1);
        // Not mistaken for a link.
        assert_eq!(has_style(&d, &StyleKind::Link), 0);
        // A line that is ONLY the image renders as a block image widget.
        assert_eq!(d.block, Some(BlockRole::Image));
        // Inline (text around it): still a widget, but not a block line.
        let d = decor("before ![alt](x.png) after", RevealState::blurred(), 0);
        assert_eq!(widget_count(&d, &image), 1);
        assert_eq!(d.block, None);
    }

    #[test]
    fn blockquote_markers_conceal_or_dim() {
        // Blurred: marker concealed, no QuoteMarker span, quote line style.
        let d = decor("> Quote text", RevealState::blurred(), 0);
        assert_eq!(d.line_style, Some(LineStyle::Quote { depth: 1 }));
        assert_eq!(d.conceals, vec![0..2]);
        assert_eq!(has_style(&d, &StyleKind::QuoteMarker { level: 1 }), 0);
        // Caret on the line: marker DIMMED (not concealed).
        let d = decor("> Quote text", RevealState::caret(5), 0);
        assert!(d.conceals.is_empty());
        assert_eq!(has_style(&d, &StyleKind::QuoteMarker { level: 1 }), 1);
    }

    #[test]
    fn nested_blockquote_depth() {
        let buf = Buffer::new("> Outer\n> > Inner");
        let blocks = BlockMap::build(&buf);
        let l0 = line_decorations(&buf, &blocks, 0, &RevealState::blurred(), &[]);
        let l1 = line_decorations(&buf, &blocks, 1, &RevealState::blurred(), &[]);
        assert_eq!(l0.line_style, Some(LineStyle::Quote { depth: 1 }));
        assert_eq!(l1.line_style, Some(LineStyle::Quote { depth: 2 }));
    }

    #[test]
    fn atx_heading_nested_in_blockquote() {
        // `> # Quoted heading` (divergence D2): the `>` and `#` conceal, the
        // heading text gets cm-md-h*, and the line keeps its quote styling.
        let md = "> # Quoted heading";
        let d = decor(md, RevealState::blurred(), 0);
        assert_eq!(d.line_style, Some(LineStyle::Quote { depth: 1 }));
        // Both the `> ` and the `# ` markers are concealed.
        assert!(d.conceals.contains(&(0..2)), "quote marker concealed");
        assert!(d.conceals.contains(&(2..4)), "heading `# ` concealed");
        // The heading text is styled as an H1.
        assert_eq!(has_style(&d, &StyleKind::HeadingText(1)), 1);
        let h = d
            .spans
            .iter()
            .find(|s| s.styles.contains(&StyleKind::HeadingText(1)))
            .unwrap();
        assert_eq!(&md[h.range.clone()], "Quoted heading");

        // Levels beyond H1 work too.
        let d = decor("> ### Deep", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::HeadingText(3)), 1);

        // Caret on the line reveals both markers dimmed (no conceal).
        let d = decor(md, RevealState::caret(6), 0);
        assert!(d.conceals.is_empty(), "revealed line keeps its markers");
        assert_eq!(has_style(&d, &StyleKind::HeadingMarker(1)), 1);
        assert_eq!(has_style(&d, &StyleKind::QuoteMarker { level: 1 }), 1);

        // A non-heading quote is unaffected (no false ATX match).
        let d = decor("> just text", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::HeadingText(1)), 0);
    }

    #[test]
    fn bullet_widget_and_marker_reveal() {
        // Blurred/content: bullet widget replaces `-`, content styled ul-item.
        let d = decor("- Hello world", RevealState::blurred(), 0);
        assert_eq!(widget_count(&d, &WidgetKind::Bullet { depth: 0 }), 1);
        assert_eq!(has_style(&d, &StyleKind::UlItem), 1);
        // Caret within the marker (ch 0): reveal raw `-`, no bullet widget.
        let d = decor("- Hello world", RevealState::caret(0), 0);
        assert_eq!(widget_count(&d, &WidgetKind::Bullet { depth: 0 }), 0);
        assert_eq!(has_style(&d, &StyleKind::InlineMarker), 1);
    }

    #[test]
    fn task_checkbox_and_content() {
        let d = decor("- [ ] Buy milk", RevealState::blurred(), 0);
        assert_eq!(widget_count(&d, &WidgetKind::Checkbox { checked: false }), 1);
        // No bullet widget for a task (whole marker replaced by the checkbox).
        assert_eq!(widget_count(&d, &WidgetKind::Bullet { depth: 0 }), 0);
        assert_eq!(has_style(&d, &StyleKind::TaskContent), 1);
        // Boundary: caret at content start (ch 6) still renders the checkbox.
        let d = decor("- [ ] Buy milk", RevealState::caret(6), 0);
        assert_eq!(widget_count(&d, &WidgetKind::Checkbox { checked: false }), 1);
        // Caret inside the marker (ch 2) reveals the raw source.
        let d = decor("- [ ] Buy milk", RevealState::caret(2), 0);
        assert_eq!(widget_count(&d, &WidgetKind::Checkbox { checked: false }), 0);
    }

    #[test]
    fn ordered_task_has_number_and_checkbox() {
        let d = decor("1. [x] First task done", RevealState::blurred(), 0);
        assert_eq!(widget_count(&d, &WidgetKind::Number { n: 1 }), 1);
        assert_eq!(widget_count(&d, &WidgetKind::Checkbox { checked: true }), 1);
        assert_eq!(has_style(&d, &StyleKind::TaskContent), 1);
    }

    #[test]
    fn tag_styled_but_not_in_code() {
        let d = decor("This is #important text.", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Tag), 1);
        // Inside inline code: no tag decoration.
        let d = decor("Use `#notATag` in code.", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Tag), 0);
    }

    #[test]
    fn wikilink_broken_unless_resolved() {
        let d = decor("Check [[my note]] here.", RevealState::blurred(), 0);
        assert_eq!(has_style(&d, &StyleKind::Wikilink { broken: true }), 1);
        // With the id present, the link resolves (not broken).
        let ids = vec!["my note".to_string()];
        let d = decor_with_ids("Check [[my note]] here.", RevealState::blurred(), 0, &ids);
        assert_eq!(has_style(&d, &StyleKind::Wikilink { broken: false }), 1);
    }

    #[test]
    fn header_tag_block_hidden_when_blurred_revealed_on_touch() {
        let buf = Buffer::new("#project #important\n\n# Heading");
        let blocks = BlockMap::build(&buf);
        // Blurred: line 0 concealed as a unit.
        let d = line_decorations(&buf, &blocks, 0, &RevealState::blurred(), &[]);
        assert_eq!(d.conceals, vec![0..19]);
        assert!(d.spans.is_empty());
        // Caret in the block: revealed, tags styled.
        let d = line_decorations(&buf, &blocks, 0, &RevealState::caret(3), &[]);
        assert!(d.conceals.is_empty());
        assert_eq!(has_style(&d, &StyleKind::Tag), 2);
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

    // ── M-E4: elements shape, block widgets, checkbox toggle ──

    fn element_count(d: &LineDecor, style: &StyleKind) -> usize {
        d.elements
            .iter()
            .filter(|s| s.styles.contains(style))
            .count()
    }

    #[test]
    fn elements_keep_nested_marks_whole_but_split_around_conceals() {
        // Tag inside a task: ONE task element (nesting), one tag element.
        let d = decor("- [x] Write spec #done", RevealState::blurred(), 0);
        assert_eq!(element_count(&d, &StyleKind::TaskContent), 1);
        assert_eq!(element_count(&d, &StyleKind::Tag), 1);
        // But the flattened spans split at the tag boundary (TextRun source).
        assert_eq!(has_style(&d, &StyleKind::TaskContent), 2);

        // Inner concealed markers DO split the outer mark into sibling
        // elements (a replacement breaks the span in the DOM).
        let d = decor("*italic **bold-italic** italic*", RevealState::blurred(), 0);
        assert_eq!(element_count(&d, &StyleKind::Emphasis), 3);
        assert_eq!(element_count(&d, &StyleKind::Strong), 1);
    }

    #[test]
    fn hr_is_block_widget_unless_revealed() {
        let d = decor("---", RevealState::blurred(), 0);
        assert_eq!(d.block, Some(BlockRole::Hr));
        assert_eq!(d.widgets, vec![(0..3, WidgetKind::Hr)]);
        // Caret on the line: raw, unstyled.
        let d = decor("---", RevealState::caret(1), 0);
        assert_eq!(d.block, None);
        assert!(d.widgets.is_empty());
        assert!(d.spans.is_empty());
    }

    #[test]
    fn table_region_first_line_carries_widget_rest_conceals() {
        let text = "| A | B |\n|---|---|\n| 1 | 2 |";
        let d = decor(text, RevealState::blurred(), 0);
        assert_eq!(d.block, Some(BlockRole::TableFirst));
        assert_eq!(d.widgets.len(), 1);
        match &d.widgets[0].1 {
            WidgetKind::Table(t) => {
                assert_eq!(t.headers.len(), 2);
                assert_eq!(t.rows.len(), 1);
            }
            other => panic!("expected table widget, got {other:?}"),
        }
        for line in 1..=2 {
            let d = decor(text, RevealState::blurred(), line);
            assert_eq!(d.block, Some(BlockRole::TableCont), "line {line}");
            assert!(!d.conceals.is_empty());
            assert!(d.widgets.is_empty());
        }
        // Reveal is region-scoped: caret on the BODY row dissolves the header
        // line's widget too.
        let caret_in_body = RevealState::caret(text.len() - 2);
        let d = decor(text, caret_in_body, 0);
        assert_eq!(d.block, None);
        assert!(d.widgets.is_empty());
    }

    #[test]
    fn checkbox_toggle_edit_matches_first_checkbox() {
        assert_eq!(checkbox_toggle_edit("- [ ] Buy milk"), Some((3, 'x')));
        assert_eq!(checkbox_toggle_edit("- [x] Done"), Some((3, ' ')));
        assert_eq!(checkbox_toggle_edit("- [X] Done"), Some((3, ' ')));
        assert_eq!(checkbox_toggle_edit("1. [ ] Task"), Some((4, 'x')));
        assert_eq!(checkbox_toggle_edit("no checkbox here"), None);
        // TS parity: the regex matches the FIRST [ ]/[x] anywhere on the line.
        assert_eq!(checkbox_toggle_edit("text [ ] later"), Some((6, 'x')));
    }

    #[test]
    fn sole_image_line_is_block_inline_image_is_not() {
        let d = decor("![alt](x.png)", RevealState::blurred(), 0);
        assert_eq!(d.block, Some(BlockRole::Image));
        let d = decor("before ![alt](x.png)", RevealState::blurred(), 0);
        assert_eq!(d.block, None);
        // Caret inside the image range reveals the raw source (no widget).
        let d = decor("![alt](x.png)", RevealState::caret(3), 0);
        assert_eq!(d.block, None);
        assert!(d.widgets.is_empty());
    }
}
