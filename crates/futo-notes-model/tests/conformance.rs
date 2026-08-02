//! Rust side of the cross-language conformance harness — and the fixtures' updater.
//!
//! `tests/conformance/{filename,tags,image,preview,wikilinks}.json` are the
//! committed cross-language contract for the deterministic note rules. Rust is
//! the single implementation; this test asserts it reproduces every `expected`
//! bit-for-bit, and the Vitest twin (`packages/editor/src/conformance.test.ts`)
//! asserts the wasm projection the web editor calls does the same. A rule that
//! drifts in either place goes red.
//!
//! The fixture files own the case INPUTS. When a rule INTENTIONALLY changes,
//! rewrite the expectations FROM Rust (mirrors `just sync-contract`):
//!
//! ```text
//! just conformance-fixtures   # rewrite tests/conformance/*.json from Rust
//! just test-rust              # fail if any fixture is stale
//! ```
//!
//! Add a case by appending `{ "input": …, "expected": null }` to the right
//! group and running the updater; review the resulting diff.

use std::path::PathBuf;

use futo_notes_model as model;
use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::Value;

const UPDATE_FIXTURES_ENV: &str = "FUTO_UPDATE_CONFORMANCE";
const FIXTURES: [&str; 5] = ["filename", "tags", "image", "preview", "wikilinks"];

fn conformance_dir() -> PathBuf {
    // crates/futo-notes-model/tests/ -> repo root -> tests/conformance
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance")
        .canonicalize()
        .expect("tests/conformance must exist")
}

fn fixture_path(name: &str) -> PathBuf {
    conformance_dir().join(format!("{name}.json"))
}

/// A fixture file. `input` and `expected` stay as raw JSON text: the input is
/// copied through verbatim (so the updater can never perturb a case), and the
/// expected is compared as rendered text.
#[derive(Deserialize)]
struct Fixture {
    #[serde(rename = "_generated")]
    generated: String,
    description: String,
    groups: Vec<Group>,
}

#[derive(Deserialize)]
struct Group {
    op: String,
    r#fn: String,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    input: Box<RawValue>,
    expected: Box<RawValue>,
}

fn load(name: &str) -> (String, Fixture) {
    let path = fixture_path(name);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let fixture = serde_json::from_str(&text).expect("fixture is valid JSON");
    (text, fixture)
}

/// JSON with insertion-ordered objects. `serde_json::Value` sorts object keys,
/// which would reorder every `{ "target": …, "allIds": … }` in the fixtures.
enum Json {
    Null,
    Bool(bool),
    Num(usize),
    Str(String),
    Arr(Vec<Json>),
    Obj(Vec<(&'static str, Json)>),
    /// Emitted verbatim. Only used for a case's `input`, whose captured text
    /// already carries the indentation of the depth it is re-emitted at.
    Raw(String),
}

fn strs(items: Vec<String>) -> Json {
    Json::Arr(items.into_iter().map(Json::Str).collect())
}

/// Render as `JSON.stringify(value, null, 2)` did. String escaping is delegated
/// to serde_json, which agrees with JSON.stringify for every byte the fixtures
/// contain (they differ only on U+0008/U+000C, which no case uses).
fn render(value: &Json, indent: usize) -> String {
    let quote = |s: &str| serde_json::to_string(s).expect("string is serializable");
    let seq = |items: Vec<String>, open: char, close: char| {
        if items.is_empty() {
            return format!("{open}{close}");
        }
        let pad = "  ".repeat(indent + 1);
        let body: Vec<String> = items.iter().map(|i| format!("{pad}{i}")).collect();
        format!("{open}\n{}\n{}{close}", body.join(",\n"), "  ".repeat(indent))
    };
    match value {
        Json::Null => "null".to_owned(),
        Json::Bool(b) => b.to_string(),
        Json::Num(n) => n.to_string(),
        Json::Str(s) => quote(s),
        Json::Raw(raw) => raw.clone(),
        Json::Arr(items) => seq(items.iter().map(|i| render(i, indent + 1)).collect(), '[', ']'),
        Json::Obj(fields) => seq(
            fields
                .iter()
                .map(|(k, v)| format!("{}: {}", quote(k), render(v, indent + 1)))
                .collect(),
            '{',
            '}',
        ),
    }
}

/// Dispatch a language-neutral op + input → the value the fixture should carry.
fn run_op(op: &str, input: &Value) -> Json {
    let s = || input.as_str().unwrap_or_default().to_string();
    let field = |key: &str| {
        input
            .get(key)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_string()
    };
    let ids = |key: &str| -> Vec<String> {
        input
            .get(key)
            .and_then(|v| v.as_array())
            .map(|a| a.iter().filter_map(|v| v.as_str().map(String::from)).collect())
            .unwrap_or_default()
    };
    let kinds = |issues: Vec<model::FilenameIssue>| {
        strs(issues.iter().map(|i| i.kind.as_str().to_owned()).collect())
    };
    match op {
        "sanitizeTitle" => Json::Str(model::sanitize_title(&s())),
        "validateTitle" => kinds(model::validate_title(&s())),
        "isValidTitle" => Json::Bool(model::is_valid_title(&s())),
        "isWindowsReservedName" => Json::Bool(model::is_windows_reserved_name(&s())),
        "validateFolderName" => kinds(model::validate_folder_name(&s())),
        "isValidFolderName" => Json::Bool(model::is_valid_folder_name(&s())),
        "hasCaseInsensitiveSiblingCollision" => Json::Bool(
            model::has_case_insensitive_sibling_collision(&field("name"), &ids("siblings")),
        ),
        "validateFolderPath" => kinds(model::validate_folder_path(&s())),
        "isValidFolderPath" => Json::Bool(model::is_valid_folder_path(&s())),
        "pathDepth" => Json::Num(model::path_depth(&s())),
        "tagRegexMatches" => strs(model::tags::tag_regex_matches(&s())),
        "isValidTagName" => Json::Bool(model::is_valid_tag_name(&s())),
        "normalizeTagName" => Json::Str(model::normalize_tag_name(&s())),
        "extractTags" => strs(model::extract_tags(&s())),
        "extractHeaderTagBlock" => {
            let content = s();
            let block = model::extract_header_tag_block(&content);
            Json::Obj(vec![
                ("tags", strs(block.tags)),
                ("endOffset", Json::Num(block.end_offset)),
                ("remainder", Json::Str(content[block.end_offset..].to_owned())),
            ])
        }
        "makePreview" => Json::Str(model::make_preview(&s())),
        "noteIdLeaf" => Json::Str(model::note_id_leaf(&s()).to_owned()),
        "resolveWikilink" => match model::resolve_wikilink(&field("target"), &ids("allIds")) {
            Some(id) => Json::Str(id),
            None => Json::Null,
        },
        "shortestUniqueSuffix" => Json::Str(model::shortest_unique_suffix(
            &field("targetId"),
            &ids("allIds"),
        )),
        "rewriteWikilinks" => {
            let (text, rewrites) = model::rewrite_wikilinks(
                &field("text"),
                &field("oldId"),
                &field("newId"),
                &ids("allIds"),
            );
            Json::Obj(vec![
                ("text", Json::Str(text)),
                ("rewrites", Json::Num(rewrites as usize)),
            ])
        }
        "isImageFilename" => Json::Bool(model::is_image_filename(&s())),
        "imageExtensions" => strs(model::IMAGE_EXTENSIONS.iter().map(|e| (*e).to_owned()).collect()),
        other => panic!("no Rust dispatcher for conformance op {other:?}"),
    }
}

fn case_input(case: &Case) -> Value {
    serde_json::from_str(case.input.get()).expect("case input is valid JSON")
}

/// Re-render a whole fixture file from Rust, keeping every case's `input`
/// verbatim and recomputing every `expected`.
fn render_fixture(fixture: &Fixture) -> String {
    let doc = Json::Obj(vec![
        ("_generated", Json::Str(fixture.generated.clone())),
        ("description", Json::Str(fixture.description.clone())),
        (
            "groups",
            Json::Arr(
                fixture
                    .groups
                    .iter()
                    .map(|group| {
                        Json::Obj(vec![
                            ("op", Json::Str(group.op.clone())),
                            ("fn", Json::Str(group.r#fn.clone())),
                            (
                                "cases",
                                Json::Arr(
                                    group
                                        .cases
                                        .iter()
                                        .map(|case| {
                                            Json::Obj(vec![
                                                ("input", Json::Raw(case.input.get().to_owned())),
                                                (
                                                    "expected",
                                                    run_op(&group.op, &case_input(case)),
                                                ),
                                            ])
                                        })
                                        .collect(),
                                ),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ),
    ]);
    format!("{}\n", render(&doc, 0))
}

/// Per-case assertions, so a drifted rule names the op and the input rather
/// than dumping a whole-file diff.
fn check_fixture(name: &str) {
    let (_, fixture) = load(name);
    let mut failures = Vec::new();
    let mut total = 0usize;
    for group in &fixture.groups {
        for (i, case) in group.cases.iter().enumerate() {
            total += 1;
            // `expected` is rendered at the depth it sits at in the file, so
            // the raw text captured from the fixture compares directly.
            let actual = render(&run_op(&group.op, &case_input(case)), 5);
            if actual != case.expected.get() {
                failures.push(format!(
                    "  {}[{i}] input={}\n     expected={}\n     actual  ={actual}",
                    group.op,
                    case.input.get(),
                    case.expected.get()
                ));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "{} conformance failures in {name}.json (of {total}):\n{}",
        failures.len(),
        failures.join("\n")
    );
}

#[test]
fn filename_conformance() {
    check_fixture("filename");
}

#[test]
fn tags_conformance() {
    check_fixture("tags");
}

#[test]
fn image_conformance() {
    check_fixture("image");
}

#[test]
fn preview_conformance() {
    check_fixture("preview");
}

#[test]
fn wikilinks_conformance() {
    check_fixture("wikilinks");
}

/// The fixture files are what the TypeScript side is pinned to, so they must be
/// exactly what Rust produces — formatting included. `FUTO_UPDATE_CONFORMANCE=1`
/// rewrites them instead of asserting (`just conformance-fixtures`).
#[test]
fn fixtures_are_current() {
    let update = std::env::var_os(UPDATE_FIXTURES_ENV).is_some();
    for name in FIXTURES {
        let (current, fixture) = load(name);
        let rendered = render_fixture(&fixture);
        if update {
            std::fs::write(fixture_path(name), rendered).expect("write conformance fixture");
        } else {
            assert_eq!(
                current,
                rendered,
                "tests/conformance/{name}.json is stale; run `just conformance-fixtures`"
            );
        }
    }
}

/// Cross-language constants gate (architecture-hardening.md PKT-7 gate 3).
/// `tests/conformance/constants.json` also asserted from
/// `apps/tauri/src-tauri/src/filesystem_watcher.rs` (SUPPRESSION_WINDOW_MS —
/// a different crate, not reachable from here) and
/// `src/lib/constantsConformance.test.ts` (TS side of all fields).
#[test]
fn constants_conformance() {
    let path = fixture_path("constants");
    let text = std::fs::read_to_string(&path).expect("read constants.json");
    let fixture: Value = serde_json::from_str(&text).expect("constants.json is valid JSON");
    let expected_max_title_length = fixture["maxTitleLength"]
        .as_u64()
        .expect("maxTitleLength") as usize;
    assert_eq!(
        model::MAX_TITLE_LENGTH, expected_max_title_length,
        "futo_notes_model::MAX_TITLE_LENGTH drifted from tests/conformance/constants.json"
    );
}
