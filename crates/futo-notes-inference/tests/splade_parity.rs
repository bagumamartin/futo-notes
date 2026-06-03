//! Parity tests for the SPLADE encoder.
//!
//! These integration tests are env-gated because they need the
//! `opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill`
//! tokenizer and (for the doc-side test) ONNX model file. Phase 2's
//! `scripts/fetch-splade-model.mjs` lays those down at known locations.
//!
//! Run locally:
//!
//! ```text
//! SPLADE_TOKENIZER_PATH=apps/tauri/src-tauri/gen/linux/splade-tokenizer.json \
//! SPLADE_MODEL_PATH=apps/tauri/src-tauri/gen/linux/splade-model.onnx \
//! cargo test -p futo-notes-inference --test splade_parity -- --nocapture
//! ```
//!
//! Without the env vars set, every test in this file no-ops with a printed
//! skip message.

use std::path::PathBuf;

use futo_notes_inference::{tokenize_only_query, SpladeDocEncoder};
use tokenizers::Tokenizer;

fn skip(name: &str, why: &str) {
    eprintln!("[skip {name}] {why}");
}

fn tokenizer_path() -> Option<PathBuf> {
    std::env::var("SPLADE_TOKENIZER_PATH").ok().map(PathBuf::from)
}

fn model_path() -> Option<PathBuf> {
    std::env::var("SPLADE_MODEL_PATH").ok().map(PathBuf::from)
}

#[test]
fn tokenize_only_query_sorted_and_unique() {
    let tok_path = match tokenizer_path() {
        Some(p) if p.exists() => p,
        _ => {
            skip(
                "tokenize_only_query_sorted_and_unique",
                "set SPLADE_TOKENIZER_PATH to the bundled tokenizer.json to run this",
            );
            return;
        }
    };
    let tok = Tokenizer::from_file(&tok_path).expect("load tokenizer");

    // Duplicate words should dedupe; output indices must be ascending.
    let v = tokenize_only_query(&tok, "search search search query").expect("tokenize");
    assert!(!v.indices.is_empty(), "expected nonempty for `search query`");
    for w in v.indices.windows(2) {
        assert!(w[0] < w[1], "indices not strictly ascending: {:?}", v.indices);
    }
    assert!(
        v.values.iter().all(|&x| (x - 1.0).abs() < 1e-6),
        "inference-free values must all be 1.0, got {:?}",
        v.values
    );
}

#[test]
fn tokenize_only_query_empty_input() {
    let tok_path = match tokenizer_path() {
        Some(p) if p.exists() => p,
        _ => {
            skip(
                "tokenize_only_query_empty_input",
                "set SPLADE_TOKENIZER_PATH to run this",
            );
            return;
        }
    };
    let tok = Tokenizer::from_file(&tok_path).expect("load tokenizer");
    let v = tokenize_only_query(&tok, "").expect("tokenize empty");
    assert!(v.is_empty(), "empty query should produce empty sparse vec");
}

#[test]
fn doc_encode_smoke() {
    let (tp, mp) = match (tokenizer_path(), model_path()) {
        (Some(t), Some(m)) if t.exists() && m.exists() => (t, m),
        _ => {
            skip(
                "doc_encode_smoke",
                "set SPLADE_TOKENIZER_PATH and SPLADE_MODEL_PATH to the bundled files to run this",
            );
            return;
        }
    };

    let mut enc = SpladeDocEncoder::load(&mp, &tp).expect("load encoder");
    let out = enc
        .encode_document("Barton Hills apartment hunt notes")
        .expect("encode");

    // SPLADE-v3 doc-distill typically produces ~150-300 nonzeros per chunk on
    // typical English prose. A sane sanity range.
    assert!(out.nnz() >= 20, "expected at least 20 nonzeros, got {}", out.nnz());
    assert!(
        out.nnz() <= 1000,
        "more than 1000 nonzeros looks unreasonable, got {}",
        out.nnz()
    );

    // Indices must be ascending and within vocab.
    for w in out.indices.windows(2) {
        assert!(w[0] < w[1], "doc indices not ascending");
    }
    assert!(
        out.indices.iter().all(|&i| (i as usize) < 30522),
        "doc index out of vocab range"
    );
    // Values are positive after ReLU + log + log activation.
    assert!(
        out.values.iter().all(|&v| v > 0.0),
        "doc encoder produced non-positive values"
    );
}
