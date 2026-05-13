//! Concrete [`SpladeDocEncoder`] over an ONNX Runtime session.
//!
//! Encodes text into sparse vectors in 30,522-d WordPiece-vocab space (BERT /
//! DistilBERT vocab). Matches the inference-free deployment pattern: only docs
//! are run through the neural model at index time; queries are tokenized via
//! the WordPiece tokenizer alone (no model forward pass) — see
//! [`tokenize_query`].
//!
//! The default target weights are
//! `opensearch-project/opensearch-neural-sparse-encoding-doc-v3-distill`,
//! activation `log(1 + log(1 + relu(logits)))` max-pooled over the masked
//! sequence dimension.
//!
//! The reference implementation that validated the model choice and scoring
//! lives in `scripts/splade-eval/eval.py`. Encoded vectors here should match
//! its output to within rounding for matching inputs.

use std::path::Path;

use ort::{
    inputs,
    session::{builder::GraphOptimizationLevel, Session},
    value::TensorRef,
};
use serde::{Deserialize, Serialize};
use tokenizers::{
    PaddingParams, Tokenizer, TruncationDirection, TruncationParams, TruncationStrategy,
};

use crate::embedder::{Error, Result};

/// DistilBERT max position. Beyond this the model has no position embeddings.
pub const SPLADE_MAX_SEQ_LEN: usize = 512;

/// BERT/DistilBERT WordPiece vocab size. The model outputs logits over this
/// many vocab terms, so the sparse vector lives in this space.
pub const SPLADE_VOCAB_SIZE: usize = 30522;

/// A sparse vector in [`SPLADE_VOCAB_SIZE`]-d vocab space. Indices are sorted
/// ascending so we can score against the index by linear merge.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SpladeSparseVec {
    pub indices: Vec<u32>,
    pub values: Vec<f32>,
}

impl SpladeSparseVec {
    pub fn nnz(&self) -> usize {
        self.indices.len()
    }

    pub fn is_empty(&self) -> bool {
        self.indices.is_empty()
    }
}

/// Loaded SPLADE document encoder. Owns the ORT session and tokenizer; one
/// instance per process. Cheap to call repeatedly; expensive to construct
/// because of model load.
pub struct SpladeDocEncoder {
    session: Session,
    tokenizer: Tokenizer,
}

impl SpladeDocEncoder {
    /// Load an ONNX SPLADE doc encoder and its tokenizer.
    pub fn load(model_path: &Path, tokenizer_path: &Path) -> Result<Self> {
        // ORT intra-op thread pool. Cap at 8 — beyond that the AVX2/AVX-512
        // matmuls in DistilBERT INT8 hit diminishing returns and start fighting
        // SMT siblings on the same physical core. 8 also matches the typical
        // physical-core count on dev/desktop machines, which is what the
        // migration loop runs on.
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().min(8))
            .unwrap_or(4);
        Self::load_with_threads(model_path, tokenizer_path, threads)
    }

    /// Same as [`Self::load`] but with an explicit intra-op thread count.
    /// Used by the bench example to sweep thread counts without rebuilding.
    pub fn load_with_threads(
        model_path: &Path,
        tokenizer_path: &Path,
        intra_threads: usize,
    ) -> Result<Self> {
        let mut tokenizer =
            Tokenizer::from_file(tokenizer_path).map_err(|e| Error::Tokenizer(e.to_string()))?;
        tokenizer.with_padding(Some(PaddingParams::default()));
        tokenizer
            .with_truncation(Some(TruncationParams {
                max_length: SPLADE_MAX_SEQ_LEN,
                strategy: TruncationStrategy::LongestFirst,
                stride: 0,
                direction: TruncationDirection::Right,
            }))
            .map_err(|e| Error::Tokenizer(e.to_string()))?;

        let session = Session::builder()?
            .with_optimization_level(GraphOptimizationLevel::Level3)?
            .with_intra_threads(intra_threads)?
            .commit_from_file(model_path)?;

        Ok(Self { session, tokenizer })
    }

    /// Encode a single document chunk into a sparse vocab vector.
    pub fn encode_document(&mut self, text: &str) -> Result<SpladeSparseVec> {
        let mut out = self.encode_batch(&[text])?;
        Ok(out.pop().expect("encode_batch returned empty for non-empty input"))
    }

    /// Encode a batch of document chunks. Amortizes ORT session overhead.
    pub fn encode_batch(&mut self, texts: &[&str]) -> Result<Vec<SpladeSparseVec>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }

        let encodings = self
            .tokenizer
            .encode_batch(texts.to_vec(), true)
            .map_err(|e| Error::Tokenizer(e.to_string()))?;

        let batch = encodings.len();
        let seq_len = encodings[0].get_ids().len();

        // DistilBERT-based SPLADE exports take only input_ids + attention_mask
        // (no token_type_ids — DistilBERT discards segment embeddings).
        let mut input_ids = Vec::with_capacity(batch * seq_len);
        let mut attention_mask = Vec::with_capacity(batch * seq_len);
        for enc in &encodings {
            input_ids.extend(enc.get_ids().iter().map(|&x| x as i64));
            attention_mask.extend(enc.get_attention_mask().iter().map(|&x| x as i64));
        }

        let shape = [batch, seq_len];
        let outputs = self.session.run(inputs![
            "input_ids" => TensorRef::from_array_view((shape, input_ids.as_slice()))?,
            "attention_mask" => TensorRef::from_array_view((shape, attention_mask.as_slice()))?,
        ])?;

        // SPLADE-family ONNX exports name the MLM logits output `logits`.
        let logits = outputs.get("logits").ok_or(Error::BadModelOutput)?;
        let (out_shape, data) = logits.try_extract_tensor::<f32>()?;
        if out_shape.len() != 3 {
            return Err(Error::Shape(format!(
                "expected [batch, seq, vocab] logits, got {out_shape:?}"
            )));
        }
        let out_batch = out_shape[0] as usize;
        let out_seq = out_shape[1] as usize;
        let vocab = out_shape[2] as usize;
        if out_batch != batch || out_seq != seq_len {
            return Err(Error::Shape(format!(
                "batch/seq mismatch: input ({batch}, {seq_len}) vs output ({out_batch}, {out_seq})"
            )));
        }
        if vocab != SPLADE_VOCAB_SIZE {
            return Err(Error::Shape(format!(
                "expected vocab {SPLADE_VOCAB_SIZE}, model returned {vocab}"
            )));
        }

        Ok(splade_pool(
            data,
            &attention_mask,
            batch,
            seq_len,
            vocab,
        ))
    }

    /// Tokenize-only query encoder (the inference-free retrieval path).
    /// Returns the unique WordPiece vocab IDs of the query, each weighted 1.0.
    /// No model forward pass.
    pub fn tokenize_query(&self, query: &str) -> Result<SpladeSparseVec> {
        tokenize_only_query(&self.tokenizer, query)
    }

    /// Expose the tokenizer for callers that want to tokenize without owning the encoder.
    pub fn tokenizer(&self) -> &Tokenizer {
        &self.tokenizer
    }
}

/// Stand-alone query tokenizer. Same output shape as
/// [`SpladeDocEncoder::tokenize_query`]; takes only a [`Tokenizer`] so callers
/// can do query encoding without holding the (large) ORT session.
///
/// Filters out BERT special tokens ([CLS]/[SEP]/[PAD]) and the unknown token,
/// dedupes IDs, and returns them sorted with weight 1.0.
pub fn tokenize_only_query(tokenizer: &Tokenizer, query: &str) -> Result<SpladeSparseVec> {
    let enc = tokenizer
        .encode(query, false) // add_special_tokens=false: we want bare WordPiece IDs
        .map_err(|e| Error::Tokenizer(e.to_string()))?;
    let mut ids: Vec<u32> = enc.get_ids().to_vec();
    ids.sort_unstable();
    ids.dedup();
    let values = vec![1.0f32; ids.len()];
    Ok(SpladeSparseVec {
        indices: ids,
        values,
    })
}

/// Apply SPLADE-v3-distill's activation `log(1 + log(1 + relu(x)))` to MLM
/// logits, then max-pool over the sequence dimension respecting the attention
/// mask. Returns one sparse vector per batch row.
///
/// `data` is row-major flattened `[batch, seq, vocab]`.
/// `mask` is the flattened `[batch, seq]` int64 attention mask.
fn splade_pool(
    data: &[f32],
    mask: &[i64],
    batch: usize,
    seq: usize,
    vocab: usize,
) -> Vec<SpladeSparseVec> {
    let mut out = Vec::with_capacity(batch);
    // Dense accumulator: cheaper than a hash map for vocab=30522, and we
    // re-zero it per batch row.
    let mut pooled = vec![0f32; vocab];

    for b in 0..batch {
        pooled.iter_mut().for_each(|v| *v = 0.0);

        for s in 0..seq {
            let m = mask[b * seq + s];
            if m == 0 {
                continue;
            }
            let offset = (b * seq + s) * vocab;
            for v in 0..vocab {
                let x = data[offset + v];
                let activated = if x > 0.0 {
                    // log1p(log1p(x)) = ln(1 + ln(1 + x))
                    (1.0 + (1.0 + x).ln()).ln()
                } else {
                    0.0
                };
                if activated > pooled[v] {
                    pooled[v] = activated;
                }
            }
        }

        // Compact to sparse: keep only nonzero entries.
        let mut indices = Vec::new();
        let mut values = Vec::new();
        for (i, &v) in pooled.iter().enumerate() {
            if v > 0.0 {
                indices.push(i as u32);
                values.push(v);
            }
        }
        out.push(SpladeSparseVec { indices, values });
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splade_pool_max_over_seq() {
        // batch=1, seq=2, vocab=3. Two unmasked tokens, max-pool selects per-vocab max.
        // Token 0 logits: [1.0, 0.0, -1.0]
        // Token 1 logits: [0.5, 2.0,  3.0]
        // After activation log(1+log(1+x)) (only for x>0):
        //   Token 0: [log(1+log(2)), 0, 0]
        //   Token 1: [log(1+log(1.5)), log(1+log(3)), log(1+log(4))]
        // Max-pool: pick max per vocab dim
        let data = vec![1.0, 0.0, -1.0, 0.5, 2.0, 3.0];
        let mask = vec![1i64, 1];
        let out = splade_pool(&data, &mask, 1, 2, 3);
        assert_eq!(out.len(), 1);
        // All three vocab dims should be nonzero (vocab 2 has +3 logit → log(1+log(4)) ≈ 0.81)
        assert_eq!(out[0].nnz(), 3);
        // Indices sorted
        assert_eq!(out[0].indices, vec![0, 1, 2]);
        // Verify max selection: vocab 0 → max(log(1+log(2)), log(1+log(1.5))) = log(1+log(2))
        let expected_v0 = (1.0_f32 + 2.0_f32.ln()).ln();
        assert!((out[0].values[0] - expected_v0).abs() < 1e-5, "got {:?}", out);
    }

    #[test]
    fn splade_pool_ignores_padding() {
        // batch=1, seq=2, vocab=2. Padding mask zero on token 1: its logits must not appear.
        let data = vec![
            0.5, 0.0, // token 0
            0.0, 99.0, // token 1 — should be ignored
        ];
        let mask = vec![1i64, 0];
        let out = splade_pool(&data, &mask, 1, 2, 2);
        // Only vocab 0 is nonzero; vocab 1 was only seen in the masked-out token.
        assert_eq!(out[0].nnz(), 1);
        assert_eq!(out[0].indices, vec![0]);
    }

    #[test]
    fn splade_pool_all_negative_yields_empty() {
        // All logits ≤ 0 → ReLU zeros them → empty sparse vec.
        let data = vec![-1.0, -2.0, -3.0, -4.0];
        let mask = vec![1i64, 1];
        let out = splade_pool(&data, &mask, 1, 2, 2);
        assert_eq!(out[0].nnz(), 0);
    }
}
