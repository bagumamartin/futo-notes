//! Benchmark the Whisper transcription pipeline end-to-end.
//!
//! Loads a ggml model, then runs N iterations of transcription on the same
//! WAV file. Prints load time + per-iteration timings. The first iteration is
//! the "cold" run (includes any internal whisper.cpp first-call setup); the
//! remaining iterations are "warm" — the steady-state cost we actually care
//! about when caching the model across UI calls.
//!
//! Usage:
//!   WHISPER_MODEL=/path/to/ggml-tiny.en.bin \
//!   WHISPER_AUDIO=/path/to/sample.wav \
//!   WHISPER_ITERS=5 \
//!   cargo run --release --example bench_whisper -p futo-notes-inference
//!
//! Defaults: model at /tmp/voice-bench/ggml-tiny.en.bin, audio at
//! /tmp/voice-bench/sample.wav, 3 iterations.

use std::path::PathBuf;
use std::time::Instant;

use futo_notes_inference::Transcriber;

fn main() {
    let model_path = PathBuf::from(
        std::env::var("WHISPER_MODEL")
            .unwrap_or_else(|_| "/tmp/voice-bench/ggml-tiny.en.bin".to_string()),
    );
    let audio_path = PathBuf::from(
        std::env::var("WHISPER_AUDIO")
            .unwrap_or_else(|_| "/tmp/voice-bench/sample.wav".to_string()),
    );
    let iters: usize = std::env::var("WHISPER_ITERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);

    if !model_path.exists() {
        eprintln!("Model not found at {}", model_path.display());
        eprintln!("Download: curl -L -o {} https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-tiny.en.bin", model_path.display());
        std::process::exit(1);
    }
    if !audio_path.exists() {
        eprintln!("Audio not found at {}", audio_path.display());
        eprintln!("Generate: say -o /tmp/voice-bench/sample.aiff 'test phrase' && afconvert -f WAVE -d LEI16@16000 -c 1 /tmp/voice-bench/sample.aiff /tmp/voice-bench/sample.wav");
        std::process::exit(1);
    }

    // Read WAV → f32 PCM at 16 kHz mono. Bail if the file isn't in the
    // shape Whisper expects so the benchmark numbers are meaningful.
    let reader = hound::WavReader::open(&audio_path)
        .unwrap_or_else(|e| panic!("open {}: {e}", audio_path.display()));
    let spec = reader.spec();
    assert_eq!(spec.channels, 1, "fixture must be mono");
    assert_eq!(spec.sample_rate, 16_000, "fixture must be 16 kHz");
    assert_eq!(spec.bits_per_sample, 16, "fixture must be 16-bit PCM");
    let samples_i16: Vec<i16> = reader
        .into_samples::<i16>()
        .collect::<Result<_, _>>()
        .expect("decode wav");
    let pcm: Vec<f32> = samples_i16
        .iter()
        .map(|&s| s as f32 / 32_768.0)
        .collect();
    let audio_seconds: f64 = pcm.len() as f64 / 16_000.0;

    println!("model:  {}", model_path.display());
    println!("audio:  {} ({:.2}s, {} samples)", audio_path.display(), audio_seconds, pcm.len());
    println!("iters:  {iters}");

    let load_start = Instant::now();
    let mut transcriber = Transcriber::load(&model_path).expect("load whisper model");
    let load_ms = load_start.elapsed().as_secs_f64() * 1_000.0;
    println!("load:   {load_ms:.1} ms");

    let mut timings_ms = Vec::with_capacity(iters);
    let mut last_text = String::new();
    for i in 0..iters {
        let t = Instant::now();
        let text = transcriber.transcribe(&pcm).expect("transcribe");
        let ms = t.elapsed().as_secs_f64() * 1_000.0;
        timings_ms.push(ms);
        println!("run {:02}: {ms:7.1} ms  ({:.2}x realtime)", i + 1, audio_seconds / (ms / 1_000.0));
        last_text = text;
    }

    let mut sorted = timings_ms.clone();
    sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let median = sorted[sorted.len() / 2];
    let min = sorted[0];
    let max = sorted[sorted.len() - 1];

    println!("\n--- summary ({iters} iters, {:.2}s audio) ---", audio_seconds);
    println!("load:   {load_ms:.1} ms");
    println!("min:    {min:.1} ms  ({:.2}x realtime)", audio_seconds / (min / 1_000.0));
    println!("median: {median:.1} ms");
    println!("max:    {max:.1} ms");
    println!("text:   {last_text:?}");
}
