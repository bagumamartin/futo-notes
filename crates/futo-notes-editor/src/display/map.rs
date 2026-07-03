//! DisplayMap: the buffer seen through the display layer. Answers "where
//! does doc offset X render" and "what doc offset is at (line, row, x)".
//!
//! M-E1 builds plain (undecorated) lines; the decoration engine replaces
//! [`DisplayMap::build_line`]'s body in M-E2 without changing this API. No
//! caching here — render-side caches key off `(buffer.revision, wrap_width)`.

use super::wrap::TextLayout;
use super::{DisplayLine, MapBias};
use crate::buffer::Buffer;

/// A position in display space: doc line, visual row within it, x within
/// the row (units per the [`TextLayout`] in use).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RowPoint {
    pub line: usize,
    pub row: usize,
    pub x: f32,
}

pub struct DisplayMap<'a> {
    pub buffer: &'a Buffer,
    pub layout: &'a dyn TextLayout,
    pub wrap_width: f32,
}

impl<'a> DisplayMap<'a> {
    pub fn new(buffer: &'a Buffer, layout: &'a dyn TextLayout, wrap_width: f32) -> Self {
        DisplayMap {
            buffer,
            layout,
            wrap_width,
        }
    }

    /// Build the display line for `line`. Plain in M-E1; decorated in M-E2+.
    pub fn build_line(&self, line: usize) -> DisplayLine {
        let text = self.buffer.line_text(line);
        let rows = self.layout.wrap(&text, self.wrap_width);
        DisplayLine::plain(line, text, rows)
    }

    pub fn line_count(&self) -> usize {
        self.buffer.len_lines()
    }

    /// Whether `line` renders as an atomic block widget (HR, image, table).
    /// Vertical motion skips these. Always false until M-E4.
    pub fn is_widget_line(&self, _line: usize) -> bool {
        false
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
}
