//! Selection toolbar disclosure rules + placement (port of
//! `src/lib/editorUX/selectionToolbar.ts`).
//!
//! Shows on a non-empty SINGLE-LINE selection that is not inside code
//! (inline or fenced) and not inside a table region; Bold / Italic /
//! Strikethrough / Inline code / Link buttons dispatch the shared commands.
//! Anchored above the selection, flipping below when clipped.

use crate::buffer::Buffer;
use crate::commands::Command;
use crate::parse::block::BlockMap;
use crate::parse::inline::{parse_inline, InlineKind};
use crate::popups::slash_menu::{AnchorRect, Size2};

/// The toolbar's buttons, in order (`None` label = separator).
pub const TOOLBAR_BUTTONS: &[(&str, &str, Command)] = &[
    ("Bold", "Bold", Command::Bold),
    ("Italic", "Italic", Command::Italic),
    ("Strikethrough", "Strikethrough", Command::Strikethrough),
    ("Inline code", "Code", Command::InlineCode),
    ("Link", "Link", Command::Link),
];

/// Port of `isInsideCode`: true when `pos` sits inside a fenced code block
/// or inside an inline code span (markers included — the TS tree ancestors
/// include `CodeMark`).
pub fn is_inside_code(buffer: &Buffer, blocks: &BlockMap, pos: usize) -> bool {
    let pos = pos.min(buffer.len_bytes());
    let line = buffer.byte_to_line(pos);
    if blocks.line(line).fence_role.is_some() {
        return true;
    }
    let line_start = buffer.line_start_byte(line);
    let local = pos - line_start;
    let text = buffer.line_text(line);
    parse_inline(&text)
        .iter()
        .any(|s| s.kind == InlineKind::Code && s.range.start < local && local < s.range.end)
}

/// Port of `shouldShow`: non-empty single-line selection, outside code and
/// outside any table region.
pub fn should_show(buffer: &Buffer, blocks: &BlockMap, sel: (usize, usize)) -> bool {
    let (from, to) = (sel.0.min(sel.1), sel.0.max(sel.1));
    if from == to {
        return false;
    }
    let from_line = buffer.byte_to_line(from);
    let to_line = buffer.byte_to_line(to);
    if from_line != to_line {
        return false;
    }
    if blocks.table_region_at(from_line).is_some() {
        return false;
    }
    if is_inside_code(buffer, blocks, from) || is_inside_code(buffer, blocks, to) {
        return false;
    }
    true
}

/// Toolbar placement: above the selection by default (the TS tooltip has
/// `above: true`), flipping below when the space above is clipped
/// (`strictSide: false` equivalent). Clamps horizontally like the menu.
pub fn compute_toolbar_placement(anchor: AnchorRect, size: Size2, viewport: Size2) -> (f32, f32) {
    let gap = 6.0;
    let top = if anchor.top - size.height - gap < 0.0 {
        anchor.bottom + gap // clipped above → flip below
    } else {
        anchor.top - size.height - gap
    };
    let margin = 8.0;
    let max_left = viewport.width - size.width - margin;
    let left = anchor.left.min(max_left).max(margin);
    (top, left)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(doc: &str) -> (Buffer, BlockMap) {
        let buf = Buffer::new(doc);
        let blocks = BlockMap::build(&buf);
        (buf, blocks)
    }

    // ── isInsideCode (selectionToolbar.test.ts) ──

    #[test]
    fn is_true_inside_inline_code() {
        let doc = "a `code` b";
        let (buf, blocks) = ctx(doc);
        let pos = doc.find("code").unwrap() + 1;
        assert!(is_inside_code(&buf, &blocks, pos));
    }

    #[test]
    fn is_false_in_plain_prose() {
        let (buf, blocks) = ctx("plain text here");
        assert!(!is_inside_code(&buf, &blocks, 3));
    }

    #[test]
    fn is_true_inside_a_fenced_code_block() {
        let doc = "```\nconst x = 1;\n```";
        let (buf, blocks) = ctx(doc);
        let pos = doc.find("const").unwrap() + 2;
        assert!(is_inside_code(&buf, &blocks, pos));
    }

    // ── shouldShow ──

    #[test]
    fn shows_for_single_line_prose_selection() {
        let (buf, blocks) = ctx("hello world");
        assert!(should_show(&buf, &blocks, (0, 5)));
    }

    #[test]
    fn hides_for_empty_selection() {
        let (buf, blocks) = ctx("hello world");
        assert!(!should_show(&buf, &blocks, (3, 3)));
    }

    #[test]
    fn hides_for_multiline_selection() {
        let (buf, blocks) = ctx("one\ntwo");
        assert!(!should_show(&buf, &blocks, (1, 5)));
    }

    #[test]
    fn hides_inside_code() {
        let doc = "use `inline code` here";
        let (buf, blocks) = ctx(doc);
        let from = doc.find("inline").unwrap();
        assert!(!should_show(&buf, &blocks, (from, from + 6)));
    }

    #[test]
    fn hides_inside_table_region() {
        let doc = "| A | B |\n|---|---|\n| 1 | 2 |";
        let (buf, blocks) = ctx(doc);
        assert!(!should_show(&buf, &blocks, (2, 3)));
    }

    // ── placement ──

    #[test]
    fn anchors_above_the_selection() {
        let (top, left) = compute_toolbar_placement(
            AnchorRect { top: 300.0, bottom: 324.0, left: 40.0 },
            Size2 { width: 200.0, height: 36.0 },
            Size2 { width: 1000.0, height: 800.0 },
        );
        assert_eq!(top, 300.0 - 36.0 - 6.0);
        assert_eq!(left, 40.0);
    }

    #[test]
    fn flips_below_when_clipped_at_the_top() {
        let (top, _) = compute_toolbar_placement(
            AnchorRect { top: 10.0, bottom: 34.0, left: 40.0 },
            Size2 { width: 200.0, height: 36.0 },
            Size2 { width: 1000.0, height: 800.0 },
        );
        assert_eq!(top, 34.0 + 6.0);
    }
}
