//! On-device search wiring (docs/spec/search.md). [`SearchService`] is a
//! cheap, `Clone`-able handle around the shared `futo_notes_search::SearchEngine`
//! (Tantivy BM25 + its own tokio runtime + background indexer). The engine is
//! booted on the background executor — never before first render (app.md
//! never-gate-render rule; mirrors `boot_vault_scan` in `main.rs`) — and its
//! status observer is forwarded through an mpsc channel drained on the
//! foreground into the [`SearchController`].
//!
//! Query mechanics live in the controller; this module owns the engine lifetime
//! and the synchronous engine calls (`query`, `notify_*`, `rescan`). The engine
//! is shared as `Arc<Mutex<Option<SearchEngine>>>` exactly like the Tauri shim
//! (`apps/tauri/src-tauri/src/search.rs`): it is installed once ready, and a
//! query/notify against a not-yet-installed engine is a harmless no-op.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use futures::StreamExt;
use gpui::{prelude::*, App, AsyncApp, Entity};

use futo_notes_search::{SearchConfig, SearchEngine, SearchStatus, StatusObserver};

use crate::store::search::SearchController;

pub use futo_notes_search::SearchHit;

/// A shareable handle over the BM25 engine. `Send + Sync + Clone` so it can be
/// moved into background tasks; the engine is installed asynchronously once its
/// Tantivy index opens.
#[derive(Clone, Default)]
pub struct SearchService {
    engine: Arc<Mutex<Option<SearchEngine>>>,
}

impl SearchService {
    pub fn new() -> Self {
        Self::default()
    }

    fn install(&self, engine: SearchEngine) {
        if let Ok(mut guard) = self.engine.lock() {
            *guard = Some(engine);
        }
    }

    /// Run a BM25 query. Synchronous (call from the background executor). Empty
    /// results if the engine has not been installed yet or the lock is poisoned.
    pub fn query(&self, query: &str, limit: usize) -> Vec<SearchHit> {
        let Ok(guard) = self.engine.lock() else {
            return Vec::new();
        };
        match guard.as_ref() {
            Some(engine) => engine.query(query, limit).unwrap_or_default(),
            None => Vec::new(),
        }
    }

    /// Whether the keyword index has finished its first reconcile.
    pub fn is_ready(&self) -> bool {
        self.engine
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|e| e.status().keyword.ready))
            .unwrap_or(false)
    }

    /// Incremental index update — a note was added or modified at `rel_path`
    /// (relative to the vault root). For M3/M4/M7 callers (save, watcher, sync).
    #[allow(dead_code)] // wired by M3/M4/M7 (save / watcher / sync) callers.
    pub fn notify_changed(&self, rel_path: String) {
        if let Ok(guard) = self.engine.lock() {
            if let Some(engine) = guard.as_ref() {
                engine.notify_changed(rel_path);
            }
        }
    }

    /// Incremental index update — a note at `rel_path` was removed.
    #[allow(dead_code)] // wired by M3/M4/M7 (save / watcher / sync) callers.
    pub fn notify_removed(&self, rel_path: String) {
        if let Ok(guard) = self.engine.lock() {
            if let Some(engine) = guard.as_ref() {
                engine.notify_removed(rel_path);
            }
        }
    }

    /// Incremental index update — an atomic rename `from` → `to`.
    #[allow(dead_code)] // wired by M3/M4/M7 (save / watcher / sync) callers.
    pub fn notify_renamed(&self, from: String, to: String) {
        if let Ok(guard) = self.engine.lock() {
            if let Some(engine) = guard.as_ref() {
                engine.notify_renamed(from, to);
            }
        }
    }

    /// Force a full corpus rescan (bulk wipes / dir change / live pulls).
    #[allow(dead_code)] // wired by M4/M7 (bulk wipe / dir change / live pull) callers.
    pub fn rescan(&self) {
        if let Ok(guard) = self.engine.lock() {
            if let Some(engine) = guard.as_ref() {
                engine.rescan();
            }
        }
    }
}

/// Boot the search engine for `notes_root` and wire its status into
/// `controller`. Strictly AFTER first render — spawns onto the background
/// executor to open the Tantivy index, installs the engine into the
/// controller's [`SearchService`] handle, then drains status updates on the
/// foreground so `keyword_ready` stays live. Never awaited before render.
pub fn start(controller: Entity<SearchController>, notes_root: PathBuf, cx: &mut App) {
    let service = controller.read(cx).service();
    let index_dir = crate::paths::search_index_dir();
    // futures mpsc: the observer (background threads) sends; the foreground
    // task below drains. The engine holds the sender alive for the app's life.
    let (status_tx, status_rx) = futures::channel::mpsc::unbounded::<SearchStatus>();

    cx.spawn(async move |cx: &mut AsyncApp| {
        let boot_service = service.clone();
        let observer_tx = status_tx;
        let started = cx
            .background_spawn(async move {
                let config = SearchConfig {
                    notes_root,
                    index_dir,
                };
                let on_status: StatusObserver = Arc::new(move |status: &SearchStatus| {
                    // Foreground drain owns UI application; a dropped receiver
                    // (app teardown) just makes this a no-op.
                    let _ = observer_tx.unbounded_send(status.clone());
                });
                match SearchEngine::start(config, on_status) {
                    Ok(engine) => {
                        boot_service.install(engine);
                        Ok(())
                    }
                    Err(e) => Err(e),
                }
            })
            .await;

        if let Err(e) = started {
            eprintln!("[search] failed to start engine: {e}");
            return;
        }

        // Seed the controller with the current snapshot (the index may already
        // be ready), then apply every subsequent observer update.
        let initial_ready = service.is_ready();
        if controller
            .update(cx, |c, cx| c.set_ready(initial_ready, cx))
            .is_err()
        {
            return;
        }
        let mut status_rx = status_rx;
        while let Some(status) = status_rx.next().await {
            if controller
                .update(cx, |c, cx| c.set_ready(status.keyword.ready, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}
