//! `SyncBridge` — the tokio↔GPUI bridge over the shared `futo-notes-sync`
//! crate. This is the desktop analogue of the native shells'
//! `futo-notes-ffi::SyncClient` (UniFFI marshals its async methods onto a
//! tokio runtime; we run our OWN runtime and marshal RESULTS back to the GPUI
//! foreground over a channel) and of the Tauri shell's `sync.rs`/`sync_state.rs`
//! (Tauri events → our `SyncUiEvent`s; the same watcher-suppression pre-write
//! hook).
//!
//! ## The threading contract (top risk #6 in the plan)
//!
//! Every method is called from the GPUI foreground and returns immediately —
//! the actual work is spawned on a dedicated multi-thread tokio runtime (2
//! workers, named threads). Results/progress cross back as [`SyncUiEvent`]s on
//! an [`UnboundedSender`] that a foreground `cx.spawn` task drains (see
//! [`crate::store::sync::SyncController`]). **Nothing here ever blocks the UI
//! thread** — there is no `block_on` on the foreground; the only session locks
//! taken synchronously (`stop_live`/`note_changed`) are `std::sync::Mutex`
//! `try_send`/`take`, never network I/O.
//!
//! ## What it drives
//!
//! The shared [`SyncSession`] owns the connected-state cell, the sync-gate, and
//! the live-task lifecycle; the orchestrator (`connect`/`resume`/`run_sync`)
//! and the SSE loop (`live::watch`) are the crate's. This module supplies the
//! two adapter touchpoints the crate leaves generic:
//!   - **progress** → mapped to human phase strings (settings-visual.md) and
//!     forwarded as `Progress` events;
//!   - **pre-write** → registers each touched relative path in the shared
//!     [`SuppressionMap`] BEFORE the orchestrator writes it, so the filesystem
//!     watcher swallows sync's own writes (the `Synced` summary is the
//!     authoritative refresh signal, not the watcher echo).
//!
//! Sync is **push-first** on every trigger (connect's initial sync, `sync_now`,
//! and the live loop's cycle) because `run_sync` pushes local edits before any
//! pull writes to disk — a peer edit can never silently clobber an
//! unpushed local edit (sync.md data-safety invariant).

use std::path::PathBuf;
use std::sync::Arc;

use futures::channel::mpsc::{unbounded, UnboundedReceiver, UnboundedSender};
use tokio::runtime::Runtime;

use futo_notes_sync::live::{LiveFuture, LiveHandle, SyncSessionListener};
use futo_notes_sync::{ConnectedState, SyncCounts, SyncProgress, SyncSession};

use crate::services::watcher::{suppress_filename, SuppressionMap};

// ── Public data types crossing the channel ──────────────────────────────────

/// The stored connection identity — everything `resume` needs and everything
/// the app-state persists (server URL + token + user/collection ids +
/// password). Field-compatible with the `e2ee*` `.app-state.json` keys.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SyncCreds {
    pub server_url: String,
    pub token: String,
    pub user_id: String,
    pub collection_id: String,
    pub password: String,
}

/// Outcome of a fresh `connect` (probe/login/collection/vault-key). Carries the
/// values the controller persists as credentials plus the server-reported
/// `auth_mode` (informational; unused by the desktop persist path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectInfo {
    pub server_url: String,
    pub token: String,
    pub user_id: String,
    pub collection_id: String,
    pub auth_mode: String,
    pub password: String,
}

impl ConnectInfo {
    /// The credential snapshot to persist / resume from.
    pub fn creds(&self) -> SyncCreds {
        SyncCreds {
            server_url: self.server_url.clone(),
            token: self.token.clone(),
            user_id: self.user_id.clone(),
            collection_id: self.collection_id.clone(),
            password: self.password.clone(),
        }
    }
}

/// The public projection of the orchestrator's rich `SyncSummary` (the private
/// hash-bookkeeping fields are dropped). The controller uses `peer_updated_ids`
/// / `peer_deleted_ids` / `renamed` to refresh the store + reindex + adopt.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncSummaryLite {
    pub uploaded: u32,
    pub downloaded: u32,
    pub deleted: u32,
    pub conflicts: u32,
    pub updated_ids: Vec<String>,
    pub deleted_ids: Vec<String>,
    pub peer_updated_ids: Vec<String>,
    pub peer_deleted_ids: Vec<String>,
    /// `(from_id, to_id)` pairs.
    pub renamed: Vec<(String, String)>,
}

impl From<&futo_notes_sync::SyncSummary> for SyncSummaryLite {
    fn from(s: &futo_notes_sync::SyncSummary) -> Self {
        SyncSummaryLite {
            uploaded: s.uploaded,
            downloaded: s.downloaded,
            deleted: s.deleted,
            conflicts: s.conflicts,
            updated_ids: s.updated_ids.clone(),
            deleted_ids: s.deleted_ids.clone(),
            peer_updated_ids: s.peer_updated_ids.clone(),
            peer_deleted_ids: s.peer_deleted_ids.clone(),
            renamed: s
                .renamed
                .iter()
                .map(|r| (r.from_id.clone(), r.to_id.clone()))
                .collect(),
        }
    }
}

/// A successful connect/resume, delivered via [`SyncUiEvent::ConnectDone`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectSuccess {
    pub info: ConnectInfo,
    /// `Some` when the connection itself succeeded (so credentials are valid
    /// and get persisted) but the *initial* sync failed — the controller
    /// surfaces this as an error while still landing in the connected state.
    pub sync_error: Option<String>,
    /// The initial sync's summary (empty for a bare `resume`, whose catch-up
    /// pull runs later via the live loop).
    pub summary: SyncSummaryLite,
    /// `true` when this connect ran a real initial sync (so the controller
    /// stamps `last_synced_at`); `false` for a bare `resume`, whose first
    /// catch-up pull arrives later as a `Synced` event.
    pub did_sync: bool,
}

/// Events the bridge pushes to the foreground drain in [`SyncController`].
/// Named to mirror the Tauri `sync:*` events + the FFI `SyncEventListener`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncUiEvent {
    /// A human-readable progress phase (settings-visual.md blocking overlay):
    /// "Connecting to server...", "Syncing notes...", "Reconciling N/M…",
    /// "Uploading N/M…", "Downloading N/M…".
    Progress(String),
    /// A sync cycle (manual `sync_now` or a live pull/push) completed.
    Synced(SyncSummaryLite),
    /// A manual `sync_now` failed (message already rewritten to friendly copy).
    SyncFailed(String),
    /// The live SSE stream connected (or reconnected) cleanly.
    LiveConnected,
    /// A non-fatal live error; the loop is reconnecting with backoff.
    LiveError(String),
    /// The live loop stopped (cancelled / disconnected / fatal auth).
    LiveStopped,
    /// The pinned collection is gone (404) — the vault was collapsed by the
    /// single-vault migration. The controller heals by re-connecting once.
    CollectionGone(String),
    /// A `connect`/`resume` finished: `Ok` carries the identity + initial-sync
    /// outcome; `Err` is a connect failure (friendly copy).
    ConnectDone(Result<ConnectSuccess, String>),
}

// ── Error copy (port of syncServiceE2ee `getSyncErrorMessage`) ───────────────

/// Rewrite an opaque transport error into actionable copy. The TS
/// `getSyncErrorMessage` rewrites `fetch`'s `TypeError` ("failed to fetch" /
/// "load failed" / "networkerror") to this exact string; on the Rust side the
/// equivalent is a reqwest transport error (connection refused / DNS / connect
/// timeout), which the crate stringifies as `transport error: …`. Everything
/// else (incl. HTTP 401 auth failures) passes through verbatim — the TS test
/// `getSyncErrorMessage('401 Unauthorized') === '401 Unauthorized'` locks that.
pub(crate) fn friendly_error(msg: &str) -> String {
    let lower = msg.to_lowercase();
    if lower.contains("transport error")
        || lower.contains("error sending request")
        || lower.contains("connection refused")
        || lower.contains("dns error")
        || lower.contains("failed to lookup")
        || lower.contains("tcp connect")
    {
        return "Could not reach server — check the URL and make sure it's running".to_string();
    }
    msg.to_string()
}

/// Map an orchestrator `SyncProgress` phase to the settings-visual overlay
/// label + `current/total` counter.
pub(crate) fn format_phase(p: &SyncProgress) -> String {
    let label = match p.phase {
        "reconciling" => "Reconciling",
        "pushing" => "Uploading",
        "pulling" => "Downloading",
        other => other,
    };
    format!("{label} {}/{}…", p.current, p.total)
}

fn is_collection_gone(msg: &str) -> bool {
    msg.contains("collection-gone")
}

// ── The bridge ───────────────────────────────────────────────────────────────

struct SyncBridgeInner {
    /// Dedicated multi-thread runtime — all async sync work runs here, never on
    /// the GPUI executor.
    runtime: Runtime,
    session: SyncSession,
    notes_root: PathBuf,
    /// Shared with the watcher + vault mutations: sync's writes register here
    /// (pre-write hook) so the watcher swallows its own echoes.
    suppressions: SuppressionMap,
    events: UnboundedSender<SyncUiEvent>,
}

impl SyncBridgeInner {
    fn emit(&self, event: SyncUiEvent) {
        // A dropped receiver (app teardown) makes this a harmless no-op.
        let _ = self.events.unbounded_send(event);
    }

    /// Gated, push-first full sync cycle with progress→phase mapping and
    /// watcher suppression, committing the advanced state. Shared by connect's
    /// initial sync and `sync_now`. Holds the sync-gate for the whole cycle so
    /// the cursor can't regress against a concurrent live pull.
    async fn run_full_sync(&self) -> Result<SyncSummaryLite, String> {
        let _gate = self.session.lock_sync_gate().await;
        let snap = match self.session.snapshot().await {
            Some(s) => s,
            None => return Ok(SyncSummaryLite::default()), // disconnected → no-op
        };
        let events = self.events.clone();
        let progress = move |p: SyncProgress| {
            let _ = events.unbounded_send(SyncUiEvent::Progress(format_phase(&p)));
        };
        let suppressions = self.suppressions.clone();
        let pre_write = move |filename: &str| suppress_filename(&suppressions, filename);
        let (summary, next) =
            futo_notes_sync::run_sync(&snap, &self.notes_root, &progress, &pre_write)
                .await
                .map_err(|e| e.to_string())?;
        self.session.set_connected(next).await;
        Ok((&summary).into())
    }
}

/// The GPUI-side sync bridge. Cheap to clone (`Arc` inside); held by the
/// [`SyncController`]. One instance per vault.
#[derive(Clone)]
pub struct SyncBridge {
    inner: Arc<SyncBridgeInner>,
}

impl SyncBridge {
    /// Build a bridge for the vault at `notes_root`, sharing `suppressions`
    /// with the watcher. Returns the bridge + the [`UnboundedReceiver`] the
    /// controller drains on the foreground. Spawns the tokio runtime eagerly
    /// (thread creation only — no I/O, so it never gates first render).
    pub fn new(
        notes_root: PathBuf,
        suppressions: SuppressionMap,
    ) -> (Self, UnboundedReceiver<SyncUiEvent>) {
        let (tx, rx) = unbounded::<SyncUiEvent>();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("futo-sync-bridge")
            .enable_all()
            .build()
            .expect("failed to build sync-bridge tokio runtime");
        let inner = Arc::new(SyncBridgeInner {
            runtime,
            session: SyncSession::new(),
            notes_root,
            suppressions,
            events: tx,
        });
        (SyncBridge { inner }, rx)
    }

    /// Connect (probe auth → login → pick/create collection → fetch/mint the
    /// vault key → load the object map) and run a push-first initial sync.
    /// Emits `Progress` throughout, then a single `ConnectDone`.
    pub fn connect(&self, server_url: String, password: String) {
        let inner = Arc::clone(&self.inner);
        let rt = inner.runtime.handle().clone();
        rt.spawn(async move {
            inner.emit(SyncUiEvent::Progress("Connecting to server...".to_string()));
            let (connected, result) =
                match futo_notes_sync::connect(&inner.notes_root, &server_url, &password).await {
                    Ok(v) => v,
                    Err(e) => {
                        inner.emit(SyncUiEvent::ConnectDone(Err(friendly_error(&e.to_string()))));
                        return;
                    }
                };
            inner.session.set_connected(connected).await;
            let info = ConnectInfo {
                server_url: server_url.clone(),
                token: result.token,
                user_id: result.user_id,
                collection_id: result.collection_id,
                auth_mode: result.auth_mode.to_string(),
                password: password.clone(),
            };
            inner.emit(SyncUiEvent::Progress("Syncing notes...".to_string()));
            // A successful connect auto-runs a first sync (sync.md). A failure
            // here still leaves us connected (creds valid) — surface it but keep
            // the identity so the connected UI + "Sync now" retry work.
            let done = match inner.run_full_sync().await {
                Ok(summary) => ConnectSuccess {
                    info,
                    sync_error: None,
                    summary,
                    did_sync: true,
                },
                Err(e) => ConnectSuccess {
                    info,
                    sync_error: Some(friendly_error(&e)),
                    summary: SyncSummaryLite::default(),
                    did_sync: true,
                },
            };
            inner.emit(SyncUiEvent::ConnectDone(Ok(done)));
        });
    }

    /// Resume a persisted session (no re-login): re-derive the vault key from
    /// the stored password against the server key material. Emits `ConnectDone`
    /// (with an empty summary — the live loop's first cycle catches up) or, on
    /// a 404, `CollectionGone` for the controller to heal.
    pub fn resume(&self, creds: SyncCreds) {
        let inner = Arc::clone(&self.inner);
        let rt = inner.runtime.handle().clone();
        rt.spawn(async move {
            match futo_notes_sync::resume(
                &inner.notes_root,
                &creds.server_url,
                &creds.token,
                &creds.user_id,
                &creds.collection_id,
                &creds.password,
            )
            .await
            {
                Ok(connected) => {
                    inner.session.set_connected(connected).await;
                    let info = ConnectInfo {
                        server_url: creds.server_url,
                        token: creds.token,
                        user_id: creds.user_id,
                        collection_id: creds.collection_id,
                        auth_mode: String::new(),
                        password: creds.password,
                    };
                    inner.emit(SyncUiEvent::ConnectDone(Ok(ConnectSuccess {
                        info,
                        sync_error: None,
                        summary: SyncSummaryLite::default(),
                        did_sync: false,
                    })));
                }
                Err(e) => {
                    let msg = e.to_string();
                    if is_collection_gone(&msg) {
                        inner.emit(SyncUiEvent::CollectionGone(msg));
                    } else {
                        inner.emit(SyncUiEvent::ConnectDone(Err(friendly_error(&msg))));
                    }
                }
            }
        });
    }

    /// Run one manual push-first sync. `resume_creds` supplies the identity to
    /// re-establish the session first when the in-memory session is gone (cold
    /// boot without resume, or after "Forget password" + restart) — the port of
    /// `ensureConnected`. Emits `Synced` / `SyncFailed` / `CollectionGone`.
    pub fn sync_now(&self, resume_creds: Option<SyncCreds>) {
        let inner = Arc::clone(&self.inner);
        let rt = inner.runtime.handle().clone();
        rt.spawn(async move {
            if inner.session.snapshot().await.is_none() {
                match resume_creds {
                    Some(c) => {
                        match futo_notes_sync::resume(
                            &inner.notes_root,
                            &c.server_url,
                            &c.token,
                            &c.user_id,
                            &c.collection_id,
                            &c.password,
                        )
                        .await
                        {
                            Ok(connected) => inner.session.set_connected(connected).await,
                            Err(e) => {
                                let msg = e.to_string();
                                if is_collection_gone(&msg) {
                                    inner.emit(SyncUiEvent::CollectionGone(msg));
                                } else {
                                    inner.emit(SyncUiEvent::SyncFailed(friendly_error(&msg)));
                                }
                                return;
                            }
                        }
                    }
                    None => {
                        inner.emit(SyncUiEvent::SyncFailed("Sync is not configured".to_string()));
                        return;
                    }
                }
            }
            match inner.run_full_sync().await {
                Ok(summary) => inner.emit(SyncUiEvent::Synced(summary)),
                Err(e) => {
                    if is_collection_gone(&e) {
                        inner.emit(SyncUiEvent::CollectionGone(e));
                    } else {
                        inner.emit(SyncUiEvent::SyncFailed(friendly_error(&e)));
                    }
                }
            }
        });
    }

    /// Start the SSE live loop (idempotent — replaces any running loop). Pulls
    /// on every `ready`/`change` + a 45s safety poll, and pushes debounced local
    /// edits (see [`note_changed`](Self::note_changed)). The `cycle` closure runs
    /// the SAME push-first `run_sync` as `sync_now`, emitting a rich `Synced`
    /// from inside the closure (mirroring the Tauri `sync:live-synced` event).
    /// Synchronous + non-blocking: the loop is spawned on the runtime.
    pub fn start_live(&self) {
        let inner = &self.inner;
        let session_inner = inner.session.inner_arc();
        let sync_gate = inner.session.sync_gate_arc();
        let notes_root = inner.notes_root.clone();
        let suppressions = inner.suppressions.clone();
        let events = inner.events.clone();
        let listener: Arc<dyn SyncSessionListener> = Arc::new(BridgeListener {
            events: events.clone(),
        });
        let rt = inner.runtime.handle().clone();

        inner.session.start_live_with(
            listener,
            |listener| LiveHandle {
                snapshot: {
                    let si = Arc::clone(&session_inner);
                    Box::new(move || -> LiveFuture<Option<ConnectedState>> {
                        let si = Arc::clone(&si);
                        Box::pin(async move { si.lock().await.clone() })
                    })
                },
                cycle: bridge_cycle(session_inner, sync_gate, suppressions, notes_root, events),
                listener,
            },
            move |handle, cancel_rx, note_rx| {
                rt.spawn(async move {
                    futo_notes_sync::live::watch(handle, cancel_rx, note_rx).await;
                })
            },
        );
    }

    /// Stop the live loop if running (safe when not running).
    pub fn stop_live(&self) {
        self.inner.session.stop_live();
    }

    /// Signal a local note change — the write-once auto-push input. No-op when
    /// no live loop is running (disconnected), so it is safe to call after
    /// every local save/CRUD. The loop debounces (~1s) and pushes to peers.
    pub fn note_changed(&self) {
        self.inner.session.note_changed();
    }

    /// Disconnect: stop the live loop, clear the in-memory session, and delete
    /// the persisted `.e2ee-state.json`. Fire-and-forget (the clear + file
    /// delete run on the runtime).
    pub fn disconnect(&self) {
        self.inner.session.stop_live();
        let inner = Arc::clone(&self.inner);
        let rt = inner.runtime.handle().clone();
        rt.spawn(async move {
            inner.session.clear().await;
            let _ = futo_notes_sync::state::delete_state_file(&inner.notes_root);
        });
    }
}

/// The gated full-cycle closure driving the live loop (both the SSE-pull and
/// the debounced auto-push fire it). Mirrors Tauri's `gated_run_sync_closure`:
/// gate → snapshot → push-first `run_sync` → commit → emit the rich `Synced`.
fn bridge_cycle(
    inner: Arc<tokio::sync::Mutex<Option<ConnectedState>>>,
    sync_gate: Arc<tokio::sync::Mutex<()>>,
    suppressions: SuppressionMap,
    notes_root: PathBuf,
    events: UnboundedSender<SyncUiEvent>,
) -> Box<dyn Fn() -> LiveFuture<Result<Option<SyncCounts>, String>> + Send + Sync> {
    Box::new(move || -> LiveFuture<Result<Option<SyncCounts>, String>> {
        let inner = Arc::clone(&inner);
        let sync_gate = Arc::clone(&sync_gate);
        let suppressions = suppressions.clone();
        let notes_root = notes_root.clone();
        let events = events.clone();
        Box::pin(async move {
            let _gate = sync_gate.lock().await;
            let snap = match inner.lock().await.clone() {
                Some(s) => s,
                None => return Ok(None),
            };
            let progress = |_p: SyncProgress| {}; // no overlay during the live loop
            let pre_write = move |filename: &str| suppress_filename(&suppressions, filename);
            let (summary, next) =
                futo_notes_sync::run_sync(&snap, &notes_root, &progress, &pre_write)
                    .await
                    .map_err(|e| e.to_string())?;
            *inner.lock().await = Some(next);
            // The rich summary drives the foreground refresh (the thin
            // `on_synced` counts below are inert — same split as Tauri).
            let _ = events.unbounded_send(SyncUiEvent::Synced((&summary).into()));
            Ok(Some((&summary).into()))
        })
    })
}

/// Projects the shared [`SyncSessionListener`] lifecycle onto [`SyncUiEvent`]s.
/// `on_synced` is inert: the rich `Synced` is emitted from `bridge_cycle`.
struct BridgeListener {
    events: UnboundedSender<SyncUiEvent>,
}

impl SyncSessionListener for BridgeListener {
    fn on_synced(&self, _counts: SyncCounts) {}
    fn on_connected(&self) {
        let _ = self.events.unbounded_send(SyncUiEvent::LiveConnected);
    }
    fn on_error(&self, message: String) {
        let event = if is_collection_gone(&message) {
            SyncUiEvent::CollectionGone(message)
        } else {
            SyncUiEvent::LiveError(message)
        };
        let _ = self.events.unbounded_send(event);
    }
    fn on_stopped(&self) {
        let _ = self.events.unbounded_send(SyncUiEvent::LiveStopped);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::Mutex;

    #[test]
    fn friendly_error_rewrites_transport_but_passes_auth_through() {
        // Transport failures → the actionable "could not reach" copy.
        assert_eq!(
            friendly_error("transport error: error sending request for url (...)"),
            "Could not reach server — check the URL and make sure it's running"
        );
        assert_eq!(
            friendly_error("tcp connect error: Connection refused (os error 61)"),
            "Could not reach server — check the URL and make sure it's running"
        );
        // Auth + other HTTP errors pass through verbatim (parity with the TS
        // `getSyncErrorMessage('401 Unauthorized') === '401 Unauthorized'`).
        assert_eq!(friendly_error("HTTP 401: Unauthorized"), "HTTP 401: Unauthorized");
        assert_eq!(friendly_error("invalid password"), "invalid password");
    }

    #[test]
    fn format_phase_maps_orchestrator_phases_to_overlay_labels() {
        let mk = |phase, current, total| SyncProgress {
            phase,
            current,
            total,
        };
        assert_eq!(format_phase(&mk("reconciling", 2, 5)), "Reconciling 2/5…");
        assert_eq!(format_phase(&mk("pushing", 1, 3)), "Uploading 1/3…");
        assert_eq!(format_phase(&mk("pulling", 4, 4)), "Downloading 4/4…");
        // Unknown phase falls back to its own label.
        assert_eq!(format_phase(&mk("weird", 0, 0)), "weird 0/0…");
    }

    #[test]
    fn collection_gone_detection_matches_the_prefix() {
        assert!(is_collection_gone("collection-gone: HTTP 404"));
        assert!(is_collection_gone("wrapped: collection-gone: HTTP 404"));
        assert!(!is_collection_gone("transport error: boom"));
        assert!(!is_collection_gone("HTTP 401: Unauthorized"));
    }

    /// The pre-write hook the bridge threads into `run_sync` must register each
    /// touched path in the shared suppression map BEFORE the orchestrator
    /// writes it (so the watcher swallows sync's own writes). This exercises the
    /// exact closure wiring against a real [`SuppressionMap`].
    #[test]
    fn pre_write_hook_registers_paths_for_watcher_suppression() {
        let suppressions: SuppressionMap = Arc::new(Mutex::new(HashMap::new()));
        // Build the closure the same way `run_full_sync` / `bridge_cycle` do.
        let hook = {
            let suppressions = suppressions.clone();
            move |filename: &str| suppress_filename(&suppressions, filename)
        };
        hook("Specs/alpha.md");
        hook("beta.md");
        let map = suppressions.lock().unwrap();
        assert!(map.contains_key("Specs/alpha.md"));
        assert!(map.contains_key("beta.md"));
        assert!(!map.contains_key("never-touched.md"));
    }

    #[test]
    fn summary_lite_projects_public_fields_and_renames() {
        let mut rich = futo_notes_sync::SyncSummary::default();
        rich.uploaded = 2;
        rich.downloaded = 3;
        rich.peer_updated_ids = vec!["a".into(), "b".into()];
        rich.peer_deleted_ids = vec!["gone".into()];
        rich.renamed = vec![futo_notes_sync::RenamePair {
            from_id: "old".into(),
            to_id: "new".into(),
        }];
        let lite: SyncSummaryLite = (&rich).into();
        assert_eq!(lite.uploaded, 2);
        assert_eq!(lite.downloaded, 3);
        assert_eq!(lite.peer_updated_ids, vec!["a".to_string(), "b".to_string()]);
        assert_eq!(lite.peer_deleted_ids, vec!["gone".to_string()]);
        assert_eq!(lite.renamed, vec![("old".to_string(), "new".to_string())]);
    }

    #[test]
    fn connect_info_creds_snapshot_carries_identity() {
        let info = ConnectInfo {
            server_url: "http://x".into(),
            token: "tok".into(),
            user_id: "u".into(),
            collection_id: "c".into(),
            auth_mode: "password".into(),
            password: "pw".into(),
        };
        let creds = info.creds();
        assert_eq!(creds.server_url, "http://x");
        assert_eq!(creds.token, "tok");
        assert_eq!(creds.user_id, "u");
        assert_eq!(creds.collection_id, "c");
        assert_eq!(creds.password, "pw");
    }
}
