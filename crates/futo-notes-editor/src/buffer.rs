//! Text buffer: a `ropey` rope plus the transaction model every mutation
//! flows through. Offsets are BYTE offsets into the document unless a name
//! says otherwise (`_utf16` for IME ranges, `{line, ch}` char coordinates at
//! the fixture/API boundary).

use ropey::Rope;
use std::ops::Range;

/// Where an edit came from. Drives undo grouping and event emission:
/// `External`/`SetContent` never emit `ContentChanged` (echo-free adoption is
/// enforced by construction, not timing) and never record history —
/// `External` rebases existing history through the change instead.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditSource {
    /// Direct typing/deletion by the user.
    User,
    /// IME composition traffic (grouped into one undo step per composition).
    Ime,
    /// A command (toolbar/shortcut/slash-menu); one undo group per command.
    Command,
    /// Automatic ordered-list renumbering; joins the previous undo group.
    Renumber,
    /// Content adopted from outside (sync/watcher). History is rebased.
    External,
    /// Wholesale programmatic replacement; history is cleared.
    SetContent,
}

/// One contiguous replacement. `range` addresses the document BEFORE the
/// edit; `old` is the text it replaced (kept so edits invert exactly).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub range: Range<usize>,
    pub old: String,
    pub new: String,
}

impl Edit {
    /// Signed length delta this edit applies to the document.
    pub fn delta(&self) -> isize {
        self.new.len() as isize - self.old.len() as isize
    }

    pub fn inverted(&self) -> Edit {
        Edit {
            range: self.range.start..self.range.start + self.new.len(),
            old: self.new.clone(),
            new: self.old.clone(),
        }
    }
}

/// Which side an offset sticks to when text is inserted exactly at it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bias {
    Before,
    After,
}

/// An ordered, non-overlapping set of edits, all addressed against the SAME
/// pre-edit document (CodeMirror-style). Apply/compose/map assume this
/// invariant; `ChangeSet::single` and the builder keep it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ChangeSet {
    edits: Vec<Edit>,
}

impl ChangeSet {
    pub fn single(range: Range<usize>, old: impl Into<String>, new: impl Into<String>) -> Self {
        ChangeSet {
            edits: vec![Edit {
                range,
                old: old.into(),
                new: new.into(),
            }],
        }
    }

    /// Build from multiple edits addressed against the same pre-edit doc.
    /// Sorts by start and asserts non-overlap in debug builds.
    pub fn from_edits(mut edits: Vec<Edit>) -> Self {
        edits.sort_by_key(|e| e.range.start);
        debug_assert!(edits
            .windows(2)
            .all(|w| w[0].range.end <= w[1].range.start));
        ChangeSet { edits }
    }

    pub fn is_empty(&self) -> bool {
        self.edits.is_empty()
    }

    pub fn edits(&self) -> &[Edit] {
        &self.edits
    }

    /// Map a pre-edit offset to the corresponding post-edit offset.
    pub fn map_offset(&self, offset: usize, bias: Bias) -> usize {
        let mut delta: isize = 0;
        for e in &self.edits {
            if e.range.end < offset
                || (e.range.end == offset && bias == Bias::After)
                || (e.range.start < offset && e.range.end <= offset)
            {
                delta += e.delta();
            } else if e.range.start < offset && offset < e.range.end {
                // Inside a replaced range: collapse to the replacement edge.
                let start = (e.range.start as isize + delta) as usize;
                return match bias {
                    Bias::Before => start,
                    Bias::After => start + e.new.len(),
                };
            } else if e.range.start == offset && offset == e.range.end && bias == Bias::After {
                // Pure insertion exactly at `offset`, bias after → follow it.
                delta += e.delta();
            } else {
                break;
            }
        }
        (offset as isize + delta) as usize
    }

    pub fn invert(&self) -> ChangeSet {
        // Inverted edits are addressed against the POST-edit doc, so shift
        // each start by the running delta of prior edits.
        let mut delta: isize = 0;
        let mut edits = Vec::with_capacity(self.edits.len());
        for e in &self.edits {
            let start = (e.range.start as isize + delta) as usize;
            edits.push(Edit {
                range: start..start + e.new.len(),
                old: e.new.clone(),
                new: e.old.clone(),
            });
            delta += e.delta();
        }
        ChangeSet { edits }
    }
}

/// A single applied mutation: the changes, the selections around them, and
/// the source that produced it.
#[derive(Debug, Clone)]
pub struct Transaction {
    pub changes: ChangeSet,
    pub sel_before: (usize, usize),
    pub sel_after: (usize, usize),
    pub source: EditSource,
}

/// The document. All mutation goes through [`Buffer::apply`]; reads are
/// cheap clones of rope slices.
#[derive(Debug, Clone)]
pub struct Buffer {
    rope: Rope,
    /// Bumped on every applied transaction; caches key off it.
    revision: u64,
}

impl Buffer {
    pub fn new(text: &str) -> Self {
        Buffer {
            rope: Rope::from_str(text),
            revision: 0,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn rope(&self) -> &Rope {
        &self.rope
    }

    /// Full text of `line` (0-based) WITHOUT its trailing newline.
    pub fn line_text(&self, line: usize) -> String {
        let s = self.rope.line(line).to_string();
        s.strip_suffix('\n').map(str::to_owned).unwrap_or(s)
    }

    pub fn line_start_byte(&self, line: usize) -> usize {
        self.rope.line_to_byte(line)
    }

    /// Byte offset one past the last content char of `line` (before the
    /// newline, or end of doc for the last line).
    pub fn line_end_byte(&self, line: usize) -> usize {
        let start = self.rope.line_to_byte(line);
        start + self.line_text(line).len()
    }

    pub fn byte_to_line(&self, byte: usize) -> usize {
        self.rope.byte_to_line(byte.min(self.rope.len_bytes()))
    }

    /// Convert a byte offset into `(line, ch)` where `ch` counts CHARS from
    /// the line start (the fixture/DOM coordinate convention).
    pub fn byte_to_line_ch(&self, byte: usize) -> (usize, usize) {
        let byte = byte.min(self.rope.len_bytes());
        let line = self.rope.byte_to_line(byte);
        let line_start_char = self.rope.line_to_char(line);
        let ch = self.rope.byte_to_char(byte) - line_start_char;
        (line, ch)
    }

    /// Convert `(line, ch)` char coordinates to a byte offset, clamping `ch`
    /// to the line's content length (fixture convention: ch 999 = line end).
    pub fn line_ch_to_byte(&self, line: usize, ch: usize) -> usize {
        let line = line.min(self.rope.len_lines().saturating_sub(1));
        let line_start_char = self.rope.line_to_char(line);
        let content_chars = {
            let s = self.rope.line(line);
            let mut n = s.len_chars();
            if n > 0 && s.char(n - 1) == '\n' {
                n -= 1;
            }
            n
        };
        self.rope.char_to_byte(line_start_char + ch.min(content_chars))
    }

    pub fn slice(&self, range: Range<usize>) -> String {
        let start = self.rope.byte_to_char(range.start.min(self.rope.len_bytes()));
        let end = self.rope.byte_to_char(range.end.min(self.rope.len_bytes()));
        self.rope.slice(start..end).to_string()
    }

    /// Apply a change set. Edits address the pre-apply document; apply in
    /// reverse order so earlier ranges stay valid.
    pub fn apply(&mut self, changes: &ChangeSet) {
        for e in changes.edits().iter().rev() {
            let start = self.rope.byte_to_char(e.range.start);
            let end = self.rope.byte_to_char(e.range.end);
            debug_assert_eq!(self.rope.slice(start..end).to_string(), e.old);
            self.rope.remove(start..end);
            self.rope.insert(start, &e.new);
        }
        self.revision += 1;
    }

    // ── UTF-16 conversions (IME ranges are UTF-16 code-unit offsets) ──

    pub fn byte_to_utf16(&self, byte: usize) -> usize {
        let ch = self.rope.byte_to_char(byte.min(self.rope.len_bytes()));
        self.rope.char_to_utf16_cu(ch)
    }

    pub fn utf16_to_byte(&self, cu: usize) -> usize {
        let cu = cu.min(self.rope.len_utf16_cu());
        let ch = self.rope.utf16_cu_to_char(cu);
        self.rope.char_to_byte(ch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn apply_and_invert_roundtrip() {
        let mut buf = Buffer::new("hello world");
        let cs = ChangeSet::single(6..11, "world", "there");
        buf.apply(&cs);
        assert_eq!(buf.text(), "hello there");
        buf.apply(&cs.invert());
        assert_eq!(buf.text(), "hello world");
    }

    #[test]
    fn multi_edit_changeset_applies_in_order() {
        let mut buf = Buffer::new("aaa bbb ccc");
        let cs = ChangeSet::from_edits(vec![
            Edit { range: 0..3, old: "aaa".into(), new: "X".into() },
            Edit { range: 8..11, old: "ccc".into(), new: "YYYY".into() },
        ]);
        buf.apply(&cs);
        assert_eq!(buf.text(), "X bbb YYYY");
        buf.apply(&cs.invert());
        assert_eq!(buf.text(), "aaa bbb ccc");
    }

    #[test]
    fn map_offset_through_insertion() {
        let cs = ChangeSet::single(5..5, "", "XY");
        assert_eq!(cs.map_offset(3, Bias::Before), 3);
        assert_eq!(cs.map_offset(5, Bias::Before), 5);
        assert_eq!(cs.map_offset(5, Bias::After), 7);
        assert_eq!(cs.map_offset(8, Bias::Before), 10);
    }

    #[test]
    fn map_offset_inside_replacement_collapses() {
        let cs = ChangeSet::single(2..8, "234567", "x");
        assert_eq!(cs.map_offset(4, Bias::Before), 2);
        assert_eq!(cs.map_offset(4, Bias::After), 3);
        assert_eq!(cs.map_offset(9, Bias::Before), 4);
    }

    #[test]
    fn line_ch_conversions_clamp() {
        let buf = Buffer::new("one\ntwo two\nthree");
        assert_eq!(buf.line_ch_to_byte(1, 0), 4);
        assert_eq!(buf.line_ch_to_byte(1, 999), 11); // clamps to line end
        assert_eq!(buf.byte_to_line_ch(11), (1, 7));
        assert_eq!(buf.byte_to_line_ch(4), (1, 0));
    }

    #[test]
    fn line_text_strips_newline() {
        let buf = Buffer::new("a\nb\n");
        assert_eq!(buf.line_text(0), "a");
        assert_eq!(buf.line_text(1), "b");
        assert_eq!(buf.line_end_byte(0), 1);
    }

    #[test]
    fn utf16_conversions_handle_astral_chars() {
        let buf = Buffer::new("a😀b"); // 😀 = 4 bytes, 2 UTF-16 units
        assert_eq!(buf.byte_to_utf16(0), 0);
        assert_eq!(buf.byte_to_utf16(1), 1);
        assert_eq!(buf.byte_to_utf16(5), 3);
        assert_eq!(buf.utf16_to_byte(3), 5);
        assert_eq!(buf.utf16_to_byte(1), 1);
    }
}
