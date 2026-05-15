//! Search subsystem: two Tantivy indices (BM25 + SPLADE) plus an indexer task.
//!
//! Replaces both the MiniSearch TS keyword index and the custom binary
//! SPLADE sparse-index. See `.claude/plans/rewrite-search-we-are-polished-graham.md`.
//!
//! - **BM25 index** (`bm25/`): one doc per note. Title + body + tags + folder.
//! - **SPLADE index** (`splade/`): one doc per chunk. Pre-tokenized SPLADE
//!   expansion terms, frequency encodes the quantized weight.
//! - **Indexer task**: long-lived tokio task. Reconciles at boot, then
//!   processes `IndexerMsg`s from the filesystem watcher.
//! - **Custom scorer**: `WeightedSpladeQuery` does sparse dot-product over
//!   the SPLADE index by reading term_freq and dividing by `SPLADE_SCALE`.

pub mod indexer;
pub mod splade_scorer;
pub mod tantivy_indices;

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, State};
use tokio::sync::mpsc;

use self::indexer::{IndexerHandle, IndexerMsg};

/// Quantization scale: SPLADE weights are multiplied by this and rounded
/// to produce term frequencies. Higher = better precision, larger index.
///
/// 32 gives 5-bit precision (min representable weight = 1/32 ≈ 0.031). SPLADE
/// weights below ~0.05 are noise — they correspond to expansion-term logits in
/// the bottom of the activated distribution and don't drive retrieval. The
/// per-token allocation cost in `build_splade_pretokenized` scales linearly
/// with this value (each expansion term emits `round(weight * SCALE)` Tantivy
/// `Token` clones), so smaller is better as long as quality holds.
pub const SPLADE_SCALE: f32 = 32.0;

/// Default top-K per index before RRF fusion.
pub const DEFAULT_PER_INDEX_TOPK: usize = 50;

/// Search-subsystem state held in `CoreState`. Built in `init_on_startup`.
#[derive(Default)]
pub struct SearchState {
    inner: Mutex<Option<SearchStateInner>>,
}

struct SearchStateInner {
    /// Channel to the indexer task.
    tx: mpsc::UnboundedSender<IndexerMsg>,
    /// Live status snapshot. Updated by the indexer; read by `search_status`.
    status: Arc<Mutex<SearchStatus>>,
    /// Handle for direct querying (holds shared Tantivy readers).
    handle: IndexerHandle,
}

impl SearchState {
    pub fn send(&self, msg: IndexerMsg) {
        if let Ok(guard) = self.inner.lock() {
            if let Some(inner) = guard.as_ref() {
                let _ = inner.tx.send(msg);
            }
        }
    }

    pub fn status(&self) -> SearchStatus {
        self.inner
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|i| i.status.lock().ok().map(|s| s.clone())))
            .flatten()
            .unwrap_or_default()
    }

    fn install(&self, inner: SearchStateInner) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(inner);
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct KeywordStatus {
    pub ready: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpladeStatus {
    pub ready: bool,
    pub indexed: u32,
    pub total: u32,
    /// First-launch compile of the CoreML MLProgram blocks `SpladeDocEncoder::load`
    /// for ~40s on Apple Silicon. We surface that as a distinct UI state so the
    /// indicator doesn't look frozen at "0 / N".
    pub compiling: bool,
    /// One of: "model_file_missing", "encoder_load_failed",
    /// "armv7_unsupported", or None.
    pub fallback_reason: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchStatus {
    pub keyword: KeywordStatus,
    pub splade: SpladeStatus,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub note_id: String,
    pub score: f32,
    /// "bm25" | "hybrid"
    pub source: String,
}

/// Spawn the indexer task and install its handle into `SearchState`. Idempotent.
pub fn init_on_startup(app: &AppHandle) {
    let _ = splade_trace(b"init_on_startup ENTER\n");
    let state: State<'_, super::CoreState> = app.state();
    if state.search.inner.lock().map(|g| g.is_some()).unwrap_or(false) {
        let _ = splade_trace(b"init_on_startup: already initialized\n");
        return;
    }
    let notes_root = match crate::core::notes_root(app) {
        Ok(p) => p,
        Err(e) => {
            let _ = splade_trace(format!("init_on_startup: notes_root err: {e}\n"));
            eprintln!("[search] cannot resolve notes root: {e}");
            return;
        }
    };
    let _ = splade_trace(format!("init_on_startup: notes_root={}\n", notes_root.display()));
    let index_root = match app_search_dir(app) {
        Ok(p) => p,
        Err(e) => {
            let _ = splade_trace(format!("init_on_startup: index_root err: {e}\n"));
            eprintln!("[search] cannot resolve app search dir: {e}");
            return;
        }
    };
    let _ = splade_trace(format!("init_on_startup: index_root={}\n", index_root.display()));
    let status = Arc::new(Mutex::new(SearchStatus::default()));
    let (tx, rx) = mpsc::unbounded_channel::<IndexerMsg>();
    match indexer::spawn(app.clone(), notes_root, index_root, rx, status.clone()) {
        Ok(handle) => {
            let _ = splade_trace(b"init_on_startup: indexer::spawn returned Ok\n");
            state.search.install(SearchStateInner { tx, status, handle });
        }
        Err(e) => {
            let _ = splade_trace(format!("init_on_startup: indexer::spawn err: {e}\n"));
            eprintln!("[search] failed to start indexer: {e}");
        }
    }
}

/// Where Tantivy indices live on disk. Stays out of the notes vault.
pub fn app_search_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let base = crate::core::app_data_dir(app)?;
    let dir = base.join("search");
    std::fs::create_dir_all(&dir).map_err(|e| format!("create_dir_all search: {e}"))?;
    Ok(dir)
}

/// Push the current status snapshot to the webview.
pub fn emit_status(app: &AppHandle, status: &SearchStatus) {
    let _ = app.emit("search:status", status);
}

/// Append a line to the SPLADE trace log. Used for offline debugging
/// when stderr is being eaten by launchd. Cheap: opens-appends-closes per
/// call. Never panics — failure is silently ignored.
///
/// `/tmp/...` is unreachable for an Android app process (the dir exists but
/// the app uid lacks write perms), so on Android we route the trace to
/// stderr — Tauri's RustStdoutStderr shim then surfaces it in
/// `adb logcat`. Desktop keeps the file path; that's the form launchd
/// debugging actually needs.
pub(crate) fn splade_trace<S: AsRef<[u8]>>(msg: S) {
    use std::io::Write;
    let bytes = msg.as_ref();
    #[cfg(target_os = "android")]
    {
        let _ = std::io::stderr().write_all(bytes);
        return;
    }
    #[cfg(not(target_os = "android"))]
    {
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open("/tmp/futo-splade-trace.log")
        {
            let _ = f.write_all(bytes);
        }
    }
}

#[tauri::command]
pub async fn search_query(
    state: State<'_, super::CoreState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<SearchHit>, String> {
    let handle = state
        .search
        .inner
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|i| i.handle.clone()))
        .ok_or_else(|| "search not initialized".to_string())?;
    let limit = limit.unwrap_or(50);
    tauri::async_runtime::spawn_blocking(move || handle.query(&query, limit))
        .await
        .map_err(|e| format!("join error: {e}"))?
}

#[tauri::command]
pub async fn search_status(state: State<'_, super::CoreState>) -> Result<SearchStatus, String> {
    Ok(state.search.status())
}

#[tauri::command]
pub async fn search_rebuild(state: State<'_, super::CoreState>) -> Result<(), String> {
    state.search.send(IndexerMsg::Rescan);
    Ok(())
}

/// Debug-only command: re-run the model/tokenizer probes and report what was
/// resolved + file sizes. Used to diagnose `encoder_load_failed` on iOS where
/// stderr doesn't reach os_log so eprintln from `load_encoder` is invisible.
#[tauri::command]
pub async fn search_debug_paths(app: AppHandle) -> Result<serde_json::Value, String> {
    use serde_json::json;
    let (model_path, model_size, variant) = match crate::core::locate_splade_model_file(&app) {
        Some((p, v)) => {
            let sz = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            (p.display().to_string(), sz, format!("{v:?}"))
        }
        None => (String::from("<not found>"), 0, String::from("<none>")),
    };
    let (tok_path, tok_size) = match crate::core::locate_splade_tokenizer_file(&app) {
        Some(p) => {
            let sz = std::fs::metadata(&p).map(|m| m.len()).unwrap_or(0);
            (p.display().to_string(), sz)
        }
        None => (String::from("<not found>"), 0),
    };
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<unknown>".into());
    let resource_dir = app
        .path()
        .resource_dir()
        .ok()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<unknown>".into());
    Ok(json!({
        "exe": exe,
        "resource_dir": resource_dir,
        "model_path": model_path,
        "model_size": model_size,
        "model_variant": variant,
        "tokenizer_path": tok_path,
        "tokenizer_size": tok_size,
    }))
}
