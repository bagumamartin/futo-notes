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
use crate::parse::table::{parse_markdown_table, Align, ParsedTable};
use crate::parse::table_ops;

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
        CellNext,
        CellPrev,
        CellEscape,
    ]
);

/// Character class for double-click word selection: 2 = word (alphanumeric
/// or `_`), 1 = punctuation, 0 = whitespace. A double-click expands over the
/// run sharing the clicked char's class.
fn char_class(c: char) -> u8 {
    if c.is_alphanumeric() || c == '_' {
        2
    } else if c.is_whitespace() {
        0
    } else {
        1
    }
}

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

/// Table cell edits commit (one re-serialize of the WHOLE table as a single
/// `EditSource::Command` transaction) after this quiet period — the port of
/// `SYNC_DEBOUNCE_MS` in `src/lib/editorUX/tableEditor.ts`.
pub const TABLE_CELL_SYNC_DEBOUNCE_MS: u64 = 180;

/// The in-place table cell editor: ONE focused mini cell editor overlaying
/// the rendered table widget (the plan's projection model — the table stays
/// a buffer region; this is the native port of the TS `TableEditorWidget`
/// interaction contract).
#[derive(Debug, Clone)]
pub(crate) struct TableEdit {
    /// Doc line of the region's header row — the region's identity. Cell
    /// state dissolves when no table region starts here anymore.
    pub(crate) header_line: usize,
    /// Focused row: `-1` = header row, else data row index.
    pub(crate) row: isize,
    pub(crate) col: usize,
    /// Working parsed copy (the TS widget's `this.table`) — the focused
    /// cell's live text is applied on every settled keystroke, so pending
    /// edits are never invisible to a content read.
    pub(crate) table: ParsedTable,
    /// The focused cell's raw text plus its local selection (byte offsets).
    pub(crate) text: String,
    pub(crate) anchor: usize,
    pub(crate) head: usize,
    /// IME marked range within `text` (composition suspends table sync,
    /// mirroring the TS `isComposing` gate).
    pub(crate) marked: Option<Range<usize>>,
    /// An uncommitted change is pending the debounce (or a flush).
    pub(crate) dirty: bool,
    /// Debounce generation — bumped per change; a timer task commits only
    /// while its generation is still current.
    pub(crate) generation: u64,
}

/// The right-click table context menu (anchored-popup pattern).
#[derive(Debug, Clone)]
pub(crate) struct TableMenu {
    header_line: usize,
    /// `-1` = header row.
    row: isize,
    col: usize,
    position: Point<Pixels>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableMenuOp {
    InsertRowAbove,
    InsertRowBelow,
    InsertColLeft,
    InsertColRight,
    DeleteRow,
    DeleteCol,
    CycleAlign,
}

pub(crate) const TABLE_MENU_ITEMS: &[(&str, TableMenuOp)] = &[
    ("Insert row above", TableMenuOp::InsertRowAbove),
    ("Insert row below", TableMenuOp::InsertRowBelow),
    ("Insert column left", TableMenuOp::InsertColLeft),
    ("Insert column right", TableMenuOp::InsertColRight),
    ("Delete row", TableMenuOp::DeleteRow),
    ("Delete column", TableMenuOp::DeleteCol),
    ("Cycle alignment", TableMenuOp::CycleAlign),
];

/// The focused cell's text for `(row, col)` of a parsed table (`-1` = header).
fn cell_text_of(table: &ParsedTable, row: isize, col: usize) -> String {
    if row < 0 {
        table
            .headers
            .get(col)
            .map(|c| c.content.clone())
            .unwrap_or_default()
    } else {
        table
            .rows
            .get(row as usize)
            .and_then(|r| r.get(col))
            .map(|c| c.content.clone())
            .unwrap_or_default()
    }
}

/// Cells are plain text: newlines aren't valid in markdown cells, so any
/// inserted text collapses them to spaces (TS `cellTextFromElement`).
fn clean_cell_insert(text: &str) -> String {
    text.replace("\r\n", " ").replace(['\n', '\r'], " ")
}

// UTF-16 code-unit ↔ byte offset conversions for a plain string (the cell
// editor's IME coordinate space; the buffer path uses the rope's converters).

fn str_byte_to_utf16(s: &str, byte: usize) -> usize {
    s[..byte.min(s.len())].chars().map(char::len_utf16).sum()
}

fn str_utf16_to_byte(s: &str, cu: usize) -> usize {
    let mut count = 0;
    for (ix, ch) in s.char_indices() {
        if count >= cu {
            return ix;
        }
        count += ch.len_utf16();
    }
    s.len()
}

fn prev_char_boundary(s: &str, at: usize) -> usize {
    s[..at.min(s.len())]
        .char_indices()
        .next_back()
        .map(|(ix, _)| ix)
        .unwrap_or(0)
}

fn next_char_boundary(s: &str, at: usize) -> usize {
    let at = at.min(s.len());
    s[at..]
        .chars()
        .next()
        .map(|c| at + c.len_utf8())
        .unwrap_or(s.len())
}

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
        // Steps 5/4/3/1.5/1.5 px: the top four levels are ≥3px apart so they
        // read as distinct even on a single-weight font; h5/h6 lean on the
        // color mute in `heading_color` where size can no longer carry it.
        match level {
            1 => px(28.),
            2 => px(23.),
            3 => px(19.),
            4 => px(16.),
            5 => px(14.5),
            _ => px(13.),
        }
    }

    pub fn heading_line_height(level: u8) -> Pixels {
        let ratio = match level {
            1 => 1.2,
            2 => 1.2,
            3 => 1.25,
            4 => 1.3,
            5 => 1.35,
            _ => 1.4,
        };
        Self::heading_font_size(level) * ratio
    }

    /// Per-level heading weight ramp (h1/h2 heaviest, tapering to h6). Renders
    /// fully only with a font that ships the whole 100–900 range; a family with
    /// just Regular/Bold snaps 600/700/800 to Bold — the size + color ramps
    /// still keep every level distinct there.
    pub fn heading_weight(level: u8) -> gpui::FontWeight {
        match level {
            1 | 2 => gpui::FontWeight::EXTRA_BOLD,
            3 | 4 => gpui::FontWeight::BOLD,
            _ => gpui::FontWeight::SEMIBOLD,
        }
    }

    /// Per-level heading color: h1–h4 full text color; h5/h6 mute via alpha
    /// (same blend-toward-bg technique as `marker_color`), so the smallest
    /// headings read as labels in both themes.
    pub fn heading_color(&self, level: u8) -> gpui::Hsla {
        let mute = match level {
            5 => 0.78,
            6 => 0.60,
            _ => return self.text_color,
        };
        gpui::Hsla {
            a: self.text_color.a * mute,
            ..self.text_color
        }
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

    /// Blockquote gutter bar (muted, theme-derived).
    pub fn quote_bar(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: 0.32,
            ..self.text_color
        }
    }

    /// Unchecked task-checkbox border (muted, same weight as dimmed markers).
    pub fn checkbox_border(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: 0.45,
            ..self.text_color
        }
    }

    /// Subtle recessed fill behind an unchecked task box.
    pub fn checkbox_fill(&self) -> gpui::Hsla {
        gpui::Hsla {
            a: 0.04,
            ..self.text_color
        }
    }

    /// Checked task-checkbox fill (the accent).
    pub fn checkbox_checked_bg(&self) -> gpui::Hsla {
        self.caret_color
    }

    /// On-accent checkmark glyph color (white reads on the orange accent).
    pub fn checkbox_check(&self) -> gpui::Hsla {
        gpui::white()
    }

    /// True for a dark theme (light text over a dark background).
    pub fn is_dark(&self) -> bool {
        self.text_color.l >= 0.5
    }

    /// Fenced-code token color (Atom One Light / One Dark), polarity picked
    /// from the text color like [`Self::popup_background`].
    pub fn syntax_color(&self, class: crate::decor::syntax::SyntaxClass) -> gpui::Hsla {
        use crate::decor::syntax::SyntaxClass as S;
        let hex: u32 = match (class, self.is_dark()) {
            (S::Keyword, false) => 0xA626A4,
            (S::Keyword, true) => 0xC678DD,
            (S::String, false) => 0x50A14F,
            (S::String, true) => 0x98C379,
            (S::Comment, false) => 0xA0A1A7,
            (S::Comment, true) => 0x5C6370,
            (S::Number, false) => 0x986801,
            (S::Number, true) => 0xD19A66,
            (S::Type, false) => 0xC18401,
            (S::Type, true) => 0xE5C07B,
            (S::Function, false) => 0x4078F2,
            (S::Function, true) => 0x61AFEF,
        };
        gpui::rgb(hex).into()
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
    /// Left indent (blockquote gutter) applied to this line's painted text and
    /// EVERY derived x-coordinate: caret, selection, checkbox, link hitboxes,
    /// and the reverse mouse hit-testing. `px(0.)` for ordinary lines.
    pub indent: Pixels,
    /// Checkbox hit targets (window coords at paint time), inflated past
    /// the painted glyph for a comfortable click target.
    pub checkboxes: Vec<Bounds<Pixels>>,
    /// Clickable link spans, as display byte ranges.
    pub links: Vec<(Range<usize>, LinkHit)>,
    /// Set when the line rendered as an atomic block widget.
    pub block: Option<crate::decor::BlockRole>,
    /// Cell hit targets (window coords) for a `TableFirst` block line —
    /// empty for every other line. Backs click-to-edit hit-testing.
    pub table_cells: Vec<TableCellBox>,
}

/// One table cell's paint rect (window coords) plus its identity for the
/// mouse path. `row == -1` is the header row.
#[derive(Debug, Clone)]
pub(crate) struct TableCellBox {
    pub row: isize,
    pub col: usize,
    pub bounds: Bounds<Pixels>,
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
    /// Cached block classification, kept in lockstep with `buffer`: every
    /// buffer mutation routes through `apply_to_buffer`, which repairs this
    /// map incrementally (O(damage)) instead of rebuilding the whole doc.
    /// Wholesale swaps (`new` / `set_content`) full-build it.
    pub(crate) blocks: BlockMap,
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
    /// The in-place table cell editor (the focused mini cell), when a cell is
    /// being edited. `None` = no table is in cell-edit mode.
    pub(crate) table_edit: Option<TableEdit>,
    /// The open right-click table context menu.
    pub(crate) table_menu: Option<TableMenu>,
    /// Set by a caret-moving edit/motion; the element brings the caret's line
    /// into view (block:"nearest") on the next paint and clears it. Never set
    /// for `External` adoption (that path anchors the viewport itself).
    pub(crate) pending_scroll_to_caret: bool,
}

impl EventEmitter<EditorEvent> for MarkdownEditor {}

impl MarkdownEditor {
    pub fn new(content: &str, style: EditorStyle, cx: &mut Context<Self>) -> Self {
        let buffer = Buffer::new(content);
        let blocks = BlockMap::build(&buffer);
        MarkdownEditor {
            buffer,
            blocks,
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
            table_edit: None,
            table_menu: None,
            pending_scroll_to_caret: false,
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

    /// DATA-LOSS RULE: a dirty table cell must never be invisible to a content
    /// read. The buffer lags a debounced cell edit, so when a cell is dirty we
    /// project the live table (with the focused cell's current text applied)
    /// over the region — the save path (`read(cx).text()`) always sees it.
    pub fn text(&self) -> String {
        if let Some(te) = &self.table_edit {
            if te.dirty {
                if let Some((from, to)) = self.table_region_bytes(te.header_line) {
                    let live =
                        table_ops::set_cell_content(&te.table, te.row, te.col, &te.text);
                    let md = table_ops::serialize(&live);
                    let full = self.buffer.text();
                    return format!("{}{}{}", &full[..from], md, &full[to..]);
                }
            }
        }
        self.buffer.text()
    }

    /// Programmatic replacement: clears history, emits NO ContentChanged.
    pub fn set_content(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer = Buffer::new(text);
        self.blocks = BlockMap::build(&self.buffer);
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
        self.table_edit = None;
        self.table_menu = None;
        // A wholesale content swap parks the caret at the top and resets
        // scroll; there is no caret-follow to perform.
        self.pending_scroll_to_caret = false;
        cx.notify();
    }

    /// Current vertical scroll offset (content coords). The shell reads this
    /// to persist per-tab scroll position.
    pub fn scroll_top(&self) -> Pixels {
        self.scroll_top
    }

    /// Restore the vertical scroll offset (content coords), clamped to the
    /// scrollable range when a laid-out frame is available. Cancels any
    /// pending caret-follow so an explicit restore wins.
    pub fn set_scroll_top(&mut self, y: Pixels, cx: &mut Context<Self>) {
        let max = self
            .last_frame
            .as_ref()
            .map(|f| (f.content_height - f.bounds.size.height).max(px(0.)));
        self.scroll_top = match max {
            Some(max) => y.clamp(px(0.), max),
            None => y.max(px(0.)),
        };
        self.pending_scroll_to_caret = false;
        cx.notify();
    }

    /// Ask the element to bring the caret's line into view on the next paint
    /// (block:"nearest"). Cheap flag — the actual math needs the laid-out
    /// frame, which only the element has.
    fn request_scroll_to_caret(&mut self) {
        self.pending_scroll_to_caret = true;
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
        self.apply_to_buffer(&changes);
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
        // Every caret-moving edit follows the caret (block:"nearest"), except
        // External adoption, which anchors the viewport by the top line above.
        if source != EditSource::External {
            self.request_scroll_to_caret();
        }
        self.after_transaction(&changes, source, cx);
        cx.notify();
    }

    /// The single choke point for mutating `self.buffer`. Applies `changes`
    /// and repairs the cached [`BlockMap`] incrementally in O(damage): a normal
    /// keystroke reclassifies only the damaged prefix plus the ripple down to
    /// carry convergence, never the whole document. EVERY buffer mutation MUST
    /// route through here (edits, undo, redo) so `self.blocks` can never drift
    /// from the buffer — wholesale swaps go through `new` / `set_content`,
    /// which full-build the map instead.
    fn apply_to_buffer(&mut self, changes: &ChangeSet) {
        let Some(pre) = BlockMap::pre_edit_span(&self.buffer, changes) else {
            return;
        };
        self.buffer.apply(changes);
        self.blocks.update_after(&self.buffer, changes, pre);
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
            self.request_scroll_to_caret();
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
        // Guard: the `Editor && table_cell` Tab→CellNext binding wins while a
        // cell is focused, but never let a stray Tab indent inside one.
        if self.table_edit.is_some() {
            return self.cell_move_focus(1, cx);
        }
        let sel = (self.anchor, self.head);
        let edit = list_continuation::change_quote_depth(&self.buffer, sel, 1)
            .or_else(|| crate::commands::indent_list_lines(&self.buffer, sel));
        if let Some(edit) = edit {
            self.apply_edit(edit.changes, edit.sel_after, EditSource::Command, cx);
        }
    }

    fn outdent(&mut self, _: &Outdent, _: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_move_focus(-1, cx);
        }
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

    // ── Table cell editor ──
    //
    // The table stays a buffer region; the widget is a projection. A focused
    // cell holds the live edit; every commit re-serializes the WHOLE table as
    // one `EditSource::Command` transaction over the region. Cell TEXT edits
    // are debounced (`TABLE_CELL_SYNC_DEBOUNCE_MS`); STRUCTURAL edits
    // (row/col insert/delete, align) commit immediately so the widget
    // re-renders with the new shape under the caret.

    /// Byte range `[from, to)` of the table region whose header is
    /// `header_line`, or `None` if no such region exists (dissolved).
    pub(crate) fn table_region_bytes(&self, header_line: usize) -> Option<(usize, usize)> {
        let region = self.blocks.table_region_at(header_line)?;
        if region.header_line != header_line {
            return None;
        }
        Some((
            self.buffer.line_start_byte(region.header_line),
            self.buffer.line_end_byte(region.last_line),
        ))
    }

    /// Set the focused cell from the buffer's current parse of the region.
    /// Clamps out-of-range coordinates by dissolving the edit (revalidation:
    /// a region that no longer parses as a table drops cell mode).
    fn set_cell_focus(&mut self, header_line: usize, row: isize, col: usize, cx: &mut Context<Self>) -> bool {
        let Some((from, to)) = self.table_region_bytes(header_line) else {
            self.table_edit = None;
            return false;
        };
        let Some(table) = parse_markdown_table(&self.buffer.slice(from..to)) else {
            self.table_edit = None;
            return false;
        };
        let ncols = table.headers.len();
        let nrows = table.rows.len() as isize;
        if ncols == 0 || col >= ncols || row < -1 || row >= nrows {
            self.table_edit = None;
            return false;
        }
        let text = cell_text_of(&table, row, col);
        let head = text.len();
        self.table_edit = Some(TableEdit {
            header_line,
            row,
            col,
            table,
            text,
            anchor: head,
            head,
            marked: None,
            dirty: false,
            generation: 0,
        });
        cx.notify();
        true
    }

    /// Enter cell-edit mode for `(row, col)` of the table at `header_line`
    /// (click-to-edit). Commits any cell already being edited first.
    pub(crate) fn begin_cell_edit(&mut self, header_line: usize, row: isize, col: usize, cx: &mut Context<Self>) {
        self.commit_table_cell(cx);
        self.slash_from = None;
        self.ac_open = false;
        self.table_menu = None;
        self.set_cell_focus(header_line, row, col, cx);
    }

    /// Apply a settled (non-IME) cell text edit: update the focused cell's
    /// text/selection, keep the working table current, and debounce the
    /// buffer commit.
    fn cell_set_text(&mut self, text: String, anchor: usize, head: usize, cx: &mut Context<Self>) {
        if let Some(te) = &mut self.table_edit {
            te.text = text;
            te.anchor = anchor;
            te.head = head;
            te.dirty = true;
            if te.marked.is_none() {
                te.table = table_ops::set_cell_content(&te.table, te.row, te.col, &te.text);
            }
        }
        self.schedule_cell_sync(cx);
        cx.notify();
    }

    /// Move the caret within the focused cell (no text change).
    fn cell_move(&mut self, head: usize, select: bool, cx: &mut Context<Self>) {
        if let Some(te) = &mut self.table_edit {
            te.head = head;
            if !select {
                te.anchor = head;
            }
        }
        cx.notify();
    }

    /// The focused cell's ordered byte selection.
    fn cell_ordered(&self) -> (usize, usize) {
        self.table_edit
            .as_ref()
            .map(|te| (te.anchor.min(te.head), te.anchor.max(te.head)))
            .unwrap_or((0, 0))
    }

    /// Debounce the buffer commit of the focused cell's text
    /// (`SYNC_DEBOUNCE_MS`); a stale generation never commits.
    fn schedule_cell_sync(&mut self, cx: &mut Context<Self>) {
        let Some(te) = &mut self.table_edit else {
            return;
        };
        te.generation += 1;
        let generation = te.generation;
        // Executor timer (not `smol::Timer`) so it rides the dispatcher clock —
        // production-correct and test-advanceable.
        let timer = cx
            .background_executor()
            .timer(Duration::from_millis(TABLE_CELL_SYNC_DEBOUNCE_MS));
        cx.spawn(async move |this, cx| {
            timer.await;
            this.update(cx, |editor, cx| {
                if editor.table_edit.as_ref().map(|t| t.generation) == Some(generation) {
                    editor.commit_table_cell(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Flush the focused cell's pending text into the buffer as ONE
    /// `EditSource::Command` transaction (re-serializing the whole table). A
    /// no-op when nothing is dirty or the region has dissolved.
    pub(crate) fn commit_table_cell(&mut self, cx: &mut Context<Self>) {
        let Some(te) = &self.table_edit else {
            return;
        };
        if !te.dirty {
            return;
        }
        let header_line = te.header_line;
        let table = table_ops::set_cell_content(&te.table, te.row, te.col, &te.text);
        if let Some(te) = &mut self.table_edit {
            te.table = table.clone();
            te.dirty = false;
        }
        let Some((from, to)) = self.table_region_bytes(header_line) else {
            self.table_edit = None;
            return;
        };
        let new_md = table_ops::serialize(&table);
        let old = self.buffer.slice(from..to);
        if old == new_md {
            return;
        }
        // Caret parks at the region start — harmless while cell mode suppresses
        // reveal (see `reveal_state`); Escape moves it out of the region.
        self.apply_edit(
            ChangeSet::single(from..to, old, new_md),
            (from, from),
            EditSource::Command,
            cx,
        );
    }

    /// Run a structural table transform (row/col/align) as one immediate
    /// `EditSource::Command` transaction; flushes any pending cell text first,
    /// then re-focuses `focus` clamped to the new shape (revalidation).
    fn table_mutate_and_commit(
        &mut self,
        header_line: usize,
        f: impl FnOnce(&ParsedTable) -> ParsedTable,
        focus: Option<(isize, usize)>,
        cx: &mut Context<Self>,
    ) {
        self.commit_table_cell(cx);
        let Some((from, to)) = self.table_region_bytes(header_line) else {
            self.table_edit = None;
            return;
        };
        let Some(table) = parse_markdown_table(&self.buffer.slice(from..to)) else {
            self.table_edit = None;
            return;
        };
        let new_table = f(&table);
        let new_md = table_ops::serialize(&new_table);
        let old = self.buffer.slice(from..to);
        if old != new_md {
            self.apply_edit(
                ChangeSet::single(from..to, old, new_md),
                (from, from),
                EditSource::Command,
                cx,
            );
        }
        match focus {
            Some((r, c)) => {
                let nrows = new_table.rows.len() as isize;
                let ncols = new_table.headers.len();
                let r = r.clamp(-1, (nrows - 1).max(-1));
                let c = c.min(ncols.saturating_sub(1));
                self.set_cell_focus(header_line, r, c, cx);
            }
            None => cx.notify(),
        }
    }

    /// Tab / Shift-Tab: linear cell navigation over header → data rows. Tab
    /// past the last cell of the last row appends a row (TS `moveFocus`).
    fn cell_move_focus(&mut self, dir: isize, cx: &mut Context<Self>) {
        let Some(te) = &self.table_edit else {
            return;
        };
        let header_line = te.header_line;
        let (row, col) = (te.row, te.col);
        let ncols = te.table.headers.len() as isize;
        let nrows = te.table.rows.len() as isize;
        if ncols == 0 {
            return;
        }
        let mut r = row;
        let mut c = col as isize + dir;
        if c >= ncols {
            c = 0;
            r += 1;
        } else if c < 0 {
            c = ncols - 1;
            r -= 1;
        }
        if r > nrows - 1 {
            // Off the end → append a row, focus its first cell.
            self.table_mutate_and_commit(
                header_line,
                |t| table_ops::add_row(t, t.rows.len()),
                Some((nrows, 0)),
                cx,
            );
            return;
        }
        if r == -2 {
            self.focus_cell(-1, (ncols - 1) as usize, cx);
            return;
        }
        self.focus_cell(r, c as usize, cx);
    }

    /// Switch the focused cell within the same table, committing the current
    /// cell first so no pending edit is lost.
    fn focus_cell(&mut self, row: isize, col: usize, cx: &mut Context<Self>) {
        self.commit_table_cell(cx);
        let Some(header_line) = self.table_edit.as_ref().map(|te| te.header_line) else {
            return;
        };
        self.set_cell_focus(header_line, row, col, cx);
    }

    /// Enter: append a row below the focused row and move into it (so on the
    /// last row it appends — TS parity).
    fn cell_enter(&mut self, cx: &mut Context<Self>) {
        let Some(te) = &self.table_edit else {
            return;
        };
        let header_line = te.header_line;
        let (row, col) = (te.row, te.col);
        let insert_at = (row + 1).max(0) as usize;
        self.table_mutate_and_commit(
            header_line,
            move |t| table_ops::add_row(t, insert_at.min(t.rows.len())),
            Some(((row + 1).max(0), col)),
            cx,
        );
    }

    /// Escape: commit and exit cell mode, moving the buffer caret to just past
    /// the table region.
    fn cell_escape(&mut self, cx: &mut Context<Self>) {
        self.commit_table_cell(cx);
        if let Some(te) = self.table_edit.take() {
            let after = self
                .table_region_bytes(te.header_line)
                .map(|(_, to)| {
                    let last_line = self.buffer.byte_to_line(to);
                    if last_line + 1 < self.buffer.len_lines() {
                        self.buffer.line_start_byte(last_line + 1)
                    } else {
                        to
                    }
                })
                .unwrap_or(self.head);
            self.anchor = after;
            self.head = after;
            self.goal_x = None;
        }
        cx.notify();
    }

    fn cell_backspace(&mut self, cx: &mut Context<Self>) {
        let Some(te) = &self.table_edit else {
            return;
        };
        let (a, h) = (te.anchor, te.head);
        let (s, e) = if a != h {
            (a.min(h), a.max(h))
        } else if h > 0 {
            (prev_char_boundary(&te.text, h), h)
        } else {
            return;
        };
        let mut text = te.text.clone();
        text.replace_range(s..e, "");
        self.cell_set_text(text, s, s, cx);
    }

    fn cell_delete(&mut self, cx: &mut Context<Self>) {
        let Some(te) = &self.table_edit else {
            return;
        };
        let (a, h) = (te.anchor, te.head);
        let (s, e) = if a != h {
            (a.min(h), a.max(h))
        } else if h < te.text.len() {
            (h, next_char_boundary(&te.text, h))
        } else {
            return;
        };
        let mut text = te.text.clone();
        text.replace_range(s..e, "");
        self.cell_set_text(text, s, s, cx);
    }

    /// Insert `raw` at the focused cell's selection (paste / typed text that
    /// arrives as an action rather than IME). Newlines collapse to spaces.
    fn cell_insert(&mut self, raw: &str, cx: &mut Context<Self>) {
        let insert = clean_cell_insert(raw);
        let Some(te) = &self.table_edit else {
            return;
        };
        let (s, e) = (te.anchor.min(te.head), te.anchor.max(te.head));
        let mut text = te.text.clone();
        text.replace_range(s..e, &insert);
        let caret = s + insert.len();
        self.cell_set_text(text, caret, caret, cx);
    }

    /// Vertical arrows inside a cell: move rows only at the cell boundary,
    /// else jump the caret to the cell edge (single-line cells).
    fn cell_move_vertical(&mut self, down: bool, cx: &mut Context<Self>) {
        let Some(te) = &self.table_edit else {
            return;
        };
        let (row, col, len) = (te.row, te.col, te.text.len());
        if down {
            if te.head == len {
                self.focus_cell(row + 1, col, cx);
            } else {
                self.cell_move(len, false, cx);
            }
        } else if te.head == 0 {
            self.focus_cell(row - 1, col, cx);
        } else {
            self.cell_move(0, false, cx);
        }
    }

    /// IME/typed replace scoped to the focused cell (buffer path bypassed).
    /// Newlines collapse to spaces — cells are single-line.
    fn cell_replace_text(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        cx: &mut Context<Self>,
    ) {
        let (mut text, marked, anchor, head) = match &self.table_edit {
            Some(te) => (te.text.clone(), te.marked.clone(), te.anchor, te.head),
            None => return,
        };
        let range = range_utf16
            .map(|r| str_utf16_to_byte(&text, r.start)..str_utf16_to_byte(&text, r.end))
            .or(marked)
            .unwrap_or(anchor.min(head)..anchor.max(head));
        let range = range.start.min(text.len())..range.end.min(text.len());
        let insert = clean_cell_insert(new_text);
        text.replace_range(range.clone(), &insert);
        let caret = range.start + insert.len();
        if let Some(te) = &mut self.table_edit {
            te.marked = None;
        }
        self.cell_set_text(text, caret, caret, cx);
    }

    /// IME marked (composing) text scoped to the focused cell. Composition
    /// does not sync the working table (`isComposing` gate); `text()` still
    /// projects the live cell text so a composing cell is never invisible.
    fn cell_replace_and_mark(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        cx: &mut Context<Self>,
    ) {
        let (mut text, marked, anchor, head) = match &self.table_edit {
            Some(te) => (te.text.clone(), te.marked.clone(), te.anchor, te.head),
            None => return,
        };
        let range = range_utf16
            .map(|r| str_utf16_to_byte(&text, r.start)..str_utf16_to_byte(&text, r.end))
            .or(marked)
            .unwrap_or(anchor.min(head)..anchor.max(head));
        let range = range.start.min(text.len())..range.end.min(text.len());
        text.replace_range(range.clone(), new_text);
        let new_marked = if new_text.is_empty() {
            None
        } else {
            Some(range.start..range.start + new_text.len())
        };
        let (a, h) = match new_selected_range_utf16 {
            Some(r) => {
                let base = str_byte_to_utf16(&text, range.start);
                (
                    str_utf16_to_byte(&text, base + r.start),
                    str_utf16_to_byte(&text, base + r.end),
                )
            }
            None => {
                let c = range.start + new_text.len();
                (c, c)
            }
        };
        if let Some(te) = &mut self.table_edit {
            te.text = text;
            te.marked = new_marked;
            te.anchor = a;
            te.head = h;
            te.dirty = true;
        }
        self.schedule_cell_sync(cx);
        cx.notify();
    }

    /// Apply the pending context-menu op (all via `table_ops`, one Command
    /// transaction). Re-focuses the edited cell (clamped) when a cell was
    /// active; otherwise leaves cell mode off.
    pub(crate) fn apply_table_menu_op(&mut self, op: TableMenuOp, cx: &mut Context<Self>) {
        let Some(menu) = self.table_menu.take() else {
            return;
        };
        let (header_line, row, col) = (menu.header_line, menu.row, menu.col);
        let refocus = self.table_edit.as_ref().map(|te| (te.row, te.col));
        macro_rules! mutate {
            ($f:expr) => {
                self.table_mutate_and_commit(header_line, $f, refocus, cx)
            };
        }
        match op {
            TableMenuOp::InsertRowAbove => {
                let at = if row < 0 { 0 } else { row as usize };
                mutate!(move |t| table_ops::add_row(t, at.min(t.rows.len())));
            }
            TableMenuOp::InsertRowBelow => {
                let at = if row < 0 { 0 } else { row as usize + 1 };
                mutate!(move |t| table_ops::add_row(t, at.min(t.rows.len())));
            }
            TableMenuOp::InsertColLeft => {
                mutate!(move |t| {
                    let a = t.alignments.get(col).copied().unwrap_or(Align::Left);
                    table_ops::add_column(t, col, a)
                });
            }
            TableMenuOp::InsertColRight => {
                mutate!(move |t| {
                    let a = t.alignments.get(col).copied().unwrap_or(Align::Left);
                    table_ops::add_column(t, col + 1, a)
                });
            }
            TableMenuOp::DeleteRow => {
                if row >= 0 {
                    mutate!(move |t| table_ops::delete_row(t, row as usize));
                } else {
                    cx.notify();
                }
            }
            TableMenuOp::DeleteCol => {
                mutate!(move |t| table_ops::delete_column(t, col));
            }
            TableMenuOp::CycleAlign => {
                mutate!(move |t| {
                    let cur = t.alignments.get(col).copied().unwrap_or(Align::Left);
                    table_ops::set_align(t, col, table_ops::cycle_align(cur))
                });
            }
        }
    }

    fn cell_next(&mut self, _: &CellNext, _: &mut Window, cx: &mut Context<Self>) {
        self.cell_move_focus(1, cx);
    }

    fn cell_prev(&mut self, _: &CellPrev, _: &mut Window, cx: &mut Context<Self>) {
        self.cell_move_focus(-1, cx);
    }

    fn cell_escape_action(&mut self, _: &CellEscape, _: &mut Window, cx: &mut Context<Self>) {
        self.cell_escape(cx);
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
            // While a cell is being edited the buffer caret parks inside the
            // region; suppressing reveal keeps the table rendered as its
            // widget (with the cell overlay on top) instead of dissolving to
            // raw markdown (`suppressSelectionReveal` parity).
            suppress_selection_reveal: self.table_edit.is_some(),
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
        let reveal = self.reveal_state(self.focus_handle.is_focused(window));
        let note_ids = self.notes.all_note_ids();
        let map =
            DisplayMap::decorated(&self.buffer, &layout, wrap, &self.blocks, reveal, &note_ids);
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
        self.request_scroll_to_caret();
        cx.notify();
    }

    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_move_vertical(false, cx);
        }
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Up)
        });
        self.apply_motion(next, false, cx);
    }

    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_move_vertical(true, cx);
        }
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Down)
        });
        self.apply_motion(next, false, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_move(0, true, cx);
        }
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Up)
        });
        self.apply_motion(next, true, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let len = te.text.len();
            return self.cell_move(len, true, cx);
        }
        let next = self.with_map(window, |m| {
            motion::move_vertical(m, self.cursor_state(), VerticalDir::Down)
        });
        self.apply_motion(next, true, cx);
    }

    fn move_left(&mut self, _: &MoveLeft, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let head = if te.anchor != te.head {
                self.cell_ordered().0
            } else {
                prev_char_boundary(&te.text, te.head)
            };
            return self.cell_move(head, false, cx);
        }
        if self.anchor != self.head {
            let (start, _) = self.ordered_selection();
            self.apply_motion(CursorState::at(start), false, cx);
            return;
        }
        let next = self.with_map(window, |m| motion::move_left(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn move_right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let head = if te.anchor != te.head {
                self.cell_ordered().1
            } else {
                next_char_boundary(&te.text, te.head)
            };
            return self.cell_move(head, false, cx);
        }
        if self.anchor != self.head {
            let (_, end) = self.ordered_selection();
            self.apply_motion(CursorState::at(end), false, cx);
            return;
        }
        let next = self.with_map(window, |m| motion::move_right(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let head = prev_char_boundary(&te.text, te.head);
            return self.cell_move(head, true, cx);
        }
        let next = self.with_map(window, |m| motion::move_left(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let head = next_char_boundary(&te.text, te.head);
            return self.cell_move(head, true, cx);
        }
        let next = self.with_map(window, |m| motion::move_right(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn move_home(&mut self, _: &MoveHome, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_move(0, false, cx);
        }
        let next = self.with_map(window, |m| motion::move_home(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn move_end(&mut self, _: &MoveEnd, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let len = te.text.len();
            return self.cell_move(len, false, cx);
        }
        let next = self.with_map(window, |m| motion::move_end(m, self.cursor_state()));
        self.apply_motion(next, false, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_move(0, true, cx);
        }
        let next = self.with_map(window, |m| motion::move_home(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let len = te.text.len();
            return self.cell_move(len, true, cx);
        }
        let next = self.with_map(window, |m| motion::move_end(m, self.cursor_state()));
        self.apply_motion(next, true, cx);
    }

    fn select_all(&mut self, _: &SelectAll, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let len = te.text.len();
            return self.cell_move_to(0, len, cx);
        }
        self.anchor = 0;
        self.head = self.buffer.len_bytes();
        cx.notify();
    }

    /// Set the focused cell's full selection (used by Select-All).
    fn cell_move_to(&mut self, anchor: usize, head: usize, cx: &mut Context<Self>) {
        if let Some(te) = &mut self.table_edit {
            te.anchor = anchor;
            te.head = head;
        }
        cx.notify();
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            return self.cell_backspace(cx);
        }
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
        if self.table_edit.is_some() {
            return self.cell_delete(cx);
        }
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
        if self.table_edit.is_some() {
            return self.cell_enter(cx);
        }
        // List continuation runs before the plain newline (listContinuation.ts
        // handleEnter): continue list/quote items, clear empty items, escape
        // hatch past a closing fence, strip stray leading spaces.
        if let Some(edit) =
            list_continuation::handle_enter(&self.buffer, &self.blocks, (self.anchor, self.head))
        {
            self.apply_edit(edit.changes, edit.sel_after, EditSource::User, cx);
            return;
        }
        self.replace_selection("\n", cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            // Flush the cell first so its edit is a real undo step, then exit
            // cell mode; the undo below reverts buffer transactions.
            self.commit_table_cell(cx);
            self.table_edit = None;
        }
        if let Some((steps, sel)) = self.history.undo() {
            for cs in &steps {
                self.apply_to_buffer(cs);
            }
            self.anchor = sel.0.min(self.buffer.len_bytes());
            self.head = sel.1.min(self.buffer.len_bytes());
            self.goal_x = None;
            self.request_scroll_to_caret();
            cx.emit(EditorEvent::ContentChanged);
            cx.notify();
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            self.commit_table_cell(cx);
            self.table_edit = None;
        }
        if let Some((steps, sel)) = self.history.redo() {
            for cs in &steps {
                self.apply_to_buffer(cs);
            }
            self.anchor = sel.0.min(self.buffer.len_bytes());
            self.head = sel.1.min(self.buffer.len_bytes());
            self.goal_x = None;
            self.request_scroll_to_caret();
            cx.emit(EditorEvent::ContentChanged);
            cx.notify();
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let (s, e) = self.cell_ordered();
            if s < e {
                cx.write_to_clipboard(ClipboardItem::new_string(te.text[s..e].to_string()));
            }
            return;
        }
        let (start, end) = self.ordered_selection();
        if start < end {
            cx.write_to_clipboard(ClipboardItem::new_string(self.buffer.slice(start..end)));
        }
    }

    fn cut(&mut self, _: &Cut, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(te) = &self.table_edit {
            let (s, e) = self.cell_ordered();
            if s < e {
                cx.write_to_clipboard(ClipboardItem::new_string(te.text[s..e].to_string()));
                let mut text = te.text.clone();
                text.replace_range(s..e, "");
                self.cell_set_text(text, s, s, cx);
            }
            return;
        }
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
        // Inside a cell, only text pastes (an image can't live in a cell).
        if self.table_edit.is_some() {
            if let Some(text) = item.text() {
                self.cell_insert(&text, cx);
            }
            return;
        }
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
                let local = gpui::point((x - line.indent).max(px(0.)), y - line.y);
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
            let local = gpui::point((x - line.indent).max(px(0.)), y - line.y);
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

    /// The table cell `(header_line, row, col)` under a window position, from
    /// the last painted frame.
    fn table_cell_hit(&self, position: Point<Pixels>) -> Option<(usize, isize, usize)> {
        let frame = self.last_frame.as_ref()?;
        for line in &frame.lines {
            if line.block != Some(crate::decor::BlockRole::TableFirst) {
                continue;
            }
            for cell in &line.table_cells {
                if cell.bounds.contains(&position) {
                    return Some((line.doc_line, cell.row, cell.col));
                }
            }
        }
        None
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.table_menu = None;
        // A click on a rendered table cell enters in-place edit mode.
        if let Some((header_line, row, col)) = self.table_cell_hit(event.position) {
            window.focus(&self.focus_handle);
            self.begin_cell_edit(header_line, row, col, cx);
            return;
        }
        // A click anywhere else ends any active cell edit (committing it).
        if self.table_edit.is_some() {
            self.commit_table_cell(cx);
            self.table_edit = None;
        }
        // A single click on a checkbox toggles WITHOUT moving the caret and
        // WITHOUT taking focus (checked before focus, mirroring the TS
        // widget's prevented mousedown). A double/triple click falls through
        // to word/line selection.
        if event.click_count == 1 {
            if let Some(line) = self.checkbox_hit(event.position) {
                self.toggle_checkbox_at_line(line, cx);
                return;
            }
        }

        window.focus(&self.focus_handle);
        let offset = self.offset_for_position(event.position);

        // Double-click selects the word under the pointer; triple-click
        // selects the whole logical line (standard text-input behavior).
        if event.click_count >= 2 {
            self.pending_link = None;
            let (start, end) = if event.click_count == 2 {
                self.word_range_at(offset)
            } else {
                self.line_range_at(offset)
            };
            self.anchor = start;
            self.head = end;
            self.is_selecting = true;
            self.goal_x = None;
            cx.notify();
            return;
        }

        // A link press arms navigation; it fires on mouse-up unless the
        // pointer drags away (drag-select through a link stays a selection).
        self.pending_link = self
            .link_hit(event.position)
            .map(|hit| (hit, event.position));

        self.is_selecting = true;
        self.head = offset;
        if !event.modifiers.shift {
            self.anchor = offset;
        }
        self.goal_x = None;
        cx.notify();
    }

    /// Byte range of the word (or same-class run) under `offset`, clamped to
    /// the offset's logical line. Three char classes — word (alphanumeric or
    /// `_`), whitespace, punctuation — expand over their own class, matching
    /// the double-click behavior of standard text engines.
    fn word_range_at(&self, offset: usize) -> (usize, usize) {
        let line = self.buffer.byte_to_line(offset);
        let ls = self.buffer.line_start_byte(line);
        let le = self.buffer.line_end_byte(line);
        let text = self.buffer.slice(ls..le);
        if text.is_empty() {
            return (ls, ls);
        }
        let local = offset.saturating_sub(ls).min(text.len());
        // Reference char: the one at the click, or the last char when the
        // click lands at the line end.
        let ref_byte = if local < text.len() {
            local
        } else {
            text[..local]
                .char_indices()
                .next_back()
                .map(|(i, _)| i)
                .unwrap_or(0)
        };
        let ref_char = text[ref_byte..].chars().next().unwrap();
        let cls = char_class(ref_char);

        let mut start = ref_byte;
        for (i, c) in text[..ref_byte].char_indices().rev() {
            if char_class(c) == cls {
                start = i;
            } else {
                break;
            }
        }
        let mut end = ref_byte + ref_char.len_utf8();
        for (i, c) in text.char_indices() {
            if i < end {
                continue;
            }
            if char_class(c) == cls {
                end = i + c.len_utf8();
            } else {
                break;
            }
        }
        (ls + start, ls + end)
    }

    /// Byte range of the logical line under `offset` (triple-click), excluding
    /// the trailing newline.
    fn line_range_at(&self, offset: usize) -> (usize, usize) {
        let line = self.buffer.byte_to_line(offset);
        (
            self.buffer.line_start_byte(line),
            self.buffer.line_end_byte(line),
        )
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

    /// Right-click on a table cell opens the row/column context menu anchored
    /// at the pointer (does not itself start a cell edit).
    fn on_mouse_down_right(&mut self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if let Some((header_line, row, col)) = self.table_cell_hit(event.position) {
            self.table_menu = Some(TableMenu {
                header_line,
                row,
                col,
                position: event.position,
            });
            cx.stop_propagation();
            cx.notify();
        } else if self.table_menu.take().is_some() {
            cx.notify();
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
                frame.bounds.left() + line.indent + pos.x,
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
        if !toolbar_should_show(&self.buffer, &self.blocks, (self.anchor, self.head)) {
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

    /// Right-click table context menu (anchored at the pointer). Each row
    /// commits its op via `apply_table_menu_op` on mouse-down.
    fn render_table_menu(&mut self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let menu = self.table_menu.as_ref()?;
        let position = menu.position;
        // Header rows have no "delete row" target — hide it there.
        let on_header = menu.row < 0;
        const MENU_WIDTH: f32 = 210.;

        let mut container = self.popup_container(px(MENU_WIDTH));
        for (label, op) in TABLE_MENU_ITEMS {
            if on_header && *op == TableMenuOp::DeleteRow {
                continue;
            }
            let op = *op;
            container = container.child(
                div()
                    .px(px(10.))
                    .py(px(5.))
                    .child(*label)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |editor, _, _, cx| {
                            cx.stop_propagation();
                            editor.apply_table_menu_op(op, cx);
                        }),
                    ),
            );
        }

        Some(
            deferred(anchored().position(position).child(container)).into_any_element(),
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
        if let Some(te) = &self.table_edit {
            let s = str_utf16_to_byte(&te.text, range_utf16.start);
            let e = str_utf16_to_byte(&te.text, range_utf16.end);
            actual_range
                .replace(str_byte_to_utf16(&te.text, s)..str_byte_to_utf16(&te.text, e));
            return Some(te.text[s..e].to_string());
        }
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
        if let Some(te) = &self.table_edit {
            let (s, e) = self.cell_ordered();
            return Some(UTF16Selection {
                range: str_byte_to_utf16(&te.text, s)..str_byte_to_utf16(&te.text, e),
                reversed: te.head < te.anchor,
            });
        }
        let (start, end) = self.ordered_selection();
        Some(UTF16Selection {
            range: self.range_to_utf16(&(start..end)),
            reversed: self.head < self.anchor,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        if let Some(te) = &self.table_edit {
            return te
                .marked
                .as_ref()
                .map(|r| str_byte_to_utf16(&te.text, r.start)..str_byte_to_utf16(&te.text, r.end));
        }
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if self.table_edit.is_some() {
            if let Some(te) = &mut self.table_edit {
                te.marked = None;
                te.table = table_ops::set_cell_content(&te.table, te.row, te.col, &te.text);
                te.dirty = true;
            }
            self.schedule_cell_sync(cx);
            cx.notify();
            return;
        }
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
        if self.table_edit.is_some() {
            return self.cell_replace_text(range_utf16, new_text, cx);
        }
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
        if self.table_edit.is_some() {
            return self.cell_replace_and_mark(range_utf16, new_text, new_selected_range_utf16, cx);
        }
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
        if let Some(te) = &self.table_edit {
            // IME candidate window anchors at the focused cell (window coords).
            let frame = self.last_frame.as_ref()?;
            let line = frame.lines.iter().find(|l| {
                l.doc_line == te.header_line
                    && l.block == Some(crate::decor::BlockRole::TableFirst)
            })?;
            let cell = line
                .table_cells
                .iter()
                .find(|c| c.row == te.row && c.col == te.col)?;
            return Some(Bounds::new(
                cell.bounds.origin,
                gpui::size(px(2.), cell.bounds.size.height),
            ));
        }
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
            element_bounds.left() + frame_line.indent + pos.x,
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
        if let Some(te) = &self.table_edit {
            // Best-effort: the caret position within the focused cell (cell
            // hit → glyph mapping isn't threaded through the entity).
            return Some(str_byte_to_utf16(&te.text, te.head));
        }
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
        // Popup keys (Up/Down/Enter/Tab/Escape) bind under `"Editor && popup"`;
        // cell keys (Tab/Shift-Tab/Escape) under `"Editor && table_cell"`. The
        // active sub-context is stamped here so those bindings only fire when
        // the corresponding surface is open. Cell mode wins over popups (they
        // are mutually exclusive — a cell edit closes any menu).
        let popup_open = self.any_popup_open();
        let key_context = if self.table_edit.is_some() {
            "Editor table_cell"
        } else if popup_open {
            "Editor popup"
        } else {
            "Editor"
        };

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
            .on_action(cx.listener(Self::cell_next))
            .on_action(cx.listener(Self::cell_prev))
            .on_action(cx.listener(Self::cell_escape_action))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down_right))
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
        if let Some(menu) = self.render_table_menu(cx) {
            root = root.child(menu);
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
    // Table cell navigation binds under `Editor && table_cell`, registered
    // AFTER the base bindings so Tab/Shift-Tab move cells (not indent) and
    // Escape exits the cell while one is focused. Editing keys
    // (backspace/arrows/enter) reuse the base bindings — their handlers
    // branch on the active cell.
    const CELL: Option<&str> = Some("Editor && table_cell");
    cx.bind_keys([
        KeyBinding::new("tab", CellNext, CELL),
        KeyBinding::new("shift-tab", CellPrev, CELL),
        KeyBinding::new("escape", CellEscape, CELL),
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

    // ── word / line selection (double / triple click) ──

    #[gpui::test]
    fn word_and_line_range_selection(cx: &mut TestAppContext) {
        let ed = editor(cx, "hello world_2, foo\nsecond line");
        ed.update(cx, |ed, _cx| {
            // Double-click inside "world_2" (offset 8) selects the whole
            // word run incl. the underscore + digit, stopping at the comma.
            assert_eq!(ed.word_range_at(8), (6, 13));
            assert_eq!(&ed.buffer.slice(6..13), "world_2");
            // On the comma (punctuation) selects just the comma.
            assert_eq!(ed.word_range_at(13), (13, 14));
            // Word selection is clamped to the line (doesn't cross \n).
            let (_, end) = ed.word_range_at(2);
            assert!(end <= 18);
            // Triple-click selects the whole second logical line, no newline.
            let l2 = ed.buffer.line_start_byte(1);
            assert_eq!(ed.line_range_at(l2 + 3), (19, 30));
            assert_eq!(&ed.buffer.slice(19..30), "second line");
        });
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

    // ── M-E6: in-place table cell editing ──

    const TABLE: &str = "| A | B |\n| --- | --- |\n| 1 | 2 |";

    fn cell_text(ed: &MarkdownEditor) -> String {
        ed.table_edit.as_ref().unwrap().text.clone()
    }

    fn cell_pos(ed: &MarkdownEditor) -> (isize, usize) {
        let te = ed.table_edit.as_ref().unwrap();
        (te.row, te.col)
    }

    /// DATA-LOSS: a dirty cell that has not yet been committed to the buffer
    /// must still be visible to a content read (the save path is
    /// `read(cx).text()`).
    #[gpui::test]
    fn dirty_cell_is_never_invisible_to_a_save(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 0, cx); // data cell (0,0) = "1"
            assert_eq!(cell_text(ed), "1");
            ed.cell_replace_text(None, "X", cx); // caret at end → "1X"
            assert!(ed.table_edit.as_ref().unwrap().dirty);
            // The buffer still holds the OLD serialization…
            assert!(ed.buffer.text().contains("| 1 | 2 |"));
            // …but text() projects the live cell so the dirty edit is saved.
            assert!(
                ed.text().contains("1X"),
                "dirty cell invisible to text(): {:?}",
                ed.text()
            );
            // Flushing catches the buffer up as one transaction.
            ed.commit_table_cell(cx);
            assert!(ed.buffer.text().contains("| 1X | 2 |"));
            assert!(!ed.table_edit.as_ref().unwrap().dirty);
        });
    }

    #[gpui::test]
    fn cell_commit_is_one_command_transaction_and_undoes_atomically(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, -1, 0, cx); // header cell "A"
            ed.cell_replace_text(None, "!", cx); // "A!"
            ed.commit_table_cell(cx);
            assert!(ed.buffer.text().contains("| A! | B |"));
            // One undo reverts the whole table to its original text.
            let (steps, _) = ed.history.undo().expect("undo available");
            for cs in &steps {
                ed.buffer.apply(cs);
            }
            assert_eq!(ed.buffer.text(), TABLE);
        });
    }

    #[gpui::test]
    fn tab_navigates_cells_and_appends_a_row_past_the_end(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 0, cx); // (0,0) = "1"
            ed.cell_move_focus(1, cx); // Tab → (0,1) = "2"
            assert_eq!(cell_pos(ed), (0, 1));
            assert_eq!(cell_text(ed), "2");
            // Tab past the last cell of the last row appends a row.
            ed.cell_move_focus(1, cx);
            assert_eq!(cell_pos(ed), (1, 0));
            assert_eq!(ed.buffer.text().lines().count(), 4, "a row was appended");
            assert_eq!(cell_text(ed), "");
        });
    }

    #[gpui::test]
    fn shift_tab_from_first_data_cell_wraps_to_header(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 0, cx); // (0,0)
            ed.cell_move_focus(-1, cx); // Shift-Tab → header col 1 = "B"
            assert_eq!(cell_pos(ed), (-1, 1));
            assert_eq!(cell_text(ed), "B");
        });
    }

    #[gpui::test]
    fn enter_appends_a_row_below_and_focuses_it(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 1, cx); // data cell (0,1) = "2"
            ed.cell_enter(cx);
            assert_eq!(cell_pos(ed), (1, 1));
            assert_eq!(ed.buffer.text().lines().count(), 4);
        });
    }

    #[gpui::test]
    fn escape_commits_and_moves_the_caret_past_the_table(cx: &mut TestAppContext) {
        let ed = editor(cx, "above\n| A | B |\n| --- | --- |\n| 1 | 2 |\nbelow");
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(1, 0, 0, cx); // table header is line 1
            ed.cell_replace_text(None, "9", cx); // "19"
            ed.cell_escape(cx);
            assert!(ed.table_edit.is_none(), "cell mode exited");
            assert!(ed.buffer.text().contains("| 19 | 2 |"), "escape flushed the edit");
            // Caret parked at the start of the line after the table ("below").
            let below_start = ed.buffer.line_start_byte(4);
            assert_eq!(ed.selection(), (below_start, below_start));
        });
    }

    #[gpui::test]
    fn cell_backspace_and_typing_edit_within_the_cell(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 0, cx); // "1", caret at end
            ed.cell_backspace(cx); // ""
            assert_eq!(cell_text(ed), "");
            ed.cell_replace_text(None, "hi", cx); // "hi"
            assert_eq!(cell_text(ed), "hi");
            ed.commit_table_cell(cx);
            assert!(ed.buffer.text().contains("| hi | 2 |"));
        });
    }

    #[gpui::test]
    fn debounced_cell_commit_writes_the_buffer(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 0, cx);
            ed.cell_replace_text(None, "Z", cx); // schedules the debounce
            assert!(ed.buffer.text().contains("| 1 | 2 |"), "buffer lags the debounce");
        });
        // Poll the spawned task to its `Timer::after` await, THEN advance the
        // clock past the debounce so the continuation commits.
        cx.run_until_parked();
        cx.executor()
            .advance_clock(Duration::from_millis(TABLE_CELL_SYNC_DEBOUNCE_MS + 50));
        cx.run_until_parked();
        ed.update(cx, |ed, _| {
            assert!(
                ed.buffer.text().contains("| 1Z | 2 |"),
                "debounce committed to the buffer: {:?}",
                ed.buffer.text()
            );
        });
    }

    #[gpui::test]
    fn context_menu_insert_row_below_adds_a_row(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.table_menu = Some(TableMenu {
                header_line: 0,
                row: 0,
                col: 0,
                position: point(px(0.), px(0.)),
            });
            ed.apply_table_menu_op(TableMenuOp::InsertRowBelow, cx);
            assert_eq!(ed.buffer.text().lines().count(), 4, "row inserted");
            assert!(ed.table_menu.is_none(), "menu closed after op");
        });
    }

    #[gpui::test]
    fn context_menu_delete_column_and_cycle_align(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            // Delete column 1 → single-column table.
            ed.table_menu = Some(TableMenu {
                header_line: 0,
                row: -1,
                col: 1,
                position: point(px(0.), px(0.)),
            });
            ed.apply_table_menu_op(TableMenuOp::DeleteCol, cx);
            assert!(ed.buffer.text().contains("| A |"));
            assert!(!ed.buffer.text().contains("| B |"));

            // Cycle column 0 alignment left → center.
            ed.table_menu = Some(TableMenu {
                header_line: 0,
                row: -1,
                col: 0,
                position: point(px(0.), px(0.)),
            });
            ed.apply_table_menu_op(TableMenuOp::CycleAlign, cx);
            assert!(ed.buffer.text().contains(":---:"), "align cycled to center");
        });
    }

    #[gpui::test]
    fn set_content_clears_active_cell_edit(cx: &mut TestAppContext) {
        let ed = editor(cx, TABLE);
        ed.update(cx, |ed, cx| {
            ed.begin_cell_edit(0, 0, 0, cx);
            assert!(ed.table_edit.is_some());
            ed.set_content("plain text", cx);
            assert!(ed.table_edit.is_none());
            assert_eq!(ed.text(), "plain text");
        });
    }
}
