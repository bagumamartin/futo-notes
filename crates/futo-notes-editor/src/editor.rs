//! The gpui-facing editor entity. Owns the buffer/history/selection and
//! handles input (keyboard actions, IME via `EntityInputHandler`, mouse,
//! scroll); `crate::element::EditorElement` lays out and paints it.
//!
//! M-E1 scope: plain text. The decoration/display layers slot into
//! `DisplayMap::build_line` without touching this file's input model.

use std::ops::Range;
use std::time::{Duration, Instant};

use gpui::{
    actions, anchored, deferred, div, point, prelude::*, px, App, Bounds, ClipboardEntry,
    ClipboardItem, Context, CursorStyle, EntityInputHandler, EventEmitter, FocusHandle, Focusable,
    Font, ImageFormat, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollWheelEvent, UTF16Selection, Window, WrappedLine,
};

use crate::adopt::{self, AdoptOutcome, AdoptPlan};
use crate::buffer::{Bias, Buffer, ChangeSet, EditSource};
use crate::commands::{command_edit, filter_commands, Command, SlashAction, EDITOR_COMMANDS};
use crate::list_continuation;
use crate::popups::autocomplete::{build_options, wikilink_trigger, AutocompleteOption};
use crate::popups::selection_toolbar::{
    compute_toolbar_placement, should_show as toolbar_should_show, TOOLBAR_BUTTONS,
};
use crate::popups::slash_menu::{can_open_at, compute_menu_placement, slash_query, AnchorRect, Size2};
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
        ToggleBold,
        ToggleItalic,
        ToggleStrikethrough,
        Indent,
        Outdent,
        PopupUp,
        PopupDown,
        PopupConfirm,
        PopupCancel,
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

    /// Ranked note-id search backing the wikilink autocomplete. An EMPTY
    /// query should return the most recently modified notes (the TS shows
    /// the 20 most recent). The default returns nothing — the autocomplete
    /// then falls back to a substring filter over `all_note_ids`.
    fn search(&self, _query: &str) -> Vec<String> {
        Vec::new()
    }

    /// Every tag name in the vault (no leading `#`), for the tag bar's
    /// suggestion list.
    fn all_tag_names(&self) -> Vec<String> {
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

    /// Save pasted image bytes into the vault under a generated name and
    /// return the FILENAME to reference in `![](filename)`. The default
    /// refuses — the shell injects a real store (vault writes, name
    /// generation) and the paste path silently no-ops until then.
    fn save_image(&self, _bytes: &[u8], _ext: &str) -> Result<String, String> {
        Err("image saving not wired (shell ImageStore required)".into())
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
    /// The slash menu's "Image" command was committed. The shell opens its
    /// file picker, saves the image, then calls
    /// [`MarkdownEditor::insert_image_markdown`] with the vault filename.
    PickImageRequested,
}

/// Typing runs coalesce into one undo group within this window.
const TYPING_RUN_GAP: Duration = Duration::from_secs(1);

/// File extension for a clipboard image format (mirrors the TS
/// `extFromMime`; follows `@futo-notes/shared` `IMAGE_EXTENSIONS`).
fn image_format_extension(format: ImageFormat) -> &'static str {
    match format {
        ImageFormat::Png => "png",
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Webp => "webp",
        ImageFormat::Gif => "gif",
        ImageFormat::Svg => "svg",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Tiff => "tiff",
    }
}

fn log_image_paste_failure(err: &str) {
    eprintln!("[futo-notes-editor] image paste failed: {err}");
}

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

    /// Opaque surface behind popups (slash menu / autocomplete / selection
    /// toolbar), derived from the text color's polarity so it works in both
    /// themes until the shell provides real surface tokens.
    pub fn popup_background(&self) -> gpui::Hsla {
        if self.text_color.l >= 0.5 {
            gpui::hsla(0., 0., 0.13, 1.0) // light text → dark surface
        } else {
            gpui::hsla(0., 0., 1.0, 1.0)
        }
    }

    /// Border color for popups.
    pub fn popup_border(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: 0.25,
            ..self.text_color
        }
    }

    /// Background of the selected/hovered popup row.
    pub fn popup_selected_background(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: 0.12,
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
    /// Slash menu: `Some(offset of the typed '/')` while open. Validity is
    /// re-derived from the buffer (see `popups::slash_menu::slash_query`);
    /// the offset is mapped through every transaction.
    slash_from: Option<usize>,
    slash_selected: usize,
    /// Wikilink autocomplete: open flag (dismissable via Escape until the
    /// next keystroke); the `[[` trigger and query re-derive from the buffer.
    ac_open: bool,
    ac_selected: usize,
    ac_last_query: Option<String>,
    /// An adoption queued during IME composition: `(new, expected_base)`.
    pending_external: Option<(String, String)>,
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
            slash_from: None,
            slash_selected: 0,
            ac_open: false,
            ac_selected: 0,
            ac_last_query: None,
            pending_external: None,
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
        self.slash_from = None;
        self.ac_open = false;
        self.pending_external = None;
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
        self.after_transaction(&changes, source, cx);
        cx.notify();
    }

    /// Post-transaction hooks: keep popup anchors mapped, run the popup
    /// triggers for typed input, and auto-renumber ordered lists (as
    /// `EditSource::Renumber`, which joins the trigger's undo group).
    fn after_transaction(&mut self, changes: &ChangeSet, source: EditSource, cx: &mut Context<Self>) {
        if let Some(from) = self.slash_from {
            self.slash_from = Some(changes.map_offset(from, Bias::Before));
        }

        if matches!(source, EditSource::User | EditSource::Ime) {
            // Single typed character?
            let typed: Option<&str> = match changes.edits() {
                [edit] if edit.old.is_empty() && !edit.new.contains('\n') => {
                    Some(edit.new.as_str())
                }
                _ => None,
            };

            // Slash-menu trigger: `/` typed at a block start (TS
            // slashInputHandler — plain input only, not IME).
            if source == EditSource::User && typed == Some("/") && self.slash_from.is_none() {
                let from = self.head.saturating_sub(1);
                if can_open_at(&self.buffer, from) {
                    self.slash_from = Some(from);
                    self.slash_selected = 0;
                }
            }

            // Wikilink autocomplete: any typed input re-derives the trigger
            // from the buffer (activateOnTyping); Escape only dismisses
            // until the next keystroke.
            if typed.is_some() {
                self.ac_open = self.autocomplete_query().is_some();
                if self.ac_open {
                    self.ac_selected = 0;
                }
            } else if self.ac_open && self.autocomplete_query().is_none() {
                self.ac_open = false;
            }
        }

        if matches!(source, EditSource::User | EditSource::Ime | EditSource::Command) {
            self.renumber_ordered_lists(changes, cx);
        }
    }

    /// The `orderedListRenumber` listener: fix contiguous ordered blocks
    /// touched by `changes` (already applied) in one Renumber transaction.
    fn renumber_ordered_lists(&mut self, changes: &ChangeSet, cx: &mut Context<Self>) {
        let affected = list_continuation::affected_lines_after(&self.buffer, changes);
        let edits = list_continuation::compute_ordered_renumber_changes(&self.buffer, affected);
        if edits.is_empty() {
            return;
        }
        let renumber = ChangeSet::from_edits(edits);
        let sel_after = (
            renumber.map_offset(self.anchor, Bias::Before),
            renumber.map_offset(self.head, Bias::Before),
        );
        self.apply_edit(renumber, sel_after, EditSource::Renumber, cx);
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

    // ── Commands ──

    /// Execute a formatting/tag command as one `EditSource::Command`
    /// transaction (or a pure selection move for selection-only outcomes).
    pub fn exec(&mut self, command: Command, cx: &mut Context<Self>) {
        let sel = (self.anchor, self.head);
        let Some(edit) = command_edit(&self.buffer, sel, &command) else {
            return;
        };
        if edit.changes.is_empty() {
            self.anchor = edit.sel_after.0;
            self.head = edit.sel_after.1;
            self.goal_x = None;
            cx.notify();
        } else {
            self.apply_edit(edit.changes, edit.sel_after, EditSource::Command, cx);
        }
    }

    fn toggle_bold(&mut self, _: &ToggleBold, _: &mut Window, cx: &mut Context<Self>) {
        self.exec(Command::Bold, cx);
    }

    fn toggle_italic(&mut self, _: &ToggleItalic, _: &mut Window, cx: &mut Context<Self>) {
        self.exec(Command::Italic, cx);
    }

    fn toggle_strikethrough(
        &mut self,
        _: &ToggleStrikethrough,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exec(Command::Strikethrough, cx);
    }

    /// Tab: quote lines gain a `>` level; list lines indent one step;
    /// anything else is left alone (Tab types nothing).
    fn indent(&mut self, _: &Indent, _: &mut Window, cx: &mut Context<Self>) {
        let sel = (self.anchor, self.head);
        let edit = list_continuation::change_quote_depth(&self.buffer, sel, 1)
            .or_else(|| crate::commands::indent_list_lines(&self.buffer, sel));
        if let Some(edit) = edit {
            self.apply_edit(edit.changes, edit.sel_after, EditSource::Command, cx);
        }
    }

    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        let sel = (self.anchor, self.head);
        let edit = list_continuation::change_quote_depth(&self.buffer, sel, -1)
            .or_else(|| crate::commands::outdent_list_lines(&self.buffer, sel));
        if let Some(edit) = edit {
            self.apply_edit(edit.changes, edit.sel_after, EditSource::Command, cx);
        }
    }

    /// Insert `![](filename)\n` at the caret (image paste / picker flow;
    /// mirrors the TS `insertImageMarkdown` + `saveAndInsert`).
    pub fn insert_image_markdown(&mut self, filename: &str, cx: &mut Context<Self>) {
        let pos = self.head;
        let insert = format!("![]({filename})\n");
        let caret = pos + insert.len();
        self.apply_edit(
            ChangeSet::single(pos..pos, "", insert),
            (caret, caret),
            EditSource::Command,
            cx,
        );
    }

    // ── External-content adoption (sync/watcher) ──

    /// Adopt `new` when the buffer still matches `expected_base`: one
    /// minimal-diff `EditSource::External` transaction (history rebased,
    /// NO `ContentChanged`), caret/selection and scroll mapped through.
    /// Deferred while an IME composition is active (applied on unmark).
    pub fn apply_external_content(
        &mut self,
        new: &str,
        expected_base: &str,
        cx: &mut Context<Self>,
    ) -> AdoptOutcome {
        if self.marked_range.is_some() {
            self.pending_external = Some((new.to_string(), expected_base.to_string()));
            return AdoptOutcome::Deferred;
        }
        match adopt::plan_adoption(
            &self.buffer.text(),
            new,
            expected_base,
            (self.anchor, self.head),
        ) {
            AdoptPlan::SkippedDirty => AdoptOutcome::SkippedDirty,
            AdoptPlan::Noop => AdoptOutcome::Adopted,
            AdoptPlan::Apply { changes, sel_after } => {
                // Scroll anchor: the top visible line's start offset. After
                // the edit, shift scroll_top by the whole lines inserted or
                // removed above it so the viewport keeps showing the same
                // content.
                let scroll_anchor = self.last_frame.as_ref().and_then(|f| {
                    f.lines
                        .first()
                        .map(|l| (self.buffer.line_start_byte(l.doc_line), l.doc_line))
                });
                self.apply_edit(changes.clone(), sel_after, EditSource::External, cx);
                if let Some((offset, old_line)) = scroll_anchor {
                    let mapped = changes.map_offset(offset, Bias::Before);
                    let new_line = self.buffer.byte_to_line(mapped);
                    let delta = new_line as isize - old_line as isize;
                    if delta != 0 {
                        self.scroll_top = (self.scroll_top
                            + self.style.line_height * delta as f32)
                            .max(px(0.));
                    }
                }
                AdoptOutcome::Adopted
            }
        }
    }

    /// Apply an adoption queued during IME composition (composition ended).
    fn flush_pending_external(&mut self, cx: &mut Context<Self>) {
        if let Some((new, base)) = self.pending_external.take() {
            self.apply_external_content(&new, &base, cx);
        }
    }

    // ── Popup state (slash menu / wikilink autocomplete) ──

    /// The open slash menu, when still valid: `(from, query)`.
    fn slash_state(&self) -> Option<(usize, String)> {
        let from = self.slash_from?;
        slash_query(&self.buffer, from, (self.anchor, self.head)).map(|q| (from, q))
    }

    /// The open autocomplete, when still valid:
    /// `(line, open_offset_in_line, query)`.
    fn autocomplete_state(&self) -> Option<(usize, usize, String)> {
        if !self.ac_open {
            return None;
        }
        self.autocomplete_query()
    }

    /// The `[[` trigger at the caret regardless of the open flag.
    fn autocomplete_query(&self) -> Option<(usize, usize, String)> {
        if self.anchor != self.head {
            return None;
        }
        let line = self.buffer.byte_to_line(self.head);
        let line_start = self.buffer.line_start_byte(line);
        let text = self.buffer.line_text(line);
        let (open, query) = wikilink_trigger(&text, self.head - line_start)?;
        Some((line, open, query.to_string()))
    }

    /// Drop popup state that no longer validates (cursor moved, `/`
    /// deleted, newline crossed, `]]` closed, …). Runs at render + before
    /// popup key actions.
    fn validate_popups(&mut self) {
        if self.slash_from.is_some() && self.slash_state().is_none() {
            self.slash_from = None;
        }
        if self.ac_open {
            match self.autocomplete_query() {
                Some((_, _, query)) => {
                    if self.ac_last_query.as_deref() != Some(query.as_str()) {
                        self.ac_selected = 0;
                        self.ac_last_query = Some(query);
                    }
                }
                None => self.ac_open = false,
            }
        }
    }

    fn any_popup_open(&mut self) -> bool {
        self.validate_popups();
        self.slash_from.is_some() || self.ac_open
    }

    fn popup_up(&mut self, _: &PopupUp, window: &mut Window, cx: &mut Context<Self>) {
        self.move_popup_selection(-1, window, cx);
    }

    fn popup_down(&mut self, _: &PopupDown, window: &mut Window, cx: &mut Context<Self>) {
        self.move_popup_selection(1, window, cx);
    }

    fn move_popup_selection(&mut self, delta: isize, _: &mut Window, cx: &mut Context<Self>) {
        self.validate_popups();
        if let Some((_, query)) = self.slash_state() {
            let len = filter_commands(&query, EDITOR_COMMANDS).len();
            if len > 0 {
                self.slash_selected =
                    (self.slash_selected as isize + delta).rem_euclid(len as isize) as usize;
            }
        } else if let Some((_, _, query)) = self.autocomplete_state() {
            let len = build_options(&query, self.notes.as_ref()).len();
            if len > 0 {
                self.ac_selected =
                    (self.ac_selected as isize + delta).rem_euclid(len as isize) as usize;
            }
        }
        cx.notify();
    }

    fn popup_confirm(&mut self, _: &PopupConfirm, _: &mut Window, cx: &mut Context<Self>) {
        self.validate_popups();
        if self.slash_from.is_some() {
            let ix = self.slash_selected;
            self.commit_slash_command(ix, cx);
        } else if self.ac_open {
            let ix = self.ac_selected;
            self.commit_autocomplete(ix, cx);
        }
    }

    fn popup_cancel(&mut self, _: &PopupCancel, _: &mut Window, cx: &mut Context<Self>) {
        self.slash_from = None;
        self.ac_open = false;
        cx.notify();
    }

    /// Commit slash command `ix` of the CURRENT filtered list: delete
    /// `/query`, close the menu, run the command (TS `commitCommand`).
    fn commit_slash_command(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((from, query)) = self.slash_state() else {
            return;
        };
        let action = {
            let filtered = filter_commands(&query, EDITOR_COMMANDS);
            let Some(cmd) = filtered.get(ix) else {
                return;
            };
            cmd.action.clone()
        };
        let to = self.head;
        let old = self.buffer.slice(from..to);
        self.slash_from = None;
        self.apply_edit(
            ChangeSet::single(from..to, old, ""),
            (from, from),
            EditSource::Command,
            cx,
        );
        match action {
            SlashAction::Exec(command) => self.exec(command, cx),
            SlashAction::PickImage => cx.emit(EditorEvent::PickImageRequested),
        }
    }

    /// Commit autocomplete row `ix`: replace the query with the full path
    /// plus `]]` (the dropdown label shows the shortest unique suffix, the
    /// document gets the unambiguous full path).
    fn commit_autocomplete(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some((line, open, query)) = self.autocomplete_state() else {
            return;
        };
        let options = build_options(&query, self.notes.as_ref());
        let Some(option) = options.get(ix) else {
            return;
        };
        let (start, end, insert) = crate::popups::autocomplete::commit_edit(
            &self.buffer,
            line,
            open,
            self.head,
            &option.id,
        );
        let caret = start + insert.len();
        let old = self.buffer.slice(start..end);
        self.ac_open = false;
        self.apply_edit(
            ChangeSet::single(start..end, old, insert),
            (caret, caret),
            EditSource::Command,
            cx,
        );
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
            // List-item Backspace first: dedent at content start / delete an
            // empty item (listContinuation.ts handleBackspace).
            if let Some(edit) =
                list_continuation::handle_backspace(&self.buffer, (self.anchor, self.head))
            {
                self.apply_edit(edit.changes, edit.sel_after, EditSource::User, cx);
                return;
            }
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
        // List continuation runs before the plain newline (listContinuation.ts
        // handleEnter): continue list/quote items, clear empty items, escape
        // hatch past a closing fence, strip stray leading spaces.
        let blocks = BlockMap::build(&self.buffer);
        if let Some(edit) =
            list_continuation::handle_enter(&self.buffer, &blocks, (self.anchor, self.head))
        {
            self.apply_edit(edit.changes, edit.sel_after, EditSource::User, cx);
            return;
        }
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
        let Some(item) = cx.read_from_clipboard() else {
            return;
        };
        self.paste_clipboard_item(item, cx);
    }

    /// Paste gate: text wins whenever present (a browser "Copy Image" that
    /// also carries text/plain pastes as text — same rule as the TS
    /// `looksLikeImagePaste`: image only when NO text entry exists). An
    /// image-only clipboard goes through the shell's `ImageStore` and
    /// inserts `![](filename)`.
    pub(crate) fn paste_clipboard_item(&mut self, item: ClipboardItem, cx: &mut Context<Self>) {
        if let Some(text) = item.text() {
            self.replace_selection(&text, cx);
            return;
        }
        if let Some(image) = item.into_entries().find_map(|entry| match entry {
            ClipboardEntry::Image(image) => Some(image),
            _ => None,
        }) {
            let ext = image_format_extension(image.format);
            match self.images.save_image(&image.bytes, ext) {
                Ok(filename) => self.insert_image_markdown(&filename, cx),
                Err(err) => log_image_paste_failure(&err),
            }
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

    // ── Popup rendering ──

    /// Window position + row height of a doc offset, from the last painted
    /// frame (`None` before the first frame or when scrolled out of view).
    fn window_position_for_offset(&self, offset: usize) -> Option<(Point<Pixels>, Pixels)> {
        let frame = self.last_frame.as_ref()?;
        let line_ix = self.buffer.byte_to_line(offset);
        let line = frame.lines.iter().find(|l| l.doc_line == line_ix)?;
        let local = offset.saturating_sub(self.buffer.line_start_byte(line_ix));
        let display = line.display.display_for_doc(local, MapBias::Start);
        let pos = line.wrapped.position_for_index(display, line.line_height)?;
        Some((
            point(
                frame.bounds.left() + pos.x,
                frame.bounds.top() + line.y - frame.scroll_top + pos.y,
            ),
            line.line_height,
        ))
    }

    fn popup_container(&self, width: Pixels) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .w(width)
            .bg(self.style.popup_background())
            .border_1()
            .border_color(self.style.popup_border())
            .rounded(px(8.))
            .py(px(4.))
            .text_size(px(13.))
            .text_color(self.style.text_color)
    }

    fn render_slash_menu(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (from, query) = self.slash_state()?;
        let (anchor_pos, line_height) = self.window_position_for_offset(from)?;
        let filtered = filter_commands(&query, EDITOR_COMMANDS);
        let selected = self.slash_selected.min(filtered.len().saturating_sub(1));

        const MENU_WIDTH: f32 = 260.;
        const ROW_HEIGHT: f32 = 40.;
        let menu_height = if filtered.is_empty() {
            36.
        } else {
            (filtered.len() as f32 * ROW_HEIGHT + 8.).min(328.)
        };
        let viewport = window.viewport_size();
        let (top, left) = compute_menu_placement(
            AnchorRect {
                top: f32::from(anchor_pos.y),
                bottom: f32::from(anchor_pos.y + line_height),
                left: f32::from(anchor_pos.x),
            },
            Size2 {
                width: MENU_WIDTH,
                height: menu_height,
            },
            Size2 {
                width: f32::from(viewport.width),
                height: f32::from(viewport.height),
            },
        );

        let mut menu = self.popup_container(px(MENU_WIDTH));
        if filtered.is_empty() {
            menu = menu.child(
                div()
                    .px(px(10.))
                    .py(px(6.))
                    .text_color(self.style.marker_color())
                    .child("No matching blocks"),
            );
        }
        for (ix, cmd) in filtered.iter().enumerate() {
            let is_selected = ix == selected;
            let mut row = div()
                .flex()
                .flex_col()
                .px(px(10.))
                .py(px(4.))
                .child(div().child(cmd.label))
                .child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.style.marker_color())
                        .child(cmd.hint),
                )
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, _, _, cx| {
                        // Commit on the PRESS (spec editor.md: mouse commit
                        // happens on mousedown, not click).
                        cx.stop_propagation();
                        editor.commit_slash_command(ix, cx);
                    }),
                )
                .on_mouse_move(cx.listener(move |editor, _, _, cx| {
                    if editor.slash_selected != ix {
                        editor.slash_selected = ix;
                        cx.notify();
                    }
                }));
            if is_selected {
                row = row.bg(self.style.popup_selected_background());
            }
            menu = menu.child(row);
        }

        Some(
            deferred(
                anchored()
                    .position(point(px(left), px(top)))
                    .child(menu),
            )
            .into_any_element(),
        )
    }

    fn render_autocomplete(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        let (line, open, query) = self.autocomplete_state()?;
        let open_offset = self.buffer.line_start_byte(line) + open;
        let (anchor_pos, line_height) = self.window_position_for_offset(open_offset)?;
        let options: Vec<AutocompleteOption> = build_options(&query, self.notes.as_ref());
        if options.is_empty() {
            return None; // TS returns null → no dropdown
        }
        let selected = self.ac_selected.min(options.len() - 1);

        const MENU_WIDTH: f32 = 320.;
        const ROW_HEIGHT: f32 = 26.;
        let menu_height = (options.len() as f32 * ROW_HEIGHT + 8.).min(320.);
        let viewport = window.viewport_size();
        let (top, left) = compute_menu_placement(
            AnchorRect {
                top: f32::from(anchor_pos.y),
                bottom: f32::from(anchor_pos.y + line_height),
                left: f32::from(anchor_pos.x),
            },
            Size2 {
                width: MENU_WIDTH,
                height: menu_height,
            },
            Size2 {
                width: f32::from(viewport.width),
                height: f32::from(viewport.height),
            },
        );

        let mut menu = self.popup_container(px(MENU_WIDTH));
        for (ix, option) in options.iter().enumerate() {
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.))
                .px(px(10.))
                .py(px(3.))
                .child(div().child(option.display.clone()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |editor, _, _, cx| {
                        cx.stop_propagation();
                        editor.commit_autocomplete(ix, cx);
                    }),
                )
                .on_mouse_move(cx.listener(move |editor, _, _, cx| {
                    if editor.ac_selected != ix {
                        editor.ac_selected = ix;
                        cx.notify();
                    }
                }));
            if let Some(detail) = &option.detail {
                row = row.child(
                    div()
                        .text_size(px(11.))
                        .text_color(self.style.marker_color())
                        .child(detail.clone()),
                );
            }
            if ix == selected {
                row = row.bg(self.style.popup_selected_background());
            }
            menu = menu.child(row);
        }

        Some(
            deferred(
                anchored()
                    .position(point(px(left), px(top)))
                    .child(menu),
            )
            .into_any_element(),
        )
    }

    fn render_selection_toolbar(
        &mut self,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::AnyElement> {
        if !self.focus_handle.is_focused(window) {
            return None;
        }
        let blocks = BlockMap::build(&self.buffer);
        if !toolbar_should_show(&self.buffer, &blocks, (self.anchor, self.head)) {
            return None;
        }
        let (start, _) = self.ordered_selection();
        let (anchor_pos, line_height) = self.window_position_for_offset(start)?;

        const BUTTON_WIDTH: f32 = 34.;
        const TOOLBAR_HEIGHT: f32 = 32.;
        let width = TOOLBAR_BUTTONS.len() as f32 * BUTTON_WIDTH + 10.;
        let viewport = window.viewport_size();
        let (top, left) = compute_toolbar_placement(
            AnchorRect {
                top: f32::from(anchor_pos.y),
                bottom: f32::from(anchor_pos.y + line_height),
                left: f32::from(anchor_pos.x),
            },
            Size2 {
                width,
                height: TOOLBAR_HEIGHT,
            },
            Size2 {
                width: f32::from(viewport.width),
                height: f32::from(viewport.height),
            },
        );

        let mut bar = div()
            .flex()
            .flex_row()
            .items_center()
            .gap(px(2.))
            .px(px(5.))
            .h(px(TOOLBAR_HEIGHT))
            .bg(self.style.popup_background())
            .border_1()
            .border_color(self.style.popup_border())
            .rounded(px(8.))
            .text_size(px(12.))
            .text_color(self.style.text_color);
        for (label, glyph, command) in TOOLBAR_BUTTONS {
            let command = command.clone();
            let glyph_text = match *glyph {
                "Bold" => "B",
                "Italic" => "I",
                "Strikethrough" => "S̶",
                "Code" => "<>",
                "Link" => "🔗",
                other => other,
            };
            let _ = label; // reserved for tooltips once the shell styles this
            bar = bar.child(
                div()
                    .w(px(BUTTON_WIDTH - 4.))
                    .h(px(24.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(5.))
                    .child(glyph_text)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _, _, cx| {
                            // preventDefault-equivalent: keep the selection
                            // alive so the command sees the original range.
                            cx.stop_propagation();
                            editor.exec(command.clone(), cx);
                        }),
                    ),
            );
        }

        Some(
            deferred(
                anchored()
                    .position(point(px(left), px(top)))
                    .child(bar),
            )
            .into_any_element(),
        )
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

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.history.end_composition();
        self.flush_pending_external(cx);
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
        if was_composing {
            self.flush_pending_external(cx);
        }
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
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Popup keys (Up/Down/Enter/Tab/Escape) bind under
        // `"Editor && popup"` — the flag is stamped here so the bindings
        // only fire while a menu is actually open.
        let popup_open = self.any_popup_open();
        let key_context = if popup_open { "Editor popup" } else { "Editor" };

        let mut root = div()
            .key_context(key_context)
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
            .on_action(cx.listener(Self::toggle_bold))
            .on_action(cx.listener(Self::toggle_italic))
            .on_action(cx.listener(Self::toggle_strikethrough))
            .on_action(cx.listener(Self::indent))
            .on_action(cx.listener(Self::outdent))
            .on_action(cx.listener(Self::popup_up))
            .on_action(cx.listener(Self::popup_down))
            .on_action(cx.listener(Self::popup_confirm))
            .on_action(cx.listener(Self::popup_cancel))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_scroll_wheel(cx.listener(Self::on_scroll_wheel))
            .child(EditorElement::new(cx.entity()));

        // Popups render deferred + anchored inside the editor's own tree:
        // the editor keeps focus, commits happen on mouse-down.
        if let Some(menu) = self.render_slash_menu(window, cx) {
            root = root.child(menu);
        } else if let Some(menu) = self.render_autocomplete(window, cx) {
            root = root.child(menu);
        } else if let Some(toolbar) = self.render_selection_toolbar(window, cx) {
            root = root.child(toolbar);
        }
        root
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
        // Formatting commands (markdownToolbar.ts keymap).
        KeyBinding::new("cmd-b", ToggleBold, CTX),
        KeyBinding::new("ctrl-b", ToggleBold, CTX),
        KeyBinding::new("cmd-i", ToggleItalic, CTX),
        KeyBinding::new("ctrl-i", ToggleItalic, CTX),
        KeyBinding::new("cmd-shift-s", ToggleStrikethrough, CTX),
        KeyBinding::new("ctrl-shift-s", ToggleStrikethrough, CTX),
        // Tab handles list indent + quote depth only; on other lines it is
        // a no-op (the handler bails), never a literal tab.
        KeyBinding::new("tab", Indent, CTX),
        KeyBinding::new("shift-tab", Outdent, CTX),
    ]);
    // Popup navigation binds under `Editor && popup` and is registered
    // AFTER the base bindings so it wins while a menu is open.
    const POPUP: Option<&str> = Some("Editor && popup");
    cx.bind_keys([
        KeyBinding::new("up", PopupUp, POPUP),
        KeyBinding::new("down", PopupDown, POPUP),
        KeyBinding::new("enter", PopupConfirm, POPUP),
        KeyBinding::new("tab", PopupConfirm, POPUP),
        KeyBinding::new("escape", PopupCancel, POPUP),
    ]);
}

#[cfg(test)]
mod entity_tests {
    use super::*;
    use gpui::TestAppContext;
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::Mutex;

    fn editor(cx: &mut TestAppContext, content: &str) -> gpui::Entity<MarkdownEditor> {
        let content = content.to_string();
        cx.new(|cx| MarkdownEditor::new(&content, EditorStyle::default_for_tests(), cx))
    }

    fn events_of(
        cx: &mut TestAppContext,
        editor: &gpui::Entity<MarkdownEditor>,
    ) -> Rc<RefCell<Vec<EditorEvent>>> {
        let events: Rc<RefCell<Vec<EditorEvent>>> = Rc::default();
        let sink = events.clone();
        cx.update(|cx| {
            cx.subscribe(editor, move |_, event: &EditorEvent, _| {
                sink.borrow_mut().push(event.clone());
            })
            .detach();
        });
        events
    }

    // ── apply_external_content (adopt contract) ──

    #[gpui::test]
    fn clean_adopt_preserves_caret_across_upstream_insertion(cx: &mut TestAppContext) {
        let ed = editor(cx, "alpha\nbeta");
        ed.update(cx, |ed, cx| {
            ed.set_selection(8, 8, cx); // inside "beta"
            let outcome = ed.apply_external_content("inserted\nalpha\nbeta", "alpha\nbeta", cx);
            assert_eq!(outcome, AdoptOutcome::Adopted);
            assert_eq!(ed.text(), "inserted\nalpha\nbeta");
            // Caret still points at the same character ("ta").
            assert_eq!(ed.selection(), (17, 17));
        });
    }

    #[gpui::test]
    fn dirty_editor_refuses_adoption(cx: &mut TestAppContext) {
        let ed = editor(cx, "local draft");
        ed.update(cx, |ed, cx| {
            let outcome = ed.apply_external_content("remote", "some other base", cx);
            assert_eq!(outcome, AdoptOutcome::SkippedDirty);
            assert_eq!(ed.text(), "local draft", "dirty draft always wins");
        });
    }

    #[gpui::test]
    fn adopt_emits_no_content_changed(cx: &mut TestAppContext) {
        let ed = editor(cx, "base");
        let events = events_of(cx, &ed);
        ed.update(cx, |ed, cx| {
            let outcome = ed.apply_external_content("base plus remote", "base", cx);
            assert_eq!(outcome, AdoptOutcome::Adopted);
        });
        assert!(
            events.borrow().is_empty(),
            "adoption must be echo-free (got {:?})",
            events.borrow()
        );
        // Sanity: a user edit through the same pipeline DOES emit.
        ed.update(cx, |ed, cx| {
            let len = ed.buffer.len_bytes();
            ed.apply_edit(
                ChangeSet::single(len..len, "", "!"),
                (len + 1, len + 1),
                EditSource::User,
                cx,
            );
        });
        assert_eq!(events.borrow().as_slice(), &[EditorEvent::ContentChanged]);
    }

    #[gpui::test]
    fn adopt_defers_during_ime_composition_and_applies_on_unmark(cx: &mut TestAppContext) {
        let ed = editor(cx, "base");
        let events = events_of(cx, &ed);
        ed.update(cx, |ed, cx| {
            ed.marked_range = Some(0..0); // composition active
            let outcome = ed.apply_external_content("base remote", "base", cx);
            assert_eq!(outcome, AdoptOutcome::Deferred);
            assert_eq!(ed.text(), "base", "deferred adopt must not touch the buffer");
            assert!(ed.pending_external.is_some());

            // Composition ends → the queued adopt applies (still clean).
            ed.marked_range = None;
            ed.flush_pending_external(cx);
            assert_eq!(ed.text(), "base remote");
            assert!(ed.pending_external.is_none());
        });
        assert!(events.borrow().is_empty(), "deferred adopt is still echo-free");
    }

    #[gpui::test]
    fn adopt_rebases_undo_history(cx: &mut TestAppContext) {
        let ed = editor(cx, "abc");
        ed.update(cx, |ed, cx| {
            // User appends "X".
            ed.apply_edit(
                ChangeSet::single(3..3, "", "X"),
                (4, 4),
                EditSource::User,
                cx,
            );
            assert_eq!(ed.text(), "abcX");
            // External prepend rebases history.
            let outcome = ed.apply_external_content("00abcX", "abcX", cx);
            assert_eq!(outcome, AdoptOutcome::Adopted);
            // Undo removes the "X" at its REBASED position.
            let (steps, _) = ed.history.undo().expect("undo available after rebase");
            for cs in &steps {
                ed.buffer.apply(cs);
            }
            assert_eq!(ed.text(), "00abc");
        });
    }

    // ── clipboard paste gate ──

    struct RecordingImages {
        saved: Mutex<Vec<(usize, String)>>,
        result: Result<String, String>,
    }

    impl ImageStore for RecordingImages {
        fn save_image(&self, bytes: &[u8], ext: &str) -> Result<String, String> {
            self.saved.lock().unwrap().push((bytes.len(), ext.into()));
            self.result.clone()
        }
    }

    #[gpui::test]
    fn image_only_clipboard_saves_and_inserts_markdown(cx: &mut TestAppContext) {
        let ed = editor(cx, "");
        let events = events_of(cx, &ed);
        let store = std::sync::Arc::new(RecordingImages {
            saved: Mutex::new(Vec::new()),
            result: Ok("image-1.png".into()),
        });
        ed.update(cx, |ed, cx| {
            ed.set_image_store(store.clone());
            let image = gpui::Image::from_bytes(ImageFormat::Png, vec![1, 2, 3]);
            ed.paste_clipboard_item(ClipboardItem::new_image(&image), cx);
            assert_eq!(ed.text(), "![](image-1.png)\n");
        });
        assert_eq!(
            store.saved.lock().unwrap().as_slice(),
            &[(3usize, "png".to_string())]
        );
        assert_eq!(events.borrow().as_slice(), &[EditorEvent::ContentChanged]);
    }

    #[gpui::test]
    fn text_clipboard_pastes_as_text_never_as_image(cx: &mut TestAppContext) {
        let ed = editor(cx, "");
        let store = std::sync::Arc::new(RecordingImages {
            saved: Mutex::new(Vec::new()),
            result: Ok("never.png".into()),
        });
        ed.update(cx, |ed, cx| {
            ed.set_image_store(store.clone());
            ed.paste_clipboard_item(ClipboardItem::new_string("hello".into()), cx);
            assert_eq!(ed.text(), "hello");
        });
        assert!(store.saved.lock().unwrap().is_empty());
    }

    #[gpui::test]
    fn image_paste_without_store_is_a_safe_noop(cx: &mut TestAppContext) {
        let ed = editor(cx, "keep");
        let events = events_of(cx, &ed);
        ed.update(cx, |ed, cx| {
            let image = gpui::Image::from_bytes(ImageFormat::Png, vec![9]);
            ed.paste_clipboard_item(ClipboardItem::new_image(&image), cx);
            assert_eq!(ed.text(), "keep");
        });
        assert!(events.borrow().is_empty());
    }

    // ── slash menu triggers + commit (entity level) ──

    fn type_char(ed: &mut MarkdownEditor, ch: &str, cx: &mut Context<MarkdownEditor>) {
        let at = ed.head;
        ed.apply_edit(
            ChangeSet::single(at..at, "", ch),
            (at + ch.len(), at + ch.len()),
            EditSource::User,
            cx,
        );
    }

    #[gpui::test]
    fn slash_at_block_start_opens_menu_and_commit_runs_command(cx: &mut TestAppContext) {
        let ed = editor(cx, "");
        ed.update(cx, |ed, cx| {
            type_char(ed, "/", cx);
            assert_eq!(ed.slash_from, Some(0));
            for ch in ["h", "e", "a", "d"] {
                type_char(ed, ch, cx);
            }
            let (_, query) = ed.slash_state().expect("menu open");
            assert_eq!(query, "head");
            // Second row = heading-2 (filter order pins heading-1..3 first).
            ed.commit_slash_command(1, cx);
            assert_eq!(ed.text(), "## ");
            assert_eq!(ed.slash_from, None);
        });
    }

    #[gpui::test]
    fn slash_mid_line_does_not_open(cx: &mut TestAppContext) {
        let ed = editor(cx, "hello");
        ed.update(cx, |ed, cx| {
            ed.set_selection(5, 5, cx);
            type_char(ed, "/", cx);
            assert_eq!(ed.slash_from, None);
        });
    }

    #[gpui::test]
    fn deleting_the_slash_closes_the_menu(cx: &mut TestAppContext) {
        let ed = editor(cx, "");
        ed.update(cx, |ed, cx| {
            type_char(ed, "/", cx);
            assert!(ed.slash_state().is_some());
            ed.apply_edit(
                ChangeSet::single(0..1, "/", ""),
                (0, 0),
                EditSource::User,
                cx,
            );
            assert!(ed.slash_state().is_none());
            ed.validate_popups();
            assert_eq!(ed.slash_from, None);
        });
    }

    // ── wikilink autocomplete (entity level) ──

    struct StaticNotes(Vec<String>);
    impl NotesProvider for StaticNotes {
        fn all_note_ids(&self) -> Vec<String> {
            self.0.clone()
        }
    }

    #[gpui::test]
    fn double_bracket_opens_autocomplete_and_commit_inserts_full_path(cx: &mut TestAppContext) {
        let ed = editor(cx, "");
        ed.update(cx, |ed, cx| {
            ed.set_notes_provider(std::sync::Arc::new(StaticNotes(vec![
                "Projects/Roadmap".into(),
                "Notes/Other".into(),
            ])));
            type_char(ed, "[", cx);
            assert!(!ed.ac_open, "single bracket is not a trigger");
            type_char(ed, "[", cx);
            assert!(ed.ac_open);
            for ch in ["r", "o", "a", "d"] {
                type_char(ed, ch, cx);
            }
            let (_, _, query) = ed.autocomplete_state().expect("open");
            assert_eq!(query, "road");
            ed.commit_autocomplete(0, cx);
            assert_eq!(ed.text(), "[[Projects/Roadmap]]");
            assert!(!ed.ac_open);
            assert_eq!(ed.selection(), (ed.text().len(), ed.text().len()));
        });
    }

    #[gpui::test]
    fn escape_dismisses_until_next_keystroke(cx: &mut TestAppContext) {
        let ed = editor(cx, "");
        ed.update(cx, |ed, cx| {
            ed.set_notes_provider(std::sync::Arc::new(StaticNotes(vec!["note".into()])));
            type_char(ed, "[", cx);
            type_char(ed, "[", cx);
            assert!(ed.ac_open);
            // Escape (via the action handler's state change).
            ed.ac_open = false;
            ed.validate_popups();
            assert!(!ed.ac_open, "stays closed while nothing is typed");
            // Next keystroke re-derives the trigger and reopens (TS
            // activateOnTyping semantics).
            type_char(ed, "n", cx);
            assert!(ed.ac_open);
        });
    }

    // ── ordered-list renumber wiring (entity level) ──

    #[gpui::test]
    fn user_edit_triggers_renumber_and_undo_reverts_both(cx: &mut TestAppContext) {
        let ed = editor(cx, "1. a\n2. b");
        ed.update(cx, |ed, cx| {
            // Insert a new item line after "1. a" (what Enter continuation
            // produces), as a USER edit.
            ed.apply_edit(
                ChangeSet::single(4..4, "", "\n2. x"),
                (9, 9),
                EditSource::User,
                cx,
            );
            assert_eq!(ed.text(), "1. a\n2. x\n3. b", "renumber joined the edit");
            // One undo reverts BOTH the renumber and the user edit.
            if let Some((steps, sel)) = ed.history.undo() {
                for cs in &steps {
                    ed.buffer.apply(cs);
                }
                ed.anchor = sel.0;
                ed.head = sel.1;
            }
            assert_eq!(ed.text(), "1. a\n2. b");
        });
    }

    // ── exec / tag bar commands through the editor ──

    #[gpui::test]
    fn exec_insert_header_tag_emits_content_changed(cx: &mut TestAppContext) {
        let ed = editor(cx, "body");
        let events = events_of(cx, &ed);
        ed.update(cx, |ed, cx| {
            ed.exec(Command::InsertHeaderTag("work".into()), cx);
            assert_eq!(ed.text(), "#work\n\nbody");
            ed.exec(Command::RemoveHeaderTag("#work".into()), cx);
            assert_eq!(ed.text(), "body");
        });
        assert_eq!(
            events.borrow().as_slice(),
            &[EditorEvent::ContentChanged, EditorEvent::ContentChanged]
        );
    }

    #[gpui::test]
    fn exec_bold_wraps_selection_as_one_command_transaction(cx: &mut TestAppContext) {
        let ed = editor(cx, "hello world");
        ed.update(cx, |ed, cx| {
            ed.set_selection(0, 5, cx);
            ed.exec(Command::Bold, cx);
            assert_eq!(ed.text(), "**hello** world");
            assert_eq!(ed.selection(), (2, 7));
        });
    }
}
