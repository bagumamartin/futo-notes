//! Text measurement + wrapping abstraction.
//!
//! Production implements [`TextLayout`] over gpui's text system (real font
//! metrics); the fixture harness uses [`MonoLayout`], a deterministic fake
//! (every char = 1 unit) so the 268-case suite — including wrapped-line
//! cursor-movement cases — runs headlessly and identically on every machine.

use std::ops::Range;

/// Measures and wraps ONE display line. All x values and `wrap_width` share
/// one unit system: pixels in production, columns in the fake.
pub trait TextLayout {
    /// Split `text` into visual rows no wider than `wrap_width`. Returns
    /// byte ranges covering `text` in order; must return at least one row
    /// (`0..len`, or `0..0` for empty text).
    fn wrap(&self, text: &str, wrap_width: f32) -> Vec<Range<usize>>;

    /// x of the caret before the char at `offset`, relative to its row's
    /// start (`row` is a byte range from `wrap`).
    fn x_in_row(&self, text: &str, row: Range<usize>, offset: usize) -> f32;

    /// Byte offset (within `row`) whose caret position is nearest `x`.
    fn offset_for_x(&self, text: &str, row: Range<usize>, x: f32) -> usize;
}

/// Deterministic monospace fake: every char is exactly 1 unit wide.
/// Greedy word wrap: break after the last space that fits (the breaking
/// space stays on the earlier row, browser-like); hard-break unbreakable
/// runs.
pub struct MonoLayout;

impl TextLayout for MonoLayout {
    fn wrap(&self, text: &str, wrap_width: f32) -> Vec<Range<usize>> {
        let max_cols = wrap_width.max(1.0) as usize;
        if text.is_empty() {
            return vec![0..0];
        }
        let mut rows = Vec::new();
        let mut row_start = 0usize;
        let mut col = 0usize;
        let mut last_break: Option<usize> = None; // byte offset AFTER a space

        for (ix, ch) in text.char_indices() {
            col += 1;
            if col > max_cols {
                let break_at = match last_break {
                    Some(after_space) if after_space > row_start => after_space,
                    _ => ix, // hard break before this char
                };
                rows.push(row_start..break_at);
                row_start = break_at;
                col = text[break_at..ix + ch.len_utf8()].chars().count();
                last_break = None;
            }
            if ch == ' ' {
                last_break = Some(ix + ch.len_utf8());
            }
        }
        rows.push(row_start..text.len());
        rows
    }

    fn x_in_row(&self, text: &str, row: Range<usize>, offset: usize) -> f32 {
        let offset = offset.clamp(row.start, row.end);
        text[row.start..offset].chars().count() as f32
    }

    fn offset_for_x(&self, text: &str, row: Range<usize>, x: f32) -> usize {
        let target = x.max(0.0).round() as usize;
        let mut count = 0usize;
        for (ix, _) in text[row.start..row.end].char_indices() {
            if count == target {
                return row.start + ix;
            }
            count += 1;
        }
        row.end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_text_is_one_empty_row() {
        assert_eq!(MonoLayout.wrap("", 10.0), vec![0..0]);
    }

    #[test]
    fn short_text_is_one_row() {
        assert_eq!(MonoLayout.wrap("hello", 10.0), vec![0..5]);
    }

    #[test]
    fn wraps_at_word_boundary() {
        // width 5: "aaa " + "bb " + "ccc" (break after the last fitting space).
        let rows = MonoLayout.wrap("aaa bb ccc", 5.0);
        assert_eq!(rows, vec![0..4, 4..7, 7..10]);
        // width 6: "bb ccc" fits in 6 cols → only two rows.
        let rows = MonoLayout.wrap("aaa bb ccc", 6.0);
        assert_eq!(rows, vec![0..4, 4..10]);
    }

    #[test]
    fn hard_breaks_unbreakable_runs() {
        let rows = MonoLayout.wrap("abcdefghij", 4.0);
        assert_eq!(rows, vec![0..4, 4..8, 8..10]);
    }

    #[test]
    fn rows_cover_text_exactly() {
        for width in [3.0, 5.0, 8.0, 30.0] {
            let text = "the quick brown fox jumps over the lazy dog";
            let rows = MonoLayout.wrap(text, width);
            assert_eq!(rows.first().unwrap().start, 0);
            assert_eq!(rows.last().unwrap().end, text.len());
            for pair in rows.windows(2) {
                assert_eq!(pair[0].end, pair[1].start, "contiguous rows at width {width}");
            }
        }
    }

    #[test]
    fn x_and_offset_roundtrip() {
        let text = "aaa bb ccc";
        let rows = MonoLayout.wrap(text, 5.0);
        let row = rows[1].clone(); // "bb "
        assert_eq!(MonoLayout.x_in_row(text, row.clone(), 5), 1.0);
        assert_eq!(MonoLayout.offset_for_x(text, row.clone(), 1.0), 5);
        // x beyond the row clamps to row end.
        assert_eq!(MonoLayout.offset_for_x(text, row, 99.0), 7);
    }
}
