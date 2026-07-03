//! Markdown-spec fixture conformance harness.
//!
//! Loads the SAME YAML corpus the Playwright runner uses
//! (`markdown-spec/cases/**`, canonical schema in `markdown-spec/schema.ts`)
//! and drives the editor's pure layers headlessly. The CM6 class names in
//! `expect.decorations[].class` are mapped to native decoration kinds via a
//! translation table as those layers land (M-E2+).
//!
//! Milestone gates: M-E1 = corpus loads + movement subset; M-E2 = cats
//! 01–03; M-E3 = 04–06, 08, 09, 14; M-E4 = all 268.

use serde::Deserialize;
use std::path::{Path, PathBuf};

// ── Schema mirror of markdown-spec/schema.ts ──

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct SpecCase {
    pub name: String,
    pub complexity: u32,
    pub markdown: String,
    /// Distinguishes `cursor: null` (explicitly blurred) from an absent
    /// field: `None` = absent, `Some(None)` = blurred.
    #[serde(default, deserialize_with = "deserialize_double_option")]
    pub cursor: Option<Option<CursorPosition>>,
    #[serde(default)]
    pub start_cursor: Option<CursorPosition>,
    #[serde(default)]
    pub moves: Option<Vec<CursorMove>>,
    #[serde(default)]
    pub require_wrapped_start_line: Option<bool>,
    #[serde(default)]
    pub checkpoints: Option<Vec<CursorCheckpoint>>,
    #[serde(default)]
    pub expect_final: Option<CursorExpectation>,
    #[serde(default)]
    pub expect: Option<Expectations>,
}

fn deserialize_double_option<'de, D>(
    deserializer: D,
) -> Result<Option<Option<CursorPosition>>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(Some(Option::<CursorPosition>::deserialize(deserializer)?))
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct CursorPosition {
    pub line: usize,
    pub ch: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub enum CursorMove {
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorVerticalDirection {
    Up,
    Down,
    Same,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct CursorExpectation {
    pub line: usize,
    #[serde(default)]
    pub ch: Option<usize>,
    #[serde(default)]
    pub vertical: Option<CursorVerticalDirection>,
    #[serde(default)]
    pub visible_text_contains: Option<String>,
    #[serde(default)]
    pub visible_text_excludes: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct CursorCheckpoint {
    pub after: usize,
    pub line: usize,
    #[serde(default)]
    pub ch: Option<usize>,
    #[serde(default)]
    pub vertical: Option<CursorVerticalDirection>,
    #[serde(default)]
    pub visible_text_contains: Option<String>,
    #[serde(default)]
    pub visible_text_excludes: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct Expectations {
    #[serde(default)]
    pub decorations: Option<Vec<DecorationExpectation>>,
    #[serde(default)]
    pub visible_text: Option<String>,
    #[serde(default)]
    pub visible_text_contains: Option<String>,
    #[serde(default)]
    pub visible_text_excludes: Option<String>,
    #[serde(default)]
    pub widgets: Option<Vec<WidgetExpectation>>,
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    #[serde(default)]
    pub header_tag_block: Option<HeaderTagBlockExpectation>,
    #[serde(default)]
    pub chunk_count: Option<u32>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct DecorationExpectation {
    pub class: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub count: Option<usize>,
    #[serde(default)]
    pub attrs: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct WidgetExpectation {
    pub class: String,
    #[serde(default)]
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
pub struct HeaderTagBlockExpectation {
    pub tags: Vec<String>,
    pub hidden: bool,
}

// ── Loader (mirrors markdown-spec/loader.ts) ──

pub fn cases_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../markdown-spec/cases")
        .canonicalize()
        .expect("markdown-spec/cases must exist relative to the crate")
}

pub fn load_spec_cases() -> Vec<(PathBuf, SpecCase)> {
    let mut cases = Vec::new();
    let mut stack = vec![cases_dir()];
    while let Some(dir) = stack.pop() {
        let mut entries: Vec<_> = std::fs::read_dir(&dir)
            .unwrap_or_else(|e| panic!("read_dir {dir:?}: {e}"))
            .map(|e| e.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            if path.is_dir() {
                stack.push(path);
            } else if matches!(
                path.extension().and_then(|e| e.to_str()),
                Some("yaml") | Some("yml")
            ) {
                let raw = std::fs::read_to_string(&path).unwrap();
                let parsed: Vec<SpecCase> = serde_yaml::from_str(&raw)
                    .unwrap_or_else(|e| panic!("parse {path:?}: {e}"));
                for mut case in parsed {
                    // loader.ts strips ONE trailing newline from block scalars.
                    if case.markdown.ends_with('\n') {
                        case.markdown.pop();
                    }
                    cases.push((path.clone(), case));
                }
            }
        }
    }
    cases.sort_by_key(|(_, c)| c.complexity);
    cases
}

/// Optional `SPEC_MAX_COMPLEXITY` filter, same contract as the TS loader.
pub fn max_complexity() -> Option<u32> {
    std::env::var("SPEC_MAX_COMPLEXITY").ok()?.parse().ok()
}

// ── Movement driver ──

use futo_notes_editor::headless::{DecoSpan, HeadlessEditor, Move};

fn to_move(mv: CursorMove) -> Move {
    match mv {
        CursorMove::ArrowUp => Move::Up,
        CursorMove::ArrowDown => Move::Down,
        CursorMove::ArrowLeft => Move::Left,
        CursorMove::ArrowRight => Move::Right,
        CursorMove::Home => Move::Home,
        CursorMove::End => Move::End,
    }
}

/// One line consisting only of `#tag` tokens (the TS `TAG_LINE_RE`) — a
/// header tag block opener, whose hiding is M-E3.
fn is_tag_line(line: &str) -> bool {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return false;
    }
    trimmed.split_whitespace().all(|tok| {
        let Some(name) = tok.strip_prefix('#') else {
            return false;
        };
        let mut chars = name.chars();
        matches!(chars.next(), Some(c) if c.is_ascii_alphabetic())
            && name.len() <= 50
            && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    })
}

/// Movement cases run when the markdown uses only constructs the engine
/// renders with in-place motion: plain text, headings, emphasis/code,
/// wikilinks, blockquotes, and lists (M-E3 enables the list-marker reveal
/// motion cases). Tables and images still need widget-skip motion (M-E4), so
/// their cases stay skipped; a header-tag-block opener also stays out (its
/// lines hide as a unit). A bare `---`/`***` renders as a paragraph, which the
/// enabled cases only ever sit *below*.
fn movement_supported(markdown: &str) -> bool {
    for (ix, line) in markdown.lines().enumerate() {
        let t = line.trim_start();
        if t.starts_with('|') || t.starts_with("![") {
            return false; // table / image → widget-skip motion (M-E4)
        }
        if ix == 0 && is_tag_line(line) {
            return false; // header tag block hides as a unit
        }
    }
    !markdown.contains("](") && !markdown.contains('<')
}

fn run_movement_case(case: &SpecCase) -> Result<(), String> {
    let err = |msg: String| Err(format!("case {:?}: {msg}", case.name));

    let mut ed = HeadlessEditor::new(&case.markdown);
    let start = case
        .start_cursor
        .ok_or_else(|| format!("case {:?}: movement case without start_cursor", case.name))?;

    if case.require_wrapped_start_line == Some(true) && ed.row_count(start.line) < 2 {
        return err(format!(
            "start line {} does not wrap at the fixture wrap width",
            start.line
        ));
    }

    ed.set_cursor(start.line, start.ch);
    let mut prev_row = ed.visual_row_index();
    let moves = case.moves.clone().unwrap_or_default();
    let checkpoints = case.checkpoints.clone().unwrap_or_default();

    for (ix, mv) in moves.iter().enumerate() {
        ed.apply_move(to_move(*mv));
        let row = ed.visual_row_index();
        let (line, ch) = ed.cursor_line_ch();
        for cp in checkpoints.iter().filter(|cp| cp.after == ix + 1) {
            if line != cp.line {
                return err(format!(
                    "after move {}: line {line} != expected {}",
                    ix + 1,
                    cp.line
                ));
            }
            if let Some(want_ch) = cp.ch {
                if ch != want_ch {
                    return err(format!("after move {}: ch {ch} != expected {want_ch}", ix + 1));
                }
            }
            let ok = match cp.vertical {
                Some(CursorVerticalDirection::Up) => row < prev_row,
                Some(CursorVerticalDirection::Down) => row > prev_row,
                Some(CursorVerticalDirection::Same) => row == prev_row,
                None => true,
            };
            if !ok {
                return err(format!(
                    "after move {}: vertical {:?} violated (row {prev_row} → {row})",
                    ix + 1,
                    cp.vertical
                ));
            }
            let visible = ed.visible_text();
            if let Some(sub) = &cp.visible_text_contains {
                if !visible.contains(sub.as_str()) {
                    return err(format!("after move {}: visible text missing {sub:?}", ix + 1));
                }
            }
            if let Some(sub) = &cp.visible_text_excludes {
                if visible.contains(sub.as_str()) {
                    return err(format!("after move {}: visible text contains {sub:?}", ix + 1));
                }
            }
        }
        prev_row = row;
    }

    if let Some(fin) = &case.expect_final {
        let (line, ch) = ed.cursor_line_ch();
        if line != fin.line {
            return err(format!("final line {line} != expected {}", fin.line));
        }
        if let Some(want_ch) = fin.ch {
            if ch != want_ch {
                return err(format!("final ch {ch} != expected {want_ch}"));
            }
        }
    }
    Ok(())
}

// ── Tests ──

/// The corpus is the contract: every case file deserializes into the schema
/// mirror, and the well-known corpus size holds (updating fixtures should
/// consciously touch this number, mirroring the docs).
#[test]
fn corpus_loads_completely() {
    let cases = load_spec_cases();
    assert_eq!(
        cases.len(),
        268,
        "markdown-spec corpus size changed — update milestone gates"
    );

    // Every case is either a static render check or a movement check.
    for (path, case) in &cases {
        let is_movement = case.moves.is_some();
        let is_static = case.expect.is_some();
        assert!(
            is_movement || is_static,
            "{}: case {:?} has neither moves nor expect",
            path.display(),
            case.name
        );
    }
}

// ── Static-case driver (decorations / visible text) ──

/// Categories whose static cases are gated green. Everything else stays
/// skipped (counted) until its milestone. M-E3 adds links/quotes/lists/
/// wikilinks/tags/cursor-reveal/server + commonmark-extras + adversarial.
/// Still out (M-E4): 07-tables, 11-interactions (HR/table/image *interaction*
/// widgets), and the named table cases in `CAT13_TABLE_SKIPS` below.
const STATIC_CATEGORIES: &[&str] = &[
    "01-headings",
    "02-emphasis",
    "03-code",
    "04-links",
    "05-blockquotes",
    "06-lists",
    "08-wikilinks",
    "09-tags",
    "10-cursor-reveal",
    "12-server",
    "13-adversarial",
    "14-commonmark-extras",
];

/// Cat-13 cases that assert a `sf-table` widget — tables land in M-E4, so these
/// are skipped by name (each counted). `table-no-separator` is NOT here: it
/// asserts `sf-table count: 0`, which a table-less engine already satisfies.
const CAT13_TABLE_SKIPS: &[&str] = &["table-single-column", "table-empty-cells"];

/// Cases whose bare (count-less/text-less) class expectation legitimately
/// matches no rendered element, exactly as in the Playwright runner (a bare
/// class asserts nothing there). Only the empty ATX heading qualifies.
const BARE_CLASS_MAY_BE_EMPTY: &[&str] = &["heading-with-only-hashes"];

fn category(path: &Path) -> &str {
    path.parent()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
        .unwrap_or("")
}

/// Elements whose class-set contains every token of `class` — the headless
/// equivalent of `querySelectorAll('.a.b')`. Both decoration and widget
/// expectations resolve against the same `decorations()` output (in the DOM
/// they are both just elements with a class), so this backs both.
fn matching<'a>(all: &'a [DecoSpan], class: &str) -> Vec<&'a DecoSpan> {
    let want: Vec<&str> = class.split_whitespace().collect();
    all.iter()
        .filter(|d| {
            let have: std::collections::HashSet<&str> = d.class.split_whitespace().collect();
            want.iter().all(|c| have.contains(c))
        })
        .collect()
}

fn run_static_case(case: &SpecCase) -> Result<(), String> {
    let err = |msg: String| Err(format!("case {:?}: {msg}", case.name));

    let mut ed = HeadlessEditor::new(&case.markdown);
    match case.cursor {
        Some(Some(pos)) => ed.set_cursor(pos.line, pos.ch),
        // `cursor: null` blurs; the Playwright runner rejects an absent
        // cursor on static cases, so treat absence as blurred too.
        _ => ed.blur(),
    }
    let expect = case.expect.as_ref().expect("static case has expect");

    let all = ed.decorations();
    if let Some(expectations) = &expect.decorations {
        for exp in expectations {
            let matches = matching(&all, &exp.class);
            if let Some(count) = exp.count {
                if matches.len() != count {
                    return err(format!(
                        "{:?} count {} != expected {count}",
                        exp.class,
                        matches.len()
                    ));
                }
                if count == 0 {
                    continue;
                }
            }
            if let Some(text) = &exp.text {
                if !matches.iter().any(|d| d.text.trim() == text) {
                    return err(format!(
                        "{:?} has no element with text {text:?} (got {:?})",
                        exp.class,
                        matches.iter().map(|d| &d.text).collect::<Vec<_>>()
                    ));
                }
            }
            if let Some(attrs) = &exp.attrs {
                let Some(first) = matches.first() else {
                    return err(format!("{:?} matched no elements for attrs", exp.class));
                };
                for (key, value) in attrs {
                    if first.attrs.get(key) != Some(value) {
                        return err(format!(
                            "{:?} first element attr {key:?} = {:?}, expected {value:?}",
                            exp.class,
                            first.attrs.get(key)
                        ));
                    }
                }
            }
            // Bare class expectation: require presence. (Stricter than the
            // Playwright runner, which asserts nothing without count/text/
            // attrs — presence is the fixture's evident intent.) Exception:
            // `heading-with-only-hashes` ("######") is an empty ATX heading, so
            // its `cm-md-h6` content element genuinely can't exist (marker
            // hidden, no text) — the Playwright runner passes it precisely
            // because a bare class asserts nothing. FIXTURE WINS.
            if exp.count.is_none() && exp.text.is_none() && exp.attrs.is_none() {
                if matches.is_empty() && !BARE_CLASS_MAY_BE_EMPTY.contains(&case.name.as_str()) {
                    return err(format!("{:?} matched no elements", exp.class));
                }
            }
        }
    }

    // Widgets are DOM elements too (`checkWidgets` = `querySelectorAll('.c')`),
    // so they resolve against the same rendered-element list.
    if let Some(widgets) = &expect.widgets {
        for exp in widgets {
            let matches = matching(&all, &exp.class);
            match exp.count {
                Some(count) if matches.len() != count => {
                    return err(format!(
                        "widget {:?} count {} != expected {count}",
                        exp.class,
                        matches.len()
                    ));
                }
                None if matches.is_empty() => {
                    return err(format!("widget {:?} matched no elements", exp.class));
                }
                _ => {}
            }
        }
    }

    // Tags + header-tag-block are server-side rules → delegate to the shared
    // model crate (the same source the sync server uses), not the editor's
    // decoration layer.
    if let Some(expected_tags) = &expect.tags {
        let actual = futo_notes_model::extract_tags(&case.markdown);
        if &actual != expected_tags {
            return err(format!(
                "extract_tags = {actual:?}, expected {expected_tags:?}"
            ));
        }
    }
    if let Some(htb) = &expect.header_tag_block {
        let block = futo_notes_model::extract_header_tag_block(&case.markdown);
        if block.tags != htb.tags {
            return err(format!(
                "header_tag_block tags = {:?}, expected {:?}",
                block.tags, htb.tags
            ));
        }
        // These cases are all cursor-null (blurred), so the block hides iff it
        // exists (`endOffset > 0`), matching the schema's definition.
        let hidden = block.end_offset > 0;
        if hidden != htb.hidden {
            return err(format!(
                "header_tag_block hidden = {hidden}, expected {}",
                htb.hidden
            ));
        }
    }

    let visible = ed.visible_text();
    if let Some(expected) = &expect.visible_text {
        let normalized = visible
            .split('\n')
            .map(str::trim_end)
            .collect::<Vec<_>>()
            .join("\n");
        if normalized.trim() != expected.trim() {
            return err(format!(
                "visible text {:?} != expected {:?}",
                normalized.trim(),
                expected.trim()
            ));
        }
    }
    if let Some(sub) = &expect.visible_text_contains {
        if !visible.contains(sub.as_str()) {
            return err(format!("visible text missing {sub:?} (got {visible:?})"));
        }
    }
    if let Some(sub) = &expect.visible_text_excludes {
        if visible.contains(sub.as_str()) {
            return err(format!("visible text contains {sub:?}"));
        }
    }
    // widgets / tags / header_tag_block / chunk_count: later categories.
    Ok(())
}

/// M-E3 gate: every static case in [`STATIC_CATEGORIES`] passes, minus the
/// named table skip-list in cat-13 (M-E4). Cases carrying `chunk_count` still
/// run their other assertions but the chunk count itself is a counted skip
/// (chunking is a server concern, not the editor's).
#[test]
fn static_cases_enabled_categories() {
    let cases = load_spec_cases();
    let mut ran_by_cat: std::collections::BTreeMap<&str, usize> = Default::default();
    let mut skipped = 0;
    let mut table_skips = 0;
    let mut chunk_skips = 0;
    let mut failures = Vec::new();
    for (path, case) in &cases {
        if case.expect.is_none() || case.moves.is_some() {
            continue;
        }
        let cat = category(path);
        if !STATIC_CATEGORIES.contains(&cat) {
            skipped += 1;
            continue;
        }
        if cat == "13-adversarial" && CAT13_TABLE_SKIPS.contains(&case.name.as_str()) {
            table_skips += 1;
            continue;
        }
        if case.expect.as_ref().and_then(|e| e.chunk_count).is_some() {
            // The chunk_count assertion is skipped (counted), but any tags /
            // header-block / decoration assertions on the same case still run.
            chunk_skips += 1;
        }
        *ran_by_cat.entry(cat).or_default() += 1;
        if let Err(msg) = run_static_case(case) {
            failures.push(format!("[{cat}] {msg}"));
        }
    }
    for (cat, n) in &ran_by_cat {
        println!("static {cat}: {n} cases");
    }
    println!("static skipped (later milestones): {skipped}");
    println!("cat-13 table cases skipped (M-E4): {table_skips} {CAT13_TABLE_SKIPS:?}");
    println!("chunk_count assertions skipped (server concern): {chunk_skips}");
    assert!(
        failures.is_empty(),
        "{} static cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
}

/// Movement cases over the constructs the M-E2 engine supports (plain
/// text + headings/emphasis/code/wikilinks — includes the cat-10 reveal
/// motion cases) run through the real motion engine over the DECORATED
/// display. The rest unlock per milestone.
#[test]
fn movement_cases_supported_subset() {
    let cases = load_spec_cases();
    let mut ran = 0;
    let mut skipped = 0;
    let mut failures = Vec::new();
    for (_, case) in cases.iter().filter(|(_, c)| c.moves.is_some()) {
        if !movement_supported(&case.markdown) {
            skipped += 1;
            continue;
        }
        ran += 1;
        if let Err(msg) = run_movement_case(case) {
            failures.push(msg);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {ran} movement cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    println!("movement subset: {ran} ran, {skipped} skipped (later milestones)");
}

#[test]
fn case_names_are_unique() {
    let cases = load_spec_cases();
    let mut seen = std::collections::HashSet::new();
    for (path, case) in &cases {
        assert!(
            seen.insert(case.name.clone()),
            "duplicate case name {:?} (in {})",
            case.name,
            path.display()
        );
    }
}
