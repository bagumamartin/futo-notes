//! External-content adoption (the sync/watcher path): the pure planning
//! behind `MarkdownEditor::apply_external_content` — the native port of
//! `src/lib/editorContentSync.ts` (`buildSetContentTransaction` with
//! `preserveSelection`) plus the base-check gate from `noteSession`.
//!
//! Invariants (docs/spec/sync.md "adopt" section):
//! - the adopt REFUSES unless the current text equals `expected_base`
//!   (a dirty draft always wins, never overwritten);
//! - the change applies as ONE minimal-diff `EditSource::External`
//!   transaction — history is REBASED (never recorded), `ContentChanged` is
//!   never emitted (echo-free by construction), and the caret/selection map
//!   through the change;
//! - during IME composition the adopt is DEFERRED and retried on unmark.

use crate::buffer::{Bias, ChangeSet, Edit};

/// Outcome of `apply_external_content`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdoptOutcome {
    /// Content adopted (or already identical).
    Adopted,
    /// Refused: the editor no longer matches `expected_base`.
    SkippedDirty,
    /// IME composition active: queued, applied when composition ends.
    Deferred,
}

/// The minimal single-replacement diff `old -> new`: longest common byte
/// prefix and suffix, snapped to char boundaries. `None` when equal.
pub fn minimal_diff(old: &str, new: &str) -> Option<Edit> {
    if old == new {
        return None;
    }
    let old_b = old.as_bytes();
    let new_b = new.as_bytes();

    let mut prefix = old_b
        .iter()
        .zip(new_b.iter())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) {
        prefix -= 1;
    }

    // Common suffix — never overlapping the prefix.
    let mut old_end = old.len();
    let mut new_end = new.len();
    while old_end > prefix && new_end > prefix && old_b[old_end - 1] == new_b[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    // Snap forward to a char boundary. The matched suffix bytes are
    // identical, so both sides reach a boundary in lockstep.
    while !old.is_char_boundary(old_end) {
        old_end += 1;
        new_end += 1;
    }

    Some(Edit {
        range: prefix..old_end,
        old: old[prefix..old_end].to_string(),
        new: new[prefix..new_end].to_string(),
    })
}

/// What an adoption should do, computed purely.
#[derive(Debug, Clone, PartialEq)]
pub enum AdoptPlan {
    /// Current text != expected base: refuse.
    SkippedDirty,
    /// New content equals the current text: nothing to apply.
    Noop,
    /// Apply `changes` as one `EditSource::External` transaction; move the
    /// selection to `sel_after` (the old selection mapped through).
    Apply {
        changes: ChangeSet,
        sel_after: (usize, usize),
    },
}

/// Plan an adoption of `new` against `expected_base`, mapping `sel` through
/// the minimal diff.
pub fn plan_adoption(
    current_text: &str,
    new: &str,
    expected_base: &str,
    sel: (usize, usize),
) -> AdoptPlan {
    if current_text != expected_base {
        return AdoptPlan::SkippedDirty;
    }
    let Some(edit) = minimal_diff(current_text, new) else {
        return AdoptPlan::Noop;
    };
    let changes = ChangeSet::from_edits(vec![edit]);
    let sel_after = (
        changes.map_offset(sel.0, Bias::Before),
        changes.map_offset(sel.1, Bias::Before),
    );
    AdoptPlan::Apply { changes, sel_after }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::buffer::Buffer;

    fn diff_applies(old: &str, new: &str) {
        let Some(edit) = minimal_diff(old, new) else {
            assert_eq!(old, new);
            return;
        };
        let mut buf = Buffer::new(old);
        buf.apply(&ChangeSet::from_edits(vec![edit]));
        assert_eq!(buf.text(), new);
    }

    #[test]
    fn equal_texts_have_no_diff() {
        assert_eq!(minimal_diff("same", "same"), None);
    }

    #[test]
    fn diff_is_minimal_for_middle_change() {
        let edit = minimal_diff("hello brave world", "hello new world").unwrap();
        assert_eq!(edit.range, 6..11);
        assert_eq!(edit.old, "brave");
        assert_eq!(edit.new, "new");
    }

    #[test]
    fn overlapping_prefix_suffix_resolves_as_insertion() {
        // "aa" -> "aaa": prefix eats both a's; suffix must not overlap it.
        let edit = minimal_diff("aa", "aaa").unwrap();
        assert_eq!(edit.range, 2..2);
        assert_eq!(edit.new, "a");
        diff_applies("aa", "aaa");
        diff_applies("aaa", "aa");
    }

    #[test]
    fn multibyte_boundaries_are_respected() {
        // The é variants share a first UTF-8 byte with each other in some
        // encodings; sweep several multibyte swaps for boundary panics.
        diff_applies("caffé", "caffè");
        diff_applies("aé", "aè");
        diff_applies("日本語です", "日本語だよ");
        diff_applies("🙂🙂", "🙂😀🙂");
        diff_applies("", "😀");
        diff_applies("😀", "");
    }

    #[test]
    fn prepend_and_append_diffs() {
        let edit = minimal_diff("abc", "00abc").unwrap();
        assert_eq!(edit.range, 0..0);
        assert_eq!(edit.new, "00");
        let edit = minimal_diff("abc", "abc!!").unwrap();
        assert_eq!(edit.range, 3..3);
        assert_eq!(edit.new, "!!");
    }

    // ── plan_adoption ──

    #[test]
    fn dirty_editor_refuses_adoption() {
        assert_eq!(
            plan_adoption("local edit", "remote", "the base", (0, 0)),
            AdoptPlan::SkippedDirty
        );
    }

    #[test]
    fn identical_content_is_a_noop() {
        assert_eq!(
            plan_adoption("same", "same", "same", (2, 2)),
            AdoptPlan::Noop
        );
    }

    #[test]
    fn clean_adopt_maps_caret_across_upstream_insertion() {
        // Remote inserted a line ABOVE the caret: caret shifts down.
        let base = "alpha\nbeta";
        let new = "inserted\nalpha\nbeta";
        let caret = 8; // inside "beta"
        match plan_adoption(base, new, base, (caret, caret)) {
            AdoptPlan::Apply { changes, sel_after } => {
                let mut buf = Buffer::new(base);
                buf.apply(&changes);
                assert_eq!(buf.text(), new);
                assert_eq!(sel_after, (caret + 9, caret + 9));
                // The mapped caret still points at the same character.
                assert_eq!(&buf.text()[sel_after.0..sel_after.0 + 2], "ta");
            }
            other => panic!("expected Apply, got {other:?}"),
        }
    }

    #[test]
    fn caret_after_a_remote_edit_below_stays_put() {
        let base = "alpha\nbeta";
        let new = "alpha\nbeta and more";
        match plan_adoption(base, new, base, (3, 3)) {
            AdoptPlan::Apply { sel_after, .. } => assert_eq!(sel_after, (3, 3)),
            other => panic!("expected Apply, got {other:?}"),
        }
    }
}
