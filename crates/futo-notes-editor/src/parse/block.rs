//! Per-line block classifier with carry state.
//!
//! Each line classifies from `(line text, carry-in state)` alone; the carry
//! is the open-fence context. That makes damage repair incremental:
//! reclassify from the first damaged line and stop as soon as the running
//! carry equals the stored carry-in of the next untouched line
//! ([`BlockMap::update`]).
//!
//! Setext headings never produce an H2 (spec decision — a `===`/`---`
//! underline never gains heading styling). But CommonMark parity (divergence
//! D1) requires that a dashes-only `---` line DIRECTLY under a paragraph text
//! line is a setext underline, NOT a thematic break: CM6/Lezer parse it as
//! `SetextHeading`, and — with headings disabled — the transform leaves it as
//! raw paragraph text. So [`BlockMap::is_setext_underline`] suppresses the HR
//! widget for that shape; a `---` preceded by a blank line or block boundary
//! stays a thematic break. `*`/`_` breaks and `- - -` (internal spaces) are
//! never setext underlines and always stay HRs.
//!
//! Tables need one line of lookahead (a header row is only a header because
//! the NEXT line is a valid separator), which doesn't fit the carry model —
//! so table grouping is a REGION OVERLAY: per-line pipe/separator flags are
//! computed during classification (pure per line), and [`BlockMap::build`] /
//! [`BlockMap::update`] rebuild the region list from those flags (an O(lines)
//! pass over two booleans, no text access).

use crate::buffer::{Bias, Buffer, ChangeSet};
use crate::parse::table;
use std::ops::Range;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlockKind {
    Blank,
    Paragraph,
    /// `#`–`######` followed by a space or end-of-line; 7+ hashes, a missing
    /// space, or `\#` all fall through to `Paragraph`.
    AtxHeading { level: u8 },
    /// Any line of a fenced code block. `lang`/`hideable` are populated on
    /// the opening line only (Content/Close lines carry the fence identity
    /// from the opener via the carry state).
    FencedCode {
        fence_char: u8,
        fence_len: usize,
        /// The info word, only when the opener is `hideable` and the word is
        /// non-empty (mirrors the TS conceal regex capture).
        lang: Option<String>,
        /// Whether the opening fence line may be concealed: the TS gate
        /// `^\s*(`{3,}|~{3,})\s*([A-Za-z0-9_+-]*)\s*$` — nothing after the
        /// fence but an optional single charset-limited word.
        hideable: bool,
    },
    /// A `>`-prefixed line. `depth` is the max nesting level (`> >` → 2).
    /// Per-line (no lazy continuation — the fixtures require only explicit
    /// `>` markers), so each quote line classifies from its own text.
    Blockquote { depth: u8 },
    /// A list-item line: bullet (`- `/`* `/`+ `), ordered (`N. `), or task
    /// (`- [ ] `/`N. [ ] `). `indent` is the leading-whitespace byte count;
    /// the render derives the nesting level from it (`floor(indent / 2)`).
    ListItem { marker: ListMarker, indent: u16 },
    /// A thematic break (`---`, `***`, `___`, `- - -`, …) — renders as the
    /// HR block widget. Checked before lists so `- - -` is a break, not a
    /// bullet (CommonMark precedence).
    Hr,
}

/// The marker flavor of a [`BlockKind::ListItem`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMarker {
    /// `- `/`* `/`+ ` → bullet glyph widget.
    Bullet,
    /// `N. ` → number widget.
    Ordered(u32),
    /// `- [ ] ` → checkbox widget.
    Task { checked: bool },
    /// `N. [ ] ` → number widget + checkbox widget.
    OrderedTask { num: u32, checked: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FenceRole {
    Open,
    Content,
    Close,
}

/// Block state carried INTO a line. Line-number-free on purpose so carry
/// equality survives line insertions/deletions above.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Carry {
    open_fence: Option<FenceState>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct FenceState {
    ch: u8,
    len: usize,
}

/// Per-line table participation flags, computed purely from the line's own
/// text during classification (only for `Paragraph` lines — every other kind
/// carries the default). The region overlay pass reads only these.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct TableFlags {
    /// Contains an unescaped `|` (candidate header / body row).
    pipe: bool,
    /// A valid separator row (`|---|:---:|…`).
    separator: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineInfo {
    pub kind: BlockKind,
    pub fence_role: Option<FenceRole>,
    carry_in: Carry,
    table: TableFlags,
}

/// One recognized table: `header_line..=last_line` doc lines rendered as a
/// single `sf-table` widget (raw-reveal editing — in-place cells are M-E6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableRegion {
    pub header_line: usize,
    pub last_line: usize,
}

/// A fenced code block located around one of its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodeBlockRegion {
    pub open_line: usize,
    /// Closing fence line when closed, otherwise the last content line
    /// (unclosed fences run to end of document).
    pub last_line: usize,
    pub closed: bool,
    pub lang: Option<String>,
    pub hideable_open: bool,
}

pub struct BlockMap {
    lines: Vec<LineInfo>,
    /// End byte offset of the leading header tag block (0 = none). Recognized
    /// via `futo_notes_model::extract_header_tag_block`; concealment is
    /// deferred to M-E3.
    pub header_tag_end: usize,
    /// Recognized table regions, sorted by `header_line` (non-overlapping).
    tables: Vec<TableRegion>,
}

/// CommonMark thematic break: ≤3 leading spaces, then 3+ of one of `-*_`,
/// optionally interleaved with spaces/tabs, nothing else on the line.
pub fn thematic_break(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i > 3 {
        return false;
    }
    let Some(&ch) = b.get(i) else {
        return false;
    };
    if !matches!(ch, b'-' | b'*' | b'_') {
        return false;
    }
    let mut count = 0;
    for &c in &b[i..] {
        if c == ch {
            count += 1;
        } else if c != b' ' && c != b'\t' {
            return false;
        }
    }
    count >= 3
}

/// `^ {0,3}-+[ \t]*$` — the dashes-only shape a setext H2 underline shares
/// with a thematic break. `*`/`_` runs and dashes split by internal spaces
/// (`- - -`) return false (CommonMark: only a contiguous `-`/`=` run can
/// underline a setext heading; `=` is never a thematic break so isn't checked
/// here).
fn is_setext_dash_line(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i > 3 {
        return false;
    }
    let start = i;
    while i < b.len() && b[i] == b'-' {
        i += 1;
    }
    if i == start {
        return false;
    }
    b[i..].iter().all(|&c| c == b' ' || c == b'\t')
}

/// `# ` marker of an ATX heading: `(level, marker byte range)` where the
/// range covers the hashes plus the following space when present. Up to 3
/// leading spaces allowed (CommonMark); the range starts at the first `#`.
pub fn atx_heading(text: &str) -> Option<(u8, Range<usize>)> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i > 3 {
        return None;
    }
    let start = i;
    while i < b.len() && b[i] == b'#' {
        i += 1;
    }
    let level = i - start;
    if level == 0 || level > 6 {
        return None;
    }
    match b.get(i) {
        None => Some((level as u8, start..i)),
        Some(b' ') => Some((level as u8, start..i + 1)),
        _ => None,
    }
}

/// A blockquote line, located by [`parse_quote_line`]. Byte offsets are
/// line-local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuoteLine {
    pub depth: u8,
    /// One `(range, level)` per `>` marker (the `>` plus its optional trailing
    /// space), outermost first.
    pub markers: Vec<(Range<usize>, u8)>,
    /// Byte offset where the quote content begins (after the last marker).
    pub content_start: usize,
}

/// Parse a blockquote line: up to 3 leading spaces, then a run of `>` markers
/// (each optionally followed by one space). Mirrors the TS `processBlockQuote`
/// marker walk. `None` when the line is not a blockquote.
pub fn parse_quote_line(text: &str) -> Option<QuoteLine> {
    let b = text.as_bytes();
    let mut pos = 0;
    while pos < b.len() && b[pos] == b' ' {
        pos += 1;
    }
    if pos > 3 || pos >= b.len() || b[pos] != b'>' {
        return None;
    }
    let mut markers = Vec::new();
    let mut level = 0u8;
    while pos < b.len() && b[pos] == b'>' {
        level += 1;
        let start = pos;
        pos += 1;
        if pos < b.len() && b[pos] == b' ' {
            pos += 1;
        }
        markers.push((start..pos, level));
    }
    Some(QuoteLine {
        depth: level,
        markers,
        content_start: pos,
    })
}

/// A list-item line, located by [`parse_list_line`]. Byte offsets are
/// line-local.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListLine {
    pub marker: ListMarker,
    /// Leading-whitespace byte count (the marker char begins here).
    pub indent: usize,
    /// Nesting level, `floor(indent / 2)` (the TS heuristic).
    pub indent_level: usize,
    /// Byte offset of the marker char (== `indent`).
    pub marker_start: usize,
    /// Byte offset where the content begins (after the whole marker).
    pub content_start: usize,
    /// For ordered / ordered-task: byte offset after the `N. ` run (the split
    /// point between the number widget and any checkbox). `None` otherwise.
    pub number_end: Option<usize>,
}

/// Count `[ ]` / `[x] `-style checkbox at `text[after..]`: returns
/// `(checked, bytes_consumed_including_trailing_space)` or `None`.
fn checkbox_at(text: &str, after: usize) -> Option<(bool, usize)> {
    let b = text.as_bytes();
    if b.get(after) != Some(&b'[') {
        return None;
    }
    let mark = *b.get(after + 1)?;
    let checked = match mark {
        b' ' => false,
        b'x' | b'X' => true,
        _ => return None,
    };
    if b.get(after + 2) != Some(&b']') {
        return None;
    }
    let mut end = after + 3;
    // Require at least one trailing space (matches the TS `\]\s*` where a task
    // needs the marker separated from the content). Consume the run.
    if b.get(end) != Some(&b' ') {
        return None;
    }
    while end < b.len() && b[end] == b' ' {
        end += 1;
    }
    Some((checked, end))
}

/// Parse a list-item line. Order matches the TS `processListItem`: unordered
/// task, ordered task, bullet, ordered. `None` when the line is not a list.
pub fn parse_list_line(text: &str) -> Option<ListLine> {
    let b = text.as_bytes();
    let mut indent = 0;
    while indent < b.len() && b[indent] == b' ' {
        indent += 1;
    }
    let indent_level = indent / 2;
    let rest = &b[indent..];
    let first = *rest.first()?;

    // Bullet-based marker (`- `, `* `, `+ `), possibly a task.
    if matches!(first, b'-' | b'*' | b'+') {
        // Require a space after the bullet char.
        if rest.get(1) != Some(&b' ') {
            return None;
        }
        let mut after = indent + 1;
        while after < b.len() && b[after] == b' ' {
            after += 1;
        }
        if let Some((checked, end)) = checkbox_at(text, after) {
            return Some(ListLine {
                marker: ListMarker::Task { checked },
                indent,
                indent_level,
                marker_start: indent,
                content_start: end,
                number_end: None,
            });
        }
        return Some(ListLine {
            marker: ListMarker::Bullet,
            indent,
            indent_level,
            marker_start: indent,
            content_start: after,
            number_end: None,
        });
    }

    // Ordered marker (`N. `), possibly a task.
    if first.is_ascii_digit() {
        let mut j = indent;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if b.get(j) != Some(&b'.') {
            return None;
        }
        j += 1;
        if b.get(j) != Some(&b' ') {
            return None;
        }
        let mut number_end = j;
        while number_end < b.len() && b[number_end] == b' ' {
            number_end += 1;
        }
        let num: u32 = text[indent..j - 1].parse().ok()?;
        if let Some((checked, end)) = checkbox_at(text, number_end) {
            return Some(ListLine {
                marker: ListMarker::OrderedTask { num, checked },
                indent,
                indent_level,
                marker_start: indent,
                content_start: end,
                number_end: Some(number_end),
            });
        }
        return Some(ListLine {
            marker: ListMarker::Ordered(num),
            indent,
            indent_level,
            marker_start: indent,
            content_start: number_end,
            number_end: Some(number_end),
        });
    }

    None
}

/// Opening fence: `(fence_char, fence_len, lang, hideable)`. CommonMark
/// rules: ≤3 spaces indent, 3+ backticks or tildes; a backtick fence's info
/// string may not contain a backtick.
fn fence_open(text: &str) -> Option<(u8, usize, Option<String>, bool)> {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i > 3 {
        return None;
    }
    let ch = *b.get(i)?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let start = i;
    while i < b.len() && b[i] == ch {
        i += 1;
    }
    let len = i - start;
    if len < 3 {
        return None;
    }
    let info = text[i..].trim();
    if ch == b'`' && info.contains('`') {
        return None;
    }
    let hideable = info
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '-'));
    let lang = (hideable && !info.is_empty()).then(|| info.to_string());
    Some((ch, len, lang, hideable))
}

/// Closing fence for `open`: same char, at least as long, nothing but
/// whitespace after, ≤3 spaces indent.
fn is_fence_close(text: &str, open: &FenceState) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() && b[i] == b' ' {
        i += 1;
    }
    if i > 3 {
        return false;
    }
    let start = i;
    while i < b.len() && b[i] == open.ch {
        i += 1;
    }
    if i - start < open.len {
        return false;
    }
    text[i..].trim().is_empty()
}

fn classify(text: &str, carry: &Carry) -> (BlockKind, Option<FenceRole>, Carry) {
    if let Some(open) = &carry.open_fence {
        let kind = BlockKind::FencedCode {
            fence_char: open.ch,
            fence_len: open.len,
            lang: None,
            hideable: false,
        };
        if is_fence_close(text, open) {
            return (kind, Some(FenceRole::Close), Carry::default());
        }
        return (kind, Some(FenceRole::Content), carry.clone());
    }
    if text.trim().is_empty() {
        return (BlockKind::Blank, None, Carry::default());
    }
    if let Some((ch, len, lang, hideable)) = fence_open(text) {
        return (
            BlockKind::FencedCode {
                fence_char: ch,
                fence_len: len,
                lang,
                hideable,
            },
            Some(FenceRole::Open),
            Carry {
                open_fence: Some(FenceState { ch, len }),
            },
        );
    }
    if let Some((level, _)) = atx_heading(text) {
        return (BlockKind::AtxHeading { level }, None, Carry::default());
    }
    // Thematic break beats list ("- - -") and paragraph (CommonMark).
    if thematic_break(text) {
        return (BlockKind::Hr, None, Carry::default());
    }
    if let Some(q) = parse_quote_line(text) {
        return (BlockKind::Blockquote { depth: q.depth }, None, Carry::default());
    }
    if let Some(l) = parse_list_line(text) {
        return (
            BlockKind::ListItem {
                marker: l.marker,
                indent: l.indent.min(u16::MAX as usize) as u16,
            },
            None,
            Carry::default(),
        );
    }
    (BlockKind::Paragraph, None, Carry::default())
}

/// Table flags for a freshly classified line (only paragraphs participate).
fn table_flags(kind: &BlockKind, text: &str) -> TableFlags {
    if *kind != BlockKind::Paragraph {
        return TableFlags::default();
    }
    TableFlags {
        pipe: table::has_unescaped_pipe(text),
        separator: table::is_separator_row(text),
    }
}

/// Region overlay: a pipe-bearing paragraph line followed by a separator row
/// starts a table; contiguous pipe-bearing paragraph lines below are body
/// rows. Pure over the per-line flags.
fn compute_tables(lines: &[LineInfo]) -> Vec<TableRegion> {
    let mut out = Vec::new();
    let mut i = 0;
    while i + 1 < lines.len() {
        if lines[i].table.pipe && lines[i + 1].table.separator {
            let mut last = i + 1;
            while last + 1 < lines.len() && lines[last + 1].table.pipe {
                last += 1;
            }
            out.push(TableRegion {
                header_line: i,
                last_line: last,
            });
            i = last + 1;
        } else {
            i += 1;
        }
    }
    out
}

impl BlockMap {
    pub fn build(buffer: &Buffer) -> BlockMap {
        let mut lines = Vec::with_capacity(buffer.len_lines());
        let mut carry = Carry::default();
        for l in 0..buffer.len_lines() {
            let text = buffer.line_text(l);
            let (kind, fence_role, carry_out) = classify(&text, &carry);
            let table = table_flags(&kind, &text);
            lines.push(LineInfo {
                kind,
                fence_role,
                carry_in: carry,
                table,
            });
            carry = carry_out;
        }
        let header_tag_end =
            futo_notes_model::extract_header_tag_block(&buffer.text()).end_offset;
        let tables = compute_tables(&lines);
        BlockMap {
            lines,
            header_tag_end,
            tables,
        }
    }

    /// Whether `line` is a SETEXT heading underline rather than a thematic
    /// break: a dashes-only `---` line directly under a paragraph text line.
    /// CommonMark/Lezer parse this as `SetextHeading`; with headings disabled
    /// the render leaves both lines as raw paragraph text (divergence D1). A
    /// `---` preceded by a blank line / heading / list / block boundary — or
    /// a paragraph row that belongs to a table region — stays an HR, as do
    /// `*`/`_` breaks and `- - -`. Reads only the stable per-line
    /// classification + the line's own text, so it's correct incrementally.
    pub fn is_setext_underline(&self, buffer: &Buffer, line: usize) -> bool {
        if line == 0 || self.lines.get(line).map(|l| &l.kind) != Some(&BlockKind::Hr) {
            return false;
        }
        if self.lines[line - 1].kind != BlockKind::Paragraph
            || self.table_region_at(line - 1).is_some()
        {
            return false;
        }
        is_setext_dash_line(&buffer.line_text(line))
    }

    /// The table region containing `line`, if any.
    pub fn table_region_at(&self, line: usize) -> Option<TableRegion> {
        let ix = self
            .tables
            .partition_point(|r| r.last_line < line);
        self.tables
            .get(ix)
            .filter(|r| r.header_line <= line && line <= r.last_line)
            .copied()
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    pub fn line(&self, ix: usize) -> &LineInfo {
        &self.lines[ix]
    }

    /// Repair after an edit that replaced old lines `old_lines` with the
    /// buffer's current lines `new_lines` (same start). Reclassifies the
    /// damaged region, then continues down the tail only until the running
    /// carry state converges with the stored carry-in — O(damage) in the
    /// common case. Falls back to a full rebuild on inconsistent inputs.
    ///
    /// Returns the NEW-doc line span whose stored per-line state changed
    /// (reclassified lines ∪ the table-rescan window ∪ the header-tag prefix
    /// when it moved) — the structural damage a render layer must restyle.
    /// This is deliberately conservative (over-reporting is fine); note that
    /// per-line DECOR can additionally depend on adjacent-line state the map
    /// does not store (setext underlines look one line up; code-block
    /// First/Middle/Last positions depend on region extent), so damage-based
    /// consumers should widen by enclosing region + one line below.
    pub fn update(
        &mut self,
        buffer: &Buffer,
        old_lines: Range<usize>,
        new_lines: Range<usize>,
    ) -> Range<usize> {
        let total_new = buffer.len_lines();
        let old_len = self.lines.len();
        let consistent = old_lines.start == new_lines.start
            && old_lines.start < old_len
            && old_lines.end <= old_len
            && old_lines.end >= old_lines.start
            && new_lines.end <= total_new
            && new_lines.end >= new_lines.start
            && old_len - old_lines.end == total_new - new_lines.end;
        if !consistent {
            *self = BlockMap::build(buffer);
            return 0..total_new;
        }

        // Reclassify the damaged span, then ripple down until the running carry
        // reconverges with a stored line's carry-in. Collect ONLY the changed
        // lines into `repl`; the prefix and the tail are left untouched (they
        // are spliced around, never cloned).
        let mut repl: Vec<LineInfo> = Vec::new();
        let mut carry = self.lines[old_lines.start].carry_in.clone();
        for l in new_lines.clone() {
            let text = buffer.line_text(l);
            let (kind, fence_role, out) = classify(&text, &carry);
            let table = table_flags(&kind, &text);
            repl.push(LineInfo {
                kind,
                fence_role,
                carry_in: carry,
                table,
            });
            carry = out;
        }
        let mut old_ix = old_lines.end;
        let mut new_ix = new_lines.end;
        while old_ix < old_len {
            if carry == self.lines[old_ix].carry_in {
                break;
            }
            let text = buffer.line_text(new_ix);
            let (kind, fence_role, out) = classify(&text, &carry);
            let table = table_flags(&kind, &text);
            repl.push(LineInfo {
                kind,
                fence_role,
                carry_in: carry,
                table,
            });
            carry = out;
            old_ix += 1;
            new_ix += 1;
        }
        // Reclassified new-doc line span: `[new_lines.start, changed_hi)`. Only
        // these lines can carry NEW table flags; the prefix and the tail are
        // byte-identical LineInfos (the tail merely shifted by `delta` lines),
        // so table regions outside this span are structurally unchanged and
        // only their absolute indices move.
        let changed_hi = new_ix;
        let delta = total_new as isize - old_len as isize;

        // In-place splice: the untouched prefix and tail are never cloned; the
        // tail is memmoved once (no per-line String allocations). This is what
        // keeps a keystroke O(damage) in allocations rather than O(doc) — the
        // whole-`Vec` clone was the real O(doc) residual, not the block scan.
        self.lines.splice(old_lines.start..old_ix, repl);

        let old_tables = std::mem::take(&mut self.tables);
        let (tables, window) = self.rescan_tables(&old_tables, new_lines.start, changed_hi, delta);
        self.tables = tables;

        let mut damage_start = new_lines.start.min(window.start);
        let mut damage_end = changed_hi.max(window.end);

        // The header tag block is a prefix construct: an edit strictly below
        // the line after it cannot change it.
        let guard_line = buffer.byte_to_line(self.header_tag_end.min(buffer.len_bytes()));
        if new_lines.start <= guard_line + 1 {
            let old_end = self.header_tag_end;
            self.header_tag_end =
                futo_notes_model::extract_header_tag_block(&buffer.text()).end_offset;
            if self.header_tag_end != old_end {
                // The whole (old ∪ new) prefix block re-renders.
                let hi = buffer
                    .byte_to_line(self.header_tag_end.max(old_end).min(buffer.len_bytes()));
                damage_start = 0;
                damage_end = damage_end.max(hi + 1);
            }
        }
        damage_start..damage_end.min(total_new)
    }

    /// Incrementally repair the table-region overlay after `self.lines` was
    /// reclassified over the new-doc span `[changed_lo, changed_hi)`, given
    /// the pre-edit regions `old_tables` and the line-count `delta`.
    ///
    /// Table grouping needs one line of lookahead (a header row is a header
    /// only because the NEXT line is a separator), so it can't ride the carry.
    /// But regions are still a pure function of the per-line pipe/separator
    /// flags, and those flags changed ONLY inside `[changed_lo, changed_hi)`
    /// (the prefix and the shifted tail are verbatim). Every line of a table
    /// (header, separator, body) carries `pipe` (separators contain unescaped
    /// pipes), so a `!pipe && !separator` line is a hard region boundary. We
    /// widen `[changed_lo, changed_hi)` outward to the nearest such boundaries
    /// (`[lo, hi)`) — no region can straddle those — then: keep pre-edit
    /// regions that end before `lo` verbatim, freshly scan the bounded
    /// `[lo, hi)` window, and shift pre-edit regions that start at/after the
    /// window's old position by `delta`. O(window + regions), never O(doc).
    ///
    /// Also returns the widened `[lo, hi)` window: the line span whose table
    /// membership may have changed (feeds [`BlockMap::update`]'s damage).
    fn rescan_tables(
        &self,
        old_tables: &[TableRegion],
        changed_lo: usize,
        changed_hi: usize,
        delta: isize,
    ) -> (Vec<TableRegion>, Range<usize>) {
        let lines = &self.lines;
        let member = |i: usize| lines[i].table.pipe || lines[i].table.separator;

        // Widen to clean boundaries: `lines[lo-1]` and `lines[hi]` are not
        // table-participating, so no region crosses `lo` or `hi`.
        let mut lo = changed_lo.min(lines.len());
        while lo > 0 && member(lo - 1) {
            lo -= 1;
        }
        let mut hi = changed_hi.min(lines.len());
        while hi < lines.len() && member(hi) {
            hi += 1;
        }

        let mut out = Vec::new();
        // Head: pre-edit regions fully above the window (in the untouched
        // prefix, so their indices are unchanged). Sorted by header_line with
        // strictly increasing last_line, so this prefix is contiguous.
        let head_end = old_tables.partition_point(|r| r.last_line < lo);
        out.extend_from_slice(&old_tables[..head_end]);

        // Window: rescan `[lo, hi)` from scratch (bounded by the region span).
        let mut i = lo;
        while i + 1 < hi {
            if lines[i].table.pipe && lines[i + 1].table.separator {
                let mut last = i + 1;
                while last + 1 < hi && lines[last + 1].table.pipe {
                    last += 1;
                }
                out.push(TableRegion {
                    header_line: i,
                    last_line: last,
                });
                i = last + 1;
            } else {
                i += 1;
            }
        }

        // Tail: pre-edit regions fully below the window, shifted by `delta`.
        // `hi` is a clean boundary in new coords; its pre-edit line is
        // `hi - delta`, an equally-clean boundary (the tail is verbatim), so
        // no old region straddles it.
        let old_hi = (hi as isize - delta) as usize;
        let tail_start = old_tables.partition_point(|r| r.header_line < old_hi);
        for r in &old_tables[tail_start..] {
            out.push(TableRegion {
                header_line: (r.header_line as isize + delta) as usize,
                last_line: (r.last_line as isize + delta) as usize,
            });
        }
        (out, lo..hi)
    }

    /// The pre-edit line span `changes` will damage, read from the buffer
    /// state that this map currently classifies (i.e. BEFORE `buffer.apply`).
    /// `None` for an empty change set (nothing to repair). Capture this, apply
    /// the change to the buffer, then pass the span to [`BlockMap::update_after`].
    ///
    /// This is the single definition of the edit→damage mapping — the editor
    /// wiring and the equivalence fuzz test both go through this pair so the
    /// line math can never drift between the shipped path and its oracle.
    pub fn pre_edit_span(buffer: &Buffer, changes: &ChangeSet) -> Option<Range<usize>> {
        let first = changes.edits().first()?;
        let last = changes.edits().last()?;
        Some(buffer.byte_to_line(first.range.start)..buffer.byte_to_line(last.range.end) + 1)
    }

    /// Incrementally repair the map after `changes` were applied to `buffer`,
    /// given the pre-edit span from [`BlockMap::pre_edit_span`] (captured on
    /// the pre-edit buffer). Derives the post-edit span from the change set —
    /// the bounding end maps forward through the edit — and reclassifies from
    /// the damaged prefix down to carry convergence. O(damage) in the common
    /// case; falls back to a full rebuild only on inconsistent inputs (via
    /// [`BlockMap::update`]). Returns [`BlockMap::update`]'s structural
    /// damage span (new-doc lines).
    pub fn update_after(
        &mut self,
        buffer: &Buffer,
        changes: &ChangeSet,
        pre: Range<usize>,
    ) -> Range<usize> {
        let Some(last) = changes.edits().last() else {
            return pre.start..pre.start;
        };
        let new_end = buffer.byte_to_line(changes.map_offset(last.range.end, Bias::After));
        self.update(buffer, pre.clone(), pre.start..new_end + 1)
    }

    /// The fenced code block containing `line`, if any.
    pub fn code_block_at(&self, line: usize) -> Option<CodeBlockRegion> {
        self.lines.get(line)?.fence_role?;
        let mut open = line;
        while self.lines[open].fence_role != Some(FenceRole::Open) {
            open -= 1;
        }
        let (lang, hideable_open) = match &self.lines[open].kind {
            BlockKind::FencedCode { lang, hideable, .. } => (lang.clone(), *hideable),
            _ => (None, false),
        };
        let mut last = open;
        let mut closed = false;
        for l in open + 1..self.lines.len() {
            match self.lines[l].fence_role {
                Some(FenceRole::Content) => last = l,
                Some(FenceRole::Close) => {
                    last = l;
                    closed = true;
                    break;
                }
                _ => break,
            }
        }
        Some(CodeBlockRegion {
            open_line: open,
            last_line: last,
            closed,
            lang,
            hideable_open,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<BlockKind> {
        let buf = Buffer::new(text);
        let map = BlockMap::build(&buf);
        (0..map.len()).map(|l| map.line(l).kind.clone()).collect()
    }

    #[test]
    fn heading_levels_and_rejects() {
        assert_eq!(kinds("# a")[0], BlockKind::AtxHeading { level: 1 });
        assert_eq!(kinds("###### a")[0], BlockKind::AtxHeading { level: 6 });
        assert_eq!(kinds("######")[0], BlockKind::AtxHeading { level: 6 }); // empty H6 is valid
        assert_eq!(kinds("####### a")[0], BlockKind::Paragraph); // 7 hashes
        assert_eq!(kinds("#NoSpace")[0], BlockKind::Paragraph); // no space
        assert_eq!(kinds("\\# a")[0], BlockKind::Paragraph); // escaped
        assert_eq!(kinds("   # a")[0], BlockKind::AtxHeading { level: 1 }); // ≤3 indent
        assert_eq!(kinds("    # a")[0], BlockKind::Paragraph); // 4-space indent
        assert_eq!(kinds("text # a")[0], BlockKind::Paragraph);
    }

    #[test]
    fn setext_underlines_never_form_headings() {
        // Raw classification is unchanged: `===` is inert, `---` is Hr, and no
        // AtxHeading is ever produced from an underline.
        let k = kinds("Title\n===\nBody\n---");
        assert_eq!(k[0], BlockKind::Paragraph);
        assert_eq!(k[1], BlockKind::Paragraph); // `===` never classifies specially
        assert_eq!(k[3], BlockKind::Hr);
        assert!(k.iter().all(|kind| !matches!(kind, BlockKind::AtxHeading { .. })));
    }

    #[test]
    fn dashes_under_paragraph_are_setext_underlines_not_hrs() {
        // Divergence D1: `---` directly under paragraph text is a setext
        // underline (rendered raw), NOT a thematic break. The raw `kind`
        // stays `Hr`; `is_setext_underline` is the render-time suppression.
        let buf = Buffer::new("Body\n---");
        let map = BlockMap::build(&buf);
        assert_eq!(map.line(1).kind, BlockKind::Hr);
        assert!(map.is_setext_underline(&buf, 1));

        // Blank-separated `---` stays an HR.
        let buf = Buffer::new("Body\n\n---");
        assert!(!BlockMap::build(&buf).is_setext_underline(&buf, 2));

        // A leading `---` (line 0) is an HR.
        let buf = Buffer::new("---\nBody");
        assert!(!BlockMap::build(&buf).is_setext_underline(&buf, 0));

        // `*`/`_` breaks and `- - -` (internal spaces) are never setext.
        for hr in ["***", "___", "- - -"] {
            let buf = Buffer::new(&format!("Body\n{hr}"));
            let map = BlockMap::build(&buf);
            assert_eq!(map.line(1).kind, BlockKind::Hr, "{hr} should classify as Hr");
            assert!(!map.is_setext_underline(&buf, 1), "{hr} is not a setext underline");
        }

        // `---` under a heading / list item is an HR, not setext.
        let buf = Buffer::new("# Heading\n---");
        assert!(!BlockMap::build(&buf).is_setext_underline(&buf, 1));
        let buf = Buffer::new("- item\n---");
        assert!(!BlockMap::build(&buf).is_setext_underline(&buf, 1));

        // A `---` under a table BODY row (a paragraph, but part of a table
        // region) stays an HR.
        let buf = Buffer::new("| a |\n|---|\n| r |\n---");
        let map = BlockMap::build(&buf);
        assert!(map.table_region_at(2).is_some());
        assert!(!map.is_setext_underline(&buf, 3));
    }

    #[test]
    fn thematic_breaks() {
        assert_eq!(kinds("---")[0], BlockKind::Hr);
        assert_eq!(kinds("***")[0], BlockKind::Hr);
        assert_eq!(kinds("___")[0], BlockKind::Hr);
        assert_eq!(kinds("- - -")[0], BlockKind::Hr); // beats the bullet
        assert_eq!(kinds("   ---")[0], BlockKind::Hr); // ≤3 indent
        assert_eq!(kinds("-----")[0], BlockKind::Hr);
        assert_eq!(kinds("--")[0], BlockKind::Paragraph); // too short
        assert_eq!(kinds("    ---")[0], BlockKind::Paragraph); // 4-space indent
        assert_eq!(kinds("--- x")[0], BlockKind::Paragraph); // trailing text
        assert_eq!(kinds("-*-")[0], BlockKind::Paragraph); // mixed chars
        // Inside a fence it's code.
        assert!(matches!(kinds("```\n---")[1], BlockKind::FencedCode { .. }));
    }

    #[test]
    fn fence_open_close_matching() {
        let buf = Buffer::new("```rust\ncode\n```\nafter");
        let map = BlockMap::build(&buf);
        assert_eq!(map.line(0).fence_role, Some(FenceRole::Open));
        assert_eq!(map.line(1).fence_role, Some(FenceRole::Content));
        assert_eq!(map.line(2).fence_role, Some(FenceRole::Close));
        assert_eq!(map.line(3).fence_role, None);
        let region = map.code_block_at(1).unwrap();
        assert_eq!((region.open_line, region.last_line, region.closed), (0, 2, true));
        assert_eq!(region.lang.as_deref(), Some("rust"));
    }

    #[test]
    fn longer_fence_swallows_shorter_inner_fences() {
        let buf = Buffer::new("````\n```\ninner\n```\n````");
        let map = BlockMap::build(&buf);
        assert_eq!(map.line(1).fence_role, Some(FenceRole::Content));
        assert_eq!(map.line(3).fence_role, Some(FenceRole::Content));
        assert_eq!(map.line(4).fence_role, Some(FenceRole::Close));
    }

    #[test]
    fn tilde_fence_and_mismatched_close() {
        let buf = Buffer::new("~~~python\nx\n```\n~~~");
        let map = BlockMap::build(&buf);
        assert_eq!(map.line(2).fence_role, Some(FenceRole::Content)); // ``` can't close ~~~
        assert_eq!(map.line(3).fence_role, Some(FenceRole::Close));
        assert_eq!(map.code_block_at(0).unwrap().lang.as_deref(), Some("python"));
    }

    #[test]
    fn unclosed_fence_runs_to_eof() {
        let buf = Buffer::new("```\na\nb");
        let map = BlockMap::build(&buf);
        let region = map.code_block_at(2).unwrap();
        assert_eq!((region.open_line, region.last_line, region.closed), (0, 2, false));
    }

    #[test]
    fn backtick_info_string_may_not_contain_backticks() {
        assert_eq!(kinds("``` a`b")[0], BlockKind::Paragraph);
        // Tilde info strings may.
        assert!(matches!(
            kinds("~~~ a`b")[0],
            BlockKind::FencedCode { hideable: false, .. }
        ));
    }

    #[test]
    fn multiword_info_is_a_fence_but_not_hideable() {
        match &kinds("```js extra")[0] {
            BlockKind::FencedCode { lang, hideable, .. } => {
                assert_eq!(lang.as_deref(), None);
                assert!(!hideable);
            }
            other => panic!("expected fence, got {other:?}"),
        }
    }

    #[test]
    fn blockquote_depth_and_markers() {
        assert_eq!(kinds("> a")[0], BlockKind::Blockquote { depth: 1 });
        assert_eq!(kinds("> > a")[0], BlockKind::Blockquote { depth: 2 });
        assert_eq!(kinds("> > > a")[0], BlockKind::Blockquote { depth: 3 });
        let q = parse_quote_line("> > inner").unwrap();
        assert_eq!(q.depth, 2);
        assert_eq!(q.markers, vec![(0..2, 1), (2..4, 2)]);
        assert_eq!(q.content_start, 4);
        // Not a quote (no `>`), fence beats quote via carry.
        assert!(parse_quote_line("just text").is_none());
    }

    #[test]
    fn list_markers_bullet_ordered_task() {
        assert_eq!(
            kinds("- item")[0],
            BlockKind::ListItem { marker: ListMarker::Bullet, indent: 0 }
        );
        assert_eq!(
            kinds("  - nested")[0],
            BlockKind::ListItem { marker: ListMarker::Bullet, indent: 2 }
        );
        assert_eq!(
            kinds("1. item")[0],
            BlockKind::ListItem { marker: ListMarker::Ordered(1), indent: 0 }
        );
        assert_eq!(
            kinds("- [ ] todo")[0],
            BlockKind::ListItem { marker: ListMarker::Task { checked: false }, indent: 0 }
        );
        assert_eq!(
            kinds("- [x] done")[0],
            BlockKind::ListItem { marker: ListMarker::Task { checked: true }, indent: 0 }
        );
        assert_eq!(
            kinds("2. [X] done")[0],
            BlockKind::ListItem { marker: ListMarker::OrderedTask { num: 2, checked: true }, indent: 0 }
        );
        // Not lists.
        assert_eq!(kinds("---")[0], BlockKind::Hr); // HR, not a bullet
        assert_eq!(kinds("-notaspace")[0], BlockKind::Paragraph);
        assert_eq!(kinds("1.notaspace")[0], BlockKind::Paragraph);
    }

    #[test]
    fn table_regions_recognized() {
        let buf = Buffer::new("| A | B |\n|---|---|\n| 1 | 2 |\n\nafter");
        let map = BlockMap::build(&buf);
        let region = map.table_region_at(0).unwrap();
        assert_eq!((region.header_line, region.last_line), (0, 2));
        assert_eq!(map.table_region_at(1), Some(region));
        assert_eq!(map.table_region_at(2), Some(region));
        assert_eq!(map.table_region_at(3), None);
        assert_eq!(map.table_region_at(4), None);
    }

    #[test]
    fn table_without_separator_is_not_a_region() {
        let buf = Buffer::new("| A | B |\n| 1 | 2 |");
        let map = BlockMap::build(&buf);
        assert_eq!(map.table_region_at(0), None);
        assert_eq!(map.table_region_at(1), None);
    }

    #[test]
    fn table_body_stops_at_non_pipe_line() {
        let buf = Buffer::new("| A |\n|---|\n| 1 |\nplain text\n| x |");
        let map = BlockMap::build(&buf);
        let region = map.table_region_at(0).unwrap();
        assert_eq!(region.last_line, 2);
        assert_eq!(map.table_region_at(3), None);
        assert_eq!(map.table_region_at(4), None); // no separator below it
    }

    #[test]
    fn table_not_recognized_inside_fence_or_lists() {
        let buf = Buffer::new("```\n| A |\n|---|\n```");
        let map = BlockMap::build(&buf);
        assert_eq!(map.table_region_at(1), None);
        // A list line with a pipe is not a table header.
        let buf = Buffer::new("- a | b\n|---|");
        let map = BlockMap::build(&buf);
        assert_eq!(map.table_region_at(0), None);
    }

    #[test]
    fn escaped_pipe_only_line_is_not_a_table_row() {
        // Header candidacy requires an UNESCAPED pipe.
        let buf = Buffer::new("a \\| b\n|---|");
        let map = BlockMap::build(&buf);
        assert_eq!(map.table_region_at(0), None);
    }

    #[test]
    fn list_line_offsets() {
        let l = parse_list_line("1. [x] First").unwrap();
        assert_eq!(l.marker, ListMarker::OrderedTask { num: 1, checked: true });
        assert_eq!(l.number_end, Some(3)); // after "1. "
        assert_eq!(l.content_start, 7); // after "1. [x] "
        let b = parse_list_line("- hi").unwrap();
        assert_eq!((b.marker_start, b.content_start), (0, 2));
    }

    #[test]
    fn list_and_quote_inside_fence_are_code() {
        let buf = Buffer::new("```\n- not a list\n> not a quote\n```");
        let map = BlockMap::build(&buf);
        assert!(matches!(map.line(1).kind, BlockKind::FencedCode { .. }));
        assert!(matches!(map.line(2).kind, BlockKind::FencedCode { .. }));
    }

    #[test]
    fn header_tag_block_is_recognized() {
        let buf = Buffer::new("#work #todo\n\n# Heading");
        let map = BlockMap::build(&buf);
        assert!(map.header_tag_end > 0);
        let buf2 = Buffer::new("# Heading\nbody");
        assert_eq!(BlockMap::build(&buf2).header_tag_end, 0);
    }

    // ── Incrementality ──

    fn assert_matches_full_build(map: &BlockMap, buffer: &Buffer) {
        let full = BlockMap::build(buffer);
        assert_eq!(map.lines, full.lines);
        assert_eq!(map.header_tag_end, full.header_tag_end);
        assert_eq!(map.tables, full.tables);
    }

    #[test]
    fn update_tracks_table_regions() {
        // Deleting the separator dissolves the table; restoring re-forms it.
        let mut buf = Buffer::new("| A |\n|---|\n| 1 |");
        let mut map = BlockMap::build(&buf);
        assert!(map.table_region_at(0).is_some());
        let start = buf.line_start_byte(1);
        let end = buf.line_end_byte(1);
        let old = buf.slice(start..end);
        let cs = crate::buffer::ChangeSet::single(start..end, old, "x");
        buf.apply(&cs);
        map.update(&buf, 1..2, 1..2);
        assert_matches_full_build(&map, &buf);
        assert!(map.table_region_at(0).is_none());
    }

    #[test]
    fn update_shifts_table_region_below_a_line_inserting_edit() {
        // A table below the edit is structurally unchanged but its absolute
        // line indices must move by the inserted line count (scoped rescan's
        // tail-shift path — the region is NOT rescanned, only re-indexed).
        let mut buf = Buffer::new("top\n\n| A |\n|---|\n| 1 |\n");
        let mut map = BlockMap::build(&buf);
        assert_eq!(
            map.table_region_at(2),
            Some(TableRegion { header_line: 2, last_line: 4 })
        );
        // Insert two whole lines at the very top.
        let cs = crate::buffer::ChangeSet::single(0..0, "", "x\ny\n");
        let pre = BlockMap::pre_edit_span(&buf, &cs).unwrap();
        buf.apply(&cs);
        map.update_after(&buf, &cs, pre);
        assert_matches_full_build(&map, &buf);
        assert_eq!(
            map.table_region_at(4),
            Some(TableRegion { header_line: 4, last_line: 6 })
        );
    }

    #[test]
    fn update_keeps_table_above_an_edit_and_rescans_only_the_local_one() {
        // Two tables; edit dissolves the SECOND (delete its separator). The
        // first table (head, above the window) must survive untouched.
        let mut buf =
            Buffer::new("| A |\n|---|\n| 1 |\n\nmid\n\n| C |\n|---|\n| 3 |\n");
        let mut map = BlockMap::build(&buf);
        assert!(map.table_region_at(0).is_some());
        assert!(map.table_region_at(6).is_some());
        // Break the second separator (line 7: "|---|" → "xxx").
        let start = buf.line_start_byte(7);
        let end = buf.line_end_byte(7);
        let old = buf.slice(start..end);
        let cs = crate::buffer::ChangeSet::single(start..end, old, "xxx");
        let pre = BlockMap::pre_edit_span(&buf, &cs).unwrap();
        buf.apply(&cs);
        map.update_after(&buf, &cs, pre);
        assert_matches_full_build(&map, &buf);
        assert!(map.table_region_at(0).is_some(), "first table survives");
        assert!(map.table_region_at(6).is_none(), "second table dissolved");
    }

    #[test]
    fn update_converges_immediately_for_paragraph_edit() {
        let mut buf = Buffer::new("aaa\nbbb\nccc\nddd");
        let mut map = BlockMap::build(&buf);
        let cs = crate::buffer::ChangeSet::single(4..7, "bbb", "BXB");
        buf.apply(&cs);
        map.update(&buf, 1..2, 1..2);
        assert_matches_full_build(&map, &buf);
    }

    #[test]
    fn update_reclassifies_below_a_new_fence_opener() {
        let mut buf = Buffer::new("para\ncode\nmore\nlast");
        let mut map = BlockMap::build(&buf);
        // Turn line 0 into an opening fence: everything below becomes content.
        let cs = crate::buffer::ChangeSet::single(0..4, "para", "```");
        buf.apply(&cs);
        map.update(&buf, 0..1, 0..1);
        assert_matches_full_build(&map, &buf);
        assert_eq!(map.line(3).fence_role, Some(FenceRole::Content));
    }

    #[test]
    fn update_handles_line_insertions_and_deletions() {
        let mut buf = Buffer::new("a\n```\nb\n```\nc");
        let mut map = BlockMap::build(&buf);
        // Insert two lines inside the fence.
        let at = buf.line_start_byte(2);
        let cs = crate::buffer::ChangeSet::single(at..at, "", "x\ny\n");
        buf.apply(&cs);
        map.update(&buf, 2..3, 2..5);
        assert_matches_full_build(&map, &buf);

        // Delete the closing fence line (joins with next): block reopens to EOF.
        let start = buf.line_start_byte(5);
        let end = buf.line_start_byte(6);
        let old = buf.slice(start..end);
        let cs = crate::buffer::ChangeSet::single(start..end, old, "");
        buf.apply(&cs);
        map.update(&buf, 5..7, 5..6);
        assert_matches_full_build(&map, &buf);
    }

    #[test]
    fn update_falls_back_to_rebuild_on_inconsistent_damage() {
        let mut buf = Buffer::new("a\nb");
        let mut map = BlockMap::build(&buf);
        let cs = crate::buffer::ChangeSet::single(0..1, "a", "# a");
        buf.apply(&cs);
        map.update(&buf, 0..9, 0..9); // bogus ranges
        assert_matches_full_build(&map, &buf);
    }

    /// Load-bearing equivalence oracle: a batch of random edits applied
    /// through the shipped incremental path (`pre_edit_span` + `update_after`
    /// — the exact mapping `MarkdownEditor::apply_to_buffer` uses) must, after
    /// EVERY edit, produce a block map byte-identical to a from-scratch
    /// `BlockMap::build` of the same buffer. Convergence bugs corrupt
    /// rendering silently, so this asserts on lines, table regions, and the
    /// header-tag prefix together. Deterministic (seeded xorshift), so a
    /// failure reproduces exactly.
    #[test]
    fn update_equals_full_build_under_random_edits() {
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

        // Structurally loaded, all-ASCII alphabet: newlines (weighted) plus the
        // chars that flip block kinds — fences, table pipes/separators,
        // headings, lists, tasks, quotes, HRs — so edits ripple across carry
        // boundaries. All-ASCII keeps every byte offset a char boundary.
        const ALPHABET: &[u8] = b"\n\n #`~|-*_>0.[]x abcXY";

        let seeds = [
            "#work #todo\n\n# Heading\n\npara one\npara two\n",
            "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |\n\ntail\n",
            "```rust\nlet x = 1;\nlet y = 2;\n```\nafter fence\n",
            "- a\n- b\n  - c\n1. one\n2. two\n> quote\n> > nested\n\n---\nBody\n---\n",
            "plain paragraph text\nanother line\nyet another line here\n",
            // Two tables sandwiching prose — stresses the scoped table rescan's
            // head / window / tail partitioning as edits shift regions around.
            "| A | B |\n| --- | --- |\n| 1 | 2 |\n\nmiddle prose line\n\n| C | D |\n| --- | --- |\n| 3 | 4 |\n| 5 | 6 |\n\nfooter\n",
        ];

        for (si, seed) in seeds.iter().enumerate() {
            let mut rng = Rng(0x9E37_79B9_7F4A_7C15 ^ (si as u64).wrapping_mul(0x1_0000_0100_01B3));
            let mut buf = Buffer::new(seed);
            let mut map = BlockMap::build(&buf);
            for step in 0..300 {
                let len = buf.len_bytes();
                let start = rng.below(len + 1);
                let kind = rng.below(3); // 0 insert, 1 delete, 2 replace
                let range = if kind == 0 {
                    start..start
                } else {
                    start..(start + 1 + rng.below(8)).min(len)
                };
                let mut insert = String::new();
                if kind != 1 {
                    for _ in 0..1 + rng.below(6) {
                        insert.push(ALPHABET[rng.below(ALPHABET.len())] as char);
                    }
                }
                let old = buf.slice(range.clone());
                let cs = ChangeSet::single(range.clone(), old, insert);

                // Exactly the editor's edit→damage mapping.
                let pre = BlockMap::pre_edit_span(&buf, &cs).unwrap();
                buf.apply(&cs);
                map.update_after(&buf, &cs, pre);

                let full = BlockMap::build(&buf);
                assert_eq!(
                    map.lines, full.lines,
                    "seed {si} step {step}: incremental lines diverged for doc {:?}",
                    buf.text()
                );
                assert_eq!(
                    map.tables, full.tables,
                    "seed {si} step {step}: table regions diverged for doc {:?}",
                    buf.text()
                );
                assert_eq!(
                    map.header_tag_end, full.header_tag_end,
                    "seed {si} step {step}: header_tag_end diverged for doc {:?}",
                    buf.text()
                );
            }
        }
    }
}
