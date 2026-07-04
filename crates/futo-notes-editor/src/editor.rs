//! The gpui-facing editor entity. Owns the buffer/history/selection and
//! handles input (keyboard actions, IME via `EntityInputHandler`, mouse,
//! scroll); `crate::element::EditorElement` lays out and paints it.
//!
//! M-E1 scope: plain text. The decoration/display layers slot into
//! `DisplayMap::build_line` without touching this file's input model.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    actions, div, prelude::*, px, App, Bounds, ClipboardItem, Context, CursorStyle,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, Font, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollWheelEvent, UTF16Selection, Window,
    WrappedLine,
};

use crate::buffer::{Buffer, ChangeSet, EditSource};
use crate::decor::reveal::{RevealState, SelectionRange};
use crate::decor::LineStyle;
use crate::display::map::DisplayMap;
use crate::display::{DisplayLine, MapBias};
use crate::element::EditorElement;
use crate::history::History;
use crate::motion::{self, CursorState, VerticalDir};
use crate::parse::block::BlockMap;

actions!(
    editor,
    [
        MoveUp,
        MoveDown,
        MoveLeft,
        MoveRight,
        MoveHome,
        MoveEnd,
        SelectUp,
        SelectDown,
        SelectLeft,
        SelectRight,
        SelectHome,
        SelectEnd,
        SelectAll,
        Backspace,
        Delete,
        Enter,
        Undo,
        Redo,
        Copy,
        Cut,
        Paste,
    ]
);

/// Read-only view of the vault's note ids, used by the editor's wikilink
/// resolver to distinguish live links from broken ones (and, later, to compute
/// the shortest-unique-suffix display). Pure and gpui-free; the shell injects a
/// real implementation, the default resolves nothing.
pub trait NotesProvider: Send + Sync {
    fn all_note_ids(&self) -> Vec<String> {
        Vec::new()
    }
}

/// The default provider: an empty vault (every wikilink is "broken").
pub struct NoNotes;
impl NotesProvider for NoNotes {}

/// Resolves image sources to measured pixel sizes for exact block-image
/// widget heights. The shell injects a real store (vault files, decode
/// cache); the default knows nothing, so every image renders as a bordered
/// placeholder at the ESTIMATED height (200px, the TS `ImageWidget`
/// default) until a store reports a measured size — the estimated→measured
/// transition just changes the next frame's height.
pub trait ImageStore: Send + Sync {
    /// Intrinsic `(width, height)` of `src` in pixels, when known.
    fn measured_size(&self, _src: &str) -> Option<(u32, u32)> {
        None
    }
}

/// The default store: nothing measured (placeholder boxes everywhere).
pub struct NoImages;
impl ImageStore for NoImages {}

/// Events the shell subscribes to. `ContentChanged` fires once per USER
/// transaction — programmatic `set_content`/external adoption never emit it
/// (echo-free by construction).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorEvent {
    ContentChanged,
    FocusChanged(bool),
    /// A wikilink was clicked. `target` is the raw inner text of
    /// `[[target]]`; `resolved` is the note id it resolves to (`None` =
    /// broken — desktop still navigates and creates the note on open);
    /// `new_tab` is set when Cmd/Ctrl was held.
    OpenNote {
        target: String,
        resolved: Option<String>,
        new_tab: bool,
    },
    /// A regular `[text](url)` link was clicked.
    OpenUrl { url: String },
}

/// Typing runs coalesce into one undo group within this window.
const TYPING_RUN_GAP: Duration = Duration::from_secs(1);

/// Visual metrics the entity and element share.
#[derive(Clone)]
pub struct EditorStyle {
    pub font: Font,
    pub font_size: Pixels,
    pub line_height: Pixels,
    pub text_color: gpui::Hsla,
    pub selection_color: gpui::Hsla,
    pub caret_color: gpui::Hsla,
}

impl EditorStyle {
    pub fn default_for_tests() -> Self {
        EditorStyle {
            font: gpui::font("Helvetica"),
            font_size: px(15.),
            line_height: px(24.),
            text_color: gpui::black(),
            selection_color: gpui::hsla(0.08, 0.9, 0.55, 0.25),
            caret_color: gpui::hsla(0.08, 0.9, 0.55, 1.0),
        }
    }

    // Heading metrics from src/styles/markdown.css (.cm-md-h*-line rules);
    // the CSS is ground truth where docs disagree. Methods rather than
    // fields: the shell constructs EditorStyle with an exhaustive struct
    // literal, so new fields would break it.

    pub fn heading_font_size(level: u8) -> Pixels {
        match level {
            1 => px(28.),
            2 => px(23.),
            3 => px(20.),
            4 => px(18.),
            5 => px(16.),
            _ => px(14.),
        }
    }

    pub fn heading_line_height(level: u8) -> Pixels {
        let ratio = match level {
            1 => 1.1,
            2 => 1.15,
            3 => 1.2,
            4 => 1.25,
            5 => 1.3,
            _ => 1.4,
        };
        Self::heading_font_size(level) * ratio
    }

    pub fn font_size_for(&self, line_style: Option<&LineStyle>) -> Pixels {
        match line_style {
            Some(LineStyle::Heading(level)) => Self::heading_font_size(*level),
            _ => self.font_size,
        }
    }

    pub fn line_height_for(&self, line_style: Option<&LineStyle>) -> Pixels {
        match line_style {
            Some(LineStyle::Heading(level)) => Self::heading_line_height(*level),
            _ => self.line_height,
        }
    }

    pub fn code_font(&self) -> Font {
        let mut font = self.font.clone();
        font.family = "Menlo".into();
        font
    }

    /// Dimmed color for revealed syntax markers (`#`, `**`, backticks).
    pub fn marker_color(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: self.text_color.a * 0.45,
            ..self.text_color
        }
    }

    /// Subtle background behind inline code and code-block lines.
    pub fn code_background(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: 0.07,
            ..self.text_color
        }
    }
}

/// Per-frame layout the element hands back for mouse/IME hit-testing.
pub(crate) struct FrameLayout {
    pub bounds: Bounds<Pixels>,
    pub line_height: Pixels,
    pub scroll_top: Pixels,
    /// Total estimated content height (for scroll clamping).
    pub content_height: Pixels,
    /// Visible lines only.
    pub lines: Vec<FrameLine>,
}

pub(crate) struct FrameLine {
    pub doc_line: usize,
    /// y of this line's first row, in content coordinates (scroll-independent).
    pub y: Pixels,
    /// Shaped DISPLAY text (post-conceal); indices into it are display
    /// offsets — map through `display` to reach doc offsets.
    pub wrapped: WrappedLine,
    pub display: DisplayLine,
    /// Row height for this line (headings render taller than body text;
    /// block widget lines report the WIDGET height with a single row).
    pub line_height: Pixels,
    /// Checkbox hit targets (window coords at paint time), inflated past
    /// the painted glyph for a comfortable click target.
    pub checkboxes: Vec<Bounds<Pixels>>,
    /// Clickable link spans, as display byte ranges.
    pub links: Vec<(Range<usize>, LinkHit)>,
    /// Set when the line rendered as an atomic block widget.
    pub block: Option<crate::decor::BlockRole>,
}

/// What a click on a link span should do — resolved at prepaint time so the
/// mouse path never re-parses.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum LinkHit {
    Wikilink {
        target: String,
        resolved: Option<String>,
    },
    Url(String),
}

pub struct MarkdownEditor {
    pub(crate) buffer: Buffer,
    history: History,
    /// Selection as byte offsets; `anchor == head` is a caret.
    pub(crate) anchor: usize,
    pub(crate) head: usize,
    goal_x: Option<f32>,
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) scroll_top: Pixels,
    pub(crate) style: EditorStyle,
    pub(crate) wrap_width: Option<Pixels>,
    pub(crate) last_frame: Option<FrameLayout>,
    pub(crate) notes: std::sync::Arc<dyn NotesProvider>,
    pub(crate) images: std::sync::Arc<dyn ImageStore>,
    last_user_edit: Option<(Instant, usize)>,
    is_selecting: bool,
    /// A link under the pointer at mouse-down; navigation fires on mouse-up
    /// unless the pointer dragged away first (drag-select wins over click).
    pending_link: Option<(LinkHit, Point<Pixels>)>,
}

impl EventEmitter<EditorEvent> for MarkdownEditor {}

impl MarkdownEditor {
    pub fn new(content: &str, style: EditorStyle, cx: &mut Context<Self>) -> Self {
        MarkdownEditor {
            buffer: Buffer::new(content),
            history: History::new(),
            anchor: 0,
            head: 0,
            goal_x: None,
            marked_range: None,
            focus_handle: cx.focus_handle(),
            scroll_top: px(0.),
            style,
            wrap_width: None,
            last_frame: None,
            notes: std::sync::Arc::new(NoNotes),
            images: std::sync::Arc::new(NoImages),
            last_user_edit: None,
            is_selecting: false,
            pending_link: None,
        }
    }

    /// Inject the vault's note-id provider for wikilink resolution. Defaults to
    /// [`NoNotes`] (every wikilink broken) until the shell sets a real one.
    pub fn set_notes_provider(&mut self, notes: std::sync::Arc<dyn NotesProvider>) {
        self.notes = notes;
    }

    /// Inject the vault's image store for block-image widget sizing. Defaults
    /// to [`NoImages`] (placeholder boxes at the estimated height).
    pub fn set_image_store(&mut self, images: std::sync::Arc<dyn ImageStore>) {
        self.images = images;
    }

    pub fn text(&self) -> String {
        self.buffer.text()
    }

    /// Programmatic replacement: clears history, emits NO ContentChanged.
    pub fn set_content(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer = Buffer::new(text);
        self.history.clear();
        self.anchor = 0;
        self.head = 0;
        self.goal_x = None;
        self.marked_range = None;
        self.scroll_top = px(0.);
        self.last_user_edit = None;
        cx.notify();
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.anchor, self.head)
    }

    pub fn set_selection(&mut self, anchor: usize, head: usize, cx: &mut Context<Self>) {
        let max = self.buffer.len_bytes();
        self.anchor = anchor.min(max);
        self.head = head.min(max);
        self.goal_x = None;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window) {
        window.focus(&self.focus_handle);
    }

    // ── Edits ──

    /// Apply one transaction: mutate buffer, record history, move caret,
    /// emit change event for user-visible sources.
    pub(crate) fn apply_edit(
        &mut self,
        changes: ChangeSet,
        sel_after: (usize, usize),
        source: EditSource,
        cx: &mut Context<Self>,
    ) {
        if changes.is_empty() {
            return;
        }
        let sel_before = (self.anchor, self.head);
        let join = match source {
            EditSource::User => self.is_typing_run(&changes),
            _ => false,
        };
        self.buffer.apply(&changes);
        self.history
            .record(&changes, sel_before, sel_after, source, join);
        self.anchor = sel_after.0;
        self.head = sel_after.1;
        self.goal_x = None;
        if matches!(source, EditSource::User | EditSource::Ime | EditSource::Command) {
            self.last_user_edit = if source == EditSource::User {
                Some((Instant::now(), sel_after.1))
            } else {
                None
            };
            cx.emit(EditorEvent::ContentChanged);
        }
        cx.notify();
    }

    /// A `User` insertion continues the previous undo group when it's a
    /// single-caret insertion (no newline) landing where typing left off,
    /// within the run gap.
    fn is_typing_run(&self, changes: &ChangeSet) -> bool {
        let Some((at, last_head)) = self.last_user_edit else {
            return false;
        };
        if at.elapsed() > TYPING_RUN_GAP {
            return false;
        }
        let [edit] = changes.edits() else {
            return false;
        };
        edit.old.is_empty()
            && !edit.new.contains('\n')
            && edit.range.start == last_head
            && self.anchor == self.head
            && self.head == last_head
    }

    fn replace_selection(&mut self, text: &str, cx: &mut Context<Self>) {
        let (start, end) = self.ordered_selection();
        let old = self.buffer.slice(start..end);
        let caret = start + text.len();
        self.apply_edit(
            ChangeSet::single(start..end, old, text),
            (caret, caret),
            EditSource::User,
            cx,
        );
    }

    pub(crate) fn ordered_selection(&self) -> (usize, usize) {
        (self.anchor.min(self.head), self.anchor.max(self.head))
    }

    // ── Keyboard actions ──

    pub(crate) fn reveal_state(&self, focused: bool) -> RevealState {
        let (start, end) = self.ordered_selection();
        RevealState {
            has_focus: focused,
            ranges: vec![SelectionRange {
                from: start,
                to: end,
            }],
            ..Default::default()
        }
    }

    fn with_map<R>(
        &self,
        window: &Window,
        f: impl FnOnce(&DisplayMap<'_>) -> R,
    ) -> R {
        let layout = crate::element::GpuiLayout::new(window, &self.style);
        let wrap = self
            .wrap_width
            .map(f32::from)
            .unwrap_or(f32::INFINITY);
        let blocks = BlockMap::build(&self.buffer);
        let reveal = self.reveal_state(self.focus_handle.is_focused(window));
        let note_ids = self.notes.all_note_ids();
        let map = DisplayMap::decorated(&self.buffer, &layout, wrap, &blocks, reveal, &note_ids);
        f(&map)
    }

    fn cursor_state(&self) -> CursorState {
        CursorState {
            offset: self.head,
            goal_x: self.goal_x,
        }
    }

    fn apply_motion(&mut self, next: CursorState, select: bool, cx: &mut Context<Self>) {
        self.head = next.offset;
        if !select {
            self.anchor = next.offset;
        }
        self.goal_x = next.goal_x;
        cx.notify();
    }

    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Up)
        });
        self.apply_motion(next, false, cx);
    }

    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Down)
        });
        self.apply_motion(next, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Up)
        });
        self.apply_motion(next, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Down)
        });
        self.apply_motion(next, true, cx);
    }

    fn move_left(&mut self, _: &MoveLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.anchor != self.head {
            let (start, _) = self.ordered_selection();
            self.apply_motion(CursorState::at(start), false, cx);
            return;
        }
        let next = self.with_map(window, |m| motion::move_left(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn move_right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        if self.anchor != self.head {
            let (_, end) = self.ordered_selection();
            self.apply_motion(CursorState::at(end), false, cx);
            return;
        }
        let next = self.with_map(window, |m| motion::move_right(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| motion::move_left(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| motion::move_right(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn move_home(&mut self, _: &MoveHome, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| motion::move_home(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn move_end(&mut self, _: &MoveEnd, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| motion::move_end(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| motion::move_home(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        let next = self.with_map(window, |m| motion::move_end(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        self.anchor = 0;
        self.head = self.buffer.len_bytes();
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.anchor == self.head {
            let next = self.with_map(window, |m| motion::move_left(m, self.cursor_state()));
            if next.offset == self.head {
                return;
            }
            self.anchor = next.offset;
        }
        self.replace_selection("", cx);
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.anchor == self.head {
            let next = self.with_map(window, |m| motion::move_right(m, self.cursor_state()));
            if next.offset == self.head {
                return;
            }
            self.anchor = next.offset;
        }
        self.replace_selection("", cx);
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        self.replace_selection("\n", cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((steps, sel)) = self.history.undo() {
            for cs in &steps {
                self.buffer.apply(cs);
            }
            self.anchor = sel.0.min(self.buffer.len_bytes());
            self.head = sel.1.min(self.buffer.len_bytes());
            self.goal_x = None;
            cx.emit(EditorEvent::ContentChanged);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((steps, sel)) = self.history.redo() {
            for cs in &steps {
                self.buffer.apply(cs);
            }
            self.anchor = sel.0.min(self.buffer.len_bytes());
            self.head = sel.1.min(self.buffer.len_bytes());
            self.goal_x = None;
            cx.emit(EditorEvent::ContentChanged);
            cx.notify();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let (start, end) = self.ordered_selection();
        if start < end {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.slice(start..end)));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        let (start, end) = self.ordered_selection();
        if start < end {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.slice(start..end)));
            self.replace_selection("", cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.replace_selection(&text, cx);
        }
    }

    // ── Mouse ──

    /// Window position → doc byte offset, via the last painted frame.
    pub(crate) fn offset_for_position(&self, position: Point<Pixels>) -> usize {
        let Some(frame) = &self.last_frame else {
            return 0;
        };
        let y = position.y - frame.bounds.top() + frame.scroll_top;
        let x = position.x - frame.bounds.left();
        let Some(first) = frame.lines.first() else {
            return 0;
        };
        if y < first.y {
            return self.buffer.line_start_byte(first.doc_line);
        }
        for line in &frame.lines {
            let rows = line.wrapped.wrap_boundaries().len() + 1;
            let height = line.line_height * rows as f32;
            if y < line.y + height {
                // Clicking a block image places the caret at the END of its
                // line (TS `ImageWidget` mousedown parity).
                if line.block == Some(crate::decor::BlockRole::Image) {
                    return self.buffer.line_end_byte(line.doc_line);
                }
                let local = gpui::point(x.max(px(0.)), y - line.y);
                let ix = match line.wrapped.closest_index_for_position(local, line.line_height)
                {
                    Ok(ix) | Err(ix) => ix,
                };
                // `ix` is a display offset; clicks never land inside
                // concealed ranges (atomic-range snap in the display map).
                let doc_local = line.display.doc_for_display(ix);
                return self.buffer.line_start_byte(line.doc_line)
                    + doc_local.min(self.buffer.line_text(line.doc_line).len());
            }
        }
        // Below the last visible line.
        frame
            .lines
            .last()
            .map(|l| self.buffer.line_end_byte(l.doc_line))
            .unwrap_or_else(|| self.buffer.len_bytes())
    }

    /// The checkbox hit at a window position, as the doc line it toggles.
    fn checkbox_hit(&self, position: Point<Pixels>) -> Option<usize> {
        let frame = self.last_frame.as_ref()?;
        for line in &frame.lines {
            if line.checkboxes.iter().any(|b| b.contains(&position)) {
                return Some(line.doc_line);
            }
        }
        None
    }

    /// The link span under a window position, if any.
    fn link_hit(&self, position: Point<Pixels>) -> Option<LinkHit> {
        let frame = self.last_frame.as_ref()?;
        let y = position.y - frame.bounds.top() + frame.scroll_top;
        let x = position.x - frame.bounds.left();
        for line in &frame.lines {
            if line.links.is_empty() {
                continue;
            }
            let rows = line.wrapped.wrap_boundaries().len() + 1;
            let height = line.line_height * rows as f32;
            if y < line.y || y >= line.y + height {
                continue;
            }
            let local = gpui::point(x.max(px(0.)), y - line.y);
            let ix = match line.wrapped.index_for_position(local, line.line_height) {
                Ok(ix) => ix,
                // Between/past glyphs — not ON a link's text.
                Err(_) => return None,
            };
            return line
                .links
                .iter()
                .find(|(range, _)| range.contains(&ix))
                .map(|(_, hit)| hit.clone());
        }
        None
    }

    /// Toggle the FIRST `[ ]`/`[x]` on `line` (TS `toggleCheckbox` parity):
    /// a single-char `Command` transaction that keeps the selection where it
    /// was, never focuses the editor, and emits `ContentChanged` (autosave).
    pub fn toggle_checkbox_at_line(&mut self, line: usize, cx: &mut Context<Self>) -> bool {
        if line >= self.buffer.len_lines() {
            return false;
        }
        let text = self.buffer.line_text(line);
        let Some((local, replacement)) = crate::decor::checkbox_toggle_edit(&text) else {
            return false;
        };
        let at = self.buffer.line_start_byte(line) + local;
        let old = self.buffer.slice(at..at + 1);
        let sel = (self.anchor, self.head); // same-length edit: offsets stable
        self.apply_edit(
            ChangeSet::single(at..at + 1, old, replacement.to_string()),
            sel,
            EditSource::Command,
            cx,
        );
        true
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // A checkbox click toggles WITHOUT moving the caret and WITHOUT
        // taking focus (checked before focus, mirroring the TS widget's
        // prevented mousedown).
        if let Some(line) = self.checkbox_hit(event.position) {
            self.toggle_checkbox_at_line(line, cx);
            return;
        }
        // A link press arms navigation; it fires on mouse-up unless the
        // pointer drags away (drag-select through a link stays a selection).
        self.pending_link = self
            .link_hit(event.position)
            .map(|hit| (hit, event.position));

        window.focus(&self.focus_handle);
        self.is_selecting = true;
        let offset = self.offset_for_position(event.position);
        self.head = offset;
        if !event.modifiers.shift {
            self.anchor = offset;
        }
        self.goal_x = None;
        cx.notify();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((_, down_at)) = &self.pending_link {
            let delta = event.position - *down_at;
            if delta.x.abs() > px(3.) || delta.y.abs() > px(3.) {
                self.pending_link = None;
            }
        }
        if self.is_selecting {
            self.head = self.offset_for_position(event.position);
            cx.notify();
        }
    }

    fn on_mouse_up(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.is_selecting = false;
        if let Some((hit, _)) = self.pending_link.take() {
            match hit {
                LinkHit::Wikilink { target, resolved } => {
                    // Broken links still emit — desktop navigates and creates
                    // the note on open (spec editor.md).
                    cx.emit(EditorEvent::OpenNote {
                        target,
                        resolved,
                        new_tab: event.modifiers.secondary(),
                    });
                }
                LinkHit::Url(url) => cx.emit(EditorEvent::OpenUrl { url }),
            }
        }
    }

    fn on_scroll_wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(frame) = &self.last_frame else {
            return;
        };
        let delta = event.delta.pixel_delta(frame.line_height);
        let viewport = frame.bounds.size.height;
        let max_scroll = (frame.content_height - viewport).max(px(0.));
        self.scroll_top = (self.scroll_top - delta.y).clamp(px(0.), max_scroll);
        cx.notify();
    }

    // ── UTF-16 helpers for IME ──

    fn range_from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.buffer.utf16_to_byte(range.start)..self.buffer.utf16_to_byte(range.end)
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.buffer.byte_to_utf16(range.start)..self.buffer.byte_to_utf16(range.end)
    }
}

impl EntityInputHandler for MarkdownEditor {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.buffer.slice(range))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let (start, end) = self.ordered_selection();
        Some(UTF16Selection {
            range: self.range_to_utf16(&(start..end)),
            reversed: self.head < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
        self.history.end_composition();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| {
                let (s, e) = self.ordered_selection();
                s..e
            });
        let was_composing = self.marked_range.take().is_some();
        if was_composing {
            self.history.end_composition();
        }
        let old = self.buffer.slice(range.clone());
        let caret = range.start + new_text.len();
        let source = if was_composing {
            EditSource::Ime
        } else {
            EditSource::User
        };
        self.apply_edit(
            ChangeSet::single(range, old, new_text),
            (caret, caret),
            source,
            cx,
        );
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| {
                let (s, e) = self.ordered_selection();
                s..e
            });
        if self.marked_range.is_none() {
            self.history.begin_composition();
        }
        let old = self.buffer.slice(range.clone());
        let marked = if new_text.is_empty() {
            None
        } else {
            Some(range.start..range.start + new_text.len())
        };
        let sel = new_selected_range_utf16
            .as_ref()
            .map(|r_utf16| {
                // Relative to the start of the marked text.
                let start_utf16 = self.buffer.byte_to_utf16(range.start);
                let s = start_utf16 + r_utf16.start;
                let e = start_utf16 + r_utf16.end;
                (s, e)
            });
        self.apply_edit(
            ChangeSet::single(range.clone(), old, new_text),
            {
                let caret = range.start + new_text.len();
                (caret, caret)
            },
            EditSource::Ime,
            cx,
        );
        self.marked_range = marked;
        if self.marked_range.is_none() {
            self.history.end_composition();
        }
        if let Some((s_utf16, e_utf16)) = sel {
            self.anchor = self.buffer.utf16_to_byte(s_utf16);
            self.head = self.buffer.utf16_to_byte(e_utf16);
        }
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        element_bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let frame = self.last_frame.as_ref()?;
        let range = self.range_from_utf16(&range_utf16);
        let line_ix = self.buffer.byte_to_line(range.start);
        let frame_line = frame.lines.iter().find(|l| l.doc_line == line_ix)?;
        let local = range.start - self.buffer.line_start_byte(line_ix);
        let display = frame_line.display.display_for_doc(local, MapBias::Start);
        let pos = frame_line
            .wrapped
            .position_for_index(display, frame_line.line_height)?;
        let origin = gpui::point(
            element_bounds.left() + pos.x,
            element_bounds.top() + frame_line.y - frame.scroll_top + pos.y,
        );
        Some(Bounds::new(
            origin,
            gpui::size(px(2.), frame_line.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        let offset = self.offset_for_position(point);
        Some(self.buffer.byte_to_utf16(offset))
    }
}

impl Focusable for MarkdownEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for MarkdownEditor {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context("Editor")
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .size_full()
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_home))
            .on_action(cx.listener(Self::move_end))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .child(EditorElement::new(cx.entity()))
    }
}

/// Key bindings for the `"Editor"` context. The host app calls this once.
pub fn init(cx: &mut App) {
    use gpui::KeyBinding;
    const CTX: Option<&str> = Some("Editor");
    cx.bind_keys([
        KeyBinding::new("up", MoveUp, CTX),
        KeyBinding::new("down", MoveDown, CTX),
        KeyBinding::new("left", MoveLeft, CTX),
        KeyBinding::new("right", MoveRight, CTX),
        KeyBinding::new("home", MoveHome, CTX),
        KeyBinding::new("end", MoveEnd, CTX),
        KeyBinding::new("shift-up", SelectUp, CTX),
        KeyBinding::new("shift-down", SelectDown, CTX),
        KeyBinding::new("shift-left", SelectLeft, CTX),
        KeyBinding::new("shift-right", SelectRight, CTX),
        KeyBinding::new("shift-home", SelectHome, CTX),
        KeyBinding::new("shift-end", SelectEnd, CTX),
        KeyBinding::new("backspace", Backspace, CTX),
        KeyBinding::new("delete", Delete, CTX),
        KeyBinding::new("enter", Enter, CTX),
        KeyBinding::new("cmd-a", SelectAll, CTX),
        KeyBinding::new("ctrl-a", SelectAll, CTX),
        KeyBinding::new("cmd-z", Undo, CTX),
        KeyBinding::new("ctrl-z", Undo, CTX),
        KeyBinding::new("cmd-shift-z", Redo, CTX),
        KeyBinding::new("ctrl-shift-z", Redo, CTX),
        KeyBinding::new("cmd-c", Copy, CTX),
        KeyBinding::new("ctrl-c", Copy, CTX),
        KeyBinding::new("cmd-x", Cut, CTX),
        KeyBinding::new("ctrl-x", Cut, CTX),
        KeyBinding::new("cmd-v", Paste, CTX),
        KeyBinding::new("ctrl-v", Paste, CTX),
        KeyBinding::new("cmd-left", MoveHome, CTX),
        KeyBinding::new("cmd-right", MoveEnd, CTX),
    ]);
}
