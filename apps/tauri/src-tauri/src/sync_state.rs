//! Tauri-managed E2EE sync state.
//!
//! Thin wrapper around the shared `futo-notes-sync` crate. The crate owns
//! the orchestrator, the `ConnectedState` type, the on-disk `.e2ee-state.json`
//! format, and all persistence/migration logic. This module is just the
//! Tauri-managed cell that holds the in-memory session.
//!
//! Discipline mirrors `futo-notes-ffi`'s `SyncClient`:
//!   - `inner` holds the optional `ConnectedState` behind an async mutex,
//!     locked only briefly (clone / commit) and never across network I/O.
//!   - `sync_gate` serializes every snapshot→sync→commit critical section
//!     (manual `e2ee_sync_run` and the live loop's pull) so the persisted
//!     `max_version` cursor can never regress.
//!   - `live` holds the running live-sync task (Phase 3).
//!
//! Persistence is the crate's concern now: `connect` / `run_sync` persist
//! internally, and `e2ee_disconnect` calls `futo_notes_sync::state::delete_state_file`.

use std::sync::Arc;

use futo_notes_sync::ConnectedState;
use tokio::sync::Mutex;

/// A running live-sync task: a cancel channel + the spawned task's join handle.
pub struct LiveTask {
    pub cancel: tokio::sync::mpsc::Sender<()>,
    pub join: tauri::async_runtime::JoinHandle<()>,
}

/// Tauri-managed sync state cell.
#[derive(Default)]
pub struct SyncState {
    inner: Arc<Mutex<Option<ConnectedState>>>,
    /// Serializes manual sync vs. live pull so the object-map cursor can't
    /// regress when a user-tapped sync races the live loop.
    sync_gate: Arc<Mutex<()>>,
    /// The running live-sync task, if any. `std::sync::Mutex` so `stop_live`
    /// (sync) can swap it without an executor.
    live: std::sync::Mutex<Option<LiveTask>>,
}

impl SyncState {
    /// Read-only snapshot of the connected state. `None` if disconnected.
    pub async fn snapshot(&self) -> Option<ConnectedState> {
        self.inner.lock().await.clone()
    }

    /// Replace the entire connected state.
    pub async fn set_connected(&self, state: ConnectedState) {
        *self.inner.lock().await = Some(state);
    }

    /// Clear the in-memory state. Does not delete the on-disk file — callers
    /// do that via `futo_notes_sync::state::delete_state_file` so disconnect
    /// ordering stays explicit.
    pub async fn clear(&self) {
        *self.inner.lock().await = None;
    }

    /// Whether a session is currently connected.
    pub async fn is_connected(&self) -> bool {
        self.inner.lock().await.is_some()
    }

    /// The inner `Arc<Mutex<Option<ConnectedState>>>` — needed by the
    /// `start_live` closures, which clone it to snapshot / commit.
    pub fn inner_arc(&self) -> Arc<Mutex<Option<ConnectedState>>> {
        Arc::clone(&self.inner)
    }

    /// The `sync_gate` `Arc` — needed by the live `pull` closure to serialize
    /// against manual sync.
    pub fn sync_gate_arc(&self) -> Arc<Mutex<()>> {
        Arc::clone(&self.sync_gate)
    }

    /// Acquire the sync gate. Held for the whole manual-sync cycle.
    pub async fn lock_sync_gate(&self) -> tokio::sync::OwnedMutexGuard<()> {
        Arc::clone(&self.sync_gate).lock_owned().await
    }

    /// Store the running live task (replacing any prior handle — callers
    /// `stop_live` first for idempotent restart).
    pub fn set_live(&self, task: LiveTask) {
        *self.live.lock().unwrap() = Some(task);
    }

    /// Stop live sync if running. Safe to call when not running.
    pub fn stop_live(&self) {
        if let Some(task) = self.live.lock().unwrap().take() {
            // Best-effort graceful cancel, then abort as a backstop in case
            // the task is parked in a network read between cancel checkpoints.
            let _ = task.cancel.try_send(());
            task.join.abort();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futo_notes_sync::E2eeObjectMapEntry;
    use std::collections::HashMap;

    fn make_connected() -> ConnectedState {
        let mut map = HashMap::new();
        map.insert(
            "note.md".to_owned(),
            E2eeObjectMapEntry {
                object_id: "o1".into(),
                version: 3,
                blob_key: "bk1".into(),
                hash: Some("h".into()),
                mtime_ms: Some(1),
                size_bytes: Some(2),
            },
        );
        ConnectedState {
            base_url: "http://127.0.0.1:3100".into(),
            token: "tok".into(),
            user_id: "u1".into(),
            collection_id: "c1".into(),
            vault_key: [9u8; 32],
            object_map: map,
            max_version: 10,
        }
    }

    #[tokio::test]
    async fn snapshot_set_clear_round_trip() {
        let s = SyncState::default();
        assert!(s.snapshot().await.is_none());
        assert!(!s.is_connected().await);

        s.set_connected(make_connected()).await;
        assert!(s.is_connected().await);
        let snap = s.snapshot().await.unwrap();
        assert_eq!(snap.max_version, 10);
        assert_eq!(snap.object_map.len(), 1);
        assert_eq!(snap.collection_id, "c1");

        s.clear().await;
        assert!(!s.is_connected().await);
        assert!(s.snapshot().await.is_none());
    }

    #[tokio::test]
    async fn stop_live_is_safe_when_not_running() {
        let s = SyncState::default();
        // No live task: must be a no-op, not panic.
        s.stop_live();
        s.stop_live();
    }
}
