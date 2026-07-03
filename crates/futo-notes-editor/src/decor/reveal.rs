//! Cursor-reveal predicates, ported VERBATIM from
//! `src/lib/liveMarkdownTransform.ts` (translate, don't redesign — the
//! markdown-spec fixtures encode these exact semantics).
//!
//! Blurred = reveal nothing. Block constructs (headings, any line of a
//! fence) reveal when the selection touches the construct's SOURCE range;
//! inline spans and wikilinks reveal by range-touch, not by line.

use std::collections::BTreeSet;

/// `SelectionRangeLike` — `from <= to` is not assumed; the predicates work
/// on either orientation the same way the TS ones do (they only compare).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionRange {
    pub from: usize,
    pub to: usize,
}

impl SelectionRange {
    pub fn caret(offset: usize) -> Self {
        SelectionRange {
            from: offset,
            to: offset,
        }
    }
}

/// The reveal inputs a decoration pass runs against. `suppress` mirrors
/// `suppressSelectionReveal` (active mouse drag), `frozen` mirrors
/// `frozenSelectionReveal` (pointer-down freeze); both default off — the
/// gpui layer will drive them from mouse state in a later milestone.
#[derive(Debug, Clone, Default)]
pub struct RevealState {
    pub has_focus: bool,
    pub ranges: Vec<SelectionRange>,
    pub suppress_selection_reveal: bool,
    pub frozen: Option<(bool, Vec<SelectionRange>)>,
}

impl RevealState {
    pub fn blurred() -> Self {
        RevealState::default()
    }

    pub fn caret(offset: usize) -> Self {
        RevealState {
            has_focus: true,
            ranges: vec![SelectionRange::caret(offset)],
            ..Default::default()
        }
    }

    pub fn selection(from: usize, to: usize) -> Self {
        RevealState {
            has_focus: true,
            ranges: vec![SelectionRange { from, to }],
            ..Default::default()
        }
    }
}

/// Port of `effectiveRevealRanges`: the cross-cutting reveal gate. Returns
/// the ranges to test for intersection, or `None` when reveal is off
/// regardless of geometry.
fn effective_reveal_ranges(state: &RevealState) -> Option<&[SelectionRange]> {
    if let Some((frozen_focus, frozen_ranges)) = &state.frozen {
        return frozen_focus.then_some(frozen_ranges.as_slice());
    }
    if state.suppress_selection_reveal {
        return None;
    }
    if !state.has_focus {
        return None;
    }
    Some(&state.ranges)
}

/// Port of `selectionIntersectsRange`: a caret at either boundary of
/// `from..to` (closed interval) counts as touching, so hidden closing
/// markers reveal while the cursor sits right after them.
pub fn selection_intersects_range(
    ranges: &[SelectionRange],
    from: usize,
    to: usize,
) -> bool {
    for range in ranges {
        if range.from == range.to {
            if range.from >= from && range.from <= to {
                return true;
            }
            continue;
        }
        if range.from < to && range.to > from {
            return true;
        }
    }
    false
}

/// Port of `selectionTouchesRange`.
pub fn selection_touches_range(state: &RevealState, from: usize, to: usize) -> bool {
    match effective_reveal_ranges(state) {
        Some(eff) => selection_intersects_range(eff, from, to),
        None => false,
    }
}

/// Port of `shouldRevealMarkdownSyntax`.
pub fn should_reveal_markdown_syntax(state: &RevealState, from: usize, to: usize) -> bool {
    selection_touches_range(state, from, to)
}

fn ranges_intersect_half_open(ranges: &[SelectionRange], start: usize, end: usize) -> bool {
    for range in ranges {
        if range.from == range.to {
            if range.from >= start && range.from < end {
                return true;
            }
            continue;
        }
        if range.from < end && range.to > start {
            return true;
        }
    }
    false
}

/// Port of `selectionWithinMarkerRange`: half-open `[marker_start,
/// content_start)` — a caret exactly at content start re-renders the
/// list/task widget (stricter than `selection_touches_range`).
pub fn selection_within_marker_range(
    state: &RevealState,
    marker_start: usize,
    content_start: usize,
) -> bool {
    match effective_reveal_ranges(state) {
        Some(eff) => ranges_intersect_half_open(eff, marker_start, content_start),
        None => false,
    }
}

/// The construct vocabulary the reveal-sensitivity predicates classify —
/// the native stand-in for the TS node-name strings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RevealClass {
    AtxHeading,
    FencedCode,
    CodeBlock,
    HorizontalRule,
    Link,
    Image,
    Task,
    ListItem,
    Blockquote,
    Emphasis,
    StrongEmphasis,
    Strikethrough,
    InlineCode,
}

/// Port of `isBlockRevealSensitive` (`/^(ATXHeading|FencedCode|CodeBlock|
/// HorizontalRule)/`). ListItem deliberately excluded — bullets stay
/// rendered on cursor lines.
pub fn is_block_reveal_sensitive(class: RevealClass) -> bool {
    matches!(
        class,
        RevealClass::AtxHeading
            | RevealClass::FencedCode
            | RevealClass::CodeBlock
            | RevealClass::HorizontalRule
    )
}

/// Port of `isInlineRevealSensitive` (`/^(Link|Image|Task)/`).
pub fn is_inline_reveal_sensitive(class: RevealClass) -> bool {
    matches!(
        class,
        RevealClass::Link | RevealClass::Image | RevealClass::Task
    )
}

/// Port of `getCursorLinesForReveal`. `line_of` maps a doc offset to its
/// 1-based line number (the TS uses `doc.lineAt(pos).number`).
pub fn get_cursor_lines_for_reveal(
    has_focus: bool,
    ranges: &[SelectionRange],
    line_of: impl Fn(usize) -> usize,
) -> BTreeSet<usize> {
    let mut lines = BTreeSet::new();
    if !has_focus {
        return lines;
    }
    for range in ranges {
        lines.insert(line_of(range.from));
    }
    lines
}

/// Port of `shouldHideHeaderTagBlock` (1-based lines, like the TS).
pub fn should_hide_header_tag_block(
    block_last_line: usize,
    cursor_lines: &BTreeSet<usize>,
) -> bool {
    for line in 1..=block_last_line {
        if cursor_lines.contains(&line) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blurred_reveals_nothing() {
        let state = RevealState::blurred();
        assert!(!selection_touches_range(&state, 0, 100));
    }

    #[test]
    fn caret_touches_closed_interval() {
        let state = RevealState::caret(10);
        assert!(selection_touches_range(&state, 10, 20)); // at start
        assert!(selection_touches_range(&state, 0, 10)); // at end
        assert!(!selection_touches_range(&state, 11, 20));
        assert!(!selection_touches_range(&state, 0, 9));
    }

    #[test]
    fn nonempty_selection_uses_open_interval() {
        let state = RevealState::selection(5, 10);
        assert!(selection_touches_range(&state, 9, 20));
        assert!(!selection_touches_range(&state, 10, 20)); // abutting only
        assert!(!selection_touches_range(&state, 0, 5));
    }

    #[test]
    fn suppress_and_frozen_gate() {
        let mut state = RevealState::caret(10);
        state.suppress_selection_reveal = true;
        assert!(!selection_touches_range(&state, 0, 20));

        let mut state = RevealState::blurred();
        state.frozen = Some((true, vec![SelectionRange::caret(10)]));
        assert!(selection_touches_range(&state, 0, 20)); // frozen overrides blur

        state.frozen = Some((false, vec![SelectionRange::caret(10)]));
        assert!(!selection_touches_range(&state, 0, 20));
    }

    #[test]
    fn marker_range_is_half_open() {
        let state = RevealState::caret(6);
        assert!(!selection_within_marker_range(&state, 0, 6)); // at content start
        let state = RevealState::caret(5);
        assert!(selection_within_marker_range(&state, 0, 6));
    }

    #[test]
    fn sensitivity_classes() {
        assert!(is_block_reveal_sensitive(RevealClass::AtxHeading));
        assert!(is_block_reveal_sensitive(RevealClass::FencedCode));
        assert!(!is_block_reveal_sensitive(RevealClass::ListItem));
        assert!(is_inline_reveal_sensitive(RevealClass::Link));
        assert!(!is_inline_reveal_sensitive(RevealClass::Emphasis));
    }

    #[test]
    fn cursor_lines_and_header_tag_block() {
        let lines = get_cursor_lines_for_reveal(
            true,
            &[SelectionRange::caret(4)],
            |_| 2,
        );
        assert!(lines.contains(&2));
        assert!(!should_hide_header_tag_block(2, &lines));
        assert!(should_hide_header_tag_block(1, &lines));
        assert!(get_cursor_lines_for_reveal(false, &[SelectionRange::caret(4)], |_| 2).is_empty());
    }
}
