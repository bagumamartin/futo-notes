//! Undo history over [`crate::buffer`] transactions.
//!
//! Grouping rules (ported from the CM6 behavior the spec encodes):
//! - consecutive `User` edits coalesce while they form one typing run
//!   (no selection jump between them);
//! - `Renumber` JOINS the previous group so undoing an edit also undoes the
//!   ordered-list renumber it triggered;
//! - a whole IME composition is one group;
//! - `Command` edits are one group each;
//! - `External` edits are never recorded — instead every stored group is
//!   REBASED through them so undo stays correct after sync adoption;
//! - `SetContent` clears history.

use crate::buffer::{Bias, ChangeSet, EditSource};

#[derive(Debug, Clone)]
struct Group {
    /// Inverse change sets, most recent last. Undoing a group applies them
    /// in reverse push order.
    inverses: Vec<ChangeSet>,
    sel_before: (usize, usize),
    sel_after: (usize, usize),
}

#[derive(Debug, Default)]
pub struct History {
    undo: Vec<Group>,
    redo: Vec<Group>,
    /// True while an IME composition is open: everything joins one group and
    /// undo/redo are refused.
    composing: bool,
}

/// What `History::record` decided about grouping — exposed for tests.
#[derive(Debug, PartialEq, Eq)]
pub enum Grouping {
    NewGroup,
    Joined,
    NotRecorded,
}

const MAX_GROUPS: usize = 500;

impl History {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_composition(&mut self) {
        self.composing = true;
    }

    pub fn end_composition(&mut self) {
        self.composing = false;
    }

    pub fn is_composing(&self) -> bool {
        self.composing
    }

    pub fn clear(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.composing = false;
    }

    /// Record an applied transaction. `join_previous` is the caller's typing
    /// -run judgment for `User` edits (same-direction consecutive typing,
    /// ≤1s apart, cursor contiguous) — the editor computes it because it
    /// owns timestamps; history owns the source-based rules.
    pub fn record(
        &mut self,
        changes: &ChangeSet,
        sel_before: (usize, usize),
        sel_after: (usize, usize),
        source: EditSource,
        join_previous: bool,
    ) -> Grouping {
        match source {
            EditSource::SetContent => {
                self.clear();
                return Grouping::NotRecorded;
            }
            EditSource::External => {
                self.rebase(changes);
                return Grouping::NotRecorded;
            }
            _ => {}
        }

        self.redo.clear();
        let inverse = changes.invert();

        let join = match source {
            EditSource::Renumber => true,
            EditSource::Ime => self.composing && !self.undo.is_empty(),
            EditSource::User => join_previous,
            _ => false,
        };

        if join {
            if let Some(last) = self.undo.last_mut() {
                last.inverses.push(inverse);
                last.sel_after = sel_after;
                return Grouping::Joined;
            }
        }
        self.undo.push(Group {
            inverses: vec![inverse],
            sel_before,
            sel_after,
        });
        if self.undo.len() > MAX_GROUPS {
            self.undo.remove(0);
        }
        Grouping::NewGroup
    }

    /// Pop the most recent undo group. Returns the inverse change sets to
    /// apply IN THE RETURNED ORDER plus the selection to restore.
    pub fn undo(&mut self) -> Option<(Vec<ChangeSet>, (usize, usize))> {
        if self.composing {
            return None;
        }
        let group = self.undo.pop()?;
        // Redo = invert the group: re-applying the original changes.
        let redo_group = Group {
            inverses: group.inverses.iter().rev().map(|c| c.invert()).collect(),
            sel_before: group.sel_after,
            sel_after: group.sel_before,
        };
        self.redo.push(redo_group);
        let mut steps = group.inverses;
        steps.reverse();
        Some((steps, group.sel_before))
    }

    pub fn redo(&mut self) -> Option<(Vec<ChangeSet>, (usize, usize))> {
        if self.composing {
            return None;
        }
        let group = self.redo.pop()?;
        let undo_group = Group {
            inverses: group.inverses.iter().rev().map(|c| c.invert()).collect(),
            sel_before: group.sel_after,
            sel_after: group.sel_before,
        };
        self.undo.push(undo_group);
        let mut steps = group.inverses;
        steps.reverse();
        Some((steps, group.sel_before))
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty() && !self.composing
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty() && !self.composing
    }

    /// Rebase every stored group through an external change set so offsets
    /// keep pointing at the text they described.
    fn rebase(&mut self, external: &ChangeSet) {
        for stack in [&mut self.undo, &mut self.redo] {
            for group in stack.iter_mut() {
                for cs in group.inverses.iter_mut() {
                    *cs = rebase_changeset(cs, external);
                }
                group.sel_before = (
                    external.map_offset(group.sel_before.0, Bias::Before),
                    external.map_offset(group.sel_before.1, Bias::Before),
                );
                group.sel_after = (
                    external.map_offset(group.sel_after.0, Bias::Before),
                    external.map_offset(group.sel_after.1, Bias::Before),
                );
            }
        }
    }
}

/// Shift a stored change set's ranges through `external`. Content conflicts
/// (external edit overlapping a stored range) are resolved by dropping the
/// stored edit — matching CM6, where mapped-away positions delete the change.
fn rebase_changeset(cs: &ChangeSet, external: &ChangeSet) -> ChangeSet {
    let edits = cs
        .edits()
        .iter()
        .filter_map(|e| {
            let start = external.map_offset(e.range.start, Bias::After);
            let end = external.map_offset(e.range.end, Bias::Before);
            if end < start || (end - start) != e.range.len() {
                // The external change bit into this range; drop the step.
                return None;
            }
            Some(crate::buffer::Edit {
                range: start..end,
                old: e.old.clone(),
                new: e.new.clone(),
            })
        })
        .collect();
    ChangeSet::from_edits(edits)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn apply_and_record(
        buf: &mut Buffer,
        hist: &mut History,
        cs: ChangeSet,
        source: EditSource,
        join: bool,
    ) {
        let sel = (0, 0);
        buf.apply(&cs);
        hist.record(&cs, sel, sel, source, join);
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut buf = Buffer::new("hello");
        let mut hist = History::new();
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(5..5, "", " world"),
            EditSource::User,
            false,
        );
        assert_eq!(buf.text(), "hello world");

        let (steps, _) = hist.undo().unwrap();
        for cs in &steps {
            buf.apply(cs);
        }
        assert_eq!(buf.text(), "hello");

        let (steps, _) = hist.redo().unwrap();
        for cs in &steps {
            buf.apply(cs);
        }
        assert_eq!(buf.text(), "hello world");
    }

    #[test]
    fn renumber_joins_previous_group() {
        let mut buf = Buffer::new("1. a\n2. b");
        let mut hist = History::new();
        // User edit: insert a new list line after line 0.
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(4..4, "", "\n2. x"),
            EditSource::User,
            false,
        );
        // Renumber pass fixes the old "2." to "3.".
        let renumber_at = buf.text().find("2. b").unwrap();
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(renumber_at..renumber_at + 1, "2", "3"),
            EditSource::Renumber,
            false,
        );
        assert_eq!(buf.text(), "1. a\n2. x\n3. b");

        // One undo reverts BOTH the renumber and the user edit.
        let (steps, _) = hist.undo().unwrap();
        for cs in &steps {
            buf.apply(cs);
        }
        assert_eq!(buf.text(), "1. a\n2. b");
        assert!(!hist.can_undo());
    }

    #[test]
    fn set_content_clears_history() {
        let mut buf = Buffer::new("a");
        let mut hist = History::new();
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(1..1, "", "b"),
            EditSource::User,
            false,
        );
        hist.record(&ChangeSet::default(), (0, 0), (0, 0), EditSource::SetContent, false);
        assert!(!hist.can_undo());
    }

    #[test]
    fn external_edit_rebases_undo() {
        let mut buf = Buffer::new("abc");
        let mut hist = History::new();
        // User appends "X" at the end: "abcX"
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(3..3, "", "X"),
            EditSource::User,
            false,
        );
        // External edit prepends "00" (sync adoption): "00abcX"
        let ext = ChangeSet::single(0..0, "", "00");
        buf.apply(&ext);
        hist.record(&ext, (0, 0), (0, 0), EditSource::External, false);
        assert_eq!(buf.text(), "00abcX");

        // Undo must remove the "X" at its REBASED position.
        let (steps, _) = hist.undo().unwrap();
        for cs in &steps {
            buf.apply(cs);
        }
        assert_eq!(buf.text(), "00abc");
    }

    #[test]
    fn composition_blocks_undo_and_groups() {
        let mut buf = Buffer::new("");
        let mut hist = History::new();
        hist.begin_composition();
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(0..0, "", "に"),
            EditSource::Ime,
            false,
        );
        assert!(!hist.can_undo()); // refused mid-composition
        apply_and_record(
            &mut buf,
            &mut hist,
            ChangeSet::single(0..3, "に", "日本"),
            EditSource::Ime,
            false,
        );
        hist.end_composition();

        // Whole composition is one group.
        let (steps, _) = hist.undo().unwrap();
        for cs in &steps {
            buf.apply(cs);
        }
        assert_eq!(buf.text(), "");
        assert!(!hist.can_undo());
    }

    #[test]
    fn user_typing_run_coalesces_when_joined() {
        let mut buf = Buffer::new("");
        let mut hist = History::new();
        apply_and_record(&mut buf, &mut hist, ChangeSet::single(0..0, "", "h"), EditSource::User, false);
        apply_and_record(&mut buf, &mut hist, ChangeSet::single(1..1, "", "i"), EditSource::User, true);
        assert_eq!(buf.text(), "hi");
        let (steps, _) = hist.undo().unwrap();
        for cs in &steps {
            buf.apply(cs);
        }
        assert_eq!(buf.text(), "");
    }
}
