//! DisplayMap: the buffer seen through the display layer. Answers "where
//! does doc offset X render" and "what doc offset is at (line, row, x)".
//!
//! With a decoration source attached ([`DisplayMap::decorated`]) each line
//! is built through the decoration layer: concealed markers collapse,
//! widget substitutions replace their source, and styled spans come out in
//! DISPLAY coordinates for the harness and the element to read. Without
//! one, lines are plain (M-E1 behavior, still used by plain-text tests).
//! No caching here — decorations are recomputed per query; render-side
//! caches key off `(buffer.revision, wrap_width)`.

use super::wrap::TextLayout;
use super::{DisplayLine, MapBias, SegKind, Segment};
use crate::buffer::Buffer;
use crate::decor::reveal::RevealState;
use crate::decor::{line_decorations, BlockRole, LineDecor, LineStyle, StyleKind, WidgetKind};
use crate::parse::block::BlockMap;
use std::ops::Range;

/// A position in display space: doc line, visual row within it, x within
/// the row (units per the [`TextLayout`] in use).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowPoint {
    pub line: usize,
    pub row: usize,
    pub x: f32,
}

/// One styled interval of a display line, in display byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplaySpan {
    pub range: Range<usize>,
    pub styles: Vec<StyleKind>,
    pub attrs: Vec<(String, String)>,
}

/// A widget substitution of a display line, in display byte offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayWidget {
    pub range: Range<usize>,
    pub kind: WidgetKind,
}

/// A display line plus its style outputs — what the fixture harness and
/// the editor element consume.
#[derive(Debug, Clone)]
pub struct RenderedLine {
    pub display: DisplayLine,
    pub line_style: Option<LineStyle>,
    /// Flattened atomic styled intervals (display offsets) — `TextRun` source.
    pub spans: Vec<DisplaySpan>,
    /// CM6-DOM-shaped elements (display offsets) — what the harness counts.
    pub elements: Vec<DisplaySpan>,
    pub widgets: Vec<DisplayWidget>,
    /// Set when the line renders as an atomic block widget (HR/table/image);
    /// vertical motion skips such lines and the element sizes them itself.
    pub block: Option<BlockRole>,
}

pub struct DecorSource<'a> {
    pub blocks: &'a BlockMap,
    pub reveal: RevealState,
    /// Note ids the wikilink resolver checks against (empty → all broken).
    pub note_ids: &'a [String],
}

pub struct DisplayMap<'a> {
    pub buffer: &'a Buffer,
    pub layout: &'a dyn TextLayout,
    pub wrap_width: f32,
    decor: Option<DecorSource<'a>>,
}

/// Build `(display_text, segments)` for one line from its decorations.
/// Shared by the headless path (rows from a [`TextLayout`]) and the gpui
/// element (rows from real shaping).
pub fn compose_display(text: &str, decor: &LineDecor) -> (String, Vec<Segment>) {
    compose_display_with(text, decor, WidgetKind::display_text)
}

/// [`compose_display`] with a custom widget-text projection. The element
/// layer shapes with [`WidgetKind::paint_text`] (checkboxes reserve glyph
/// space for the painted square); the fixture harness keeps
/// [`WidgetKind::display_text`] (DOM innerText parity).
pub fn compose_display_with(
    text: &str,
    decor: &LineDecor,
    widget_text: impl Fn(&WidgetKind) -> String,
) -> (String, Vec<Segment>) {
    let mut replaced: Vec<(Range<usize>, Option<String>)> = decor
        .conceals
        .iter()
        .map(|r| (r.clone(), None))
        .chain(
            decor
                .widgets
                .iter()
                .map(|(r, w)| (r.clone(), Some(widget_text(w)))),
        )
        .collect();
    if replaced.is_empty() {
        let len = text.len();
        return (
            text.to_string(),
            vec![Segment {
                doc: 0..len,
                display: 0..len,
                kind: SegKind::Verbatim,
            }],
        );
    }
    replaced.sort_by_key(|(r, _)| r.start);

    let mut segments = Vec::new();
    let mut out = String::new();
    let mut pos = 0usize;
    for (r, label) in replaced {
        let start = r.start.max(pos).min(text.len());
        let end = r.end.max(start).min(text.len());
        if start > pos {
            segments.push(Segment {
                doc: pos..start,
                display: out.len()..out.len() + (start - pos),
                kind: SegKind::Verbatim,
            });
            out.push_str(&text[pos..start]);
        }
        match label {
            None => segments.push(Segment {
                doc: start..end,
                display: out.len()..out.len(),
                kind: SegKind::Concealed,
            }),
            Some(l) => {
                let s = out.len();
                out.push_str(&l);
                segments.push(Segment {
                    doc: start..end,
                    display: s..out.len(),
                    kind: SegKind::Substituted,
                });
            }
        }
        pos = end;
    }
    if pos < text.len() {
        segments.push(Segment {
            doc: pos..text.len(),
            display: out.len()..out.len() + (text.len() - pos),
            kind: SegKind::Verbatim,
        });
        out.push_str(&text[pos..]);
    }
    (out, segments)
}

impl<'a> DisplayMap<'a> {
    pub fn new(buffer: &'a Buffer, layout: &'a dyn TextLayout, wrap_width: f32) -> Self {
        DisplayMap {
            buffer,
            layout,
            wrap_width,
            decor: None,
        }
    }

    pub fn decorated(
        buffer: &'a Buffer,
        layout: &'a dyn TextLayout,
        wrap_width: f32,
        blocks: &'a BlockMap,
        reveal: RevealState,
        note_ids: &'a [String],
    ) -> Self {
        DisplayMap {
            buffer,
            layout,
            wrap_width,
            decor: Some(DecorSource {
                blocks,
                reveal,
                note_ids,
            }),
        }
    }

    /// Build the display line for `line` with its style outputs.
    pub fn render_line(&self, line: usize) -> RenderedLine {
        let text = self.buffer.line_text(line);
        let Some(decor) = &self.decor else {
            let rows = self.layout.wrap(&text, self.wrap_width);
            return RenderedLine {
                display: DisplayLine::plain(line, text, rows),
                line_style: None,
                spans: Vec::new(),
                elements: Vec::new(),
                widgets: Vec::new(),
                block: None,
            };
        };

        let ld = line_decorations(self.buffer, decor.blocks, line, &decor.reveal, decor.note_ids);
        let (display_text, segments) = compose_display(&text, &ld);
        let rows = self.layout.wrap(&display_text, self.wrap_width);
        let display = DisplayLine {
            doc_line: line,
            display_text,
            segments,
            rows,
        };
        let to_display = |s: &crate::decor::StyleSpan| DisplaySpan {
            range: display.display_for_doc(s.range.start, MapBias::Start)
                ..display.display_for_doc(s.range.end, MapBias::End),
            styles: s.styles.clone(),
            attrs: s.attrs.clone(),
        };
        let spans = ld.spans.iter().map(to_display).collect();
        let elements = ld.elements.iter().map(to_display).collect();
        let widgets = ld
            .widgets
            .iter()
            .map(|(r, w)| DisplayWidget {
                range: display.display_for_doc(r.start, MapBias::Start)
                    ..display.display_for_doc(r.end, MapBias::End),
                kind: w.clone(),
            })
            .collect();
        RenderedLine {
            display,
            line_style: ld.line_style,
            spans,
            elements,
            widgets,
            block: ld.block,
        }
    }

    /// Build the display line for `line` (offset mapping + rows only).
    pub fn build_line(&self, line: usize) -> DisplayLine {
        self.render_line(line).display
    }

    pub fn line_count(&self) -> usize {
        self.buffer.len_lines()
    }

    /// Whether `line` renders as an atomic block widget (HR, any line of a
    /// table region, or a block image) under the CURRENT reveal state.
    /// Vertical motion skips these; a revealed widget line (raw markdown)
    /// is an ordinary text line again.
    pub fn is_widget_line(&self, line: usize) -> bool {
        let Some(decor) = &self.decor else {
            return false;
        };
        line_decorations(self.buffer, decor.blocks, line, &decor.reveal, decor.note_ids)
            .block
            .is_some()
    }

    pub fn is_empty_line(&self, line: usize) -> bool {
        self.buffer.line_text(line).is_empty()
    }

    /// Where a doc byte offset renders.
    pub fn point_for_offset(&self, offset: usize) -> RowPoint {
        let line = self.buffer.byte_to_line(offset);
        let dl = self.build_line(line);
        let local = offset.saturating_sub(self.buffer.line_start_byte(line));
        let display = dl.display_for_doc(local, MapBias::Start);
        let row_ix = dl.row_of_display(display);
        let x = self
            .layout
            .x_in_row(&dl.display_text, dl.rows[row_ix].clone(), display);
        RowPoint {
            line,
            row: row_ix,
            x,
        }
    }

    /// The doc byte offset nearest x on (line, row). Clamps row and x.
    pub fn offset_for_point(&self, line: usize, row: usize, x: f32) -> usize {
        let line = line.min(self.line_count().saturating_sub(1));
        let dl = self.build_line(line);
        let row = row.min(dl.rows.len().saturating_sub(1));
        let display = self
            .layout
            .offset_for_x(&dl.display_text, dl.rows[row].clone(), x);
        self.buffer.line_start_byte(line) + dl.doc_for_display(display)
    }

    pub fn row_count(&self, line: usize) -> usize {
        self.build_line(line).row_count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display::wrap::MonoLayout;

    #[test]
    fn point_roundtrip_on_wrapped_line() {
        let buf = Buffer::new("first\naaa bb ccc\nlast");
        let map = DisplayMap::new(&buf, &MonoLayout, 5.0);
        assert_eq!(map.row_count(1), 3); // "aaa " / "bb " / "ccc"

        // Offset of the first 'c' (doc line 1, local 7).
        let c_offset = buf.line_start_byte(1) + 7;
        let pt = map.point_for_offset(c_offset);
        assert_eq!((pt.line, pt.row, pt.x), (1, 2, 0.0));
        assert_eq!(map.offset_for_point(1, 2, 0.0), c_offset);
    }

    #[test]
    fn offset_for_point_clamps() {
        let buf = Buffer::new("ab");
        let map = DisplayMap::new(&buf, &MonoLayout, 80.0);
        assert_eq!(map.offset_for_point(9, 9, 99.0), 2);
    }

    #[test]
    fn decorated_line_conceals_heading_marker() {
        let buf = Buffer::new("# Hello");
        let blocks = BlockMap::build(&buf);
        let map = DisplayMap::decorated(
            &buf,
            &MonoLayout,
            80.0,
            &blocks,
            RevealState::blurred(),
            &[],
        );
        let rl = map.render_line(0);
        assert_eq!(rl.display.display_text, "Hello");
        assert_eq!(rl.line_style, Some(LineStyle::Heading(1)));
        assert_eq!(rl.spans.len(), 1);
        assert_eq!(rl.spans[0].range, 0..5); // display coords

        // Caret inside the concealed marker maps to display 0.
        assert_eq!(rl.display.display_for_doc(1, MapBias::Start), 0);
        assert_eq!(rl.display.doc_for_display(0), 2);
    }

    #[test]
    fn decorated_lang_fence_substitutes_label() {
        let buf = Buffer::new("```ruby\nx\n```");
        let blocks = BlockMap::build(&buf);
        let map = DisplayMap::decorated(
            &buf,
            &MonoLayout,
            80.0,
            &blocks,
            RevealState::blurred(),
            &[],
        );
        let rl = map.render_line(0);
        assert_eq!(rl.display.display_text, "Ruby");
        assert_eq!(rl.widgets.len(), 1);
        assert_eq!(rl.widgets[0].range, 0..4);
        assert_eq!(map.render_line(2).display.display_text, "");
    }
}
