//! The display layer: how document lines map to what's on screen.
//!
//! A [`DisplayLine`] is one document line after conceal/substitution
//! (`display_text`), with a [`Segment`] bimap connecting LINE-LOCAL doc byte
//! offsets to display byte offsets, plus visual row boundaries from wrapping.
//! In M-E1 (plain text) every line is a single `Verbatim` segment; the
//! conceal machinery lands with the decoration engine (M-E2) but the offset
//! mapping is exercised from day one so nothing downstream assumes
//! doc == display.

pub mod map;
pub mod wrap;

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SegKind {
    /// Display text == doc text (linear offset mapping).
    Verbatim,
    /// Doc text hidden entirely (zero-width in display).
    Concealed,
    /// Doc text replaced by different display text (e.g. wikilink alias).
    Substituted,
    /// No doc text consumed; display space for an inline widget.
    WidgetSlot,
}

/// One mapping segment. `doc` is LINE-LOCAL (bytes from the doc line start,
/// newline excluded); `display` indexes into [`DisplayLine::display_text`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    pub doc: Range<usize>,
    pub display: Range<usize>,
    pub kind: SegKind,
}

/// Which side to land on when an offset falls inside a replaced range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MapBias {
    Start,
    End,
}

#[derive(Debug, Clone)]
pub struct DisplayLine {
    pub doc_line: usize,
    pub display_text: String,
    pub segments: Vec<Segment>,
    /// Visual rows: display-byte ranges, in order, covering `display_text`.
    /// Always at least one row (possibly empty for an empty line).
    pub rows: Vec<Range<usize>>,
}

impl DisplayLine {
    /// Plain passthrough line (no conceals), wrapped into `rows`.
    pub fn plain(doc_line: usize, text: String, rows: Vec<Range<usize>>) -> Self {
        let len = text.len();
        DisplayLine {
            doc_line,
            display_text: text,
            segments: vec![Segment {
                doc: 0..len,
                display: 0..len,
                kind: SegKind::Verbatim,
            }],
            rows,
        }
    }

    /// Map a line-local doc offset to a display offset.
    pub fn display_for_doc(&self, doc_offset: usize, bias: MapBias) -> usize {
        for seg in &self.segments {
            if seg.kind == SegKind::WidgetSlot {
                continue; // consumes no doc text
            }
            if doc_offset < seg.doc.start {
                return seg.display.start;
            }
            if seg.doc.contains(&doc_offset) || (doc_offset == seg.doc.end && seg.doc.is_empty()) {
                return match seg.kind {
                    SegKind::Verbatim => seg.display.start + (doc_offset - seg.doc.start),
                    _ => match bias {
                        MapBias::Start => seg.display.start,
                        MapBias::End => seg.display.end,
                    },
                };
            }
        }
        self.display_text.len()
    }

    /// Map a display offset back to a line-local doc offset. Offsets inside
    /// replaced/widget segments snap to the segment's doc edge nearest the
    /// display position (atomic-range behavior: the caret never lands inside).
    pub fn doc_for_display(&self, display_offset: usize) -> usize {
        for seg in &self.segments {
            if display_offset < seg.display.start {
                return seg.doc.start;
            }
            if seg.display.contains(&display_offset)
                || (display_offset == seg.display.end && seg.display.is_empty())
            {
                return match seg.kind {
                    SegKind::Verbatim => seg.doc.start + (display_offset - seg.display.start),
                    SegKind::WidgetSlot => seg.doc.start,
                    _ => {
                        // Snap to nearer edge by display midpoint.
                        let mid = seg.display.start + (seg.display.len() / 2);
                        if display_offset < mid {
                            seg.doc.start
                        } else {
                            seg.doc.end
                        }
                    }
                };
            }
        }
        self.segments.last().map(|s| s.doc.end).unwrap_or(0)
    }

    /// The row index containing `display_offset`. An offset exactly at a row
    /// boundary belongs to the LATER row (caret after the break sits at the
    /// start of the next visual row), except at end of line.
    pub fn row_of_display(&self, display_offset: usize) -> usize {
        for (ix, row) in self.rows.iter().enumerate() {
            if display_offset < row.end {
                return ix;
            }
        }
        self.rows.len().saturating_sub(1)
    }

    pub fn row_count(&self) -> usize {
        self.rows.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subst_line() -> DisplayLine {
        // doc:  "[[note]] x"  → display: "note x"
        // segs: [[  → concealed, note verbatim, ]] concealed, " x" verbatim
        DisplayLine {
            doc_line: 0,
            display_text: "note x".into(),
            segments: vec![
                Segment { doc: 0..2, display: 0..0, kind: SegKind::Concealed },
                Segment { doc: 2..6, display: 0..4, kind: SegKind::Verbatim },
                Segment { doc: 6..8, display: 4..4, kind: SegKind::Concealed },
                Segment { doc: 8..10, display: 4..6, kind: SegKind::Verbatim },
            ],
            rows: vec![0..6],
        }
    }

    #[test]
    fn plain_line_maps_identity() {
        let l = DisplayLine::plain(0, "hello".into(), vec![0..5]);
        assert_eq!(l.display_for_doc(3, MapBias::Start), 3);
        assert_eq!(l.doc_for_display(3), 3);
    }

    #[test]
    fn concealed_prefix_collapses() {
        let l = subst_line();
        assert_eq!(l.display_for_doc(0, MapBias::Start), 0); // inside [[ → 0
        assert_eq!(l.display_for_doc(1, MapBias::Start), 0);
        assert_eq!(l.display_for_doc(2, MapBias::Start), 0); // 'n'
        assert_eq!(l.display_for_doc(5, MapBias::Start), 3); // 'e'
        assert_eq!(l.display_for_doc(7, MapBias::End), 4);   // inside ]]
        assert_eq!(l.display_for_doc(9, MapBias::Start), 5); // 'x'
    }

    #[test]
    fn display_to_doc_snaps_out_of_concealed() {
        let l = subst_line();
        assert_eq!(l.doc_for_display(0), 2); // start of "note" → doc 'n'
        assert_eq!(l.doc_for_display(4), 8); // after "note" → doc after ]]
        assert_eq!(l.doc_for_display(6), 10);
    }

    #[test]
    fn row_lookup_prefers_later_row_at_boundary() {
        let l = DisplayLine::plain(0, "aaaa bbbb".into(), vec![0..5, 5..9]);
        assert_eq!(l.row_of_display(0), 0);
        assert_eq!(l.row_of_display(4), 0);
        assert_eq!(l.row_of_display(5), 1); // boundary → later row
        assert_eq!(l.row_of_display(9), 1); // end of line stays in last row
    }
}
