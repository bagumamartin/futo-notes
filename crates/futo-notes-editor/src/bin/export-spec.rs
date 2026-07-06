//! Export the markdown-spec YAML corpus (`markdown-spec/cases/**`) to a single
//! JSON file, so non-Rust consumers (the Swift TextKit 2 layer-2 harness —
//! docs/plan/ios-textkit2-editor-poc.md §6) never parse YAML.
//!
//! Usage: `cargo run -p futo-notes-editor --bin export-spec -- [--out <path>]`
//! (default: print to stdout).
//!
//! The schema structs and loader semantics below are duplicated from the
//! authoritative conformance harness,
//! `crates/futo-notes-editor/tests/markdown-spec-conformance.rs` (which itself
//! mirrors `markdown-spec/schema.ts` + `loader.ts`). Tests can't be imported
//! by bins, so this copy exists; if `SpecCase` changes THERE, update it HERE.
//!
//! JSON contract for the Swift decoder:
//! - Top level: `{ "cases": [ { "category": "01-headings", ...SpecCase } ], "count": N }`,
//!   cases sorted by (category, name).
//! - `cursor` preserves the YAML double-option: the key is ABSENT when the
//!   YAML had no `cursor`, `"cursor": null` when explicitly null (blurred),
//!   and an object otherwise. All other optional fields are simply absent
//!   when unset (never null).
//! - `moves` are the YAML enum spellings verbatim: "ArrowUp", "ArrowDown",
//!   "ArrowLeft", "ArrowRight", "Home", "End".
//! - `vertical` is lowercase: "up" | "down" | "same".
//! - `markdown` has exactly ONE trailing newline stripped (loader.ts parity).

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

// ── Schema mirror (source of truth: tests/markdown-spec-conformance.rs) ──

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct SpecCase {
    pub name: String,
    pub complexity: u32,
    pub markdown: String,
    /// Distinguishes `cursor: null` (explicitly blurred) from an absent
    /// field: `None` = absent, `Some(None)` = blurred. Serialization keeps
    /// the distinction: skip when absent, emit `null` when blurred.
    #[serde(
        default,
        deserialize_with = "deserialize_double_option",
        serialize_with = "serialize_double_option",
        skip_serializing_if = "Option::is_none"
    )]
    pub cursor: Option<Option<CursorPosition>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_cursor: Option<CursorPosition>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub moves: Option<Vec<CursorMove>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub require_wrapped_start_line: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checkpoints: Option<Vec<CursorCheckpoint>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expect_final: Option<CursorExpectation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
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

fn serialize_double_option<S>(
    value: &Option<Option<CursorPosition>>,
    serializer: S,
) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    // `skip_serializing_if = "Option::is_none"` guarantees the outer Some;
    // serialize the inner Option so `Some(None)` becomes an explicit `null`.
    value
        .as_ref()
        .expect("outer None is skipped by skip_serializing_if")
        .serialize(serializer)
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize)]
pub struct CursorPosition {
    pub line: usize,
    pub ch: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
pub enum CursorMove {
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum CursorVerticalDirection {
    Up,
    Down,
    Same,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CursorExpectation {
    pub line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ch: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical: Option<CursorVerticalDirection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text_excludes: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CursorCheckpoint {
    pub after: usize,
    pub line: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ch: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical: Option<CursorVerticalDirection>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text_excludes: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Expectations {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decorations: Option<Vec<DecorationExpectation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text_contains: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub visible_text_excludes: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widgets: Option<Vec<WidgetExpectation>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header_tag_block: Option<HeaderTagBlockExpectation>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chunk_count: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DecorationExpectation {
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attrs: Option<std::collections::BTreeMap<String, String>>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WidgetExpectation {
    pub class: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HeaderTagBlockExpectation {
    pub tags: Vec<String>,
    pub hidden: bool,
}

// ── Loader (mirrors markdown-spec/loader.ts, same as the conformance test) ──

fn cases_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../markdown-spec/cases")
        .canonicalize()
        .expect("markdown-spec/cases must exist relative to the crate")
}

fn load_spec_cases() -> Vec<(PathBuf, SpecCase)> {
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
    cases
}

// ── Export ──

#[derive(Serialize)]
struct ExportCase {
    /// The case's directory name relative to `cases/` (e.g. "01-headings").
    category: String,
    #[serde(flatten)]
    case: SpecCase,
}

#[derive(Serialize)]
struct Export {
    cases: Vec<ExportCase>,
    count: usize,
}

fn main() {
    let mut out_path: Option<PathBuf> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out" => {
                let path = args.next().unwrap_or_else(|| {
                    eprintln!("--out requires a path argument");
                    std::process::exit(2);
                });
                out_path = Some(PathBuf::from(path));
            }
            other => {
                eprintln!("unknown argument: {other}");
                eprintln!("usage: export-spec [--out <path>]");
                std::process::exit(2);
            }
        }
    }

    let root = cases_dir();
    let mut cases: Vec<ExportCase> = load_spec_cases()
        .into_iter()
        .map(|(path, case)| {
            let category = path
                .parent()
                .expect("case file has a parent dir")
                .strip_prefix(&root)
                .expect("case file lives under cases/")
                .to_string_lossy()
                .into_owned();
            ExportCase { category, case }
        })
        .collect();
    cases.sort_by(|a, b| {
        (a.category.as_str(), a.case.name.as_str()).cmp(&(b.category.as_str(), b.case.name.as_str()))
    });

    let count = cases.len();
    let export = Export { cases, count };
    let mut json = serde_json::to_string_pretty(&export).expect("serialize export");
    json.push('\n');

    match out_path {
        Some(path) => {
            std::fs::write(&path, json).unwrap_or_else(|e| panic!("write {path:?}: {e}"));
            eprintln!("wrote {count} cases to {}", path.display());
        }
        None => print!("{json}"),
    }
}
