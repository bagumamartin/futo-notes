//! `EditorEngine` — the platform-neutral UniFFI surface over the pure
//! `futo-notes-editor` engine layers (plan `docs/plan/ios-textkit2-editor-poc.md`
//! §3 D1/D4/D5, milestone P1), for the native TextKit 2 (and later Compose)
//! editors.
//!
//! Contract (load-bearing):
//!
//! - **UTF-16 code units at the boundary, bytes internally.** Every offset a
//!   method takes or returns is a UTF-16 code-unit offset (native for
//!   NSString and Java), except line indices, which are 0-based document
//!   lines. Conversion rides ropey's utf16 counters (O(log n) per offset).
//!   Offsets are clamped to the document; an offset that would split a
//!   surrogate pair floors to the character it is inside.
//! - **Damage, not snapshots.** Every mutation returns [`DamagedLines`]: the
//!   POST-edit document line ranges whose [`LineRender`] may have changed.
//!   Over-reporting is allowed (and happens — region-scoped constructs widen
//!   damage to their whole region); under-reporting is a bug, gated by the
//!   randomized damage test below. Lines outside the damage that merely
//!   SHIFTED (an insertion above them) keep their attributes with the text
//!   the platform text storage already moved — no restyle needed.
//! - **Source == display (plan D5).** [`LineRender`] ranges address the RAW
//!   markdown line (line-local UTF-16): concealment is the platform's
//!   attribute trick, so there is no display-map at this boundary. Semantic
//!   kinds only — the `cm-md-*` class strings stay in `headless.rs`.
//! - **Commands invert the flow (plan D1).** [`EditorEngine::command`] is
//!   PURE: it computes an [`EditPlan`] against the current mirror and does
//!   NOT apply it. The platform applies the plan through NSTextStorage (so
//!   UndoManager records it) and the mirror syncs via the normal
//!   `replace_range` echo. `EditPlan.replacements` address the PRE-edit
//!   document, are non-overlapping and sorted ascending — apply back-to-front.
//! - **Focus model.** The engine starts blurred (reveal nothing).
//!   `set_selection` focuses; `blur()` blurs. `replace_range` moves the
//!   caret to the end of the replacement (typing semantics) without changing
//!   focus. `apply_move` moves the caret (collapsing any selection) with the
//!   engine's sticky-goal visual-row motion over a [`MonoLayout`] wrap at
//!   [`FIXTURE_WRAP_COLUMNS`] (40 columns) by default, so markdown-spec
//!   fixture moves replay exactly; `set_wrap_columns` retunes it.
//!
//! Deviations from the plan's D4 sketch (deliberate, documented):
//! - `DamagedLines` is a *list* of line ranges, not one range — a caret jump
//!   across a long document damages its old and new neighborhoods, not the
//!   thousands of untouched lines between them.
//! - `set_note_ids` returns `DamagedLines` too (wikilink resolution can
//!   restyle any line; it reports full damage).
//! - `WidgetKind::Table` carries `TableData` (cell strings + alignments), and
//!   shared cell/row edit plans keep both native table adapters authoritative.
//! - Ordered-list renumbering is exposed as a pure follow-up plan. Native
//!   adapters feed it the post-edit damaged lines and apply it through their
//!   ordinary text-storage mirror loop, just as desktop dispatches a follow-up
//!   transaction.

use std::ops::Range;
use std::sync::{Arc, Mutex};

use futo_notes_editor::buffer::{Bias, Buffer, ChangeSet};
use futo_notes_editor::commands::{self, Command, CommandEdit};
use futo_notes_editor::decor::reveal::RevealState;
use futo_notes_editor::decor::syntax::SyntaxClass as EdSyntaxClass;
use futo_notes_editor::decor::{
    self, BlockRole as EdBlockRole, CodePos as EdCodePos, LineStyle as EdLineStyle,
    StyleKind as EdStyleKind, WidgetKind as EdWidgetKind,
};
use futo_notes_editor::display::map::DisplayMap;
use futo_notes_editor::display::wrap::MonoLayout;
use futo_notes_editor::headless::FIXTURE_WRAP_COLUMNS;
use futo_notes_editor::list_continuation;
use futo_notes_editor::motion::{self, CursorState, VerticalDir};
use futo_notes_editor::parse::block::BlockMap;
use futo_notes_editor::parse::table::{
    parse_markdown_table, Align as EdAlign, ParsedTable,
};
use futo_notes_editor::parse::table_ops;

// ════════════════════════════════════════════════════════════════════════
//  FFI value types
// ════════════════════════════════════════════════════════════════════════

/// A half-open range of DOCUMENT LINE indices (`start..end`), post-edit.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct LineRange {
    pub start: u32,
    pub end: u32,
}

/// The document lines whose [`LineRender`] may have changed after a
/// mutation. Sorted, non-overlapping, non-adjacent. Conservative:
/// over-reporting is fine, under-reporting is a bug.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct DamagedLines {
    pub ranges: Vec<LineRange>,
}

/// A document-absolute UTF-16 code-unit range. For selections `start` is the
/// anchor and `end` the head (may be reversed); for edit plans it is ordered.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Utf16Range {
    pub start: u64,
    pub end: u64,
}

/// A LINE-LOCAL UTF-16 code-unit range within one line's raw markdown text.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Utf16Span {
    pub start: u32,
    pub end: u32,
}

/// One `key=value` attribute a span carries (e.g. `data-url` on links,
/// `data-wikilink` on wikilinks) so the shell can handle taps without
/// re-parsing.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SpanAttr {
    pub key: String,
    pub value: String,
}

/// FFI mirror of the engine's semantic `StyleKind` (`decor/mod.rs`).
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum StyleKind {
    HeadingText { level: u8 },
    HeadingMarker { level: u8 },
    Emphasis,
    EmphasisMarker,
    Strong,
    StrongMarker,
    Strikethrough,
    StrikethroughMarker,
    InlineCode,
    CodeMarker,
    Wikilink { broken: bool },
    Link,
    Autolink,
    InlineMarker,
    Tag,
    QuoteMarker { level: u8 },
    UlItem,
    OlItem,
    TaskContent,
}

/// Position class of a fenced-code line.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum CodePos {
    Single,
    First,
    Middle,
    Last,
    OpeningFence,
    ClosingFence,
}

/// Language-token class for fenced-code content. Native adapters own only
/// the theme palette; tokenization remains shared in the Rust editor engine.
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum SyntaxClass {
    Keyword,
    Type,
    Function,
    String,
    Number,
    Comment,
}

#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct SyntaxSpan {
    pub start: u32,
    pub end: u32,
    pub class: SyntaxClass,
}

/// FFI mirror of the engine's `LineStyle`.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum LineStyle {
    Heading { level: u8 },
    CodeBlock { pos: CodePos },
    Quote { depth: u8 },
    List { indent_level: u32 },
}

/// Cell alignment of a parsed table column.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum TextAlign {
    Left,
    Center,
    Right,
}

/// Parsed table payload shared by the native renderers and cell editors.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct TableData {
    pub headers: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub alignments: Vec<TextAlign>,
}

/// FFI mirror of the engine's `WidgetKind`.
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum WidgetKind {
    CodeLangLabel { label: String },
    Bullet { depth: u32 },
    Number { n: u32 },
    Checkbox { checked: bool },
    Image { alt: String, src: String },
    Hr,
    Table { table: TableData },
    WikilinkDisplay { display: String, target: String, broken: bool },
}

/// The atomic block-widget role of a line (vertical motion skips these).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum BlockRole {
    Hr,
    TableFirst,
    TableCont,
    Image,
}

/// A widget substitution: the LINE-LOCAL UTF-16 source range it replaces.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct WidgetAt {
    pub start: u32,
    pub end: u32,
    pub kind: WidgetKind,
}

/// One styled interval (flattened, atomic — intervals never overlap;
/// each carries every style covering it, in emission order).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct StyleSpan {
    pub start: u32,
    pub end: u32,
    pub styles: Vec<StyleKind>,
    pub attrs: Vec<SpanAttr>,
}

/// Everything the platform needs to style ONE line of raw markdown.
/// All ranges are line-local UTF-16 code units into the line's source text
/// (source == display, plan D5). `line_styles` currently holds 0 or 1 entry.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct LineRender {
    pub line_styles: Vec<LineStyle>,
    pub spans: Vec<StyleSpan>,
    pub widgets: Vec<WidgetAt>,
    pub concealed: Vec<Utf16Span>,
    pub block_role: Option<BlockRole>,
    /// For interior fenced-code content lines: the fence language (empty =
    /// no info word). Drives paint-time syntax coloring later.
    pub code_lang: Option<String>,
    pub syntax_spans: Vec<SyntaxSpan>,
}

#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessibilityRole {
    Text,
    Heading,
    Checkbox,
    Image,
    TableRow,
}

/// Engine-composed reading semantics for one document line. Native screen
/// readers consume this instead of announcing concealed Markdown source.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct LineAccessibility {
    pub label: String,
    pub role: AccessibilityRole,
    pub checked: Option<bool>,
}

/// Cursor motion, replayed through the engine's motion layer (visual rows
/// over the current wrap; Home/End are logical-line).
#[derive(uniffi::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum MoveCommand {
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
}

/// The toolbar/interaction command surface (the 10 toolbar exec ids from
/// `packages/editor/src/toolbar.ts`, plus return-key list continuation and
/// checkbox taps).
#[derive(uniffi::Enum, Debug, Clone, PartialEq, Eq)]
pub enum EditorCommand {
    Bold,
    Italic,
    Strikethrough,
    /// The toolbar `heading` id: cycles `#` → `##` → `###` → none.
    Heading,
    Quote,
    BulletList,
    OrderedList,
    TaskList,
    Indent,
    Outdent,
    /// Return key: list/quote continuation via `list_continuation.rs`;
    /// falls back to a plain `\n` replacing the selection.
    InsertNewline,
    /// Backspace at list-content start: dedent or remove the marker; an empty
    /// plan means the platform should perform its ordinary character delete.
    Backspace,
    /// Tap on the checkbox widget of `line`: flips the first `[ ]`/`[x]`.
    ToggleCheckbox { line: u32 },
}

/// One replacement of an [`EditPlan`], in PRE-edit document UTF-16 offsets.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct Replacement {
    pub start: u64,
    pub end: u64,
    pub text: String,
}

/// An engine-computed edit plan. `replacements` all address the PRE-edit
/// document (non-overlapping, ascending — apply back-to-front);
/// `selection` is the POST-edit selection (anchor, head). An inapplicable
/// command yields an empty plan with the current selection.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct EditPlan {
    pub replacements: Vec<Replacement>,
    pub selection: Utf16Range,
}

/// Cursor-position context for the shell (toolbar item visibility).
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct CursorContext {
    /// Document line the cursor head is on.
    pub line: u32,
    /// Whether that line is a bullet / ordered / task item (drives the
    /// toolbar Indent/Outdent visibility).
    pub on_list_line: bool,
}

/// One native `[[` autocomplete row. `label` is the shortest unique suffix
/// shown to the user; `id` is always the unambiguous full path inserted into
/// Markdown. `detail` shows that full path when it differs from the label.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct WikilinkCompletion {
    pub id: String,
    pub label: String,
    pub detail: Option<String>,
}

/// Current open wikilink query and its ranked native completion rows.
#[derive(uniffi::Record, Debug, Clone, PartialEq, Eq)]
pub struct WikilinkCompletionState {
    pub replace: Utf16Range,
    pub query: String,
    pub options: Vec<WikilinkCompletion>,
}

// ════════════════════════════════════════════════════════════════════════
//  Hashing (mirror divergence checks)
// ════════════════════════════════════════════════════════════════════════

fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01B3);
    }
    h
}

/// FNV-1a 64 over the UTF-8 bytes of `text` — the same function
/// [`EditorEngine::text_hash`] uses, exported so the platform can hash its
/// own copy of the storage identically for the debug divergence assertion.
#[uniffi::export]
pub fn hash_text(text: String) -> u64 {
    fnv1a64(text.as_bytes())
}

// ════════════════════════════════════════════════════════════════════════
//  Engine state
// ════════════════════════════════════════════════════════════════════════

struct EngineState {
    buffer: Buffer,
    /// Persistent block map, repaired incrementally per edit
    /// (`BlockMap::update_after` — O(damage), not O(doc)).
    blocks: BlockMap,
    /// Selection in BYTE offsets (anchor, head — head is the moving end).
    anchor: usize,
    head: usize,
    /// Sticky x for consecutive vertical moves.
    goal_x: Option<f32>,
    focused: bool,
    wrap_columns: f32,
    note_ids: Vec<String>,
}

impl EngineState {
    fn reveal(&self) -> RevealState {
        if self.focused {
            let (from, to) = (self.anchor.min(self.head), self.anchor.max(self.head));
            RevealState::selection(from, to)
        } else {
            RevealState::blurred()
        }
    }

    fn clamp16(&self, o: u64) -> usize {
        let len16 = self.buffer.byte_to_utf16(self.buffer.len_bytes());
        (o as usize).min(len16)
    }

    /// Widen an inclusive line interval over region-scoped constructs:
    /// fenced-code regions (First/Middle/Last classes and reveal are
    /// region-wide) and table regions (header/continuation roles and reveal
    /// are region-wide). Loops to a fixpoint (regions never overlap, so this
    /// terminates in a couple of passes).
    fn widen_lines(&self, lo: usize, hi: usize) -> (usize, usize) {
        let last = self.buffer.len_lines().saturating_sub(1);
        let mut lo = lo.min(last);
        let mut hi = hi.min(last);
        loop {
            let (plo, phi) = (lo, hi);
            for edge in [lo, hi] {
                if let Some(r) = self.blocks.code_block_at(edge) {
                    lo = lo.min(r.open_line);
                    hi = hi.max(r.last_line);
                }
                if let Some(r) = self.blocks.table_region_at(edge) {
                    lo = lo.min(r.header_line);
                    hi = hi.max(r.last_line);
                }
            }
            if (lo, hi) == (plo, phi) {
                return (lo, hi);
            }
        }
    }

    /// The line range whose decor depends on reveal at the byte selection
    /// `[from_b, to_b]`: its lines, widened by enclosing regions, plus the
    /// leading header-tag block when the selection touches it.
    fn reveal_damage(&self, from_b: usize, to_b: usize) -> Range<usize> {
        let (from_b, to_b) = (from_b.min(to_b), from_b.max(to_b));
        let lo_line = self.buffer.byte_to_line(from_b);
        let hi_line = self.buffer.byte_to_line(to_b);
        let (mut lo, mut hi) = self.widen_lines(lo_line, hi_line);
        let he = self.blocks.header_tag_end;
        if he > 0 && from_b <= he {
            lo = 0;
            hi = hi.max(self.buffer.byte_to_line(he.min(self.buffer.len_bytes())));
        }
        lo..hi + 1
    }

    /// Structural damage from a block-map repair, widened by enclosing
    /// regions plus one line below (a setext underline's decor looks one
    /// line UP, so the line after the last reclassified one can change).
    fn widen_block_damage(&self, block: Range<usize>) -> Range<usize> {
        if block.start >= block.end {
            return block;
        }
        let (lo, hi) = self.widen_lines(block.start, block.end - 1);
        lo..(hi + 2).min(self.buffer.len_lines())
    }
}

fn merged(mut ranges: Vec<Range<usize>>, line_count: usize) -> DamagedLines {
    for r in &mut ranges {
        r.end = r.end.min(line_count);
    }
    ranges.retain(|r| r.start < r.end);
    ranges.sort_by_key(|r| r.start);
    let mut out: Vec<LineRange> = Vec::new();
    for r in ranges {
        match out.last_mut() {
            Some(last) if r.start <= last.end as usize => {
                last.end = last.end.max(r.end as u32);
            }
            _ => out.push(LineRange {
                start: r.start as u32,
                end: r.end as u32,
            }),
        }
    }
    DamagedLines { ranges: out }
}

fn table_transform_plan(
    state: &Mutex<EngineState>,
    header_line: u32,
    transform: impl FnOnce(&ParsedTable) -> ParsedTable,
) -> EditPlan {
    let s = state.lock().unwrap();
    let current = || Utf16Range {
        start: s.buffer.byte_to_utf16(s.anchor) as u64,
        end: s.buffer.byte_to_utf16(s.head) as u64,
    };
    let Some(region) = s.blocks.table_region_at(header_line as usize) else {
        return EditPlan { replacements: Vec::new(), selection: current() };
    };
    if region.header_line != header_line as usize {
        return EditPlan { replacements: Vec::new(), selection: current() };
    }
    let from = s.buffer.line_start_byte(region.header_line);
    let to = s.buffer.line_end_byte(region.last_line);
    let old = s.buffer.slice(from..to);
    let Some(table) = parse_markdown_table(&old) else {
        return EditPlan { replacements: Vec::new(), selection: current() };
    };
    let replacement = table_ops::serialize(&transform(&table));
    if replacement == old {
        return EditPlan { replacements: Vec::new(), selection: current() };
    }

    let changes = ChangeSet::single(from..to, old, replacement.clone());
    let anchor = changes.map_offset(s.anchor, Bias::Before);
    let head = changes.map_offset(s.head, Bias::Before);
    let mut post = s.buffer.clone();
    post.apply(&changes);
    EditPlan {
        replacements: vec![Replacement {
            start: s.buffer.byte_to_utf16(from) as u64,
            end: s.buffer.byte_to_utf16(to) as u64,
            text: replacement,
        }],
        selection: Utf16Range {
            start: post.byte_to_utf16(anchor) as u64,
            end: post.byte_to_utf16(head) as u64,
        },
    }
}

// ── engine → FFI type conversions ──

fn conv_style(k: &EdStyleKind) -> StyleKind {
    match k {
        EdStyleKind::HeadingText(n) => StyleKind::HeadingText { level: *n },
        EdStyleKind::HeadingMarker(n) => StyleKind::HeadingMarker { level: *n },
        EdStyleKind::Emphasis => StyleKind::Emphasis,
        EdStyleKind::EmphasisMarker => StyleKind::EmphasisMarker,
        EdStyleKind::Strong => StyleKind::Strong,
        EdStyleKind::StrongMarker => StyleKind::StrongMarker,
        EdStyleKind::Strikethrough => StyleKind::Strikethrough,
        EdStyleKind::StrikethroughMarker => StyleKind::StrikethroughMarker,
        EdStyleKind::InlineCode => StyleKind::InlineCode,
        EdStyleKind::CodeMarker => StyleKind::CodeMarker,
        EdStyleKind::Wikilink { broken } => StyleKind::Wikilink { broken: *broken },
        EdStyleKind::Link => StyleKind::Link,
        EdStyleKind::Autolink => StyleKind::Autolink,
        EdStyleKind::InlineMarker => StyleKind::InlineMarker,
        EdStyleKind::Tag => StyleKind::Tag,
        EdStyleKind::QuoteMarker { level } => StyleKind::QuoteMarker { level: *level },
        EdStyleKind::UlItem => StyleKind::UlItem,
        EdStyleKind::OlItem => StyleKind::OlItem,
        EdStyleKind::TaskContent => StyleKind::TaskContent,
    }
}

fn conv_code_pos(p: EdCodePos) -> CodePos {
    match p {
        EdCodePos::Single => CodePos::Single,
        EdCodePos::First => CodePos::First,
        EdCodePos::Middle => CodePos::Middle,
        EdCodePos::Last => CodePos::Last,
        EdCodePos::OpeningFence => CodePos::OpeningFence,
        EdCodePos::ClosingFence => CodePos::ClosingFence,
    }
}

fn conv_syntax_class(class: EdSyntaxClass) -> SyntaxClass {
    match class {
        EdSyntaxClass::Keyword => SyntaxClass::Keyword,
        EdSyntaxClass::Type => SyntaxClass::Type,
        EdSyntaxClass::Function => SyntaxClass::Function,
        EdSyntaxClass::String => SyntaxClass::String,
        EdSyntaxClass::Number => SyntaxClass::Number,
        EdSyntaxClass::Comment => SyntaxClass::Comment,
    }
}

fn conv_line_style(ls: &EdLineStyle) -> LineStyle {
    match ls {
        EdLineStyle::Heading(n) => LineStyle::Heading { level: *n },
        EdLineStyle::CodeBlock(pos) => LineStyle::CodeBlock {
            pos: conv_code_pos(*pos),
        },
        EdLineStyle::Quote { depth } => LineStyle::Quote { depth: *depth },
        EdLineStyle::List { indent_level } => LineStyle::List {
            indent_level: *indent_level as u32,
        },
    }
}

fn conv_table(t: &ParsedTable) -> TableData {
    let cells = |row: &[futo_notes_editor::parse::table::TableCell]| {
        row.iter().map(|c| c.content.clone()).collect::<Vec<_>>()
    };
    TableData {
        headers: cells(&t.headers),
        rows: t.rows.iter().map(|r| cells(r)).collect(),
        alignments: t
            .alignments
            .iter()
            .map(|a| match a {
                EdAlign::Left => TextAlign::Left,
                EdAlign::Center => TextAlign::Center,
                EdAlign::Right => TextAlign::Right,
            })
            .collect(),
    }
}

fn conv_widget(w: &EdWidgetKind) -> WidgetKind {
    match w {
        EdWidgetKind::CodeLangLabel(label) => WidgetKind::CodeLangLabel {
            label: label.clone(),
        },
        EdWidgetKind::Bullet { depth } => WidgetKind::Bullet {
            depth: *depth as u32,
        },
        EdWidgetKind::Number { n } => WidgetKind::Number { n: *n },
        EdWidgetKind::Checkbox { checked } => WidgetKind::Checkbox { checked: *checked },
        EdWidgetKind::Image { alt, src } => WidgetKind::Image {
            alt: alt.clone(),
            src: src.clone(),
        },
        EdWidgetKind::Hr => WidgetKind::Hr,
        EdWidgetKind::Table(t) => WidgetKind::Table {
            table: conv_table(t),
        },
        EdWidgetKind::WikilinkDisplay {
            display,
            target,
            broken,
        } => WidgetKind::WikilinkDisplay {
            display: display.clone(),
            target: target.clone(),
            broken: *broken,
        },
    }
}

fn conv_block_role(b: EdBlockRole) -> BlockRole {
    match b {
        EdBlockRole::Hr => BlockRole::Hr,
        EdBlockRole::TableFirst => BlockRole::TableFirst,
        EdBlockRole::TableCont => BlockRole::TableCont,
        EdBlockRole::Image => BlockRole::Image,
    }
}

// ════════════════════════════════════════════════════════════════════════
//  EditorEngine
// ════════════════════════════════════════════════════════════════════════

/// The engine mirror of the platform text storage (plan D1): the platform
/// owns text + input; this object owns markdown semantics, decorations,
/// reveal, motion, and edit plans. Interior mutability via `Mutex`, same as
/// `NoteStore` — all methods are cheap and synchronous.
#[derive(uniffi::Object)]
pub struct EditorEngine {
    state: Mutex<EngineState>,
}

#[uniffi::export]
impl EditorEngine {
    /// Build an engine over `markdown`. Starts BLURRED with the selection at
    /// 0 and the fixture wrap width (40 columns).
    #[uniffi::constructor]
    pub fn new(markdown: String) -> Arc<Self> {
        let buffer = Buffer::new(&markdown);
        let blocks = BlockMap::build(&buffer);
        Arc::new(Self {
            state: Mutex::new(EngineState {
                buffer,
                blocks,
                anchor: 0,
                head: 0,
                goal_x: None,
                focused: false,
                wrap_columns: FIXTURE_WRAP_COLUMNS,
                note_ids: Vec::new(),
            }),
        })
    }

    /// Mirror one platform edit: replace `[start, end)` (document UTF-16
    /// code units, unordered/clamped) with `replacement`. Moves the caret to
    /// the end of the replacement (focus unchanged) and repairs the block
    /// map incrementally. Returns the post-edit damaged lines.
    pub fn replace_range(&self, start: u64, end: u64, replacement: String) -> DamagedLines {
        let mut s = self.state.lock().unwrap();
        let s = &mut *s;
        let (a16, b16) = if start <= end { (start, end) } else { (end, start) };
        let start_b = s.buffer.utf16_to_byte(s.clamp16(a16));
        let end_b = s.buffer.utf16_to_byte(s.clamp16(b16));
        let old = s.buffer.slice(start_b..end_b);
        let cs = ChangeSet::single(start_b..end_b, old, replacement.clone());

        // Old-selection reveal damage, evaluated in POST-edit coordinates via
        // mapped offsets (a caret inside the replaced range collapses onto
        // the edit, which is damaged anyway).
        let old_from = cs.map_offset(s.anchor.min(s.head), Bias::Before);
        let old_to = cs.map_offset(s.anchor.max(s.head), Bias::Before);
        let was_focused = s.focused;

        let pre = BlockMap::pre_edit_span(&s.buffer, &cs).expect("single-edit change set");
        s.buffer.apply(&cs);
        let block = s.blocks.update_after(&s.buffer, &cs, pre);

        let caret = start_b + replacement.len();
        s.anchor = caret;
        s.head = caret;
        s.goal_x = None;

        let mut ranges = vec![s.widen_block_damage(block)];
        if was_focused {
            ranges.push(s.reveal_damage(old_from, old_to));
            ranges.push(s.reveal_damage(caret, caret));
        }
        merged(ranges, s.buffer.len_lines())
    }

    /// Move the selection (document UTF-16; `anchor`/`head` may be
    /// reversed). Focuses the engine. Returns the reveal damage: the old and
    /// new selection neighborhoods, region-widened.
    pub fn set_selection(&self, anchor: u64, head: u64) -> DamagedLines {
        let mut s = self.state.lock().unwrap();
        let s = &mut *s;
        let a = s.buffer.utf16_to_byte(s.clamp16(anchor));
        let h = s.buffer.utf16_to_byte(s.clamp16(head));
        let mut ranges = Vec::new();
        if s.focused {
            ranges.push(s.reveal_damage(s.anchor, s.head));
        }
        s.anchor = a;
        s.head = h;
        s.goal_x = None;
        s.focused = true;
        ranges.push(s.reveal_damage(a, h));
        merged(ranges, s.buffer.len_lines())
    }

    /// Blur: reveal nothing (fixture `cursor: null`). Returns the lines that
    /// were revealed and now re-conceal.
    pub fn blur(&self) -> DamagedLines {
        let mut s = self.state.lock().unwrap();
        let s = &mut *s;
        if !s.focused {
            return DamagedLines { ranges: Vec::new() };
        }
        let r = s.reveal_damage(s.anchor, s.head);
        s.focused = false;
        merged(vec![r], s.buffer.len_lines())
    }

    /// The current selection as `(anchor, head)` UTF-16 offsets.
    pub fn selection(&self) -> Utf16Range {
        let s = self.state.lock().unwrap();
        Utf16Range {
            start: s.buffer.byte_to_utf16(s.anchor) as u64,
            end: s.buffer.byte_to_utf16(s.head) as u64,
        }
    }

    /// Apply a cursor motion through the engine's motion layer (visual rows
    /// over the current wrap width; widget lines are skipped; Home/End are
    /// logical). Collapses any selection to the moved caret. Returns reveal
    /// damage like [`EditorEngine::set_selection`].
    pub fn apply_move(&self, mv: MoveCommand) -> DamagedLines {
        let mut s = self.state.lock().unwrap();
        let s = &mut *s;
        let next = {
            let reveal = s.reveal();
            let layout = MonoLayout;
            let map = DisplayMap::decorated(
                &s.buffer,
                &layout,
                s.wrap_columns,
                &s.blocks,
                reveal,
                &s.note_ids,
            );
            let cur = CursorState {
                offset: s.head,
                goal_x: s.goal_x,
            };
            match mv {
                MoveCommand::Up => motion::move_vertical(&map, cur, VerticalDir::Up),
                MoveCommand::Down => motion::move_vertical(&map, cur, VerticalDir::Down),
                MoveCommand::Left => motion::move_left(&map, cur),
                MoveCommand::Right => motion::move_right(&map, cur),
                MoveCommand::Home => motion::move_home(&map, cur),
                MoveCommand::End => motion::move_end(&map, cur),
            }
        };
        let (old_from, old_to) = (s.anchor.min(s.head), s.anchor.max(s.head));
        s.anchor = next.offset;
        s.head = next.offset;
        s.goal_x = next.goal_x;
        let mut ranges = Vec::new();
        if s.focused {
            ranges.push(s.reveal_damage(old_from, old_to));
            ranges.push(s.reveal_damage(next.offset, next.offset));
        }
        merged(ranges, s.buffer.len_lines())
    }

    /// Full mirror text (debug divergence checks; O(doc)).
    pub fn text(&self) -> String {
        self.state.lock().unwrap().buffer.text()
    }

    /// FNV-1a 64 of the mirror text (see [`hash_text`]). O(doc) — a
    /// debug-assertion API, not a per-keystroke one.
    pub fn text_hash(&self) -> u64 {
        fnv1a64(self.state.lock().unwrap().buffer.text().as_bytes())
    }

    /// Number of document lines (a trailing newline yields a final empty
    /// line, matching the engine/fixture convention).
    pub fn line_count(&self) -> u32 {
        self.state.lock().unwrap().buffer.len_lines() as u32
    }

    /// Decorations for one line under the CURRENT selection/focus, in
    /// line-local UTF-16 source offsets. Out-of-range lines return an empty
    /// render.
    pub fn line_decor(&self, line: u32) -> LineRender {
        let s = self.state.lock().unwrap();
        let line = line as usize;
        if line >= s.buffer.len_lines() {
            return LineRender {
                line_styles: Vec::new(),
                spans: Vec::new(),
                widgets: Vec::new(),
                concealed: Vec::new(),
                block_role: None,
                code_lang: None,
                syntax_spans: Vec::new(),
            };
        }
        let reveal = s.reveal();
        let ld = decor::line_decorations(&s.buffer, &s.blocks, line, &reveal, &s.note_ids);
        let ls_b = s.buffer.line_start_byte(line);
        let ls_16 = s.buffer.byte_to_utf16(ls_b);
        let to16 = |b: usize| (s.buffer.byte_to_utf16(ls_b + b) - ls_16) as u32;
        let syntax_spans = ld
            .code_lang
            .as_deref()
            .map(|lang| {
                let text = s.buffer.line_text(line);
                decor::syntax::highlight_line(lang, &text)
                    .into_iter()
                    .map(|(range, class)| SyntaxSpan {
                        start: to16(range.start),
                        end: to16(range.end),
                        class: conv_syntax_class(class),
                    })
                    .collect()
            })
            .unwrap_or_default();
        LineRender {
            line_styles: ld.line_style.iter().map(conv_line_style).collect(),
            spans: ld
                .spans
                .iter()
                .map(|sp| StyleSpan {
                    start: to16(sp.range.start),
                    end: to16(sp.range.end),
                    styles: sp.styles.iter().map(conv_style).collect(),
                    attrs: sp
                        .attrs
                        .iter()
                        .map(|(k, v)| SpanAttr {
                            key: k.clone(),
                            value: v.clone(),
                        })
                        .collect(),
                })
                .collect(),
            widgets: ld
                .widgets
                .iter()
                .map(|(r, w)| WidgetAt {
                    start: to16(r.start),
                    end: to16(r.end),
                    kind: conv_widget(w),
                })
                .collect(),
            concealed: ld
                .conceals
                .iter()
                .map(|r| Utf16Span {
                    start: to16(r.start),
                    end: to16(r.end),
                })
                .collect(),
            block_role: ld.block.map(conv_block_role),
            code_lang: ld.code_lang,
            syntax_spans,
        }
    }

    /// Rendered reading semantics for TalkBack/VoiceOver. This deliberately
    /// composes from the canonical decor model inside Rust: native adapters
    /// must not independently strip Markdown markers or parse table cells.
    pub fn line_accessibility(&self, line: u32) -> LineAccessibility {
        let s = self.state.lock().unwrap();
        let line = line as usize;
        if line >= s.buffer.len_lines() {
            return LineAccessibility {
                label: String::new(),
                role: AccessibilityRole::Text,
                checked: None,
            };
        }

        if let Some(region) = s.blocks.table_region_at(line) {
            let from = s.buffer.line_start_byte(region.header_line);
            let to = s.buffer.line_end_byte(region.last_line);
            if let Some(table) = parse_markdown_table(&s.buffer.slice(from..to)) {
                let cells = if line == region.header_line {
                    Some(&table.headers)
                } else if line == region.header_line + 1 {
                    None
                } else {
                    table.rows.get(line - region.header_line - 2)
                };
                return LineAccessibility {
                    label: cells
                        .map(|row| {
                            row.iter()
                                .map(|cell| cell.content.as_str())
                                .collect::<Vec<_>>()
                                .join(" ")
                        })
                        .unwrap_or_default(),
                    role: AccessibilityRole::TableRow,
                    checked: None,
                };
            }
        }

        let source = s.buffer.line_text(line);
        let decor = decor::line_decorations(
            &s.buffer,
            &s.blocks,
            line,
            &s.reveal(),
            &s.note_ids,
        );
        let checked = decor.widgets.iter().find_map(|(_, widget)| match widget {
            EdWidgetKind::Checkbox { checked } => Some(*checked),
            _ => None,
        });
        let image_alt = decor.widgets.iter().find_map(|(_, widget)| match widget {
            EdWidgetKind::Image { alt, .. } => Some(alt.clone()),
            _ => None,
        });
        let role = if image_alt.is_some() {
            AccessibilityRole::Image
        } else if checked.is_some() {
            AccessibilityRole::Checkbox
        } else if matches!(decor.line_style, Some(EdLineStyle::Heading(_))) {
            AccessibilityRole::Heading
        } else {
            AccessibilityRole::Text
        };
        let label = image_alt.unwrap_or_else(|| {
            futo_notes_editor::display::map::compose_display(&source, &decor)
                .0
                .trim()
                .to_string()
        });
        LineAccessibility { label, role, checked }
    }

    /// Compute (but do NOT apply — plan D1) the edit plan for `cmd` against
    /// the current mirror + selection. The platform applies the plan through
    /// its text storage and echoes it back via [`EditorEngine::replace_range`].
    pub fn command(&self, cmd: EditorCommand) -> EditPlan {
        let s = self.state.lock().unwrap();
        let sel = (s.anchor, s.head);
        let edit: Option<CommandEdit> = match &cmd {
            EditorCommand::Bold => commands::command_edit(&s.buffer, sel, &Command::Bold),
            EditorCommand::Italic => commands::command_edit(&s.buffer, sel, &Command::Italic),
            EditorCommand::Strikethrough => {
                commands::command_edit(&s.buffer, sel, &Command::Strikethrough)
            }
            EditorCommand::Heading => {
                commands::command_edit(&s.buffer, sel, &Command::CycleHeading)
            }
            EditorCommand::Quote => commands::command_edit(&s.buffer, sel, &Command::Blockquote),
            EditorCommand::BulletList => {
                commands::command_edit(&s.buffer, sel, &Command::BulletList)
            }
            EditorCommand::OrderedList => {
                commands::command_edit(&s.buffer, sel, &Command::OrderedList)
            }
            EditorCommand::TaskList => commands::command_edit(&s.buffer, sel, &Command::TaskList),
            EditorCommand::Indent => commands::command_edit(&s.buffer, sel, &Command::Indent),
            EditorCommand::Outdent => commands::command_edit(&s.buffer, sel, &Command::Outdent),
            EditorCommand::InsertNewline => Some(
                list_continuation::handle_enter(&s.buffer, &s.blocks, sel)
                    .unwrap_or_else(|| plain_newline(&s.buffer, sel)),
            ),
            EditorCommand::Backspace => list_continuation::handle_backspace(&s.buffer, sel),
            EditorCommand::ToggleCheckbox { line } => checkbox_edit(&s.buffer, *line as usize, sel),
        };
        let Some(edit) = edit else {
            return EditPlan {
                replacements: Vec::new(),
                selection: Utf16Range {
                    start: s.buffer.byte_to_utf16(s.anchor) as u64,
                    end: s.buffer.byte_to_utf16(s.head) as u64,
                },
            };
        };
        let replacements = edit
            .changes
            .edits()
            .iter()
            .map(|e| Replacement {
                start: s.buffer.byte_to_utf16(e.range.start) as u64,
                end: s.buffer.byte_to_utf16(e.range.end) as u64,
                text: e.new.clone(),
            })
            .collect();
        // Post-edit selection needs post-edit UTF-16 coordinates. Rope clones
        // share nodes, so this is cheap; commands are user-frequency anyway.
        let mut post = s.buffer.clone();
        post.apply(&edit.changes);
        EditPlan {
            replacements,
            selection: Utf16Range {
                start: post.byte_to_utf16(edit.sel_after.0) as u64,
                end: post.byte_to_utf16(edit.sel_after.1) as u64,
            },
        }
    }

    /// Compute the desktop-equivalent ordered-list follow-up transaction for
    /// the supplied POST-edit document lines. The method is pure: native text
    /// storage applies the returned replacements and echoes them through
    /// [`EditorEngine::replace_range`]. Calling it again after applying the
    /// plan returns no replacements, so adapter mirror loops cannot recurse.
    pub fn ordered_list_renumber(&self, affected_lines: Vec<u32>) -> EditPlan {
        let s = self.state.lock().unwrap();
        let edits = list_continuation::compute_ordered_renumber_changes(
            &s.buffer,
            affected_lines.into_iter().map(|line| line as usize),
        );
        if edits.is_empty() {
            return EditPlan {
                replacements: Vec::new(),
                selection: Utf16Range {
                    start: s.buffer.byte_to_utf16(s.anchor) as u64,
                    end: s.buffer.byte_to_utf16(s.head) as u64,
                },
            };
        }
        let changes = ChangeSet::from_edits(edits);
        let selection = (
            changes.map_offset(s.anchor, Bias::Before),
            changes.map_offset(s.head, Bias::Before),
        );
        let replacements = changes
            .edits()
            .iter()
            .map(|edit| Replacement {
                start: s.buffer.byte_to_utf16(edit.range.start) as u64,
                end: s.buffer.byte_to_utf16(edit.range.end) as u64,
                text: edit.new.clone(),
            })
            .collect();
        let mut post = s.buffer.clone();
        post.apply(&changes);
        EditPlan {
            replacements,
            selection: Utf16Range {
                start: post.byte_to_utf16(selection.0) as u64,
                end: post.byte_to_utf16(selection.1) as u64,
            },
        }
    }

    /// Plan insertion of a vault image reference at the current selection.
    /// The platform owns the picker and saves the bytes; the shared editor
    /// owns the Markdown shape so iOS and Android cannot drift from each other.
    /// Like [`EditorEngine::command`], this is pure: the platform applies the
    /// returned replacement through its native text storage and echoes the
    /// mutation through [`EditorEngine::replace_range`].
    pub fn insert_image(&self, filename: String) -> EditPlan {
        let s = self.state.lock().unwrap();
        let from = s.anchor.min(s.head);
        let to = s.anchor.max(s.head);
        let insert = format!("![]({filename})\n");
        let start = s.buffer.byte_to_utf16(from) as u64;
        let end = s.buffer.byte_to_utf16(to) as u64;
        let caret = start + insert.encode_utf16().count() as u64;
        EditPlan {
            replacements: vec![Replacement {
                start,
                end,
                text: insert,
            }],
            selection: Utf16Range {
                start: caret,
                end: caret,
            },
        }
    }

    /// Revalidate a native table-cell editor against the current mirror and
    /// plan a whole-region replacement using the shared table transform.
    /// `row == -1` addresses the header. Stale header/row/column coordinates
    /// yield an empty plan, so an overlay can never overwrite a table that
    /// dissolved or changed shape underneath it.
    pub fn table_set_cell(
        &self,
        header_line: u32,
        row: i32,
        col: u32,
        text: String,
    ) -> EditPlan {
        table_transform_plan(&self.state, header_line, |table| {
            table_ops::set_cell_content(table, row as isize, col as usize, &text)
        })
    }

    /// Append one empty data row to a revalidated table. Native adapters use
    /// this when Tab/Return advances beyond the final cell, matching the CM6
    /// table editor without duplicating Markdown serialization in Swift/Kotlin.
    pub fn table_append_row(&self, header_line: u32) -> EditPlan {
        table_transform_plan(&self.state, header_line, |table| {
            table_ops::add_row(table, table.rows.len())
        })
    }

    /// Insert an empty data row at `index` (clamped to append). Return/Enter
    /// in a native cell uses this to add a row immediately below that cell.
    pub fn table_insert_row(&self, header_line: u32, index: u32) -> EditPlan {
        table_transform_plan(&self.state, header_line, |table| {
            table_ops::add_row(table, index as usize)
        })
    }

    /// Toolbar context at the cursor head.
    pub fn cursor_context(&self) -> CursorContext {
        let s = self.state.lock().unwrap();
        let line = s.buffer.byte_to_line(s.head);
        CursorContext {
            line: line as u32,
            on_list_line: commands::is_list_line(&s.buffer.line_text(line)),
        }
    }

    /// Native equivalent of `wikilinkAutocomplete.ts`: when the collapsed
    /// caret follows an unclosed `[[query` on its current line, return up to
    /// `limit` matching note ids. Labels use the canonical shortest-unique
    /// suffix rule, while commits always insert the full id.
    pub fn wikilink_completions(&self, limit: u32) -> Option<WikilinkCompletionState> {
        let s = self.state.lock().unwrap();
        let (replace, query) = wikilink_query(&s)?;
        let lower = query.to_lowercase();
        let options = s
            .note_ids
            .iter()
            .filter(|id| lower.trim().is_empty() || id.to_lowercase().contains(&lower))
            .take(limit.max(1) as usize)
            .map(|id| {
                let label = futo_notes_model::wikilinks::shortest_unique_suffix(id, &s.note_ids);
                WikilinkCompletion {
                    detail: (label != *id).then(|| id.clone()),
                    id: id.clone(),
                    label,
                }
            })
            .collect::<Vec<_>>();
        (!options.is_empty()).then_some(WikilinkCompletionState {
            replace,
            query,
            options,
        })
    }

    /// Plan a selected native wikilink completion. Recomputes the open query
    /// at commit time so stale popup rows can never replace unrelated text.
    pub fn complete_wikilink(&self, id: String) -> EditPlan {
        let s = self.state.lock().unwrap();
        let current = Utf16Range {
            start: s.buffer.byte_to_utf16(s.anchor) as u64,
            end: s.buffer.byte_to_utf16(s.head) as u64,
        };
        let Some((replace, _)) = wikilink_query(&s) else {
            return EditPlan { replacements: Vec::new(), selection: current };
        };
        if !s.note_ids.contains(&id) {
            return EditPlan { replacements: Vec::new(), selection: current };
        }
        let text = format!("{id}]]");
        let caret = replace.start + text.encode_utf16().count() as u64;
        EditPlan {
            replacements: vec![Replacement {
                start: replace.start,
                end: replace.end,
                text,
            }],
            selection: Utf16Range { start: caret, end: caret },
        }
    }

    /// Inject the vault's note ids for wikilink resolution (empty → every
    /// wikilink is broken). Any line may restyle, so this reports full
    /// damage — call it on note load / vault change, not per keystroke.
    pub fn set_note_ids(&self, ids: Vec<String>) -> DamagedLines {
        let mut s = self.state.lock().unwrap();
        s.note_ids = ids;
        DamagedLines {
            ranges: vec![LineRange {
                start: 0,
                end: s.buffer.len_lines() as u32,
            }],
        }
    }

    /// Resolve a wikilink target (the raw `[[...]]` text the decor's
    /// `data-wikilink` attr / `WikilinkDisplay.target` carry) against the
    /// injected note ids, via the canonical model rule
    /// (`futo_notes_model::resolve_wikilink` — one definition, all apps).
    /// `None` = broken/ambiguous: the shell must not navigate (P4 wikilink
    /// tap; spec editor.md — on mobile only a RESOLVED link opens).
    pub fn resolve_wikilink(&self, target: String) -> Option<String> {
        let s = self.state.lock().unwrap();
        futo_notes_model::resolve_wikilink(&target, &s.note_ids)
    }

    /// Retune the motion layer's wrap width (columns of the deterministic
    /// mono layout). Defaults to the fixture width (40.0). Does not affect
    /// styling, so no damage is returned.
    pub fn set_wrap_columns(&self, columns: f32) {
        self.state.lock().unwrap().wrap_columns = columns.max(1.0);
    }
}

fn wikilink_query(s: &EngineState) -> Option<(Utf16Range, String)> {
    if s.anchor != s.head {
        return None;
    }
    let line = s.buffer.byte_to_line(s.head);
    let line_start = s.buffer.line_start_byte(line);
    let before = s.buffer.slice(line_start..s.head);
    let opener = before.rfind("[[")?;
    let query = &before[opener + 2..];
    if query.contains(']') {
        return None;
    }
    let replace_start = line_start + opener + 2;
    Some((
        Utf16Range {
            start: s.buffer.byte_to_utf16(replace_start) as u64,
            end: s.buffer.byte_to_utf16(s.head) as u64,
        },
        query.to_string(),
    ))
}

/// Plain-newline fallback for `InsertNewline` when list continuation does
/// not handle the position: replace the selection with `\n`.
fn plain_newline(buffer: &Buffer, sel: (usize, usize)) -> CommandEdit {
    let (from, to) = (sel.0.min(sel.1), sel.0.max(sel.1));
    let old = buffer.slice(from..to);
    CommandEdit {
        changes: ChangeSet::single(from..to, old, "\n"),
        sel_after: (from + 1, from + 1),
    }
}

/// The single-char checkbox toggle on `line` (engine
/// `checkbox_toggle_edit` semantics: first `[ ]`/`[x]` anywhere on the
/// line; no cursor move, no focus requirement).
fn checkbox_edit(buffer: &Buffer, line: usize, sel: (usize, usize)) -> Option<CommandEdit> {
    if line >= buffer.len_lines() {
        return None;
    }
    let text = buffer.line_text(line);
    let (local, replacement) = decor::checkbox_toggle_edit(&text)?;
    let at = buffer.line_start_byte(line) + local;
    let old = buffer.slice(at..at + 1);
    Some(CommandEdit {
        changes: ChangeSet::single(at..at + 1, old, replacement.to_string()),
        // 1 byte → 1 byte: offsets are stable, selection unchanged.
        sel_after: sel,
    })
}

// ════════════════════════════════════════════════════════════════════════
//  Tests — the P1 gate (plan §7)
// ════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    /// Deterministic xorshift64 (seeded; failures reproduce exactly).
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            let mut x = self.0;
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            self.0 = x;
            x
        }
        fn below(&mut self, n: usize) -> usize {
            if n == 0 {
                0
            } else {
                (self.next() % n as u64) as usize
            }
        }
    }

    /// Structurally loaded fragments: multi-code-unit chars (emoji, ZWJ
    /// family, astral clef, combining mark), CRLF, and every block construct
    /// (headings, lists, tasks, quotes, fences, tables, HRs, wikilinks).
    const FRAGMENTS: &[&str] = &[
        "hello world ",
        "😀",
        "👨‍👩‍👧‍👦",
        "𝄞 clef ",
        "e\u{301} mark ",
        "# ",
        "## Heading\n",
        "**bold** ",
        "*ital* ",
        "`code` ",
        "- [ ] task\n",
        "- item\n",
        "1. one\n",
        "> quote\n",
        "```",
        "```\n",
        "| a | b |\n",
        "|---|---|\n",
        "---\n",
        "[[Projects/Roadmap]] ",
        "#tag ",
        "\n",
        "\r\n",
        "text line\n",
    ];

    fn random_doc(rng: &mut Rng) -> String {
        let n = 3 + rng.below(18);
        (0..n).map(|_| FRAGMENTS[rng.below(FRAGMENTS.len())]).collect()
    }

    fn utf16_len(s: &str) -> usize {
        s.encode_utf16().count()
    }

    /// Snap a UTF-16 offset so it never splits a surrogate pair or a CRLF
    /// (the engine floors mid-surrogate offsets; the Vec<u16> reference
    /// model would not, and splitting CRLF changes line-break counting).
    fn snap(units: &[u16], mut o: usize) -> usize {
        while o > 0
            && o < units.len()
            && ((units[o] & 0xFC00) == 0xDC00 && (units[o - 1] & 0xFC00) == 0xD800
                || (units[o] == 0x000A && units[o - 1] == 0x000D))
        {
            o -= 1;
        }
        o
    }

    /// Line index (count of `\n` fully inside the UTF-16 prefix `[0, o)`).
    fn line_of_utf16(text: &str, o: usize) -> usize {
        let mut units = 0;
        let mut line = 0;
        for ch in text.chars() {
            if units >= o {
                break;
            }
            if ch == '\n' {
                line += 1;
            }
            units += ch.len_utf16();
        }
        line
    }

    fn in_damage(d: &DamagedLines, line: usize) -> bool {
        d.ranges
            .iter()
            .any(|r| (r.start as usize) <= line && line < r.end as usize)
    }

    fn snapshot(eng: &EditorEngine) -> Vec<LineRender> {
        (0..eng.line_count()).map(|l| eng.line_decor(l)).collect()
    }

    /// The incremental engine must match a from-scratch engine over the same
    /// text + selection on EVERY line (block-map repair correctness).
    fn assert_matches_fresh(eng: &EditorEngine, ctx: &str) {
        let fresh = EditorEngine::new(eng.text());
        let sel = eng.selection();
        fresh.set_selection(sel.start, sel.end);
        assert_eq!(eng.line_count(), fresh.line_count(), "{ctx}: line_count");
        for l in 0..eng.line_count() {
            assert_eq!(
                eng.line_decor(l),
                fresh.line_decor(l),
                "{ctx}: line {l} diverged from fresh engine (doc {:?})",
                eng.text()
            );
        }
    }

    fn apply_plan(eng: &EditorEngine, plan: &EditPlan) {
        let mut reps = plan.replacements.clone();
        reps.sort_by_key(|r| r.start);
        for r in reps.iter().rev() {
            eng.replace_range(r.start, r.end, r.text.clone());
        }
    }

    // ── 1. UTF-16 ↔ byte mapping ──

    #[test]
    fn utf16_mapping_round_trips_at_every_boundary() {
        let docs = [
            "",
            "a😀b",
            "👨‍👩‍👧‍👦",
            "𝄞x𝄞",
            "e\u{301}e\u{301}",
            "a\r\nb\r\n",
            "mix 😀 e\u{301} 𝄞\r\n👨‍👩‍👧‍👦 end",
        ];
        let inserts = ["X", "😀", "\n"];
        for doc in docs {
            let units: Vec<u16> = doc.encode_utf16().collect();
            let eng = EditorEngine::new(doc.to_string());
            assert_eq!(eng.text(), doc);
            assert_eq!(utf16_len(&eng.text()), units.len(), "offset space == utf16 len");
            assert_eq!(eng.text_hash(), hash_text(doc.to_string()));

            for raw in 0..=units.len() {
                let o = snap(&units, raw);
                for ins in inserts {
                    let eng = EditorEngine::new(doc.to_string());
                    eng.replace_range(o as u64, o as u64, ins.to_string());
                    let mut expect = units.clone();
                    expect.splice(o..o, ins.encode_utf16());
                    let expect = String::from_utf16(&expect).unwrap();
                    assert_eq!(
                        eng.text(),
                        expect,
                        "doc {doc:?} insert {ins:?} at utf16 {o}"
                    );
                    assert_eq!(eng.text_hash(), hash_text(expect));
                }
            }
        }
    }

    #[test]
    fn utf16_offsets_clamp_to_document_end() {
        let eng = EditorEngine::new("ab😀".to_string());
        eng.replace_range(999, 1000, "!".to_string());
        assert_eq!(eng.text(), "ab😀!");
        // Reversed arguments are ordered.
        let eng = EditorEngine::new("abcd".to_string());
        eng.replace_range(3, 1, "X".to_string());
        assert_eq!(eng.text(), "aXd");
    }

    #[test]
    fn deleting_astral_chars_by_utf16_range() {
        // "👨‍👩‍👧‍👦" = 11 UTF-16 units; delete it exactly.
        let eng = EditorEngine::new("x👨‍👩‍👧‍👦y".to_string());
        eng.replace_range(1, 12, String::new());
        assert_eq!(eng.text(), "xy");
    }

    #[test]
    fn line_count_and_hash_basics() {
        assert_eq!(EditorEngine::new(String::new()).line_count(), 1);
        assert_eq!(EditorEngine::new("a\nb".to_string()).line_count(), 2);
        assert_eq!(EditorEngine::new("a\r\nb\r\n".to_string()).line_count(), 3);
        // FNV-1a offset basis for the empty string.
        assert_eq!(hash_text(String::new()), 0xcbf2_9ce4_8422_2325);
        assert_ne!(hash_text("a".to_string()), hash_text("b".to_string()));
    }

    // ── 2. Mirror-hash property test ──

    #[test]
    fn mirror_matches_utf16_reference_model_under_random_edits() {
        let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
        for seq in 0..220 {
            let doc = random_doc(&mut rng);
            let eng = EditorEngine::new(doc.clone());
            let mut model: Vec<u16> = doc.encode_utf16().collect();
            for step in 0..6 {
                let a = snap(&model, rng.below(model.len() + 1));
                let b = snap(&model, rng.below(model.len() + 1));
                let (a, b) = (a.min(b), a.max(b));
                let repl = if rng.below(4) == 0 {
                    String::new()
                } else {
                    FRAGMENTS[rng.below(FRAGMENTS.len())].to_string()
                };
                eng.replace_range(a as u64, b as u64, repl.clone());
                model.splice(a..b, repl.encode_utf16());
                let expect = String::from_utf16(&model).unwrap();
                assert_eq!(eng.text(), expect, "seq {seq} step {step}");
                assert_eq!(
                    eng.text_hash(),
                    hash_text(expect),
                    "seq {seq} step {step}: hash"
                );
            }
        }
    }

    // ── 3. Damage-range correctness ──

    enum Mapping {
        Identity,
        Edit {
            pre_start_line: usize,
            pre_end_line: usize,
            post_end_line: usize,
        },
    }

    /// Every line whose decor changed must fall inside the reported damage;
    /// the incremental engine must equal a fresh rebuild on every line.
    #[test]
    fn damage_covers_every_decor_change_under_random_ops() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        for seq in 0..80 {
            let doc = random_doc(&mut rng);
            let eng = EditorEngine::new(doc.clone());
            eng.set_selection(0, 0); // focus
            for step in 0..5 {
                let ctx = format!("seq {seq} step {step}");
                let pre_lines = snapshot(&eng);
                let pre_text = eng.text();
                let units: Vec<u16> = pre_text.encode_utf16().collect();
                let (damage, mapping) = match rng.below(4) {
                    0 | 1 => {
                        let a = snap(&units, rng.below(units.len() + 1));
                        let b = snap(&units, rng.below(units.len() + 1));
                        let (a, b) = (a.min(b), a.max(b));
                        let repl = if rng.below(4) == 0 {
                            String::new()
                        } else {
                            FRAGMENTS[rng.below(FRAGMENTS.len())].to_string()
                        };
                        let d = eng.replace_range(a as u64, b as u64, repl.clone());
                        let post_text = eng.text();
                        (
                            d,
                            Mapping::Edit {
                                pre_start_line: line_of_utf16(&pre_text, a),
                                pre_end_line: line_of_utf16(&pre_text, b),
                                post_end_line: line_of_utf16(&post_text, a + utf16_len(&repl)),
                            },
                        )
                    }
                    2 => {
                        let a = snap(&units, rng.below(units.len() + 1));
                        let b = snap(&units, rng.below(units.len() + 1));
                        (eng.set_selection(a as u64, b as u64), Mapping::Identity)
                    }
                    _ => {
                        const MOVES: [MoveCommand; 6] = [
                            MoveCommand::Up,
                            MoveCommand::Down,
                            MoveCommand::Left,
                            MoveCommand::Right,
                            MoveCommand::Home,
                            MoveCommand::End,
                        ];
                        (eng.apply_move(MOVES[rng.below(6)]), Mapping::Identity)
                    }
                };

                assert_matches_fresh(&eng, &ctx);

                let post_count = eng.line_count() as usize;
                for l in 0..post_count {
                    if in_damage(&damage, l) {
                        continue;
                    }
                    let pre_ix = match &mapping {
                        Mapping::Identity => l,
                        Mapping::Edit {
                            pre_start_line,
                            pre_end_line,
                            post_end_line,
                        } => {
                            if l < *pre_start_line {
                                l
                            } else if l > *post_end_line {
                                (l as isize + *pre_end_line as isize - *post_end_line as isize)
                                    as usize
                            } else {
                                panic!("{ctx}: edit-span line {l} not reported damaged ({damage:?}, doc {:?})", eng.text());
                            }
                        }
                    };
                    assert!(pre_ix < pre_lines.len(), "{ctx}: mapped index in range");
                    assert_eq!(
                        eng.line_decor(l as u32),
                        pre_lines[pre_ix],
                        "{ctx}: undamaged line {l} (pre {pre_ix}) changed; damage {damage:?}, doc {:?}",
                        eng.text()
                    );
                }
            }
        }
    }

    #[test]
    fn damage_covers_code_fence_reclassify_to_document_end() {
        let eng = EditorEngine::new("alpha\nbravo\ncharlie\ndelta".to_string());
        eng.set_selection(0, 0);
        // Opening an (unclosed) fence at the top reclassifies EVERY line.
        let d = eng.replace_range(0, 0, "```\n".to_string());
        for l in 0..eng.line_count() as usize {
            assert!(in_damage(&d, l), "line {l} must be damaged: {d:?}");
        }
        assert_matches_fresh(&eng, "fence insertion");
        // And closing it mid-doc reclassifies the tail back.
        let close_at = utf16_len("```\nalpha\nbravo\n") as u64;
        let d = eng.replace_range(close_at, close_at, "```\n".to_string());
        for l in 2..eng.line_count() as usize {
            assert!(in_damage(&d, l), "line {l} must be damaged: {d:?}");
        }
        assert_matches_fresh(&eng, "fence close");
    }

    #[test]
    fn selection_moves_damage_old_and_new_reveal_lines() {
        let eng = EditorEngine::new("# One\n# Two".to_string());
        let d = eng.set_selection(2, 2);
        assert!(in_damage(&d, 0));
        let d = eng.set_selection(8, 8);
        assert!(in_damage(&d, 0), "old caret line re-conceals: {d:?}");
        assert!(in_damage(&d, 1), "new caret line reveals: {d:?}");
    }

    #[test]
    fn fence_and_table_region_reveal_damages_whole_region() {
        let eng = EditorEngine::new("```rust\nlet x = 1;\n```\nafter".to_string());
        let d = eng.set_selection(10, 10); // inside the fence (line 1)
        for l in 0..3 {
            assert!(in_damage(&d, l), "fence line {l} on entry: {d:?}");
        }
        let d = eng.set_selection(24, 24); // "after"
        for l in 0..3 {
            assert!(in_damage(&d, l), "fence line {l} on exit: {d:?}");
        }

        let eng = EditorEngine::new("| A | B |\n|---|---|\n| 1 | 2 |\ntail".to_string());
        let d = eng.set_selection(22, 22); // inside the body row (line 2)
        for l in 0..3 {
            assert!(in_damage(&d, l), "table line {l} on entry: {d:?}");
        }
        let d = eng.set_selection(31, 31); // "tail"
        for l in 0..3 {
            assert!(in_damage(&d, l), "table line {l} on exit: {d:?}");
        }
    }

    #[test]
    fn blur_reconceals_revealed_construct() {
        let eng = EditorEngine::new("# Hello".to_string());
        eng.set_selection(3, 3);
        assert!(eng.line_decor(0).concealed.is_empty(), "caret reveals marker");
        let d = eng.blur();
        assert!(in_damage(&d, 0));
        assert_eq!(
            eng.line_decor(0).concealed,
            vec![Utf16Span { start: 0, end: 2 }],
            "blurred heading conceals '# '"
        );
        // Blurring again is a no-op.
        assert!(eng.blur().ranges.is_empty());
    }

    // ── 4. Command sanity ──

    #[test]
    fn command_plans_match_the_engine_command_path() {
        let cases: &[(EditorCommand, Command)] = &[
            (EditorCommand::Bold, Command::Bold),
            (EditorCommand::Italic, Command::Italic),
            (EditorCommand::Strikethrough, Command::Strikethrough),
            (EditorCommand::Heading, Command::CycleHeading),
            (EditorCommand::Quote, Command::Blockquote),
            (EditorCommand::BulletList, Command::BulletList),
            (EditorCommand::OrderedList, Command::OrderedList),
            (EditorCommand::TaskList, Command::TaskList),
            (EditorCommand::Indent, Command::Indent),
            (EditorCommand::Outdent, Command::Outdent),
        ];
        // All-ASCII docs so utf16 == byte offsets for the oracle comparison.
        let docs = [
            "hello world",
            "- item one\n- item two",
            "  - nested",
            "# heading line",
            "plain\nsecond line",
        ];
        for doc in docs {
            let sels: &[(u64, u64)] = &[(2, 2), (0, 5.min(doc.len() as u64))];
            for (ffi_cmd, eng_cmd) in cases {
                for &(a, b) in sels {
                    let eng = EditorEngine::new(doc.to_string());
                    eng.set_selection(a, b);
                    let plan = eng.command(ffi_cmd.clone());
                    apply_plan(&eng, &plan);

                    // Oracle: the engine's own pure command path.
                    let mut buf = Buffer::new(doc);
                    let sel = (a as usize, b as usize);
                    let expect_sel = match commands::command_edit(&buf, sel, eng_cmd) {
                        Some(e) => {
                            buf.apply(&e.changes);
                            e.sel_after
                        }
                        None => sel,
                    };
                    assert_eq!(
                        eng.text(),
                        buf.text(),
                        "cmd {ffi_cmd:?} doc {doc:?} sel ({a},{b})"
                    );
                    assert_eq!(
                        (plan.selection.start as usize, plan.selection.end as usize),
                        expect_sel,
                        "cmd {ffi_cmd:?} doc {doc:?} sel ({a},{b}): plan selection"
                    );
                }
            }
        }
    }

    #[test]
    fn insert_newline_continues_lists_and_falls_back_to_plain() {
        let eng = EditorEngine::new("- item".to_string());
        eng.set_selection(6, 6);
        let plan = eng.command(EditorCommand::InsertNewline);
        apply_plan(&eng, &plan);
        assert_eq!(eng.text(), "- item\n- ");
        assert_eq!(plan.selection, Utf16Range { start: 9, end: 9 });

        // Ordered items increment.
        let eng = EditorEngine::new("1. one".to_string());
        eng.set_selection(6, 6);
        apply_plan(&eng, &eng.command(EditorCommand::InsertNewline));
        assert_eq!(eng.text(), "1. one\n2. ");

        // Empty item clears the line.
        let eng = EditorEngine::new("- ".to_string());
        eng.set_selection(2, 2);
        apply_plan(&eng, &eng.command(EditorCommand::InsertNewline));
        assert_eq!(eng.text(), "");

        // Plain line: plain newline replacing the selection.
        let eng = EditorEngine::new("plain".to_string());
        eng.set_selection(5, 5);
        apply_plan(&eng, &eng.command(EditorCommand::InsertNewline));
        assert_eq!(eng.text(), "plain\n");
    }

    #[test]
    fn backspace_plan_strips_or_dedents_list_markers_but_leaves_plain_delete_to_platform() {
        let eng = EditorEngine::new("- item".to_string());
        eng.set_selection(2, 2);
        let plan = eng.command(EditorCommand::Backspace);
        assert_eq!(plan.replacements, vec![Replacement {
            start: 0,
            end: 2,
            text: String::new(),
        }]);
        assert_eq!(plan.selection, Utf16Range { start: 0, end: 0 });
        assert_eq!(eng.text(), "- item", "planning is pure");

        let plain = EditorEngine::new("plain".to_string());
        plain.set_selection(5, 5);
        assert!(plain.command(EditorCommand::Backspace).replacements.is_empty());
    }

    #[test]
    fn ordered_list_renumber_plan_repairs_affected_blocks_without_mutating() {
        let eng = EditorEngine::new("1. a\n3. b\n8. c".to_string());
        eng.set_selection(9, 9);

        let plan = eng.ordered_list_renumber(vec![1]);

        assert_eq!(plan.replacements, vec![
            Replacement { start: 5, end: 6, text: "2".to_string() },
            Replacement { start: 10, end: 11, text: "3".to_string() },
        ]);
        assert_eq!(plan.selection, Utf16Range { start: 9, end: 9 });
        assert_eq!(eng.text(), "1. a\n3. b\n8. c", "planning is pure");
    }

    #[test]
    fn wikilink_completion_uses_shortest_unique_labels_and_inserts_full_path() {
        let eng = EditorEngine::new("see [[road".to_string());
        eng.set_note_ids(vec!["Projects/Roadmap".into(), "Inbox".into()]);
        eng.set_selection(10, 10);

        let state = eng.wikilink_completions(20).expect("open [[ query");
        assert_eq!(state.replace, Utf16Range { start: 6, end: 10 });
        assert_eq!(state.options, vec![WikilinkCompletion {
            id: "Projects/Roadmap".into(),
            label: "Roadmap".into(),
            detail: Some("Projects/Roadmap".into()),
        }]);

        let plan = eng.complete_wikilink("Projects/Roadmap".into());
        assert_eq!(plan.replacements, vec![Replacement {
            start: 6,
            end: 10,
            text: "Projects/Roadmap]]".into(),
        }]);
        assert_eq!(eng.text(), "see [[road", "completion planning is pure");
        apply_plan(&eng, &plan);
        assert_eq!(eng.text(), "see [[Projects/Roadmap]]");
    }

    #[test]
    fn wikilink_completion_closes_outside_an_open_query() {
        let eng = EditorEngine::new("see [[Done]] and plain".to_string());
        eng.set_note_ids(vec!["Done".into()]);
        eng.set_selection(22, 22);
        assert!(eng.wikilink_completions(20).is_none());
        assert!(eng.complete_wikilink("Done".into()).replacements.is_empty());
    }

    #[test]
    fn insert_image_plan_uses_shared_markdown_shape_and_replaces_selection() {
        let eng = EditorEngine::new("before selected after".to_string());
        eng.set_selection(7, 15);

        let plan = eng.insert_image("image-20260714.png".to_string());

        assert_eq!(
            plan.replacements,
            vec![Replacement {
                start: 7,
                end: 15,
                text: "![](image-20260714.png)\n".to_string(),
            }]
        );
        assert_eq!(plan.selection, Utf16Range { start: 31, end: 31 });
        assert_eq!(eng.text(), "before selected after", "planning is pure");

        apply_plan(&eng, &plan);
        assert_eq!(eng.text(), "before ![](image-20260714.png)\n after");
    }

    #[test]
    fn toggle_checkbox_flips_state_without_moving_selection() {
        let eng = EditorEngine::new("- [ ] Buy milk\n- [x] Done".to_string());
        eng.set_selection(3, 3);
        let plan = eng.command(EditorCommand::ToggleCheckbox { line: 0 });
        assert_eq!(plan.selection, Utf16Range { start: 3, end: 3 });
        apply_plan(&eng, &plan);
        assert_eq!(eng.text(), "- [x] Buy milk\n- [x] Done");

        let plan = eng.command(EditorCommand::ToggleCheckbox { line: 1 });
        apply_plan(&eng, &plan);
        assert_eq!(eng.text(), "- [x] Buy milk\n- [ ] Done");

        // No checkbox on the line → empty plan.
        let eng = EditorEngine::new("plain".to_string());
        let plan = eng.command(EditorCommand::ToggleCheckbox { line: 0 });
        assert!(plan.replacements.is_empty());
        // Out-of-range line → empty plan.
        let plan = eng.command(EditorCommand::ToggleCheckbox { line: 99 });
        assert!(plan.replacements.is_empty());
    }

    #[test]
    fn command_is_pure_and_does_not_mutate_the_mirror() {
        let eng = EditorEngine::new("hello".to_string());
        eng.set_selection(0, 5);
        let before = eng.text();
        let _ = eng.command(EditorCommand::Bold);
        assert_eq!(eng.text(), before);
        assert_eq!(eng.selection(), Utf16Range { start: 0, end: 5 });
    }

    // ── 5. line_decor spot checks ──

    #[test]
    fn heading_conceals_when_caret_outside_and_reveals_inside() {
        let eng = EditorEngine::new("# Hi\ntext".to_string());
        eng.set_selection(6, 6); // caret on line 1
        let lr = eng.line_decor(0);
        assert_eq!(lr.concealed, vec![Utf16Span { start: 0, end: 2 }]);
        assert_eq!(lr.line_styles, vec![LineStyle::Heading { level: 1 }]);
        let text_span = lr
            .spans
            .iter()
            .find(|s| s.styles.contains(&StyleKind::HeadingText { level: 1 }))
            .expect("heading text span");
        assert_eq!((text_span.start, text_span.end), (2, 4));
        assert!(text_span
            .attrs
            .contains(&SpanAttr { key: "data-heading-level".into(), value: "1".into() }));

        eng.set_selection(1, 1); // caret inside the heading line
        let lr = eng.line_decor(0);
        assert!(lr.concealed.is_empty(), "revealed heading keeps its marker");
        assert!(lr
            .spans
            .iter()
            .any(|s| s.styles.contains(&StyleKind::HeadingMarker { level: 1 })));
    }

    #[test]
    fn bold_span_offsets_are_line_local_utf16() {
        // "😀 " = 3 UTF-16 units, so byte and UTF-16 offsets diverge.
        let eng = EditorEngine::new("😀 **bold** x".to_string());
        let lr = eng.line_decor(0);
        assert_eq!(
            lr.concealed,
            vec![
                Utf16Span { start: 3, end: 5 },
                Utf16Span { start: 9, end: 11 }
            ],
            "both ** markers concealed at utf16 offsets"
        );
        let strong = lr
            .spans
            .iter()
            .find(|s| s.styles.contains(&StyleKind::Strong))
            .expect("strong span");
        assert_eq!((strong.start, strong.end), (5, 9));
    }

    #[test]
    fn wikilink_resolution_via_set_note_ids() {
        let eng = EditorEngine::new("see [[Projects/Roadmap]] now".to_string());
        let lr = eng.line_decor(0);
        assert!(
            lr.spans
                .iter()
                .any(|s| s.styles.contains(&StyleKind::Wikilink { broken: true })),
            "unresolved wikilink is broken"
        );
        let d = eng.set_note_ids(vec!["Projects/Roadmap".into(), "Other/Note".into()]);
        assert!(in_damage(&d, 0), "set_note_ids reports damage");
        let lr = eng.line_decor(0);
        assert!(
            lr.widgets.iter().any(|w| matches!(
                &w.kind,
                WidgetKind::WikilinkDisplay { display, broken, .. }
                    if display == "Roadmap" && !broken
            )),
            "resolved wikilink substitutes its unique suffix: {lr:?}"
        );
    }

    #[test]
    fn resolve_wikilink_uses_injected_note_ids() {
        let eng = EditorEngine::new("[[Roadmap]]".to_string());
        assert_eq!(eng.resolve_wikilink("Roadmap".into()), None, "no ids → broken");
        eng.set_note_ids(vec!["Projects/Roadmap".into(), "Other/Note".into()]);
        assert_eq!(
            eng.resolve_wikilink("Roadmap".into()),
            Some("Projects/Roadmap".into()),
            "bare-leaf target resolves via the canonical model rule"
        );
        assert_eq!(
            eng.resolve_wikilink("Missing".into()),
            None,
            "unresolvable target stays broken"
        );
    }

    #[test]
    fn table_widget_exposes_cell_strings() {
        let eng = EditorEngine::new("| A | B |\n|---|---|\n| 1 | 2 |".to_string());
        let lr = eng.line_decor(0);
        assert_eq!(lr.block_role, Some(BlockRole::TableFirst));
        match &lr.widgets[0].kind {
            WidgetKind::Table { table } => {
                assert_eq!(table.headers, vec!["A", "B"]);
                assert_eq!(table.rows, vec![vec!["1", "2"]]);
            }
            other => panic!("expected table widget, got {other:?}"),
        }
        assert_eq!(eng.line_decor(1).block_role, Some(BlockRole::TableCont));
        assert_eq!(eng.line_decor(2).block_role, Some(BlockRole::TableCont));
    }

    #[test]
    fn table_cell_edit_revalidates_and_serializes_the_whole_region() {
        let eng = EditorEngine::new(
            "before\n| A | B |\n|---|:---:|\n| 1 | 2 |\nafter".to_string(),
        );
        let plan = eng.table_set_cell(1, 0, 1, "rocket | 🚀\nlaunch".to_string());
        assert_eq!(plan.replacements.len(), 1);
        assert_eq!(
            plan.replacements[0].text,
            "| A | B |\n| --- | :---: |\n| 1 | rocket \\| 🚀 launch |"
        );
        apply_plan(&eng, &plan);
        assert_eq!(
            eng.text(),
            "before\n| A | B |\n| --- | :---: |\n| 1 | rocket \\| 🚀 launch |\nafter"
        );

        assert!(
            eng.table_set_cell(0, 0, 0, "wrong table".to_string())
                .replacements
                .is_empty(),
            "the supplied line must still be the table header"
        );
        assert!(
            eng.table_set_cell(1, 99, 0, "wrong row".to_string())
                .replacements
                .is_empty(),
            "stale native cell coordinates are rejected"
        );
    }

    #[test]
    fn table_append_row_uses_the_shared_table_transform() {
        let eng = EditorEngine::new("| A | B |\n|---|---:|\n| 1 | 2 |".to_string());
        let plan = eng.table_append_row(0);
        assert_eq!(
            plan.replacements[0].text,
            "| A | B |\n| --- | ---: |\n| 1 | 2 |\n|  |  |"
        );
        apply_plan(&eng, &plan);
        match &eng.line_decor(0).widgets[0].kind {
            WidgetKind::Table { table } => assert_eq!(table.rows.len(), 2),
            other => panic!("expected table widget, got {other:?}"),
        }

        let eng = EditorEngine::new(
            "| A | B |\n|---|---:|\n| first | row |\n| last | row |".to_string(),
        );
        let plan = eng.table_insert_row(0, 1);
        assert_eq!(
            plan.replacements[0].text,
            "| A | B |\n| --- | ---: |\n| first | row |\n|  |  |\n| last | row |"
        );
    }

    #[test]
    fn accessibility_lines_expose_rendered_semantics_not_markdown_source() {
        let eng = EditorEngine::new(
            "# Heading\n- [x] done\n| A | B |\n|---|---|\n| 1 | 2 |\n![Alt](pic.png)"
                .to_string(),
        );
        assert_eq!(
            eng.line_accessibility(0),
            LineAccessibility {
                label: "Heading".into(),
                role: AccessibilityRole::Heading,
                checked: None,
            }
        );
        assert_eq!(eng.line_accessibility(1).label, "done");
        assert_eq!(eng.line_accessibility(1).checked, Some(true));
        assert_eq!(eng.line_accessibility(2).label, "A B");
        assert_eq!(eng.line_accessibility(2).role, AccessibilityRole::TableRow);
        assert!(eng.line_accessibility(3).label.is_empty(), "separator is silent");
        assert_eq!(eng.line_accessibility(4).label, "1 2");
        assert_eq!(eng.line_accessibility(5).label, "Alt");
        assert_eq!(eng.line_accessibility(5).role, AccessibilityRole::Image);
    }

    #[test]
    fn task_line_renders_checkbox_widget_and_code_lang_rides_content_lines() {
        let eng = EditorEngine::new("- [x] done\n```ruby\ncode\n```".to_string());
        let lr = eng.line_decor(0);
        assert!(lr
            .widgets
            .iter()
            .any(|w| matches!(w.kind, WidgetKind::Checkbox { checked: true })));
        assert!(matches!(
            eng.line_decor(1).widgets.first().map(|w| &w.kind),
            Some(WidgetKind::CodeLangLabel { label }) if label == "Ruby"
        ));
        assert_eq!(eng.line_decor(2).code_lang.as_deref(), Some("ruby"));
        assert_eq!(eng.line_decor(1).code_lang, None);
    }

    #[test]
    fn fenced_code_content_exposes_shared_syntax_tokens_in_utf16() {
        let eng = EditorEngine::new("```rust\nlet rocket = \"🚀\"; // launch\n```".to_string());
        let lr = eng.line_decor(1);
        assert_eq!(lr.code_lang.as_deref(), Some("rust"));
        assert!(lr.syntax_spans.iter().any(|span| {
            span.class == SyntaxClass::Keyword && span.start == 0 && span.end == 3
        }));
        assert!(lr.syntax_spans.iter().any(|span| {
            span.class == SyntaxClass::String && span.start == 13 && span.end == 17
        }));
        assert!(lr.syntax_spans.iter().any(|span| {
            span.class == SyntaxClass::Comment && span.start == 19 && span.end == 28
        }));
    }

    #[test]
    fn out_of_range_line_decor_is_empty() {
        let eng = EditorEngine::new("a".to_string());
        let lr = eng.line_decor(99);
        assert!(lr.spans.is_empty() && lr.line_styles.is_empty() && lr.widgets.is_empty());
    }

    // ── Motion / context ──

    #[test]
    fn apply_move_replays_wrapped_vertical_motion_at_fixture_width() {
        // 40-column default wrap: this line wraps, so Up from the end stays
        // in logical line 0 on an earlier visual row (headless.rs parity).
        let text = "I wrote a long sentence that should wrap across rows in a narrow editor pane today";
        let eng = EditorEngine::new(text.to_string());
        let end = utf16_len(text) as u64;
        eng.set_selection(end, end);
        eng.apply_move(MoveCommand::Up);
        let sel = eng.selection();
        assert!(sel.start < end && sel.start > 0, "moved up a visual row");
        assert_eq!(eng.cursor_context().line, 0, "stayed in the logical line");

        // Home is logical.
        eng.apply_move(MoveCommand::Home);
        assert_eq!(eng.selection(), Utf16Range { start: 0, end: 0 });
    }

    #[test]
    fn apply_move_down_skips_hr_widget_line() {
        let eng = EditorEngine::new("above\n\n---\n\nbelow".to_string());
        eng.set_selection(6, 6); // blank line 1
        eng.apply_move(MoveCommand::Down);
        assert_eq!(eng.cursor_context().line, 3, "Down skips the HR line");
    }

    #[test]
    fn cursor_context_reports_list_lines() {
        let eng = EditorEngine::new("- item\nplain".to_string());
        eng.set_selection(3, 3);
        assert!(eng.cursor_context().on_list_line);
        eng.set_selection(9, 9);
        let cc = eng.cursor_context();
        assert!(!cc.on_list_line);
        assert_eq!(cc.line, 1);
    }

    #[test]
    fn selection_reports_anchor_and_head_order() {
        let eng = EditorEngine::new("hello world".to_string());
        eng.set_selection(7, 2); // reversed selection
        assert_eq!(eng.selection(), Utf16Range { start: 7, end: 2 });
    }
}
