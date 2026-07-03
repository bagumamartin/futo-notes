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
