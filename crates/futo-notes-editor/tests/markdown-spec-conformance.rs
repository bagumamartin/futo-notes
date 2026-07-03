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

use futo_notes_editor::headless::{HeadlessEditor, Move};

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

/// Until the decoration engine lands (M-E2+), only cases whose rendering is
/// decoration-independent can run: no block constructs, no inline markers.
fn is_plain_markdown(markdown: &str) -> bool {
    let block_prefixes = ["#", "-", "*", "+", ">", "`", "~", "|", "!["];
    for line in markdown.lines() {
        let trimmed = line.trim_start();
        if block_prefixes.iter().any(|p| trimmed.starts_with(p)) {
            return false;
        }
        // Ordered-list prefix: digits followed by '.' or ')'.
        let digits: String = trimmed.chars().take_while(|c| c.is_ascii_digit()).collect();
        if !digits.is_empty() {
            let rest = &trimmed[digits.len()..];
            if rest.starts_with('.') || rest.starts_with(')') {
                return false;
            }
        }
    }
    !markdown.contains(['*', '_', '~', '[', ']', '`', '#', '<'])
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

/// M-E1 gate: movement cases over PLAIN text (no decorations involved) pass
/// through the real motion engine. The full corpus unlocks per milestone as
/// the decoration layers land.
#[test]
fn movement_cases_plain_subset() {
    let cases = load_spec_cases();
    let mut ran = 0;
    let mut failures = Vec::new();
    for (_, case) in cases
        .iter()
        .filter(|(_, c)| c.moves.is_some() && is_plain_markdown(&c.markdown))
    {
        ran += 1;
        if let Err(msg) = run_movement_case(case) {
            failures.push(msg);
        }
    }
    assert!(
        failures.is_empty(),
        "{} of {ran} plain movement cases failed:\n{}",
        failures.len(),
        failures.join("\n")
    );
    println!("plain movement subset: {ran} cases ran");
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
