//! Tag parsing + validation. The canonical implementation of the tag rules,
//! projected to TypeScript through `crates/futo-notes-wasm`.
//!
//! Tag syntax: `#[a-z][a-z0-9_-]*` (≤ 50 chars after `#`), must follow
//! whitespace or start-of-line, must not sit inside a code fence or inline
//! code.
//!
//! **No regex engine at runtime.** Every pattern in this module is published
//! as a `*_PATTERN` constant (the spec) and implemented as a linear hand-scan
//! (the code), with a `#[cfg(test)]` differential test running the two against
//! each other. That started as a ReDoS fix — the tag pattern needs a
//! lookbehind, and a backtracking engine over a ~900 KB note pegged a core for
//! minutes — and the remaining three helpers followed for size: `fancy-regex`
//! is 95% of the wasm module this crate compiles into (1618 KB with it, 75 KB
//! without), which is the difference between the editor being able to call
//! these rules and having to keep its own copy of them. `fancy-regex` is now a
//! dev-dependency, used only by those differential tests.
//!
//! Offsets: `scan_tags` and `extract_header_tag_block` return **byte** offsets
//! (Rust UTF-8). The wasm projection converts them to the UTF-16 code-unit
//! offsets JavaScript and CodeMirror index by.

use std::borrow::Cow;

/// Maximum length of a tag name (after the `#`). Matches TS `MAX_TAG_LENGTH`.
pub const MAX_TAG_LENGTH: usize = 50;

/// The canonical *spec* of the tag grammar as a JavaScript-compatible regex
/// source. [`scan_tags`] is the *implementation* it is equivalent to (linear,
/// non-backtracking — see that function's docs for why the pattern is never
/// executed on a hot path). `packages/editor` builds its `TAG_REGEX` constant
/// from this string, so the constant is derived from Rust instead of retyped.
///
/// `tag_regex_pattern_agrees_with_scan` below locks the two together.
pub const TAG_REGEX_PATTERN: &str =
    r"(?:^|(?<=\s))#([a-zA-Z][a-zA-Z0-9_-]{0,49})(?=$|\s|[.,;:!?)}\]])";

/// JavaScript flags for [`TAG_REGEX_PATTERN`]: `g`lobal + `m`ultiline.
pub const TAG_REGEX_FLAGS: &str = "gm";

/// The character every tag match begins with. Published as data so a language
/// projection can skip the scan entirely for a document that contains none —
/// the common case for prose notes, and for every keystroke inside one.
/// `a_document_without_a_hash_has_no_tags` below is the proof.
pub const TAG_START: char = '#';

/// One [`TAG_REGEX_PATTERN`] match: the captured name and where it sits.
///
/// Offsets are **byte** offsets into the scanned `&str`. The TypeScript
/// projection converts them to UTF-16 code-unit offsets, which is the unit
/// CodeMirror document positions are measured in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagMatch {
    /// Byte offset of the `#`.
    pub start: usize,
    /// Byte offset just past the last name byte (exclusive).
    pub end: usize,
    /// Captured name WITHOUT the `#` (regex capture group 1).
    pub name: String,
}

/// A line consisting only of tags and whitespace, as a JavaScript regex
/// source. [`is_tag_only_line`] implements it; TS `TAG_LINE_RE` is the same
/// pattern. Locked by `tag_line_scan_agrees_with_pattern`.
pub const TAG_LINE_PATTERN: &str =
    r"^\s*#[a-zA-Z][a-zA-Z0-9_-]{0,49}(\s+#[a-zA-Z][a-zA-Z0-9_-]{0,49})*\s*$";

/// Inline code: a run of N backticks, the minimal non-backtick span, then the
/// same run again. [`inline_code_spans`] implements it. Locked by
/// `inline_code_scan_agrees_with_pattern`.
pub const INLINE_CODE_PATTERN: &str = r"(`+)([^`]*?)\1";

/// A fence line: ≤3 leading spaces, a run of ``` or ~~~, then the rest of the
/// line. [`fence_lines`] implements it. Locked by
/// `fence_line_scan_agrees_with_pattern`.
pub const FENCE_LINE_PATTERN: &str = r"(?m)^( {0,3})(`{3,}|~{3,})(.*)$";

/// True if `line` is nothing but tags and whitespace — [`TAG_LINE_PATTERN`].
///
/// `line` never contains a `\n` (callers split on it first), so the anchors
/// are just "start" and "end". The `{0,49}` cap needs no backtracking: a name
/// run longer than 50 leaves a name character where the pattern needs
/// whitespace or end, and every shorter alternative leaves one too.
fn is_tag_only_line(line: &str) -> bool {
    let mut chars = line.chars().peekable();

    // ^\s*
    while chars.peek().is_some_and(|c| c.is_whitespace()) {
        chars.next();
    }
    // The first #tag is mandatory.
    if !consume_tag_name(&mut chars) {
        return false;
    }
    // (\s+#tag)* \s*$
    loop {
        let mut separated = false;
        while chars.peek().is_some_and(|c| c.is_whitespace()) {
            chars.next();
            separated = true;
        }
        match chars.peek() {
            None => return true,
            // Trailing content with no whitespace separating it from the
            // previous tag can satisfy neither `\s+#tag` nor `\s*$`.
            Some(_) if !separated => return false,
            Some(_) => {
                if !consume_tag_name(&mut chars) {
                    return false;
                }
            }
        }
    }
}

/// Consume one `#[a-zA-Z][a-zA-Z0-9_-]{0,49}` from `chars`, or return false.
fn consume_tag_name(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> bool {
    if chars.next() != Some('#') {
        return false;
    }
    match chars.peek() {
        Some(c) if c.is_ascii_alphabetic() => {
            chars.next();
        }
        _ => return false,
    }
    let mut len = 1usize;
    while let Some(&c) = chars.peek() {
        if !(c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            break;
        }
        if len == MAX_TAG_LENGTH {
            // A 51st name character: the pattern can consume at most 50, and
            // whatever it stops at is a name char, never `\s` or end.
            return false;
        }
        chars.next();
        len += 1;
    }
    true
}

/// One [`FENCE_LINE_PATTERN`] match.
#[derive(Clone, Debug, PartialEq, Eq)]
struct FenceLine {
    /// Byte offset of the line start (the pattern's group-1 start).
    index: usize,
    /// Byte offset of the line's end, exclusive of the `\n` (the match end).
    end_of_line: usize,
    marker_char: u8,
    marker_len: usize,
    /// Whether the text after the marker is blank — a closing fence needs it.
    rest_blank: bool,
}

/// Every [`FENCE_LINE_PATTERN`] match in `content`, in document order.
///
/// One match per line at most, so this walks lines rather than positions.
/// The `{0,3}` indent is greedy-with-backtracking in the pattern, but every
/// retry lands on the same character: if a fence marker does not start within
/// the first three spaces it does not start at all.
fn fence_lines(content: &str) -> Vec<FenceLine> {
    let mut out = Vec::new();
    let end = content.len();
    let mut line_start = 0usize;
    loop {
        let line_end = content[line_start..]
            .find('\n')
            .map_or(end, |i| line_start + i);
        if let Some(fence) = parse_fence_line(content, line_start, line_end) {
            out.push(fence);
        }
        if line_end >= end {
            return out;
        }
        line_start = line_end + 1;
    }
}

fn parse_fence_line(content: &str, start: usize, end: usize) -> Option<FenceLine> {
    let bytes = content.as_bytes();
    let mut i = start;
    let mut indent = 0;
    while i < end && bytes[i] == b' ' && indent < 3 {
        i += 1;
        indent += 1;
    }
    let marker_char = match bytes.get(i) {
        Some(&b) if i < end && (b == b'`' || b == b'~') => b,
        _ => return None,
    };
    let marker_start = i;
    while i < end && bytes[i] == marker_char {
        i += 1;
    }
    let marker_len = i - marker_start;
    if marker_len < 3 {
        return None;
    }
    Some(FenceLine {
        index: start,
        end_of_line: end,
        marker_char,
        marker_len,
        rest_blank: content[i..end].trim().is_empty(),
    })
}

/// Byte ranges matched by [`INLINE_CODE_PATTERN`], non-overlapping and left to
/// right — what a regex engine's `find_iter` would yield.
///
/// This is the one pattern here whose backtracking is load-bearing, so the
/// scan reproduces it explicitly. At a run of `run` backticks the engine tries
/// the greedy opener first and shortens:
///
/// * `open == run` — the lazy middle walks forward to the next backtick run.
///   It can never cross one (backticks are excluded from `[^`]`), so that run
///   either closes the match or the attempt fails.
/// * `open < run` — the closer is the tail of the *same* run, with an empty
///   middle, which fits exactly when `run - open >= open`.
///
/// A run of 2 or more therefore always matches at `open == 1`; only a lone
/// unclosed backtick fails outright.
fn inline_code_spans(text: &str) -> Vec<(usize, usize)> {
    let bytes = text.as_bytes();
    let n = bytes.len();
    let mut out = Vec::new();
    let mut i = 0usize;
    while i < n {
        if bytes[i] != b'`' {
            i += 1;
            continue;
        }
        let run = backtick_run(bytes, i);
        let mut matched = None;
        for open in (1..=run).rev() {
            if open == run {
                let mut j = i + run;
                while j < n && bytes[j] != b'`' {
                    j += 1;
                }
                if j < n && backtick_run(bytes, j) >= open {
                    matched = Some(j + open);
                    break;
                }
            } else if run - open >= open {
                matched = Some(i + 2 * open);
                break;
            }
        }
        match matched {
            Some(end) => {
                out.push((i, end));
                i = end;
            }
            // No match starting here; the engine retries one position later.
            None => i += 1,
        }
    }
    out
}

/// Number of consecutive backticks starting at `from`.
fn backtick_run(bytes: &[u8], from: usize) -> usize {
    let mut j = from;
    while j < bytes.len() && bytes[j] == b'`' {
        j += 1;
    }
    j - from
}

/// Raw `TAG_REGEX` capture-group-1 values (tag names without `#`) in document
/// order, with whatever duplicates the pattern yields (`extract_tags` dedups
/// afterward). Exposed for conformance; also the per-line scan used internally.
///
/// LINEAR hand-scan, NOT a regex. It replaces the previous `fancy-regex`
/// pattern `(?m)(?:^|(?<=\s))#([a-zA-Z][a-zA-Z0-9_-]{0,49})(?=$|\s|[.,;:!?)}\]])`,
/// which — run through fancy-regex's backtracking VM via `captures_iter` —
/// was pathologically slow on large notes (a ~900 KB note pegged a core for
/// minutes), so the off-main note scan never finished and the list stayed
/// empty. This scan visits each byte O(1).
///
/// It is byte-for-byte equivalent to the pattern (locked by the
/// `tagRegexMatches` conformance fixtures) because the pattern admits NO
/// genuine backtracking: the name class `[a-zA-Z0-9_-]` is disjoint from the
/// terminator set (`\s` and `[.,;:!?)}\]]`), so the greedy `{0,49}` can only
/// satisfy the look-ahead at the natural end of the name run — a shorter name
/// is never valid when the maximal one isn't, and a run longer than 50 name
/// chars can never match (the char after any ≤50 prefix is itself a name
/// char, never a terminator). A match requires, at a `#`:
///   1. left boundary `(?:^|(?<=\s))`: start-of-string, or the preceding char
///      is `\s` (`(?m)^` after a newline is subsumed — `\n` is `\s`);
///   2. a name `[a-zA-Z][a-zA-Z0-9_-]{0,49}` (1..=50 chars);
///   3. right boundary `(?=$|\s|[.,;:!?)}\]])` (zero-width — not consumed).
/// `\s` is Unicode White_Space (`char::is_whitespace()`), which is what the
/// `regex`/`fancy-regex` `\s` resolved to.
pub fn tag_regex_matches(content: &str) -> Vec<String> {
    scan_tags(content).into_iter().map(|m| m.name).collect()
}

/// Every [`TAG_REGEX_PATTERN`] match — name **and byte position** — in
/// document order. [`tag_regex_matches`] is this with the positions dropped.
///
/// The editor needs the positions to place its live tag decorations, so this
/// is the function the wasm projection exposes as `scanTags`; keeping the
/// positions here (rather than re-deriving them in TypeScript) is what lets
/// the decoration path share this one implementation.
///
/// See [`tag_regex_matches`]'s history for why this is a hand-scan and not a
/// regex: the pattern needs a lookbehind, and running it through a
/// backtracking engine over a ~900 KB note pegged a core for minutes.
pub fn scan_tags(content: &str) -> Vec<TagMatch> {
    scan_tag_spans(content)
        .into_iter()
        .map(|(start, end)| TagMatch {
            // Names are ASCII, so `content[start + 1..end]` is a valid slice.
            name: content[start + 1..end].to_string(),
            start,
            end,
        })
        .collect()
}

/// [`scan_tags`] without the names — the canonical form of the scan;
/// `scan_tags` is the adapter that copies each name out.
///
/// Every name is exactly `content[start + 1..end]`
/// (`tag_names_are_the_slice_between_their_offsets`), so a caller that already
/// holds the document — the editor's live decorations, via the wasm
/// projection — never needs the copy, and a 10 KB note stops allocating one
/// `String` per tag on every keystroke.
pub fn scan_tag_spans(content: &str) -> Vec<(usize, usize)> {
    let bytes = content.as_bytes();
    let n = bytes.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        if bytes[i] != b'#' {
            i += 1;
            continue;
        }
        // (1) left boundary: start-of-string, or preceded by a whitespace char.
        if !(i == 0 || prev_char_is_whitespace(content, i)) {
            i += 1;
            continue;
        }
        // (2) name: first char [a-zA-Z], then up to 49 of [a-zA-Z0-9_-].
        let name_start = i + 1;
        if name_start >= n || !bytes[name_start].is_ascii_alphabetic() {
            i += 1;
            continue;
        }
        let mut j = name_start + 1;
        while j < n && is_tag_name_byte(bytes[j]) {
            j += 1;
        }
        // (3) length 1..=50 AND right boundary is EOS / \s / terminator punct.
        if (j - name_start) <= MAX_TAG_LENGTH && tag_right_boundary_ok(content, j) {
            out.push((i, j));
        }
        // No `#` lives inside a name run and the `#` at `i` is handled, so
        // resuming at `j` (the first non-name byte, always > `i`) skips no
        // candidate. On a match this is exactly where `captures_iter` would
        // resume — the zero-width look-ahead is not consumed.
        i = j;
    }
    out
}

/// True if the char ending immediately before byte index `i` is Unicode
/// whitespace — the `\s` in the tag pattern's `(?<=\s)`. `i` points at an
/// ASCII `#`, so it is a char boundary; we step back over any UTF-8
/// continuation bytes to the start of the preceding char. Caller guarantees
/// `i >= 1`.
fn prev_char_is_whitespace(s: &str, i: usize) -> bool {
    let bytes = s.as_bytes();
    let mut k = i - 1;
    while k > 0 && (bytes[k] & 0xC0) == 0x80 {
        k -= 1;
    }
    s[k..i].chars().next().is_some_and(char::is_whitespace)
}

/// A `[a-zA-Z0-9_-]` byte (a tag-name continuation char).
fn is_tag_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-'
}

/// The tag terminator look-ahead `(?=$|\s|[.,;:!?)}\]])` evaluated at byte
/// index `j` (a char boundary — the bytes before it are ASCII name chars).
fn tag_right_boundary_ok(s: &str, j: usize) -> bool {
    match s[j..].chars().next() {
        None => true, // end-of-string ($)
        Some(c) => {
            c.is_whitespace() || matches!(c, '.' | ',' | ';' | ':' | '!' | '?' | ')' | '}' | ']')
        }
    }
}

/// True if `name` (without `#`) is a valid tag name. Matches TS
/// `isValidTagName`: 1..=50 chars, `^[a-z][a-z0-9_-]*$`.
pub fn is_valid_tag_name(name: &str) -> bool {
    let len = name.chars().count();
    if len == 0 || len > MAX_TAG_LENGTH {
        return false;
    }
    let mut chars = name.chars();
    match chars.next() {
        Some(c) if c.is_ascii_lowercase() => {}
        _ => return false,
    }
    chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Normalize user-entered tag text to the canonical on-disk name. Matches TS
/// `normalizeTagName`: trim, strip leading `#`s, trim, lowercase, collapse
/// whitespace runs to a single `_`.
pub fn normalize_tag_name(name: &str) -> String {
    let stripped = name.trim().trim_start_matches('#').trim().to_lowercase();
    let mut out = String::with_capacity(stripped.len());
    let mut in_ws = false;
    for c in stripped.chars() {
        if c.is_whitespace() {
            if !in_ws {
                out.push('_');
                in_ws = true;
            }
        } else {
            out.push(c);
            in_ws = false;
        }
    }
    out
}

/// Blank out regions inside fenced code blocks (``` / ~~~) and inline code
/// (backticks), replacing them with spaces while preserving newlines and byte
/// offsets. Port of TS `stripCodeRegions`.
///
/// Returns `Cow::Borrowed` unchanged when the note contains no backtick at all
/// (no fences, no inline code) — the overwhelmingly common case for prose
/// notes. That fast path skips the two full-body copies (`bytes.to_vec()` +
/// the inline-pass result string) the general algorithm needs, which on a
/// multi-MB note is the difference between two megabyte allocations per scan
/// and none. The slow path below is byte-for-byte unchanged.
fn strip_code_regions(content: &str) -> Cow<'_, str> {
    // A code region can only exist if there is a backtick (inline code, and the
    // only fence markers that can interact with the TAG_REGEX terminator set).
    // `~~~` fences contain no tag-eligible `#...` differently than a plain line
    // would, but the reference still blanks them — so we must NOT short-circuit
    // on `~`-only content. We short-circuit only when there is no backtick AND
    // no tilde-fence marker.
    if !content.contains('`') && !content.contains('~') {
        return Cow::Borrowed(content);
    }
    Cow::Owned(strip_code_regions_full(content))
}

/// The full (allocating) `stripCodeRegions` port. Always correct; the public
/// `strip_code_regions` only calls this when a code marker is actually present.
fn strip_code_regions_full(content: &str) -> String {
    let bytes = content.as_bytes();
    let mut buf = bytes.to_vec();

    // ── Pass 1: fenced blocks ──
    let fence_lines = fence_lines(content);

    struct OpenFence {
        pos: usize,
        marker_char: u8,
        marker_len: usize,
    }
    let mut open_fences: Vec<OpenFence> = Vec::new();
    let mut regions: Vec<(usize, usize)> = Vec::new();
    for f in &fence_lines {
        if let Some(open) = open_fences.last() {
            // Closing fence: same char, at least as long, rest blank.
            if f.marker_char == open.marker_char && f.marker_len >= open.marker_len && f.rest_blank
            {
                regions.push((open.pos, f.end_of_line));
                open_fences.pop();
                continue;
            }
        }
        open_fences.push(OpenFence {
            pos: f.index,
            marker_char: f.marker_char,
            marker_len: f.marker_len,
        });
    }
    // Unclosed fences extend to end of document.
    for open in &open_fences {
        regions.push((open.pos, content.len()));
    }

    for (start, end) in regions {
        let end = end.min(buf.len());
        for b in buf.iter_mut().take(end).skip(start) {
            if *b != b'\n' {
                *b = b' ';
            }
        }
    }

    // `buf` only had non-newline bytes overwritten by spaces within
    // char-aligned ranges, so it is still valid UTF-8.
    let pass1 = String::from_utf8(buf).expect("strip pass1 stays valid UTF-8");

    // ── Pass 2: inline code (backtick runs) ──
    let mut result = String::with_capacity(pass1.len());
    let mut last = 0usize;
    for (start, end) in inline_code_spans(&pass1) {
        result.push_str(&pass1[last..start]);
        for c in pass1[start..end].chars() {
            result.push(if c == '\n' { '\n' } else { ' ' });
        }
        last = end;
    }
    result.push_str(&pass1[last..]);
    result
}

/// Extract all unique tags from note content, excluding tags inside code
/// blocks/fences. Returns canonical tags WITH the `#` prefix, in first-seen
/// order. Matches TS `extractTags`.
pub fn extract_tags(content: &str) -> Vec<String> {
    extract_tag_names(content)
        .into_iter()
        .map(|name| {
            let mut tag = String::with_capacity(name.len() + 1);
            tag.push('#');
            tag.push_str(&name);
            tag
        })
        .collect()
}

/// Same rule as [`extract_tags`] but returns the canonical tag names WITHOUT
/// the leading `#`, in first-seen order. This is the form `NoteMetadata.tags`
/// (the list/search display form) needs, so the scan path uses it directly
/// instead of building `#tag` strings only to strip the `#` back off per note.
pub fn extract_tag_names(content: &str) -> Vec<String> {
    let cleaned = strip_code_regions(content);
    let mut seen = std::collections::HashSet::new();
    let mut names = Vec::new();
    for raw in tag_regex_matches(&cleaned) {
        let name = normalize_tag_name(&raw);
        if seen.insert(name.clone()) {
            names.push(name);
        }
    }
    names
}

/// Result of `extract_header_tag_block`: the canonical tags and the byte
/// offset where the header block ends (including any trailing blank-line
/// separator).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeaderTagBlock {
    pub tags: Vec<String>,
    pub end_offset: usize,
}

/// Extract the contiguous run of tag-only lines at the very start of the note.
/// Matches TS `extractHeaderTagBlock` (offset in bytes; see module note).
pub fn extract_header_tag_block(content: &str) -> HeaderTagBlock {
    let bytes = content.as_bytes();
    let len = content.len();
    let mut tags = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut offset = 0usize;
    let mut cursor = 0usize;

    while cursor <= len {
        // indexOf('\n', cursor)
        let nl_idx = content[cursor..].find('\n').map(|i| cursor + i);
        let line_end = nl_idx.unwrap_or(len);
        let line = &content[cursor..line_end];
        if !is_tag_only_line(line) {
            break;
        }
        for name in tag_regex_matches(line) {
            let tag = format!("#{}", normalize_tag_name(&name));
            if seen.insert(tag.clone()) {
                tags.push(tag);
            }
        }
        offset = match nl_idx {
            Some(i) => i + 1,
            None => len,
        };
        match nl_idx {
            None => break,
            Some(_) => cursor = offset,
        }
    }

    if offset == 0 {
        return HeaderTagBlock {
            tags: Vec::new(),
            end_offset: 0,
        };
    }

    // Include a trailing blank line if present (the block is terminated by an
    // empty-line separator, not by a content line).
    if offset < len {
        let next_nl = content[offset..].find('\n').map(|i| offset + i);
        let trail_end = next_nl.unwrap_or(len);
        let only_blank = bytes[offset..trail_end]
            .iter()
            .all(|&b| b == 0x20 || b == 0x09 || b == 0x0d);
        if only_blank {
            offset = match next_nl {
                Some(i) => i + 1,
                None => len,
            };
        }
    }

    if offset > len {
        offset = len;
    }
    HeaderTagBlock {
        tags,
        end_offset: offset,
    }
}

#[cfg(test)]
mod tag_scan_tests {
    use super::*;
    use fancy_regex::Regex;
    use std::time::Instant;

    fn names(s: &str) -> Vec<String> {
        tag_regex_matches(s)
    }

    /// Inputs that exercise the three helper grammars: fences (plain, indented,
    /// over-indented, info strings, `~~~`, mismatched lengths, unclosed,
    /// nested), inline code (single/double/triple runs, unbalanced, spanning a
    /// newline, adjacent), and tag-only lines (single, multiple, trailing
    /// whitespace, 50/51-char names, non-tag content).
    ///
    /// The `*_agrees_with_pattern` tests below run each published pattern
    /// through `fancy-regex` over this corpus and require the hand-scan to
    /// produce identical results — that equivalence is the whole reason the
    /// patterns can be published as the spec while the scans do the work.
    const CORPUS: &[&str] = &[
        "",
        "plain prose with no markers",
        "#recipes #cooking\n#healthy\n\nbody",
        "#a #b\n#c\n#d\n\nContent",
        "  #indented #tags  ",
        "#tag\t \n\ncontent",
        "#a\nplain text\n#b",
        "no tags here\n#late",
        "#tag and words",
        "#tag#tag",
        "```\nfenced\n```",
        "```rust\nlet x = \"#nope\";\n```",
        "  ```\nindented fence\n  ```",
        "    ```\nover-indented, not a fence\n    ```",
        "~~~\ntilde fence\n~~~",
        "````\nlong open\n```\nstill open\n````",
        "```\nunclosed to EOF",
        "#outside\n\n```\n~~~\n#hidden\n~~~\n```\n\n#after",
        "#before\n````\n#hidden\nstill hidden",
        "``` info\nnot closed by an info line\n``` also info\n```",
        "text `code` more",
        "text ``#notatag`` and #yestag here",
        "```a` unbalanced",
        "`unclosed backtick",
        "``no close",
        "a `multi\nline` code",
        "`a``b`",
        "``` \n```",
        "#tag `#inline` #other",
    ];

    fn tag_line_corpus() -> Vec<String> {
        let mut lines: Vec<String> = CORPUS
            .iter()
            .flat_map(|s| s.split('\n'))
            .map(str::to_owned)
            .collect();
        lines.push(format!("#{}", "a".repeat(50)));
        lines.push(format!("#{}", "a".repeat(51)));
        lines.push(format!("#{} #b", "a".repeat(51)));
        lines.push("#a\u{00a0}#b".to_owned());
        lines.push("#a  #b   #c  ".to_owned());
        lines.push("#a #1bad".to_owned());
        lines
    }

    #[test]
    fn tag_line_scan_agrees_with_pattern() {
        let re = Regex::new(TAG_LINE_PATTERN).expect("TAG_LINE_PATTERN must compile");
        for line in tag_line_corpus() {
            assert_eq!(
                is_tag_only_line(&line),
                re.is_match(&line).unwrap_or(false),
                "TAG_LINE_PATTERN vs is_tag_only_line disagree on {line:?}"
            );
        }
    }

    #[test]
    fn inline_code_scan_agrees_with_pattern() {
        let re = Regex::new(INLINE_CODE_PATTERN).expect("INLINE_CODE_PATTERN must compile");
        for input in CORPUS {
            let via_regex: Vec<(usize, usize)> = re
                .find_iter(input)
                .flatten()
                .map(|m| (m.start(), m.end()))
                .collect();
            assert_eq!(
                inline_code_spans(input),
                via_regex,
                "INLINE_CODE_PATTERN vs inline_code_spans disagree on {input:?}"
            );
        }
    }

    #[test]
    fn fence_line_scan_agrees_with_pattern() {
        let re = Regex::new(FENCE_LINE_PATTERN).expect("FENCE_LINE_PATTERN must compile");
        for input in CORPUS {
            let via_regex: Vec<FenceLine> = re
                .captures_iter(input)
                .flatten()
                .map(|caps| {
                    let whole = caps.get(0).unwrap();
                    let indent = caps.get(1).unwrap();
                    let marker = caps.get(2).unwrap();
                    let rest = caps.get(3).unwrap();
                    FenceLine {
                        index: indent.start(),
                        end_of_line: whole.end(),
                        marker_char: marker.as_str().as_bytes()[0],
                        marker_len: marker.as_str().len(),
                        rest_blank: rest.as_str().trim().is_empty(),
                    }
                })
                .collect();
            assert_eq!(
                fence_lines(input),
                via_regex,
                "FENCE_LINE_PATTERN vs fence_lines disagree on {input:?}"
            );
        }
    }

    /// `TAG_REGEX_PATTERN` is published as the canonical spec of the tag
    /// grammar and is what `packages/editor` builds its `TAG_REGEX` from, so
    /// it must stay equivalent to the hand-scan that actually implements it.
    /// Executed here through `fancy-regex` (small inputs only — this is
    /// exactly the backtracking engine the hot path avoids).
    #[test]
    fn tag_regex_pattern_agrees_with_scan() {
        assert_eq!(TAG_REGEX_FLAGS, "gm");
        // `g` is iteration (captures_iter) and `m` is the inline `(?m)`.
        let re = Regex::new(&format!("(?m){TAG_REGEX_PATTERN}"))
            .expect("TAG_REGEX_PATTERN must be a valid regex");
        for input in [
            "#recipes #cooking",
            "#123 #a1 #Z",
            "#meal-prep #to_do",
            "# heading\n## heading2",
            "#tag\n#another",
            "example.com#section foo#bar",
            "(#tag)",
            "#tag.",
            "#tag@x",
            "word#tag",
            "a\u{00a0}#tag\u{00a0}b",
            &format!("#{} ", "a".repeat(50)),
            &format!("#{} ", "a".repeat(51)),
        ] {
            let via_regex: Vec<String> = re
                .captures_iter(input)
                .flatten()
                .map(|c| c.get(1).expect("group 1").as_str().to_string())
                .collect();
            assert_eq!(
                tag_regex_matches(input),
                via_regex,
                "scan and TAG_REGEX_PATTERN disagree on {input:?}"
            );
        }
    }

    /// `scan_tags` positions must actually bracket the captured name, since
    /// the editor turns them into CodeMirror decoration ranges.
    #[test]
    fn scan_tags_offsets_bracket_the_name() {
        let content = "intro #alpha then #beta-2, done";
        let matches = scan_tags(content);
        assert_eq!(matches.len(), 2);
        for m in &matches {
            assert_eq!(&content[m.start..m.start + 1], "#");
            assert_eq!(&content[m.start + 1..m.end], m.name);
        }
    }

    #[test]
    fn matches_basic_and_adjacent() {
        assert_eq!(names("#hello"), vec!["hello"]);
        // start-of-string and after-whitespace; adjacency must both match (the
        // boundaries are zero-width, so the shared space isn't consumed).
        assert_eq!(names("#a #b"), vec!["a", "b"]);
        // start-of-line via (?m)^ (subsumed by "preceded by \n").
        assert_eq!(names("x\n#tag"), vec!["tag"]);
        // not preceded by whitespace ⇒ no match.
        assert!(names("word#tag").is_empty());
        assert!(names("##tag").is_empty());
    }

    #[test]
    fn terminators_and_punctuation() {
        // Right-boundary terminators. Each `#` has a valid LEFT boundary (a
        // leading space) so we isolate the terminator behavior.
        for (input, want) in [
            ("#tag.", "tag"),
            ("#tag,", "tag"),
            (" #tag)", "tag"),
            ("#tag!", "tag"),
            ("#tag?", "tag"),
            ("#tag]", "tag"),
            ("#tag}", "tag"),
        ] {
            assert_eq!(names(input), vec![want], "input={input:?}");
        }
        // The `#` must follow whitespace or line-start: `(#tag)` has `#` after
        // `(`, so per `(?:^|(?<=\s))` it does NOT match (matches the TS rule).
        assert!(names("(#tag)").is_empty());
        // a non-terminator, non-name char right after the name ⇒ no match
        // (the look-ahead fails and no shorter name is valid).
        assert!(names("#tag@x").is_empty());
        assert!(names("#tag/x").is_empty());
        // hyphen/underscore/digits are name chars.
        assert_eq!(names("#a-b_c1 "), vec!["a-b_c1"]);
    }

    #[test]
    fn length_cap_50() {
        let n50: String = format!("#{}", "a".repeat(50));
        assert_eq!(names(&n50), vec!["a".repeat(50)]);
        // 51 name chars: greedy matches 50, char #51 is a name char (not a
        // terminator) ⇒ look-ahead fails for every length ⇒ no match.
        let n51: String = format!("#{} ", "a".repeat(51));
        assert!(names(&n51).is_empty(), "51-char run must not match");
    }

    #[test]
    fn first_char_must_be_letter() {
        assert!(names("#1tag").is_empty());
        assert!(names("#-tag").is_empty());
        assert!(names("#_tag").is_empty());
    }

    #[test]
    fn unicode_whitespace_boundary() {
        // U+00A0 NBSP is Unicode White_Space, so it satisfies both (?<=\s)
        // (left) and the look-ahead (right).
        assert_eq!(names("a\u{00a0}#tag\u{00a0}b"), vec!["tag"]);
    }

    // Regression for the catastrophic-backtracking hang: a ~1 MB note must
    // extract in well under a second. The old fancy-regex `captures_iter`
    // pegged a core for MINUTES on the real ~900 KB note, which left the
    // off-main iOS note scan permanently incomplete (list stuck empty).
    #[test]
    fn large_note_extracts_fast_and_correct() {
        // Markdown-ish block: headers, prose with `#`, punctuation, and one
        // real tag — the kind of content that triggered the blow-up.
        let block = "### A Heading With Words\n\nSome prose, with punctuation; \
            and the #realtag here. More text: see section #3 and item #b? Yes.\n\n";
        let big = block.repeat(10_000); // ~1.2 MB (larger than the real culprit)
        assert!(big.len() > 1_000_000);

        let t = Instant::now();
        let tags = extract_tags(&big);
        let elapsed = t.elapsed();

        assert!(
            tags.contains(&"#realtag".to_string()),
            "should still find the real tag"
        );
        // `#3` (digit-led) and `#b?` are valid/invalid per the rules; the point
        // is it COMPLETES. Linear scan ⇒ a few ms; the old code ⇒ minutes.
        assert!(
            elapsed.as_secs() < 3,
            "tag extraction on a ~1 MB note must be fast (was {elapsed:?}); \
             a regression here means catastrophic backtracking is back"
        );
    }

    /// A deterministic corpus of tag-shaped documents, reused by the
    /// projection-invariant tests below.
    fn tag_scan_corpus() -> Vec<String> {
        let mut out: Vec<String> = [
            "",
            "no tags here at all",
            "#recipes #cooking",
            "#123 #a1 #Z",
            "#meal-prep #to_do",
            "# heading\n## heading2",
            "#tag\n#another",
            "example.com#section foo#bar",
            "\u{1f389} note body #alpha and \u{1f38a} #beta",
            "caf\u{e9} #r\u{e9}sum\u{e9} #plain",
            "`#code` #real ```\n#fenced\n``` #after",
            "#a.b, #c; #d) #e]",
            "#trailing",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        out.push(format!("#{} #ok", "x".repeat(MAX_TAG_LENGTH)));
        out.push(format!("#{} #ok", "x".repeat(MAX_TAG_LENGTH + 1)));
        out
    }

    /// The wasm projection returns tag OFFSETS only and lets JavaScript slice
    /// the name out of the document it already holds — so the name has to be
    /// exactly the text between the `#` and the match end, with no
    /// normalization applied.
    #[test]
    fn tag_names_are_the_slice_between_their_offsets() {
        for content in tag_scan_corpus() {
            for m in scan_tags(&content) {
                assert_eq!(&content[m.start + 1..m.end], m.name, "{content:?}");
                assert_eq!(&content[m.start..m.start + 1], "#", "{content:?}");
            }
        }
    }

    /// The editor's fast-path guard skips the whole boundary when a document
    /// contains no [`TAG_START`]. Sound because every match begins with one.
    #[test]
    fn a_document_without_a_hash_has_no_tags() {
        assert!(TAG_REGEX_PATTERN.contains(TAG_START));
        for content in tag_scan_corpus() {
            if !content.contains(TAG_START) {
                assert!(scan_tags(&content).is_empty(), "{content:?}");
                assert!(extract_tags(&content).is_empty(), "{content:?}");
            }
            for m in scan_tags(&content) {
                assert!(content[m.start..].starts_with(TAG_START), "{content:?}");
            }
        }
        for content in ["", "plain prose", "a\nb\tc", "\u{1f389} emoji"] {
            assert!(!content.contains(TAG_START));
            assert!(scan_tags(content).is_empty());
            assert!(extract_tags(content).is_empty());
        }
    }

    /// `extractTags` crosses the boundary as one newline-joined block, which is
    /// only unambiguous because a canonical tag is `#` plus name characters.
    #[test]
    fn extracted_tags_never_contain_a_newline() {
        for content in tag_scan_corpus() {
            for tag in extract_tags(&content) {
                assert!(tag.starts_with('#'), "{tag:?}");
                assert!(
                    tag[1..]
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'),
                    "{tag:?} is not spelled with tag-name characters"
                );
            }
        }
    }
}
