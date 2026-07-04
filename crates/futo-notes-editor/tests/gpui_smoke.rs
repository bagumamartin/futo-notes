//! Real-pipeline smoke tier (macOS-gated). The headless conformance harness
//! drives the pure layers through the `MonoLayout` fake; this tier runs a
//! handful of representative fixtures through the REAL `MarkdownEditor` entity
//! in a test window — real gpui shaping (`NoopTextSystem`: a deterministic
//! 0.6em-per-char monospace shaper that wraps), the real `EditorElement`
//! prepaint/paint, the real input handler, and real action dispatch — to
//! validate that the fake is a faithful stand-in and that the shaping-driven
//! paths (wrap-aware vertical motion, table cell hit-testing + overlay) hold
//! end-to-end.
//!
//! gpui's test text system is used on every platform, so the assertions are
//! deterministic; the macOS gate matches the plan's smoke-tier scope.
#![cfg(target_os = "macos")]

use gpui::{point, px, size, Modifiers, TestAppContext};

use futo_notes_editor::editor::{MoveDown, MoveUp};
use futo_notes_editor::headless::{HeadlessEditor, Move};
use futo_notes_editor::{EditorStyle, MarkdownEditor};

/// Window width that makes gpui's monospace test shaper wrap at ~40 columns
/// (0.6 × 15px font = 9px/char × 40 ≈ 360px), matching the fixture harness's
/// `FIXTURE_WRAP_COLUMNS = 40` so the real and fake wrap points line up.
const WRAP_PX: f32 = 360.0;

fn style() -> EditorStyle {
    EditorStyle::default_for_tests()
}

/// Logical line of a byte offset within `md` (wrap-independent).
fn line_of(md: &str, byte: usize) -> usize {
    md[..byte.min(md.len())].bytes().filter(|b| *b == b'\n').count()
}

/// ~15 representative fixtures spanning the decoration surface. Each is drawn
/// through the real entity + real shaping; the invariant is that rendering
/// never mutates content and never panics in the shaping/paint pipeline.
const RENDER_FIXTURES: &[&str] = &[
    "# Heading one",
    "## Heading two with **bold** and *italic*",
    "A paragraph with `inline code` and a #tag in it.",
    "```rust\nlet x = 1;\nlet y = x + 1;\n```",
    "See [example](https://example.com) for details.",
    "> a quote line\n> > a nested quote line",
    "- one\n- two\n- three",
    "1. first\n2. second\n3. third",
    "- [ ] an open task\n- [x] a done task",
    "Link to [[Some Note]] here.",
    "| A | B |\n| --- | :---: |\n| 1 | 2 |\n| 3 | 4 |",
    "above\n\n---\n\nbelow",
    "![alt text](image.png)",
    "I wrote a long sentence that should wrap across several visual rows inside a narrow editor pane today for sure",
];

#[gpui::test]
fn render_representative_fixtures_through_real_shaping(cx: &mut TestAppContext) {
    for md in RENDER_FIXTURES {
        let (editor, vcx) = cx.add_window_view(|_, cx| MarkdownEditor::new(md, style(), cx));
        vcx.simulate_resize(size(px(WRAP_PX), px(600.)));
        vcx.run_until_parked();
        editor.update(vcx, |ed, _| {
            assert_eq!(&ed.text(), md, "rendering must not mutate content: {md:?}");
        });
    }
}

#[gpui::test]
fn wrapped_vertical_motion_matches_the_fake(cx: &mut TestAppContext) {
    let md = "I wrote a long sentence that should wrap across rows in a narrow editor pane today";

    // Fake: end of the wrapped line, ArrowUp stays in the logical line.
    let mut fake = HeadlessEditor::with_wrap_width(md, 40.0);
    assert!(fake.row_count(0) >= 2, "fixture must wrap at 40 cols");
    fake.set_cursor(0, 999);
    fake.apply_move(Move::Up);
    let fake_line = fake.cursor_line_ch().0;

    // Real: same move through the entity + real shaping at the matched width.
    let (editor, vcx) = cx.add_window_view(|_, cx| MarkdownEditor::new(md, style(), cx));
    vcx.simulate_resize(size(px(WRAP_PX), px(600.)));
    vcx.run_until_parked();
    vcx.simulate_click(point(px(4.), px(4.)), Modifiers::default()); // focus
    editor.update(vcx, |ed, cx| ed.set_selection(md.len(), md.len(), cx));
    vcx.dispatch_action(MoveUp);
    let real_head = editor.update(vcx, |ed, _| ed.selection().1);

    assert_eq!(
        line_of(md, real_head),
        fake_line,
        "real shaping and the MonoLayout fake agree on the wrapped logical line"
    );
    assert!(real_head < md.len(), "ArrowUp moved off the last visual row");
}

#[gpui::test]
fn blank_line_descent_matches_the_fake(cx: &mut TestAppContext) {
    let md = "alpha beta\n\ngamma";

    let mut fake = HeadlessEditor::new(md);
    fake.set_cursor(0, 8);
    fake.apply_move(Move::Down);
    fake.apply_move(Move::Down);
    let fake_line = fake.cursor_line_ch().0;

    let (editor, vcx) = cx.add_window_view(|_, cx| MarkdownEditor::new(md, style(), cx));
    vcx.run_until_parked();
    vcx.simulate_click(point(px(4.), px(4.)), Modifiers::default());
    editor.update(vcx, |ed, cx| ed.set_selection(8, 8, cx));
    vcx.dispatch_action(MoveDown);
    vcx.dispatch_action(MoveDown);
    let real_head = editor.update(vcx, |ed, _| ed.selection().1);

    assert_eq!(line_of(md, real_head), fake_line, "descent lands on the same line");
    assert_eq!(fake_line, 2, "both reach the third line");
}

#[gpui::test]
fn table_cell_click_and_type_through_real_shaping(cx: &mut TestAppContext) {
    let md = "| A | B |\n| --- | --- |\n| 1 | 2 |";
    let (editor, vcx) = cx.add_window_view(|_, cx| MarkdownEditor::new(md, style(), cx));
    vcx.run_until_parked(); // blurred draw → table renders as a widget with cell hit rects

    // Click the header cell (col 0). At 9px/char + 8px padding it spans
    // roughly [0, 25]px wide and [0, 32]px tall; (8, 12) lands inside it.
    vcx.simulate_click(point(px(8.), px(12.)), Modifiers::default());
    vcx.run_until_parked(); // redraw paints the focused-cell overlay (real shaping)

    // Type into the focused cell through the real input handler.
    vcx.simulate_input("X");
    vcx.run_until_parked();

    let text = editor.update(vcx, |ed, _| ed.text());
    assert!(
        text.contains("| AX | B |"),
        "clicking a cell and typing edits it in place through real shaping: {text:?}"
    );
}

#[gpui::test]
fn checkbox_toggle_round_trips(cx: &mut TestAppContext) {
    let md = "- [ ] buy milk\n- [x] done";
    let (editor, vcx) = cx.add_window_view(|_, cx| MarkdownEditor::new(md, style(), cx));
    vcx.run_until_parked();
    editor.update(vcx, |ed, cx| {
        assert!(ed.toggle_checkbox_at_line(0, cx));
        assert_eq!(ed.text(), "- [x] buy milk\n- [x] done");
        assert!(ed.toggle_checkbox_at_line(1, cx));
        assert_eq!(ed.text(), "- [x] buy milk\n- [ ] done");
    });
}
