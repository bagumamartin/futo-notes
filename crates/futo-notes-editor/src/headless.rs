//! Headless editor facade: the pure layers (buffer, block map, decorations,
//! reveal, display map, motion) behind one driver the markdown-spec fixture
//! harness and unit tests use. No gpui anywhere in this path.
//!
//! Wrap width matches the Playwright runner's spirit: the runner pins a
//! 420px editor; we pin a column budget for the deterministic MonoLayout.
//!
//! `decorations()` mirrors what the DOM runner sees: one entry per rendered
//! element (line elements for line classes, one span per atomic styled
//! interval, widget elements), with `cm-md-*` class names produced by the
//! translation table at the bottom of this file — the ONE place native
//! decoration kinds map to the class names the fixtures assert.

use std::collections::BTreeMap;

use crate::buffer::Buffer;
use crate::decor::reveal::RevealState;
use crate::decor::{CodePos, LineStyle, StyleKind, WidgetKind};
use crate::display::map::DisplayMap;
use crate::display::wrap::MonoLayout;
use crate::motion::{self, CursorState, VerticalDir};
use crate::parse::block::BlockMap;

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

/// One rendered element, as the fixture harness asserts it: the class
/// string, the rendered text, and any attributes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecoSpan {
    pub class: String,
    pub text: String,
    pub attrs: BTreeMap<String, String>,
}

pub struct HeadlessEditor {
    buffer: Buffer,
    cursor: CursorState,
    focused: bool,
    wrap_width: f32,
    layout: MonoLayout,
    note_ids: Vec<String>,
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
            note_ids: Vec::new(),
        }
    }

    /// Inject the vault's note ids so wikilink fixtures with resolvable targets
    /// render as live links (empty by default → every wikilink is broken).
    pub fn set_note_ids(&mut self, ids: Vec<String>) {
        self.note_ids = ids;
    }

    fn reveal_state(&self) -> RevealState {
        if self.focused {
            RevealState::caret(self.cursor.offset)
        } else {
            RevealState::blurred()
        }
    }

    fn with_map<R>(&self, f: impl FnOnce(&DisplayMap<'_>) -> R) -> R {
        let blocks = BlockMap::build(&self.buffer);
        let map = DisplayMap::decorated(
            &self.buffer,
            &self.layout,
            self.wrap_width,
            &blocks,
            self.reveal_state(),
            &self.note_ids,
        );
        f(&map)
    }

    pub fn buffer(&self) -> &Buffer {
        &self.buffer
    }

    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Place the cursor at fixture `{line, ch}` (ch clamps to line end —
    /// the corpus uses ch 999 for "end of line"). Focuses the editor,
    /// matching the Playwright runner's `setCursor`.
    pub fn set_cursor(&mut self, line: usize, ch: usize) {
        self.focused = true;
        self.cursor = CursorState::at(self.buffer.line_ch_to_byte(line, ch));
    }

    /// Blur (fixture `cursor: null`): reveal nothing, no cursor.
    pub fn blur(&mut self) {
        self.focused = false;
    }

    pub fn apply_move(&mut self, mv: Move) {
        self.cursor = self.with_map(|map| match mv {
            Move::Up => motion::move_vertical(map, self.cursor, VerticalDir::Up),
            Move::Down => motion::move_vertical(map, self.cursor, VerticalDir::Down),
            Move::Left => motion::move_left(map, self.cursor),
            Move::Right => motion::move_right(map, self.cursor),
            Move::Home => motion::move_home(map, self.cursor),
            Move::End => motion::move_end(map, self.cursor),
        });
    }

    pub fn cursor_line_ch(&self) -> (usize, usize) {
        self.buffer.byte_to_line_ch(self.cursor.offset)
    }

    /// Global visual row index (rows of all lines above + row within line).
    /// The fixture `vertical: up/down/same` checkpoints compare this across
    /// moves — the headless stand-in for the DOM runner's pixel `top`.
    pub fn visual_row_index(&self) -> usize {
        self.with_map(|map| {
            let pt = map.point_for_offset(self.cursor.offset);
            let mut rows_above = 0;
            for line in 0..pt.line {
                rows_above += map.row_count(line);
            }
            rows_above + pt.row
        })
    }

    pub fn row_count(&self, line: usize) -> usize {
        self.with_map(|map| map.row_count(line))
    }

    /// Rendered text: display lines joined with newlines, per-line
    /// trailing whitespace trimmed (mirrors the DOM runner's innerText
    /// normalization). Concealed markers are omitted; widget substitutions
    /// (code language labels) appear as their display text.
    pub fn visible_text(&self) -> String {
        self.with_map(|map| {
            (0..map.line_count())
                .map(|l| map.build_line(l).display_text.trim_end().to_string())
                .collect::<Vec<_>>()
                .join("\n")
        })
    }

    /// Rendered elements in document order: per line, the line element (when
    /// it carries a line class), then widgets and mark elements by position —
    /// the headless equivalent of `querySelectorAll` over the CM6 DOM. Counts
    /// the CM6-DOM-shaped `elements` (marks split only around replacements,
    /// nesting preserved), never the flattened `spans`.
    pub fn decorations(&self) -> Vec<DecoSpan> {
        self.with_map(|map| {
            let mut out = Vec::new();
            for line in 0..map.line_count() {
                let rl = map.render_line(line);
                if let Some(ls) = &rl.line_style {
                    out.push(DecoSpan {
                        class: line_style_classes(ls),
                        text: rl.display.display_text.clone(),
                        attrs: BTreeMap::new(),
                    });
                }
                for w in &rl.widgets {
                    out.push(DecoSpan {
                        class: widget_classes(&w.kind),
                        text: w.kind.display_text(),
                        attrs: widget_attrs(&w.kind),
                    });
                }
                for span in &rl.elements {
                    out.push(DecoSpan {
                        class: span
                            .styles
                            .iter()
                            .map(style_classes)
                            .collect::<Vec<_>>()
                            .join(" "),
                        text: rl.display.display_text[span.range.clone()].to_string(),
                        attrs: span.attrs.iter().cloned().collect(),
                    });
                }
            }
            out
        })
    }

    /// Drive a checkbox click the way the DOM runner's widget click does:
    /// toggle the FIRST `[ ]`/`[x]` on `line` via a single-char edit,
    /// WITHOUT moving the cursor and WITHOUT requiring focus (a blurred
    /// editor stays blurred — `TaskCheckboxWidget.toggleCheckbox` parity).
    /// Returns whether a checkbox was found and toggled.
    pub fn click_checkbox(&mut self, line: usize) -> bool {
        let text = self.buffer.line_text(line);
        let Some((local, replacement)) = crate::decor::checkbox_toggle_edit(&text) else {
            return false;
        };
        let at = self.buffer.line_start_byte(line) + local;
        let old = self.buffer.slice(at..at + 1);
        let cs = crate::buffer::ChangeSet::single(at..at + 1, old, replacement.to_string());
        self.buffer.apply(&cs);
        true
    }
}

// ── Translation table: native decoration kinds → cm-md-* class names ──
// The single source the harness asserts against; keep in lockstep with
// src/styles/markdown.css and the fixture corpus.

pub fn style_classes(kind: &StyleKind) -> String {
    match kind {
        StyleKind::HeadingText(n) => format!("cm-md-h{n}"),
        StyleKind::HeadingMarker(n) => format!("cm-md-inline-marker cm-md-h{n}-marker"),
        StyleKind::Emphasis => "cm-md-emphasis".into(),
        StyleKind::EmphasisMarker => "cm-md-inline-marker cm-md-emphasis-marker".into(),
        StyleKind::Strong => "cm-md-strong".into(),
        StyleKind::StrongMarker => "cm-md-inline-marker cm-md-strong-marker".into(),
        StyleKind::Strikethrough => "cm-md-strikethrough".into(),
        StyleKind::StrikethroughMarker => {
            "cm-md-inline-marker cm-md-strikethrough-marker".into()
        }
        StyleKind::InlineCode => "cm-md-code".into(),
        StyleKind::CodeMarker => "cm-md-inline-marker cm-md-code-marker".into(),
        StyleKind::Wikilink { broken: false } => "cm-md-link cm-md-wikilink".into(),
        StyleKind::Wikilink { broken: true } => {
            "cm-md-link cm-md-wikilink cm-md-wikilink-broken".into()
        }
        StyleKind::Link => "cm-md-link".into(),
        StyleKind::Autolink => "cm-md-link cm-md-autolink".into(),
        StyleKind::InlineMarker => "cm-md-inline-marker".into(),
        StyleKind::Tag => "cm-md-tag".into(),
        StyleKind::QuoteMarker { level } => {
            format!("cm-md-quote-marker cm-md-quote-marker-{level}")
        }
        StyleKind::UlItem => "cm-md-ul-item".into(),
        StyleKind::OlItem => "cm-md-ol-item".into(),
        StyleKind::TaskContent => "cm-md-task".into(),
    }
}

pub fn line_style_classes(style: &LineStyle) -> String {
    match style {
        LineStyle::Heading(n) => format!("cm-md-h{n}-line"),
        LineStyle::CodeBlock(pos) => {
            let suffix = match pos {
                CodePos::Single => "cm-md-code-block-single",
                CodePos::First => "cm-md-code-block-first",
                CodePos::Middle => "cm-md-code-block-middle",
                CodePos::Last => "cm-md-code-block-last",
                CodePos::OpeningFence => {
                    "cm-md-code-block-fence cm-md-code-block-opening-fence"
                }
                CodePos::ClosingFence => {
                    "cm-md-code-block-fence cm-md-code-block-closing-fence"
                }
            };
            format!("cm-md-code-block {suffix}")
        }
        LineStyle::Quote { depth } => {
            format!("cm-md-quote cm-md-quote-level-{depth}")
        }
        LineStyle::List { .. } => "cm-md-list-line".into(),
    }
}

pub fn widget_classes(kind: &WidgetKind) -> String {
    match kind {
        WidgetKind::CodeLangLabel(_) => "cm-md-code-lang-label".into(),
        WidgetKind::Bullet { .. } => "cm-md-bullet".into(),
        WidgetKind::Number { .. } => "cm-md-number".into(),
        WidgetKind::Checkbox { .. } => "cm-md-task-checkbox".into(),
        WidgetKind::Image { .. } => "cm-md-image-widget".into(),
        WidgetKind::Hr => "cm-md-hr-widget".into(),
        WidgetKind::Table(_) => "sf-table".into(),
        WidgetKind::WikilinkDisplay { broken, .. } => {
            if *broken {
                "cm-md-link cm-md-wikilink cm-md-wikilink-broken".into()
            } else {
                "cm-md-link cm-md-wikilink".into()
            }
        }
    }
}

/// Attributes the widget's DOM element carries (the TS widgets set these in
/// `toDOM`); the harness surfaces them like span attrs.
pub fn widget_attrs(kind: &WidgetKind) -> BTreeMap<String, String> {
    match kind {
        WidgetKind::WikilinkDisplay { target, .. } => {
            BTreeMap::from([("data-wikilink".to_string(), target.clone())])
        }
        _ => BTreeMap::new(),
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

    #[test]
    fn blurred_heading_hides_marker_in_visible_text() {
        let mut ed = HeadlessEditor::new("# Hello World");
        ed.blur();
        assert_eq!(ed.visible_text(), "Hello World");
        let decos = ed.decorations();
        let h1: Vec<_> = decos.iter().filter(|d| d.class == "cm-md-h1").collect();
        assert_eq!(h1.len(), 1);
        assert_eq!(h1[0].text, "Hello World");
        assert_eq!(h1[0].attrs.get("data-heading-level").unwrap(), "1");
    }

    #[test]
    fn caret_reveals_only_its_own_construct() {
        let mut ed = HeadlessEditor::new("# One\n# Two");
        ed.set_cursor(0, 3);
        let text = ed.visible_text();
        assert!(text.contains("# One"));
        assert!(!text.contains("# Two"));
    }

    #[test]
    fn fence_lang_label_and_line_classes() {
        let mut ed = HeadlessEditor::new("```ruby\nx = 1\n```");
        ed.blur();
        assert_eq!(ed.visible_text(), "Ruby\nx = 1\n");
        let decos = ed.decorations();
        let blocks = decos
            .iter()
            .filter(|d| d.class.split_whitespace().any(|c| c == "cm-md-code-block"))
            .count();
        assert_eq!(blocks, 3);
        assert!(decos.iter().any(|d| d.class == "cm-md-code-lang-label" && d.text == "Ruby"));
    }

    #[test]
    fn inline_reveal_is_range_scoped() {
        let mut ed = HeadlessEditor::new("This is *italic text* here.");
        ed.set_cursor(0, 12);
        assert!(ed.visible_text().contains("*italic text*"));
        ed.set_cursor(0, 0);
        assert_eq!(ed.visible_text(), "This is italic text here.");
    }

    // ── M-E4: block widgets, widget-skip motion, checkbox, wikilink display ──

    #[test]
    fn hr_renders_as_widget_and_reveals_on_caret() {
        // Blank-separated so the `---` is a real thematic break (a `---`
        // directly under paragraph text is a setext underline — divergence D1).
        let mut ed = HeadlessEditor::new("above\n\n---\n\nbelow");
        ed.blur();
        let decos = ed.decorations();
        assert_eq!(decos.iter().filter(|d| d.class == "cm-md-hr-widget").count(), 1);
        assert!(!ed.visible_text().contains("---"));
        // Caret on the HR line (line 2) dissolves it to raw markdown.
        ed.set_cursor(2, 1);
        assert!(ed.visible_text().contains("---"));
        assert_eq!(ed.decorations().iter().filter(|d| d.class == "cm-md-hr-widget").count(), 0);
    }

    #[test]
    fn vertical_motion_skips_hr_widget() {
        // Real HR at line 2 (blank-separated per D1). Motion from the blank
        // lines flanking it skips the widget line.
        let mut ed = HeadlessEditor::new("above\n\n---\n\nbelow");
        ed.set_cursor(1, 0);
        ed.apply_move(Move::Down);
        assert_eq!(ed.cursor_line_ch().0, 3, "Down skips the HR line");
        ed.apply_move(Move::Up);
        assert_eq!(ed.cursor_line_ch().0, 1, "Up skips the HR line");
    }

    #[test]
    fn vertical_motion_skips_whole_table_region() {
        let mut ed = HeadlessEditor::new("above\n| A | B |\n|---|---|\n| 1 | 2 |\nbelow");
        ed.set_cursor(0, 1);
        ed.apply_move(Move::Down);
        assert_eq!(ed.cursor_line_ch().0, 4, "Down lands below the table");
        ed.apply_move(Move::Up);
        assert_eq!(ed.cursor_line_ch().0, 0, "Up lands above the table");
    }

    #[test]
    fn vertical_motion_skips_block_image() {
        let mut ed = HeadlessEditor::new("above\n![alt](x.png)\nbelow");
        ed.set_cursor(0, 0);
        ed.apply_move(Move::Down);
        assert_eq!(ed.cursor_line_ch().0, 2);
        ed.apply_move(Move::Up);
        assert_eq!(ed.cursor_line_ch().0, 0);
    }

    #[test]
    fn arrow_right_crosses_into_widget_line_and_reveals_it() {
        // Horizontal (char) motion is NOT widget-skipping: stepping into the
        // HR's source range reveals it, matching the hr-cursor-reveal fixture
        // semantics (a caret ON the line shows raw `---`). The HR is
        // blank-separated so it's a real thematic break, not a setext
        // underline (divergence D1).
        let mut ed = HeadlessEditor::new("ab\n\n---");
        ed.set_cursor(1, 0);
        ed.apply_move(Move::Right);
        assert_eq!(ed.cursor_line_ch(), (2, 0));
        assert!(ed.visible_text().contains("---"));
    }

    #[test]
    fn table_renders_one_widget_and_reveals_as_region() {
        let mut ed = HeadlessEditor::new("| A | B |\n|---|---|\n| 1 | 2 |");
        ed.blur();
        let decos = ed.decorations();
        let tables: Vec<_> = decos.iter().filter(|d| d.class == "sf-table").collect();
        assert_eq!(tables.len(), 1);
        assert!(tables[0].text.contains('A'), "cell text is the widget text");
        assert!(!ed.visible_text().contains('|'));
        // Caret anywhere in the region dissolves the whole table to raw rows.
        ed.set_cursor(2, 1);
        assert_eq!(ed.decorations().iter().filter(|d| d.class == "sf-table").count(), 0);
        assert!(ed.visible_text().contains("| A | B |"));
        assert!(ed.visible_text().contains("|---|---|"));
    }

    #[test]
    fn click_checkbox_toggles_without_moving_cursor_or_focus() {
        let mut ed = HeadlessEditor::new("- [ ] Buy milk\n- [x] Done");
        ed.set_cursor(1, 3);
        let before = ed.cursor_line_ch();
        assert!(ed.click_checkbox(0));
        assert_eq!(ed.buffer().line_text(0), "- [x] Buy milk");
        assert_eq!(ed.cursor_line_ch(), before, "cursor did not move");
        assert!(ed.click_checkbox(1));
        assert_eq!(ed.buffer().line_text(1), "- [ ] Done");
        // Toggling works without focus and does not focus the editor.
        ed.blur();
        assert!(ed.click_checkbox(0));
        assert_eq!(ed.buffer().line_text(0), "- [ ] Buy milk");
        assert!(!ed.is_focused());
        // No checkbox on the line → no edit.
        let mut plain = HeadlessEditor::new("plain text");
        assert!(!plain.click_checkbox(0));
    }

    #[test]
    fn wikilink_displays_shortest_unique_suffix_via_substitution() {
        let ids = vec!["Projects/Roadmap".to_string(), "Notes/Other".to_string()];
        let mut ed = HeadlessEditor::new("see [[Projects/Roadmap]] now");
        ed.set_note_ids(ids);
        ed.blur();
        // Unique leaf → display just "Roadmap" via the substitution widget.
        assert_eq!(ed.visible_text(), "see Roadmap now");
        let decos = ed.decorations();
        let link = decos
            .iter()
            .find(|d| d.class.split_whitespace().any(|c| c == "cm-md-wikilink"))
            .expect("wikilink element");
        assert_eq!(link.text, "Roadmap");
        assert!(!link.class.contains("broken"));
        assert_eq!(link.attrs.get("data-wikilink").unwrap(), "Projects/Roadmap");
        // Revealing shows the raw on-disk text again.
        ed.set_cursor(0, 8);
        assert!(ed.visible_text().contains("[[Projects/Roadmap]]"));
    }

    #[test]
    fn wikilink_suffix_grows_until_unique() {
        let ids = vec!["A/Roadmap".to_string(), "B/Roadmap".to_string()];
        let mut ed = HeadlessEditor::new("[[A/Roadmap]]");
        ed.set_note_ids(ids);
        ed.blur();
        // Leaf collides → the full "A/Roadmap" is the shortest unique suffix,
        // which equals the title → plain mark, no substitution.
        assert_eq!(ed.visible_text(), "A/Roadmap");
    }

    #[test]
    fn wikilink_alias_pipe_is_part_of_the_target() {
        // TS/spec parity: `[[target|alias]]` resolves on the WHOLE inner
        // text — no alias splitting; unresolved → broken, raw title shown.
        let mut ed = HeadlessEditor::new("[[Projects/Roadmap|the plan]]");
        ed.set_note_ids(vec!["Projects/Roadmap".to_string()]);
        ed.blur();
        assert_eq!(ed.visible_text(), "Projects/Roadmap|the plan");
        let decos = ed.decorations();
        let link = decos
            .iter()
            .find(|d| d.class.split_whitespace().any(|c| c == "cm-md-wikilink"))
            .expect("wikilink element");
        assert!(link.class.contains("cm-md-wikilink-broken"));
        assert_eq!(
            link.attrs.get("data-wikilink").unwrap(),
            "Projects/Roadmap|the plan"
        );
    }

    #[test]
    fn autolink_cross_render() {
        // Divergence D3: bare URL is styled cm-md-link cm-md-autolink, stays
        // visible, and carries the click target as a data-url attr.
        let mut ed = HeadlessEditor::new("Visit https://example.com now");
        ed.blur();
        assert!(
            ed.visible_text().contains("https://example.com"),
            "the URL is its own visible text"
        );
        let decos = ed.decorations();
        let al = decos
            .iter()
            .find(|d| d.class == "cm-md-link cm-md-autolink")
            .expect("autolink element");
        assert_eq!(al.text, "https://example.com");
        assert_eq!(al.attrs.get("data-url").map(String::as_str), Some("https://example.com"));
    }

    #[test]
    fn atx_heading_inside_blockquote_cross_render() {
        // Divergence D2: `> # Quoted heading` conceals both `>` and `#`,
        // styles the heading text cm-md-h1, and keeps the quote line class.
        let mut ed = HeadlessEditor::new("> # Quoted heading");
        ed.blur();
        assert_eq!(ed.visible_text(), "Quoted heading");
        let decos = ed.decorations();
        let h1 = decos
            .iter()
            .find(|d| d.class == "cm-md-h1")
            .expect("heading text element");
        assert_eq!(h1.text, "Quoted heading");
        assert!(
            decos
                .iter()
                .any(|d| d.class.split_whitespace().any(|c| c == "cm-md-quote")),
            "quote line class retained"
        );
    }

    #[test]
    fn nested_marks_stay_single_elements() {
        // A `#tag` inside a task item leaves ONE `.cm-md-task` element —
        // the CM6 DOM shape the fixture counts rely on.
        let mut ed = HeadlessEditor::new("- [x] Write spec #done");
        ed.blur();
        let decos = ed.decorations();
        let tasks: Vec<_> = decos.iter().filter(|d| d.class == "cm-md-task").collect();
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].text, "Write spec #done");
        assert_eq!(decos.iter().filter(|d| d.class == "cm-md-tag").count(), 1);
    }
}
