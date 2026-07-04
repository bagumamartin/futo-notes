//! Slash command menu state + placement (port of `editorUX/slashMenu.ts`).
//!
//! State model: the editor stores `Some(from)` (the doc offset of the typed
//! `/`) while the menu is open. Validity is re-derived from the buffer +
//! selection with the SAME rules as the TS `slashMenuField.update`:
//! - the selection must be a single caret strictly after the `/`;
//! - the `/` must still exist at `from`;
//! - the caret must not have crossed onto another line.
//!
//! `from` is mapped through every transaction (`mapPos` with before-bias);
//! any violation closes the menu, and an explicit Escape closes it too.

use crate::buffer::Buffer;

/// Anchor rect of the `/` character, in window coordinates.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnchorRect {
    pub top: f32,
    pub bottom: f32,
    pub left: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Size2 {
    pub width: f32,
    pub height: f32,
}

/// Port of `computeMenuPlacement`: prefer below the anchor; flip above when
/// the menu won't fit below AND there is more room above; clamp horizontally
/// so the right edge stays inside the viewport with an 8px margin.
pub fn compute_menu_placement(anchor: AnchorRect, menu: Size2, viewport: Size2) -> (f32, f32) {
    let gap = 4.0;
    let space_below = viewport.height - anchor.bottom;
    let space_above = anchor.top;

    let flip_above = space_below < menu.height + gap && space_above > space_below;
    let top = if flip_above {
        (anchor.top - menu.height - gap).max(gap)
    } else {
        anchor.bottom + gap
    };

    let margin = 8.0;
    let max_left = viewport.width - menu.width - margin;
    let left = anchor.left.min(max_left).max(margin);

    (top, left)
}

/// `canOpenAt`: `/` opens the menu only at a block start — everything before
/// the cursor on its line is whitespace.
pub fn can_open_at(buffer: &Buffer, from: usize) -> bool {
    let line = buffer.byte_to_line(from);
    let line_start = buffer.line_start_byte(line);
    buffer
        .slice(line_start..from)
        .chars()
        .all(char::is_whitespace)
}

/// The current query, when the menu state is still valid (the TS
/// `slashMenuField.update` + `getSlashQuery` combined). `None` = the menu
/// must close.
pub fn slash_query(buffer: &Buffer, from: usize, sel: (usize, usize)) -> Option<String> {
    let (anchor, head) = sel;
    // Selection must be a single caret after the slash.
    if anchor != head {
        return None;
    }
    if head <= from {
        return None;
    }
    // The `/` must still exist at `from`.
    if from >= buffer.len_bytes() {
        return None;
    }
    if buffer.slice(from..from + 1) != "/" {
        return None;
    }
    // The query must stay on the same line.
    let line = buffer.byte_to_line(from);
    if head > buffer.line_end_byte(line) {
        return None;
    }
    Some(buffer.slice(from + 1..head))
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIEWPORT: Size2 = Size2 {
        width: 1000.0,
        height: 800.0,
    };
    const MENU: Size2 = Size2 {
        width: 240.0,
        height: 300.0,
    };

    // ── computeMenuPlacement (slashMenu.test.ts) ──

    #[test]
    fn places_below_the_anchor_when_there_is_room() {
        let (top, left) = compute_menu_placement(
            AnchorRect { top: 100.0, bottom: 116.0, left: 50.0 },
            MENU,
            VIEWPORT,
        );
        assert_eq!(top, 120.0); // bottom + 4
        assert_eq!(left, 50.0);
    }

    #[test]
    fn flips_above_when_there_is_no_room_below() {
        let (top, _) = compute_menu_placement(
            AnchorRect { top: 700.0, bottom: 716.0, left: 50.0 },
            MENU,
            VIEWPORT,
        );
        assert_eq!(top, 700.0 - 300.0 - 4.0);
    }

    #[test]
    fn does_not_flip_when_below_space_is_sufficient() {
        let (top, _) = compute_menu_placement(
            AnchorRect { top: 250.0, bottom: 266.0, left: 50.0 },
            MENU,
            VIEWPORT,
        );
        assert_eq!(top, 270.0); // spaceBelow = 534 ≥ 304 → below
    }

    #[test]
    fn clamps_left_so_menu_never_overflows_right_edge() {
        let (_, left) = compute_menu_placement(
            AnchorRect { top: 100.0, bottom: 116.0, left: 900.0 },
            MENU,
            VIEWPORT,
        );
        assert_eq!(left, 752.0); // 1000 - 240 - 8
    }

    #[test]
    fn clamps_to_left_margin_when_anchor_is_negative() {
        let (_, left) = compute_menu_placement(
            AnchorRect { top: 100.0, bottom: 116.0, left: -50.0 },
            MENU,
            VIEWPORT,
        );
        assert_eq!(left, 8.0);
    }

    // ── state rules (slashMenuField tests) ──

    #[test]
    fn open_state_yields_empty_query_right_after_slash() {
        let buf = Buffer::new("/");
        assert_eq!(slash_query(&buf, 0, (1, 1)), Some(String::new()));
    }

    #[test]
    fn tracks_query_as_user_types_after_slash() {
        let buf = Buffer::new("/hea");
        assert_eq!(slash_query(&buf, 0, (4, 4)), Some("hea".into()));
    }

    #[test]
    fn closes_when_cursor_moves_before_the_slash() {
        let buf = Buffer::new("/a");
        assert_eq!(slash_query(&buf, 0, (0, 0)), None);
    }

    #[test]
    fn closes_when_the_slash_character_is_deleted() {
        let buf = Buffer::new("a");
        assert_eq!(slash_query(&buf, 0, (0, 0)), None);
        let empty = Buffer::new("");
        assert_eq!(slash_query(&empty, 0, (0, 0)), None);
    }

    #[test]
    fn closes_when_selection_is_not_a_caret() {
        let buf = Buffer::new("/abc");
        assert_eq!(slash_query(&buf, 0, (1, 3)), None);
    }

    #[test]
    fn closes_when_a_newline_is_crossed() {
        let buf = Buffer::new("/ab\ncd");
        assert_eq!(slash_query(&buf, 0, (5, 5)), None);
    }

    // ── trigger rules (inputHandler tests) ──

    #[test]
    fn opens_when_slash_typed_on_empty_line() {
        let buf = Buffer::new("/");
        assert!(can_open_at(&buf, 0));
    }

    #[test]
    fn does_not_open_mid_line() {
        let buf = Buffer::new("hello/");
        assert!(!can_open_at(&buf, 5));
    }

    #[test]
    fn opens_after_leading_whitespace() {
        let buf = Buffer::new("  /");
        assert!(can_open_at(&buf, 2));
    }
}
