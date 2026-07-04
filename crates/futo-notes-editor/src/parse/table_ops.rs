//! Pure transforms on a parsed markdown table — a 1:1 port of
//! `src/lib/editorUX/tableOps.ts` (no DOM, no gpui). These are the
//! primitives the interactive table cell editor and its context menu
//! delegate to, so tests can cover every edit path.
//!
//! Port note: the TS returns the SAME object for out-of-range no-ops
//! (`expect(deleteRow(t, 99)).toBe(t)`); the Rust port takes `&ParsedTable`
//! and returns an owned table, so a no-op returns an equal CLONE — the
//! translated tests assert equality instead of identity.

use crate::parse::table::{Align, ParsedTable, TableCell};

fn empty_cell(align: Align) -> TableCell {
    TableCell {
        content: String::new(),
        align,
    }
}

/// Return a new table with a row inserted at `index` (0 = before first data
/// row, `rows.len()` = append). Content is empty, alignment inherits from
/// columns.
pub fn add_row(t: &ParsedTable, index: usize) -> ParsedTable {
    let mut out = t.clone();
    let clamped = index.min(out.rows.len());
    let new_row: Vec<TableCell> = out.alignments.iter().map(|a| empty_cell(*a)).collect();
    out.rows.insert(clamped, new_row);
    out
}

/// Remove the row at `index`. No-op if index out of range.
pub fn delete_row(t: &ParsedTable, index: usize) -> ParsedTable {
    if index >= t.rows.len() {
        return t.clone();
    }
    let mut out = t.clone();
    out.rows.remove(index);
    out
}

/// Move row at `from` to `to`. `to` is the target index in the *current*
/// row list.
pub fn move_row(t: &ParsedTable, from: usize, to: usize) -> ParsedTable {
    if from == to || from >= t.rows.len() || to >= t.rows.len() {
        return t.clone();
    }
    let mut out = t.clone();
    let row = out.rows.remove(from);
    out.rows.insert(to, row);
    out
}

/// Add a column. `index = 0` inserts before first column; `index = numCols`
/// appends. Alignment defaults to `Align::Left` at call sites that don't care.
pub fn add_column(t: &ParsedTable, index: usize, align: Align) -> ParsedTable {
    let num_cols = t.headers.len();
    let clamped = index.min(num_cols);
    let mut out = t.clone();
    out.headers.insert(clamped, empty_cell(align));
    out.alignments.insert(clamped, align);
    for row in &mut out.rows {
        row.insert(clamped, empty_cell(align));
    }
    out
}

/// Remove column at `index`. Requires at least one column to remain.
pub fn delete_column(t: &ParsedTable, index: usize) -> ParsedTable {
    if index >= t.headers.len() || t.headers.len() <= 1 {
        return t.clone(); // refuse to delete the last column
    }
    let mut out = t.clone();
    out.headers.remove(index);
    out.alignments.remove(index);
    for row in &mut out.rows {
        row.remove(index);
    }
    out
}

/// Move column at `from` to `to`. Both indexes are in the current column list.
pub fn move_column(t: &ParsedTable, from: usize, to: usize) -> ParsedTable {
    if from == to || from >= t.headers.len() || to >= t.headers.len() {
        return t.clone();
    }
    let mut out = t.clone();
    let h = out.headers.remove(from);
    out.headers.insert(to, h);
    let a = out.alignments.remove(from);
    out.alignments.insert(to, a);
    for row in &mut out.rows {
        let c = row.remove(from);
        row.insert(to, c);
    }
    out
}

/// Set the alignment of a column. Propagates to the `align` field on every
/// cell.
pub fn set_align(t: &ParsedTable, col_index: usize, align: Align) -> ParsedTable {
    if col_index >= t.alignments.len() {
        return t.clone();
    }
    let mut out = t.clone();
    out.alignments[col_index] = align;
    if let Some(h) = out.headers.get_mut(col_index) {
        h.align = align;
    }
    for row in &mut out.rows {
        if let Some(c) = row.get_mut(col_index) {
            c.align = align;
        }
    }
    out
}

/// Cycle: left → center → right → left.
pub fn cycle_align(current: Align) -> Align {
    match current {
        Align::Left => Align::Center,
        Align::Center => Align::Right,
        Align::Right => Align::Left,
    }
}

/// Set the content of a cell. `row_index == -1` targets the header row.
/// Content with pipe characters is escaped on serialization.
pub fn set_cell_content(
    t: &ParsedTable,
    row_index: isize,
    col_index: usize,
    content: &str,
) -> ParsedTable {
    let mut out = t.clone();
    if row_index == -1 {
        let Some(cell) = out.headers.get_mut(col_index) else {
            return t.clone();
        };
        cell.content = content.to_string();
    } else {
        let Some(cell) = usize::try_from(row_index)
            .ok()
            .and_then(|r| out.rows.get_mut(r))
            .and_then(|row| row.get_mut(col_index))
        else {
            return t.clone();
        };
        cell.content = content.to_string();
    }
    out
}

/// Escape pipe chars so they don't terminate the cell. Newlines aren't valid
/// in markdown cells — collapse them to a space (then trim, like the TS).
fn escape_cell(text: &str) -> String {
    let escaped = text.replace('|', "\\|");
    let collapsed = escaped.replace("\r\n", " ").replace('\n', " ");
    collapsed.trim().to_string()
}

fn alignment_token(a: Align) -> &'static str {
    match a {
        Align::Center => ":---:",
        Align::Right => "---:",
        Align::Left => "---",
    }
}

/// Serialize a table back to pipe-delimited markdown with a canonical shape:
/// `| h1 | h2 |\n| --- | --- |\n| a | b |`.
pub fn serialize(t: &ParsedTable) -> String {
    let mut lines: Vec<String> = Vec::with_capacity(t.rows.len() + 2);

    let join = |cells: &[TableCell]| -> String {
        format!(
            "| {} |",
            cells
                .iter()
                .map(|c| escape_cell(&c.content))
                .collect::<Vec<_>>()
                .join(" | ")
        )
    };

    lines.push(join(&t.headers));
    lines.push(format!(
        "| {} |",
        t.alignments
            .iter()
            .map(|a| alignment_token(*a))
            .collect::<Vec<_>>()
            .join(" | ")
    ));
    for row in &t.rows {
        lines.push(join(row));
    }
    lines.join("\n")
}

/// Return a copy with the same shape, useful for tests.
pub fn duplicate(t: &ParsedTable) -> ParsedTable {
    t.clone()
}

// ── Translated test suite: every case in src/lib/editorUX/tableOps.test.ts ──

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::table::parse_markdown_table;

    fn parse(md: &str) -> ParsedTable {
        parse_markdown_table(md).expect("parse failed")
    }

    const BASIC: &str = "| A | B |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |";

    fn contents(row: &[TableCell]) -> Vec<&str> {
        row.iter().map(|c| c.content.as_str()).collect()
    }

    // ── serialize round-trip ──

    #[test]
    fn round_trips_a_basic_table() {
        let t = parse(BASIC);
        assert_eq!(serialize(&t), BASIC);
    }

    #[test]
    fn canonicalizes_alignment_markers() {
        let t = parse("| A | B |\n|:-:|---:|\n| x | y |");
        assert_eq!(serialize(&t), "| A | B |\n| :---: | ---: |\n| x | y |");
    }

    #[test]
    fn escapes_pipes_in_cell_content() {
        let t = parse(BASIC);
        let t = set_cell_content(&t, 0, 0, "a | b");
        assert!(serialize(&t).contains("a \\| b"));
    }

    // ── add_row ──

    #[test]
    fn add_row_appends_at_end() {
        let t = parse(BASIC);
        let t = add_row(&t, t.rows.len());
        assert_eq!(t.rows.len(), 3);
        assert_eq!(contents(&t.rows[2]), vec!["", ""]);
    }

    #[test]
    fn add_row_inserts_in_the_middle() {
        let t = parse(BASIC);
        let t = add_row(&t, 1);
        assert_eq!(t.rows.len(), 3);
        assert_eq!(contents(&t.rows[0]), vec!["1", "2"]);
        assert_eq!(contents(&t.rows[1]), vec!["", ""]);
        assert_eq!(contents(&t.rows[2]), vec!["3", "4"]);
    }

    #[test]
    fn add_row_inherits_column_alignments() {
        let t = parse("| A | B |\n|:---:|---:|\n| x | y |");
        let t = add_row(&t, t.rows.len());
        assert_eq!(
            t.rows[1].iter().map(|c| c.align).collect::<Vec<_>>(),
            vec![Align::Center, Align::Right]
        );
    }

    // ── delete_row ──

    #[test]
    fn delete_row_removes_the_given_row() {
        let t = parse(BASIC);
        let t = delete_row(&t, 0);
        assert_eq!(t.rows.len(), 1);
        assert_eq!(contents(&t.rows[0]), vec!["3", "4"]);
    }

    #[test]
    fn delete_row_is_a_noop_for_out_of_range_index() {
        let t = parse(BASIC);
        assert_eq!(delete_row(&t, 99), t);
    }

    // ── move_row ──

    #[test]
    fn move_row_swaps_two_rows() {
        let t = parse(BASIC);
        let t = move_row(&t, 0, 1);
        assert_eq!(contents(&t.rows[0]), vec!["3", "4"]);
        assert_eq!(contents(&t.rows[1]), vec!["1", "2"]);
    }

    #[test]
    fn move_row_is_a_noop_for_same_index() {
        let t = parse(BASIC);
        assert_eq!(move_row(&t, 0, 0), t);
    }

    // ── add_column ──

    #[test]
    fn add_column_appends_at_end() {
        let t = parse(BASIC);
        let t = add_column(&t, 2, Align::Left);
        assert_eq!(t.headers.len(), 3);
        assert_eq!(t.rows[0].len(), 3);
        assert_eq!(t.alignments.len(), 3);
    }

    #[test]
    fn add_column_inserts_in_middle() {
        let t = parse(BASIC);
        let t = add_column(&t, 1, Align::Center);
        assert_eq!(contents(&t.headers), vec!["A", "", "B"]);
        assert_eq!(t.alignments, vec![Align::Left, Align::Center, Align::Left]);
        assert_eq!(contents(&t.rows[0]), vec!["1", "", "2"]);
    }

    // ── delete_column ──

    #[test]
    fn delete_column_removes_a_middle_column() {
        let t = parse("| A | B | C |\n| --- | --- | --- |\n| 1 | 2 | 3 |");
        let t = delete_column(&t, 1);
        assert_eq!(contents(&t.headers), vec!["A", "C"]);
        assert_eq!(contents(&t.rows[0]), vec!["1", "3"]);
    }

    #[test]
    fn delete_column_refuses_to_delete_the_last_column() {
        let t = parse("| A |\n| --- |\n| 1 |");
        assert_eq!(delete_column(&t, 0), t);
    }

    // ── move_column ──

    #[test]
    fn move_column_swaps_columns() {
        let t = parse(BASIC);
        let t = move_column(&t, 0, 1);
        assert_eq!(contents(&t.headers), vec!["B", "A"]);
        assert_eq!(contents(&t.rows[0]), vec!["2", "1"]);
    }

    // ── set_align ──

    #[test]
    fn set_align_sets_alignment_on_header_alignments_and_all_rows() {
        let t = parse(BASIC);
        let t = set_align(&t, 1, Align::Right);
        assert_eq!(t.alignments[1], Align::Right);
        assert_eq!(t.headers[1].align, Align::Right);
        assert_eq!(t.rows[0][1].align, Align::Right);
        assert_eq!(t.rows[1][1].align, Align::Right);
        // Serialization reflects it
        assert!(serialize(&t).contains("---:"));
    }

    // ── cycle_align ──

    #[test]
    fn cycle_align_cycles_left_center_right_left() {
        assert_eq!(cycle_align(Align::Left), Align::Center);
        assert_eq!(cycle_align(Align::Center), Align::Right);
        assert_eq!(cycle_align(Align::Right), Align::Left);
    }

    // ── set_cell_content ──

    #[test]
    fn set_cell_content_updates_a_header_cell_with_row_index_minus_1() {
        let t = parse(BASIC);
        let t = set_cell_content(&t, -1, 0, "Name");
        assert_eq!(t.headers[0].content, "Name");
        assert!(serialize(&t).contains("| Name | B |"));
    }

    #[test]
    fn set_cell_content_updates_a_data_cell() {
        let t = parse(BASIC);
        let t = set_cell_content(&t, 1, 1, "changed");
        assert_eq!(t.rows[1][1].content, "changed");
    }

    #[test]
    fn set_cell_content_is_a_noop_for_out_of_range_coordinates() {
        let t = parse(BASIC);
        assert_eq!(set_cell_content(&t, 99, 0, "x"), t);
        assert_eq!(set_cell_content(&t, 0, 99, "x"), t);
    }

    // ── extras beyond the TS suite (Rust-port edges) ──

    #[test]
    fn duplicate_returns_an_equal_copy() {
        let t = parse(BASIC);
        assert_eq!(duplicate(&t), t);
    }

    #[test]
    fn escape_cell_collapses_newlines_and_trims() {
        let t = parse(BASIC);
        let t = set_cell_content(&t, 0, 0, "  multi\nline\r\ntext  ");
        assert!(serialize(&t).contains("| multi line text |"));
    }
}
