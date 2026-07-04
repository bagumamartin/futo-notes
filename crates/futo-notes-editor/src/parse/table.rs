//! Markdown table parsing — a pure port of `src/lib/tableWidget.ts`
//! (`parseMarkdownTable`, `parseCells`, `isAlignmentRow`, `parseAlignments`),
//! plus the line-level RECOGNITION helpers the block scanner uses to find
//! table regions. The TS relies on Lezer's GFM `Table` node for recognition;
//! natively the block layer recognizes header + separator groups itself:
//! a pipe-bearing paragraph line followed by a valid separator row starts a
//! table, and subsequent contiguous pipe-bearing paragraph lines are body
//! rows (`markdown-spec/cases/13-adversarial` pins the no-separator
//! negative).

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableCell {
    pub content: String,
    pub align: Align,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ParsedTable {
    pub headers: Vec<TableCell>,
    pub rows: Vec<Vec<TableCell>>,
    pub alignments: Vec<Align>,
}

/// Port of `parseCells`: strip ONE leading and ONE trailing pipe from the
/// trimmed line (blindly, like the TS `slice` calls), split on unescaped
/// pipes, render `\|` as a literal `|`, and trim each cell.
pub fn parse_cells(line: &str) -> Vec<String> {
    let mut trimmed = line.trim();
    if let Some(rest) = trimmed.strip_prefix('|') {
        trimmed = rest;
    }
    if let Some(rest) = trimmed.strip_suffix('|') {
        trimmed = rest;
    }
    let mut cells = Vec::new();
    let mut cur = String::new();
    let mut chars = trimmed.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' && chars.peek() == Some(&'|') {
            chars.next();
            cur.push('|');
        } else if c == '|' {
            cells.push(cur.trim().to_string());
            cur.clear();
        } else {
            cur.push(c);
        }
    }
    cells.push(cur.trim().to_string());
    cells
}

/// Port of `isAlignmentRow` (`/^\|?[\s\-:|]+\|?$/` on the trimmed line):
/// non-empty and containing only `|`, `-`, `:`, and whitespace.
pub fn is_alignment_row(line: &str) -> bool {
    let t = line.trim();
    !t.is_empty()
        && t.chars()
            .all(|c| c.is_whitespace() || matches!(c, '-' | ':' | '|'))
}

/// Port of `parseAlignments`.
pub fn parse_alignments(line: &str) -> Vec<Align> {
    parse_cells(line)
        .iter()
        .map(|cell| {
            let has_left = cell.starts_with(':');
            let has_right = cell.ends_with(':');
            if has_left && has_right {
                Align::Center
            } else if has_right {
                Align::Right
            } else {
                Align::Left
            }
        })
        .collect()
}

/// Port of `parseMarkdownTable`: header row, alignment row, body rows padded
/// (or truncated) to the header's cell count.
pub fn parse_markdown_table(text: &str) -> Option<ParsedTable> {
    let lines: Vec<&str> = text.split('\n').filter(|l| !l.trim().is_empty()).collect();
    if lines.len() < 2 {
        return None;
    }
    let headers = parse_cells(lines[0]);
    if headers.is_empty() {
        return None;
    }
    if !is_alignment_row(lines[1]) {
        return None;
    }
    let mut alignments = parse_alignments(lines[1]);
    while alignments.len() < headers.len() {
        alignments.push(Align::Left);
    }
    let header_cells: Vec<TableCell> = headers
        .iter()
        .enumerate()
        .map(|(i, content)| TableCell {
            content: content.clone(),
            align: alignments.get(i).copied().unwrap_or(Align::Left),
        })
        .collect();
    let mut rows = Vec::new();
    for line in &lines[2..] {
        let cells = parse_cells(line);
        let row: Vec<TableCell> = (0..headers.len())
            .map(|j| TableCell {
                content: cells.get(j).cloned().unwrap_or_default(),
                align: alignments.get(j).copied().unwrap_or(Align::Left),
            })
            .collect();
        rows.push(row);
    }
    Some(ParsedTable {
        headers: header_cells,
        rows,
        alignments,
    })
}

// ── Recognition helpers (block-scanner side) ──

/// Whether the line contains a `|` that is not `\|`-escaped — the minimum
/// for a line to participate in a table.
pub fn has_unescaped_pipe(text: &str) -> bool {
    let b = text.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'|' => return true,
            _ => i += 1,
        }
    }
    false
}

/// A valid table SEPARATOR row for recognition: charset-valid per the TS
/// `isAlignmentRow`, contains at least one pipe (so a bare `---` stays a
/// thematic break), and every cell matches `:?-+:?` (GFM delimiter cells).
pub fn is_separator_row(text: &str) -> bool {
    if !is_alignment_row(text) || !text.contains('|') {
        return false;
    }
    let cells = parse_cells(text);
    !cells.is_empty()
        && cells.iter().all(|cell| {
            let s = cell.strip_prefix(':').unwrap_or(cell);
            let s = s.strip_suffix(':').unwrap_or(s);
            !s.is_empty() && s.bytes().all(|b| b == b'-')
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_basic_table() {
        let t = parse_markdown_table("| A | B |\n|---|---|\n| 1 | 2 |").unwrap();
        assert_eq!(t.headers.len(), 2);
        assert_eq!(t.headers[0].content, "A");
        assert_eq!(t.rows.len(), 1);
        assert_eq!(t.rows[0][1].content, "2");
    }

    #[test]
    fn alignment_row_drives_cell_alignment() {
        let t = parse_markdown_table("| L | C | R |\n|:--|:-:|--:|\n| a | b | c |").unwrap();
        assert_eq!(
            t.alignments,
            vec![Align::Left, Align::Center, Align::Right]
        );
        assert_eq!(t.rows[0][2].align, Align::Right);
    }

    #[test]
    fn escaped_pipes_stay_inside_cells() {
        // `a \| b` is ONE cell containing a literal pipe (TS placeholder trick).
        assert_eq!(parse_cells("| a \\| b | c |"), vec!["a | b", "c"]);
        let t = parse_markdown_table(
            "| Expression | Result |\n|------------|--------|\n| `a \\| b` | a \\| b |",
        )
        .unwrap();
        assert_eq!(t.rows[0][0].content, "`a | b`");
        assert_eq!(t.rows[0][1].content, "a | b");
    }

    #[test]
    fn short_rows_pad_to_header_width() {
        let t = parse_markdown_table("| A | B |\n|---|---|\n| only |").unwrap();
        assert_eq!(t.rows[0].len(), 2);
        assert_eq!(t.rows[0][1].content, "");
    }

    #[test]
    fn no_separator_is_not_a_table() {
        assert!(parse_markdown_table("| A | B |\n| 1 | 2 |").is_none());
    }

    #[test]
    fn recognition_helpers() {
        assert!(has_unescaped_pipe("| A |"));
        assert!(!has_unescaped_pipe("a \\| b"));
        assert!(has_unescaped_pipe("a \\| b | c"));

        assert!(is_separator_row("|---|---|"));
        assert!(is_separator_row("|:-----|:------:|------:|"));
        assert!(is_separator_row("| --- |"));
        assert!(!is_separator_row("---")); // thematic break, not a separator
        assert!(!is_separator_row("| A | B |"));
        assert!(!is_separator_row("| : |")); // no dashes
        assert!(!is_separator_row(""));
    }

    #[test]
    fn single_column_table() {
        let t = parse_markdown_table("| A |\n|---|\n| 1 |").unwrap();
        assert_eq!(t.headers.len(), 1);
        assert_eq!(t.rows.len(), 1);
    }

    #[test]
    fn empty_cells_parse_as_empty_strings() {
        let t = parse_markdown_table("| A | B |\n|---|---|\n| | |").unwrap();
        assert_eq!(t.rows[0][0].content, "");
        assert_eq!(t.rows[0][1].content, "");
    }
}
