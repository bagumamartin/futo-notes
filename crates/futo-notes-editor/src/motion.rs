//! Cursor motion over the display map. Pure — the fixture harness drives
//! this headlessly.
//!
//! Ports the behaviors the spec + fixtures require:
//! - vertical motion moves by VISUAL row with a sticky goal x
//!   (`docs/spec/editor.md` "arrow up/down on wrapped line");
//! - from an EMPTY line, up/down lands at the adjacent line's START and
//!   resets the goal (`src/lib/cursorMotion.ts` `moveAcrossEmptyLine`);
//! - vertical motion never lands inside a block-widget line (HR/image/
//!   table) — it continues in the same direction (`editor.md` "arrowing
//!   past a block widget");
//! - Home/End are logical-line (fixture `wikilink-hides-after-moving-to-
//!   line-start` requires Home → ch 0).

use crate::display::map::DisplayMap;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CursorState {
    /// Doc byte offset.
    pub offset: usize,
    /// Sticky x for consecutive vertical moves.
    pub goal_x: Option<f32>,
}

impl CursorState {
    pub fn at(offset: usize) -> Self {
        CursorState {
            offset,
            goal_x: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerticalDir {
    Up,
    Down,
}

/// Next non-widget line from `line` (exclusive) in `dir`. `None` when we
/// run off the document.
fn next_line(map: &DisplayMap, line: usize, dir: VerticalDir) -> Option<usize> {
    let mut cursor = line;
    loop {
        cursor = match dir {
            VerticalDir::Up => cursor.checked_sub(1)?,
            VerticalDir::Down => {
                if cursor + 1 >= map.line_count() {
                    return None;
                }
                cursor + 1
            }
        };
        if !map.is_widget_line(cursor) {
            return Some(cursor);
        }
    }
}

pub fn move_vertical(map: &DisplayMap, cursor: CursorState, dir: VerticalDir) -> CursorState {
    let pt = map.point_for_offset(cursor.offset);

    // Empty-line rule: from an empty line, land at the adjacent line's
    // start and reset the goal (port of `moveAcrossEmptyLine`).
    if map.is_empty_line(pt.line) && cursor.offset == map.buffer.line_start_byte(pt.line) {
        if let Some(target) = next_line(map, pt.line, dir) {
            return CursorState::at(map.buffer.line_start_byte(target));
        }
        return cursor;
    }

    let goal = cursor.goal_x.unwrap_or(pt.x);

    // Move within the same logical line's rows when possible.
    match dir {
        VerticalDir::Up if pt.row > 0 => {
            return CursorState {
                offset: map.offset_for_point(pt.line, pt.row - 1, goal),
                goal_x: Some(goal),
            };
        }
        VerticalDir::Down if pt.row + 1 < map.row_count(pt.line) => {
            return CursorState {
                offset: map.offset_for_point(pt.line, pt.row + 1, goal),
                goal_x: Some(goal),
            };
        }
        _ => {}
    }

    // Cross to the adjacent (non-widget) line.
    let Some(target) = next_line(map, pt.line, dir) else {
        // Doc edge: clamp to doc start/end (CM6 behavior).
        return match dir {
            VerticalDir::Up => CursorState {
                offset: 0,
                goal_x: Some(goal),
            },
            VerticalDir::Down => CursorState {
                offset: map.buffer.len_bytes(),
                goal_x: Some(goal),
            },
        };
    };
    let edge_row = match dir {
        VerticalDir::Up => map.row_count(target).saturating_sub(1),
        VerticalDir::Down => 0,
    };
    CursorState {
        offset: map.offset_for_point(target, edge_row, goal),
        goal_x: Some(goal),
    }
}

/// One char left; crosses line boundaries. Clears the goal.
pub fn move_left(map: &DisplayMap, cursor: CursorState) -> CursorState {
    let rope = map.buffer.rope();
    let ch = rope.byte_to_char(cursor.offset.min(rope.len_bytes()));
    if ch == 0 {
        return CursorState::at(0);
    }
    CursorState::at(rope.char_to_byte(ch - 1))
}

/// One char right; crosses line boundaries. Clears the goal.
pub fn move_right(map: &DisplayMap, cursor: CursorState) -> CursorState {
    let rope = map.buffer.rope();
    let ch = rope.byte_to_char(cursor.offset.min(rope.len_bytes()));
    if ch >= rope.len_chars() {
        return CursorState::at(rope.len_bytes());
    }
    CursorState::at(rope.char_to_byte(ch + 1))
}

/// Logical line start.
pub fn move_home(map: &DisplayMap, cursor: CursorState) -> CursorState {
    let line = map.buffer.byte_to_line(cursor.offset);
    CursorState::at(map.buffer.line_start_byte(line))
}

/// Logical line end (before the newline).
pub fn move_end(map: &DisplayMap, cursor: CursorState) -> CursorState {
    let line = map.buffer.byte_to_line(cursor.offset);
    CursorState::at(map.buffer.line_end_byte(line))
}

/// `scrollIntoView` with `block: "nearest"` semantics (CM6 keeps the caret
/// visible on every edit/motion). Given the caret's vertical band
/// `[band_top, band_bottom]` and the current viewport `[current, current +
/// viewport]` — all in the SAME content coordinates/units — return the new
/// scroll offset that brings the band into view with the least movement:
///
/// - band above the viewport → align the band top (scroll up);
/// - band below the viewport → scroll down just enough to reveal the bottom,
///   but never past the band top (a band taller than the viewport top-aligns);
/// - already fully visible → unchanged.
///
/// Pure and gpui-free (plain `f32`). The caller clamps the result to the
/// scrollable range.
pub fn nearest_scroll(band_top: f32, band_bottom: f32, viewport: f32, current: f32) -> f32 {
    if band_top < current {
        band_top
    } else if band_bottom > current + viewport {
        (band_bottom - viewport).min(band_top)
    } else {
        current
    }
    .max(0.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;
    use crate::display::wrap::MonoLayout;

    fn map(buf: &Buffer) -> DisplayMap<'_> {
        DisplayMap::new(buf, &MonoLayout, 5.0)
    }

    #[test]
    fn vertical_moves_by_visual_row_within_wrapped_line() {
        let buf = Buffer::new("aaa bb ccc"); // rows: "aaa " "bb " "ccc"
        let m = map(&buf);
        // Start at the second 'c' (offset 8, row 2, x 1).
        let c1 = move_vertical(&m, CursorState::at(8), VerticalDir::Up);
        assert_eq!(buf.byte_to_line_ch(c1.offset), (0, 5)); // row 1 "bb " x1 → 'b'
        let c2 = move_vertical(&m, c1, VerticalDir::Up);
        assert_eq!(buf.byte_to_line_ch(c2.offset), (0, 1)); // row 0 "aaa " x1
    }

    #[test]
    fn goal_x_is_sticky_across_short_rows() {
        let buf = Buffer::new("aaaa\nb\ncccc");
        let m = DisplayMap::new(&buf, &MonoLayout, 80.0);
        // Start at line 0 ch 3.
        let start = CursorState::at(3);
        let down1 = move_vertical(&m, start, VerticalDir::Down);
        assert_eq!(buf.byte_to_line_ch(down1.offset), (1, 1)); // clamped to "b" end
        let down2 = move_vertical(&m, down1, VerticalDir::Down);
        assert_eq!(buf.byte_to_line_ch(down2.offset), (2, 3)); // goal restored
    }

    #[test]
    fn empty_line_rule_lands_at_adjacent_line_start() {
        let buf = Buffer::new("hello there\n\nworld");
        let m = DisplayMap::new(&buf, &MonoLayout, 80.0);
        let empty_start = buf.line_start_byte(1);
        // Up from the empty line → START of line 0 (not goal-x column).
        let up = move_vertical(&m, CursorState { offset: empty_start, goal_x: Some(7.0) }, VerticalDir::Up);
        assert_eq!(buf.byte_to_line_ch(up.offset), (0, 0));
        assert_eq!(up.goal_x, None);
        // Down from the empty line → START of line 2.
        let down = move_vertical(&m, CursorState::at(empty_start), VerticalDir::Down);
        assert_eq!(buf.byte_to_line_ch(down.offset), (2, 0));
    }

    #[test]
    fn doc_edges_clamp() {
        let buf = Buffer::new("abc\ndef");
        let m = DisplayMap::new(&buf, &MonoLayout, 80.0);
        let up = move_vertical(&m, CursorState::at(1), VerticalDir::Up);
        assert_eq!(up.offset, 0);
        let down = move_vertical(&m, CursorState::at(5), VerticalDir::Down);
        assert_eq!(down.offset, buf.len_bytes());
    }

    #[test]
    fn horizontal_crosses_newlines() {
        let buf = Buffer::new("ab\ncd");
        let m = DisplayMap::new(&buf, &MonoLayout, 80.0);
        let right = move_right(&m, CursorState::at(2)); // at end of "ab"
        assert_eq!(buf.byte_to_line_ch(right.offset), (1, 0));
        let left = move_left(&m, right);
        assert_eq!(buf.byte_to_line_ch(left.offset), (0, 2));
    }

    #[test]
    fn home_end_are_logical() {
        let buf = Buffer::new("aaa bb ccc"); // wrapped at width 5
        let m = map(&buf);
        let home = move_home(&m, CursorState::at(8));
        assert_eq!(home.offset, 0);
        let end = move_end(&m, CursorState::at(2));
        assert_eq!(end.offset, 10);
    }

    #[test]
    fn up_down_roundtrip_preserves_column_via_goal() {
        let buf = Buffer::new("one two three\nfour");
        let m = DisplayMap::new(&buf, &MonoLayout, 80.0);
        let start = CursorState::at(10); // line 0 ch 10
        let down = move_vertical(&m, start, VerticalDir::Down);
        let up = move_vertical(&m, down, VerticalDir::Up);
        assert_eq!(up.offset, 10);
    }

    // ── block:"nearest" scroll math ──

    #[test]
    fn nearest_scroll_leaves_visible_caret_untouched() {
        // Caret band [150,174] sits inside viewport [0,300] → no scroll.
        assert_eq!(nearest_scroll(150.0, 174.0, 300.0, 0.0), 0.0);
    }

    #[test]
    fn nearest_scroll_follows_caret_below_the_fold() {
        // Typing/Enter pushes the caret to y=[500,524] while viewport is
        // [0,300]: scroll down just enough to reveal the bottom (524-300).
        assert_eq!(nearest_scroll(500.0, 524.0, 300.0, 0.0), 224.0);
    }

    #[test]
    fn nearest_scroll_reveals_caret_above_the_fold() {
        // Arrow-up above the viewport top → align the band top.
        assert_eq!(nearest_scroll(100.0, 124.0, 300.0, 200.0), 100.0);
    }

    #[test]
    fn nearest_scroll_minimal_movement_not_recenter() {
        // Caret one line below the fold: scroll by exactly the overflow, not
        // to the middle. Viewport [100,400] (h=300), band [410,434] → 134.
        assert_eq!(nearest_scroll(410.0, 434.0, 300.0, 100.0), 134.0);
    }

    #[test]
    fn nearest_scroll_top_aligns_a_band_taller_than_viewport() {
        // A wrapped caret line taller than the viewport top-aligns rather
        // than oscillating between its edges.
        assert_eq!(nearest_scroll(0.0, 400.0, 300.0, 0.0), 0.0);
        assert_eq!(nearest_scroll(0.0, 400.0, 300.0, 50.0), 0.0);
    }

    #[test]
    fn nearest_scroll_never_returns_negative() {
        assert_eq!(nearest_scroll(0.0, 24.0, 300.0, 0.0), 0.0);
    }
}
