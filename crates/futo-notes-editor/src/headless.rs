//! Headless editor facade: the pure layers (buffer, display map, motion —
//! decorations from M-E2) behind one driver the markdown-spec fixture
//! harness and unit tests use. No gpui anywhere in this path.
//!
//! Wrap width matches the Playwright runner's spirit: the runner pins a
//! 420px editor; we pin a column budget for the deterministic MonoLayout.

use crate::buffer::Buffer;
use crate::display::map::DisplayMap;
use crate::display::wrap::{MonoLayout, TextLayout};
use crate::motion::{self, CursorState, VerticalDir};

/// Default column budget for fixtures. Chosen so the corpus's
/// `require_wrapped_start_line` paragraphs wrap (their sentences are
/// 60–200 chars).
pub const FIXTURE_WRAP_COLUMNS: f32 = 40.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
}

pub struct HeadlessEditor {
    buffer: Buffer,
    cursor: CursorState,
    focused: bool,
    wrap_width: f32,
    layout: MonoLayout,
}

impl HeadlessEditor {
    pub fn new(markdown: &str) -> Self {
        Self::with_wrap_width(markdown, FIXTURE_WRAP_COLUMNS)
    }

    pub fn with_wrap_width(markdown: &str, wrap_width: f32) -> Self {
        HeadlessEditor {
            buffer: Buffer::new(markdown),
            cursor: CursorState::at(0),
            focused: true,
            wrap_width,
            layout: MonoLayout,
        }
    }

    fn map(&self) -> DisplayMap<'_> {
        DisplayMap::new(&self.buffer, &self.layout, self.wrap_width)
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Place the cursor at fixture `{line, ch}` (ch clamps to line end —
    /// the corpus uses ch 999 for "end of line").
    pub fn set_cursor(&mut self, line: usize, ch: usize) {
        self.focused = true;
        self.cursor = CursorState::at(self.buffer.line_ch_to_byte(line, ch));
    }

    /// Blur (fixture `cursor: null`): reveal nothing, no cursor.
    pub fn blur(&mut self) {
        self.focused = false;
    }

    pub fn apply_move(&mut self, mv: Move) {
        let map = self.map();
        self.cursor = match mv {
            Move::Up => motion::move_vertical(&map, self.cursor, VerticalDir::Up),
            Move::Down => motion::move_vertical(&map, self.cursor, VerticalDir::Down),
            Move::Left => motion::move_left(&map, self.cursor),
            Move::Right => motion::move_right(&map, self.cursor),
            Move::Home => motion::move_home(&map, self.cursor),
            Move::End => motion::move_end(&map, self.cursor),
        };
    }

    pub fn cursor_line_ch(&self) -> (usize, usize) {
        self.buffer.byte_to_line_ch(self.cursor.offset)
    }

    /// Global visual row index (rows of all lines above + row within line).
    /// The fixture `vertical: up/down/same` checkpoints compare this across
    /// moves — the headless stand-in for the DOM runner's pixel `top`.
    pub fn visual_row_index(&self) -> usize {
        let map = self.map();
        let pt = map.point_for_offset(self.cursor.offset);
        let mut rows_above = 0;
        for line in 0..pt.line {
            rows_above += map.row_count(line);
        }
        rows_above + pt.row
    }

    pub fn row_count(&self, line: usize) -> usize {
        self.map().row_count(line)
    }

    /// Rendered text: display lines joined with newlines, per-line
    /// trailing whitespace trimmed (mirrors the DOM runner's innerText
    /// normalization). With no decorations yet this is the doc text.
    pub fn visible_text(&self) -> String {
        let map = self.map();
        (0..map.line_count())
            .map(|l| map.build_line(l).display_text.trim_end().to_string())
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapped_paragraph_movement_stays_in_line_and_moves_up() {
        // A wrapped paragraph: ArrowUp from the last row must stay in the
        // same logical line and move up one visual row — the plain-text
        // shape of the corpus's wrap-movement cases.
        let text = "I wrote a long sentence that should wrap across rows in a narrow editor pane today";
        let mut ed = HeadlessEditor::new(text);
        assert!(ed.row_count(0) >= 2, "start line must wrap");

        ed.set_cursor(0, 999); // end of line
        let row_before = ed.visual_row_index();
        ed.apply_move(Move::Up);
        let (line, _) = ed.cursor_line_ch();
        assert_eq!(line, 0, "stays in the wrapped logical line");
        assert!(ed.visual_row_index() < row_before, "moved up a visual row");
    }

    #[test]
    fn descend_through_blank_line_lands_at_line_start() {
        let mut ed = HeadlessEditor::new("alpha beta\n\ngamma");
        ed.set_cursor(0, 8);
        ed.apply_move(Move::Down); // onto the blank line
        assert_eq!(ed.cursor_line_ch(), (1, 0));
        ed.apply_move(Move::Down); // empty-line rule: land at START of gamma
        assert_eq!(ed.cursor_line_ch(), (2, 0));
    }

    #[test]
    fn ch_999_clamps_to_line_end() {
        let mut ed = HeadlessEditor::new("short");
        ed.set_cursor(0, 999);
        assert_eq!(ed.cursor_line_ch(), (0, 5));
    }
}
