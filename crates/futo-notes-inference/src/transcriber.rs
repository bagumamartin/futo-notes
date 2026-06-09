//! Whisper-based audio transcription via whisper-rs (whisper.cpp).
//!
//! Mirrors the [`crate::Embedder`] shape: a single concrete struct that owns
//! a `WhisperContext` and creates a fresh state per call. Callers pass in
//! 16 kHz mono f32 PCM and receive a transcription string. No streaming,
//! no partial results — the spike is record-then-transcribe.

use std::path::Path;

use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters,
};

use crate::embedder::{Error, Result};

/// Sample rate Whisper expects. Anything else has to be resampled by the
/// caller before being handed to [`Transcriber::transcribe`].
pub const WHISPER_SAMPLE_RATE: u32 = 16_000;

/// A loaded Whisper model. Construct once per session; calling
/// [`Transcriber::transcribe`] creates a throwaway decoder state internally.
pub struct Transcriber {
    ctx: WhisperContext,
}

impl Transcriber {
    /// Load a ggml-format Whisper model (e.g. `ggml-tiny.en.bin`) from disk.
    pub fn load(model_path: &Path) -> Result<Self> {
        let path_str = model_path
            .to_str()
            .ok_or_else(|| Error::Whisper("non-UTF-8 model path".into()))?;
        let ctx = WhisperContext::new_with_params(path_str, WhisperContextParameters::default())
            .map_err(|e| Error::Whisper(format!("load: {e}")))?;
        Ok(Self { ctx })
    }

    /// Force whisper.cpp to allocate its per-state compute buffers and
    /// (on Apple targets with `metal`) JIT-compile its Metal kernels by
    /// transcribing a half second of silence. The first real call after
    /// `warmup` only pays for the actual decode work, not the multi-second
    /// kernel-compile cost.
    ///
    /// Discards any output. Errors propagate so callers can decide whether
    /// to surface them (usually fire-and-forget is fine).
    pub fn warmup(&mut self) -> Result<()> {
        let silent = vec![0.0f32; (WHISPER_SAMPLE_RATE / 2) as usize];
        let _ = self.transcribe(&silent)?;
        Ok(())
    }

    /// Transcribe a buffer of 16 kHz mono f32 PCM samples and return the
    /// concatenated text of all segments (trimmed).
    pub fn transcribe(&mut self, pcm: &[f32]) -> Result<String> {
        let mut state = self
            .ctx
            .create_state()
            .map_err(|e| Error::Whisper(format!("state: {e}")))?;

        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() as i32).clamp(1, 4))
            .unwrap_or(2);

        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_n_threads(threads);
        params.set_language(Some("en"));
        params.set_translate(false);
        params.set_print_special(false);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_suppress_blank(true);
        params.set_no_context(true);

        state
            .full(params, pcm)
            .map_err(|e| Error::Whisper(format!("full: {e}")))?;

        let n = state
            .full_n_segments()
            .map_err(|e| Error::Whisper(format!("segments: {e}")))?;
        let mut out = String::new();
        for i in 0..n {
            let seg = state
                .full_get_segment_text(i)
                .map_err(|e| Error::Whisper(format!("segment {i}: {e}")))?;
            out.push_str(&seg);
        }
        Ok(out.trim().to_string())
    }
}
