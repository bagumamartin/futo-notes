//! Inline span parser over one line of block text: code spans first
//! (backtick-run matching, which masks their interior from everything else),
//! then emphasis/strong/strikethrough via the CommonMark delimiter-stack
//! algorithm ("process emphasis", spec appendix), with backslash escapes.
//!
//! Offsets are BYTE offsets within the input text. Marker ranges are
//! recorded separately from the span range so conceal + reveal can act on
//! markers only.
//!
//! Deliberate divergences from vanilla CommonMark (fixture/Lezer-driven):
//! - Input is ONE LINE: inline constructs never span soft line breaks
//!   (`markdown-spec/cases/13-adversarial` `emphasis-at-line-boundary`
//!   expects the markers to stay literal).
//! - Strikethrough delimiters are runs of EXACTLY two tildes (Lezer's GFM
//!   extension; pulldown-cmark also accepts single `~`).
//! - Flanking punctuation is ASCII-only (the corpus is ASCII; CommonMark
//!   0.30 uses Unicode categories).

use std::ops::Range;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InlineKind {
    Code,
    Emphasis,
    Strong,
    Strikethrough,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineSpan {
    /// Full span including both markers.
    pub range: Range<usize>,
    pub open_marker: Range<usize>,
    pub close_marker: Range<usize>,
    pub kind: InlineKind,
}

impl InlineSpan {
    /// The text between the markers.
    pub fn content(&self) -> Range<usize> {
        self.open_marker.end..self.close_marker.start
    }
}

/// A bare/`<...>`-wrapped URL autolink located by [`find_autolinks`]. `range`
/// is the visible URL text (byte offsets into the input line); `url` is the
/// click target with `www.` normalized to `https://…`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Autolink {
    pub range: Range<usize>,
    pub url: String,
}

fn is_word_byte(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

/// A char that ends the URL body: whitespace or `<>()` (matches the
/// `[^\s<>()]` class in the desktop `PLAIN_URL_REGEX`).
fn is_url_stop(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n' | b'<' | b'>' | b'(' | b')')
}

/// Trailing punctuation that cannot be the LAST char of an autolink
/// (`[^\s<>().,!?;:]` final class): a `.`/`,`/`!`/`?`/`;`/`:` at the end is
/// sentence punctuation, not part of the URL.
fn is_trailing_punct(c: u8) -> bool {
    matches!(c, b'.' | b',' | b'!' | b'?' | b';' | b':')
}

/// The URL scheme prefix length at `bytes[i..]` (`https://`, `http://`, or
/// `www.`), or `None`. Byte comparison (never slices `str`, so it's safe at
/// any offset, including mid-UTF-8); case-sensitive, matching the desktop
/// regex. Prefixes are ASCII, so a hit only lands on a char boundary.
fn url_prefix_len(bytes: &[u8], i: usize) -> Option<usize> {
    for p in [b"https://".as_slice(), b"http://", b"www."] {
        if bytes[i..].starts_with(p) {
            return Some(p.len());
        }
    }
    None
}

/// Bare and `<…>`-wrapped autolinks (`https://…`, `http://…`, `www.…`), a
/// faithful port of the desktop `PLAIN_URL_REGEX`
/// (`\b(?:https?://|www\.)[^\s<>()]+[^\s<>().,!?;:]`). Angle brackets are not
/// part of the match — `<https://x>` yields the inner URL — and a bare email
/// is not an autolink (the desktop plugin only styles scheme/`www.` URLs).
/// Code masking is the CALLER's job (like the other inline rules).
pub fn find_autolinks(text: &str) -> Vec<Autolink> {
    let b = text.as_bytes();
    let n = b.len();
    let mut out = Vec::new();
    let mut i = 0;
    while i < n {
        let Some(plen) = url_prefix_len(b, i) else {
            i += 1;
            continue;
        };
        // `\b`: a word char must not precede the prefix's first char.
        if i > 0 && is_word_byte(b[i - 1]) {
            i += 1;
            continue;
        }
        let body_start = i + plen;
        let mut j = body_start;
        while j < n && !is_url_stop(b[j]) {
            j += 1;
        }
        // Strip trailing sentence punctuation; require ≥1 body char plus a
        // non-punct final char (the `[^\s<>()]+[^\s<>().,!?;:]` tail).
        let mut end = j;
        while end > body_start && is_trailing_punct(b[end - 1]) {
            end -= 1;
        }
        if end < body_start + 2 {
            i = (i + plen).max(i + 1);
            continue;
        }
        let matched = &text[i..end];
        let url = if matched.starts_with("www.") {
            format!("https://{matched}")
        } else {
            matched.to_string()
        };
        out.push(Autolink {
            range: i..end,
            url,
        });
        i = end;
    }
    out
}

#[derive(Debug)]
struct Delim {
    ch: u8,
    /// Remaining (unconsumed) delimiter chars occupy `lo..hi`. Openers are
    /// consumed from the `hi` end, closers from the `lo` end, so emitted
    /// marker ranges hug the content (`***a***` → strong markers inside,
    /// emphasis markers outside).
    lo: usize,
    hi: usize,
    orig_len: usize,
    can_open: bool,
    can_close: bool,
    active: bool,
}

fn is_punct(c: char) -> bool {
    c.is_ascii_punctuation()
}

/// Left/right flanking per CommonMark. `before`/`after` are the chars
/// around the whole delimiter run; `None` (start/end of line) counts as
/// whitespace.
fn flanking(before: Option<char>, after: Option<char>) -> (bool, bool) {
    let before_ws = before.map_or(true, char::is_whitespace);
    let after_ws = after.map_or(true, char::is_whitespace);
    let before_punct = before.is_some_and(is_punct);
    let after_punct = after.is_some_and(is_punct);
    let left = !after_ws && (!after_punct || before_ws || before_punct);
    let right = !before_ws && (!before_punct || after_ws || after_punct);
    (left, right)
}

pub fn parse_inline(text: &str) -> Vec<InlineSpan> {
    let b = text.as_bytes();
    let n = b.len();

    // ── Pass 1: escapes + code spans, one left-to-right walk ──
    // A backtick run opens a code span iff a later run of EXACTLY the same
    // length exists; escapes do not apply inside code spans (and cannot
    // stop a closer), so the closer scan is raw.
    let mut escaped = vec![false; n];
    let mut spans: Vec<InlineSpan> = Vec::new();
    let mut i = 0;
    while i < n {
        match b[i] {
            b'\\' if i + 1 < n && b[i + 1].is_ascii_punctuation() => {
                escaped[i + 1] = true;
                i += 2;
            }
            b'`' => {
                let mut j = i;
                while j < n && b[j] == b'`' {
                    j += 1;
                }
                let run = j - i;
                let mut k = j;
                let mut close = None;
                while k < n {
                    if b[k] == b'`' {
                        let s = k;
                        while k < n && b[k] == b'`' {
                            k += 1;
                        }
                        if k - s == run {
                            close = Some(s);
                            break;
                        }
                    } else {
                        k += 1;
                    }
                }
                match close {
                    Some(s) => {
                        spans.push(InlineSpan {
                            range: i..s + run,
                            open_marker: i..j,
                            close_marker: s..s + run,
                            kind: InlineKind::Code,
                        });
                        i = s + run;
                    }
                    None => i = j,
                }
            }
            _ => i += 1,
        }
    }
    let code_end = spans.len();
    let in_code =
        |pos: usize| spans[..code_end].iter().any(|c| c.range.contains(&pos));

    // ── Pass 2: delimiter runs outside code spans ──
    let mut delims: Vec<Delim> = Vec::new();
    let mut i = 0;
    while i < n {
        let c = b[i];
        if (c == b'*' || c == b'_' || c == b'~') && !escaped[i] && !in_code(i) {
            let start = i;
            let mut j = i;
            while j < n && b[j] == c && !escaped[j] && !in_code(j) {
                j += 1;
            }
            let len = j - start;
            let before = text[..start].chars().next_back();
            let after = text[j..].chars().next();
            let (left, right) = flanking(before, after);
            let (can_open, can_close) = match c {
                b'*' => (left, right),
                // `_` intraword forbidden.
                b'_' => (
                    left && (!right || before.is_some_and(is_punct)),
                    right && (!left || after.is_some_and(is_punct)),
                ),
                // `~~` only; other tilde run lengths are literal text.
                _ => {
                    if len != 2 {
                        i = j;
                        continue;
                    }
                    (left, right)
                }
            };
            if can_open || can_close {
                delims.push(Delim {
                    ch: c,
                    lo: start,
                    hi: j,
                    orig_len: len,
                    can_open,
                    can_close,
                    active: true,
                });
            }
            i = j;
        } else {
            i += text[i..].chars().next().map_or(1, char::len_utf8);
        }
    }

    // ── Pass 3: "process emphasis" (CommonMark spec appendix) ──
    // openers_bottom keyed by (char, closer orig_len % 3, closer can_open).
    let mut openers_bottom: std::collections::HashMap<(u8, usize, bool), isize> =
        std::collections::HashMap::new();
    let mut closer_ix = 0usize;
    while closer_ix < delims.len() {
        if !delims[closer_ix].active || !delims[closer_ix].can_close {
            closer_ix += 1;
            continue;
        }
        let ch = delims[closer_ix].ch;
        let c_orig = delims[closer_ix].orig_len;
        let c_can_open = delims[closer_ix].can_open;
        let key = (ch, c_orig % 3, c_can_open);
        let floor = *openers_bottom.get(&key).unwrap_or(&-1);
        let mut opener: Option<usize> = None;
        let mut j = closer_ix as isize - 1;
        while j > floor {
            let d = &delims[j as usize];
            if d.active && d.can_open && d.ch == ch {
                // Rule of 3: a delimiter that can both open and close
                // cannot pair when the run lengths sum to a multiple of 3,
                // unless both are themselves multiples of 3.
                let odd = (c_can_open || d.can_close)
                    && (d.orig_len + c_orig) % 3 == 0
                    && !(d.orig_len % 3 == 0 && c_orig % 3 == 0);
                if !odd {
                    opener = Some(j as usize);
                    break;
                }
            }
            j -= 1;
        }
        match opener {
            Some(o) => {
                let k = if ch == b'~' {
                    2
                } else if delims[o].hi - delims[o].lo >= 2
                    && delims[closer_ix].hi - delims[closer_ix].lo >= 2
                {
                    2
                } else {
                    1
                };
                let open_marker = delims[o].hi - k..delims[o].hi;
                let close_marker = delims[closer_ix].lo..delims[closer_ix].lo + k;
                spans.push(InlineSpan {
                    range: open_marker.start..close_marker.end,
                    open_marker,
                    close_marker,
                    kind: match (ch, k) {
                        (b'~', _) => InlineKind::Strikethrough,
                        (_, 2) => InlineKind::Strong,
                        _ => InlineKind::Emphasis,
                    },
                });
                for m in o + 1..closer_ix {
                    delims[m].active = false;
                }
                delims[o].hi -= k;
                if delims[o].hi == delims[o].lo {
                    delims[o].active = false;
                }
                delims[closer_ix].lo += k;
                if delims[closer_ix].lo == delims[closer_ix].hi {
                    delims[closer_ix].active = false;
                    closer_ix += 1;
                }
            }
            None => {
                openers_bottom.insert(key, closer_ix as isize - 1);
                if !c_can_open {
                    delims[closer_ix].active = false;
                }
                closer_ix += 1;
            }
        }
    }

    spans.sort_by(|a, b| {
        a.range
            .start
            .cmp(&b.range.start)
            .then(b.range.end.cmp(&a.range.end))
    });
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds_and_contents(text: &str) -> Vec<(InlineKind, String)> {
        parse_inline(text)
            .iter()
            .map(|s| (s.kind, text[s.content()].to_string()))
            .collect()
    }

    #[test]
    fn basic_emphasis_strong_strike_code() {
        assert_eq!(
            kinds_and_contents("This is *italic text* here."),
            vec![(InlineKind::Emphasis, "italic text".into())]
        );
        assert_eq!(
            kinds_and_contents("This is **bold text** here."),
            vec![(InlineKind::Strong, "bold text".into())]
        );
        assert_eq!(
            kinds_and_contents("This is ~~strikethrough~~ text."),
            vec![(InlineKind::Strikethrough, "strikethrough".into())]
        );
        assert_eq!(
            kinds_and_contents("Use `inline code` for snippets."),
            vec![(InlineKind::Code, "inline code".into())]
        );
    }

    #[test]
    fn triple_star_nests_strong_inside_emphasis() {
        let spans = parse_inline("This is ***bold italic*** here.");
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].kind, InlineKind::Emphasis);
        assert_eq!(spans[0].range, 8..25);
        assert_eq!(spans[1].kind, InlineKind::Strong);
        assert_eq!(spans[1].range, 9..24);
    }

    #[test]
    fn double_backtick_code_masks_single_backtick() {
        assert_eq!(
            kinds_and_contents("Use ``backticks ` inside code`` here."),
            vec![(InlineKind::Code, "backticks ` inside code".into())]
        );
    }

    #[test]
    fn code_span_masks_emphasis() {
        assert_eq!(
            kinds_and_contents("`*not em*`"),
            vec![(InlineKind::Code, "*not em*".into())]
        );
    }

    #[test]
    fn space_flanked_markers_do_not_match() {
        assert_eq!(kinds_and_contents("** not bold ** really"), vec![]);
        assert_eq!(kinds_and_contents("* not italic * really"), vec![]);
    }

    #[test]
    fn unclosed_markers_stay_literal() {
        assert_eq!(kinds_and_contents("**bold without closing"), vec![]);
        assert_eq!(kinds_and_contents("*italic without closing"), vec![]);
        assert_eq!(kinds_and_contents("~~strike without closing"), vec![]);
        assert_eq!(kinds_and_contents("`code without closing"), vec![]);
    }

    #[test]
    fn underscore_intraword_forbidden_star_allowed() {
        assert_eq!(kinds_and_contents("foo_bar_baz"), vec![]);
        assert_eq!(
            kinds_and_contents("foo*bar*baz"),
            vec![(InlineKind::Emphasis, "bar".into())]
        );
    }

    #[test]
    fn escapes_disable_delimiters() {
        assert_eq!(kinds_and_contents("\\*\\*not bold\\*\\*"), vec![]);
        assert_eq!(kinds_and_contents("\\`not code\\`"), vec![]);
        assert_eq!(
            kinds_and_contents("\\**em*"),
            vec![(InlineKind::Emphasis, "em".into())]
        );
    }

    #[test]
    fn degenerate_runs_stay_literal() {
        assert_eq!(kinds_and_contents("****"), vec![]);
        assert_eq!(kinds_and_contents("**"), vec![]);
        assert_eq!(kinds_and_contents("``"), vec![]);
    }

    #[test]
    fn adjacent_spans() {
        assert_eq!(
            kinds_and_contents("*first* and *second*"),
            vec![
                (InlineKind::Emphasis, "first".into()),
                (InlineKind::Emphasis, "second".into()),
            ]
        );
        assert_eq!(parse_inline("`one` and `two` and `three`").len(), 3);
    }

    #[test]
    fn strike_allows_nested_strong() {
        let spans = parse_inline("~~strikethrough with **bold** inside~~");
        assert_eq!(spans[0].kind, InlineKind::Strikethrough);
        assert_eq!(spans[1].kind, InlineKind::Strong);
        assert_eq!(spans[1].content(), 23..27);
    }

    #[test]
    fn tilde_runs_other_than_two_are_literal() {
        assert_eq!(kinds_and_contents("~x~"), vec![]);
        assert_eq!(kinds_and_contents("~~~x~~~"), vec![]);
    }

    // ── Autolinks (divergence D3) ──

    fn autolinks(text: &str) -> Vec<(String, String)> {
        find_autolinks(text)
            .into_iter()
            .map(|a| (text[a.range].to_string(), a.url))
            .collect()
    }

    #[test]
    fn autolink_bare_http_and_https() {
        assert_eq!(
            autolinks("Visit https://example.com directly."),
            vec![("https://example.com".into(), "https://example.com".into())]
        );
        assert_eq!(
            autolinks("see http://a.co here"),
            vec![("http://a.co".into(), "http://a.co".into())]
        );
    }

    #[test]
    fn autolink_www_is_normalized_to_https() {
        assert_eq!(
            autolinks("Try www.example.com today."),
            vec![("www.example.com".into(), "https://www.example.com".into())]
        );
    }

    #[test]
    fn autolink_angle_wrapped_url_excludes_brackets() {
        // `<https://x>`: the match is the inner URL; angle brackets stop it.
        assert_eq!(
            autolinks("Visit <https://example.com> please."),
            vec![("https://example.com".into(), "https://example.com".into())]
        );
    }

    #[test]
    fn autolink_strips_trailing_sentence_punctuation() {
        assert_eq!(autolinks("end https://x.com.")[0].0, "https://x.com");
        assert_eq!(autolinks("q https://x.com?")[0].0, "https://x.com");
        assert_eq!(autolinks("(https://x.com)")[0].0, "https://x.com"); // paren stops it
    }

    #[test]
    fn autolink_multiple_on_one_line() {
        let a = autolinks("See https://a.com and https://b.com both.");
        assert_eq!(a.len(), 2);
        assert_eq!(a[0].0, "https://a.com");
        assert_eq!(a[1].0, "https://b.com");
    }

    #[test]
    fn autolink_word_boundary_and_email_rejected() {
        // No word boundary before the scheme, and bare emails are not autolinks.
        assert_eq!(autolinks("xhttps://nope.com"), vec![]);
        assert_eq!(autolinks("mail user@example.com now"), vec![]);
    }

    // ── pulldown-cmark oracle ──
    // Compare full span ranges (markers included) for em/strong/strike/code
    // against pulldown-cmark on tricky single-line strings. Divergences are
    // allowed only where fixtures demand CM6/Lezer behavior; each such case
    // lives in `ORACLE_DIVERGENCES` with the reason.
    mod oracle {
        use super::*;
        use pulldown_cmark::{Event, Options, Parser, Tag};

        fn ours(text: &str) -> Vec<(InlineKind, Range<usize>)> {
            let mut v: Vec<_> = parse_inline(text)
                .into_iter()
                .map(|s| (s.kind, s.range))
                .collect();
            v.sort_by_key(|(_, r)| (r.start, r.end));
            v
        }

        fn oracle(text: &str) -> Vec<(InlineKind, Range<usize>)> {
            let parser =
                Parser::new_ext(text, Options::ENABLE_STRIKETHROUGH).into_offset_iter();
            let mut v = Vec::new();
            for (event, range) in parser {
                match event {
                    Event::Start(Tag::Emphasis) => v.push((InlineKind::Emphasis, range)),
                    Event::Start(Tag::Strong) => v.push((InlineKind::Strong, range)),
                    Event::Start(Tag::Strikethrough) => {
                        v.push((InlineKind::Strikethrough, range))
                    }
                    Event::Code(_) => v.push((InlineKind::Code, range)),
                    _ => {}
                }
            }
            v.sort_by_key(|(_, r)| (r.start, r.end));
            v
        }

        const CORPUS: &[&str] = &[
            "*foo bar*",
            "a * foo bar*",
            "* not italic * really",
            "** not bold ** really",
            "foo*bar*baz",
            "foo_bar_baz",
            "_foo_",
            "5_6_78",
            "**foo, *bar*, baz**",
            "*foo**bar**baz*",
            "***strong em***",
            "***bold** in em*",
            "*em **strong***",
            "**bold *em* bold**",
            "*abc**def***",
            "**foo*",
            "*foo**",
            "*italic **and bold* hmm**",
            "**bold *italic** not italic*",
            "~~strike~~",
            "~~a **b** c~~",
            "`code`",
            "``a `b` c``",
            "`*not em*`",
            "**a `b**` c",
            "\\*not em\\*",
            "\\**em*",
            "****",
            "**",
            "``",
            "*a* **b** *c* **d** *e*",
            "a**\"b\"**c",
            "*(bold)* test",
            "un*frigging*believable",
            "*foo*bar",
            "_foo bar _",
            "_(_foo_)_",
            "*(*foo*)*",
        ];

        /// Cases where Lezer/fixture behavior intentionally differs from
        /// pulldown-cmark. (None yet — single-tilde and multi-line inputs
        /// are excluded from the corpus instead, see module docs.)
        const ORACLE_DIVERGENCES: &[&str] = &[];

        #[test]
        fn matches_pulldown_cmark_on_corpus() {
            let mut failures = Vec::new();
            for &text in CORPUS {
                if ORACLE_DIVERGENCES.contains(&text) {
                    continue;
                }
                let mine = ours(text);
                let theirs = oracle(text);
                if mine != theirs {
                    failures.push(format!(
                        "{text:?}:\n  ours:   {mine:?}\n  oracle: {theirs:?}"
                    ));
                }
            }
            assert!(failures.is_empty(), "{}", failures.join("\n"));
        }
    }
}
