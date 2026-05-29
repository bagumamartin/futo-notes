//! `futo-notes-sync` — a Tauri-free E2EE sync + auth client for the FUTO
//! Notes native-iOS spike, exposed to Swift via UniFFI.
//!
//! Ports the crypto (`futo-notes-core::e2ee`), the reqwest HTTP client
//! (`client`), the object-map persistence (`state`), and a streamlined sync
//! orchestrator (`orchestrator`) into a single `SyncClient` UniFFI object.
//!
//! The crate uses UniFFI's proc-macro scaffolding (`setup_scaffolding!()`)
//! with async export marshalled onto a tokio runtime
//! (`#[uniffi::export(async_runtime = "tokio")]`). Swift sees `async`
//! methods. No build.rs / .udl required.

mod client;
mod orchestrator;
mod state;

use std::sync::Arc;

use tokio::sync::Mutex;

use orchestrator::{SyncCounts, SyncErrorKind};
use state::ConnectedState;

uniffi::setup_scaffolding!();

// ── Public records / errors (UniFFI surface) ─────────────────────────────

/// Outcome of a successful `connect`.
#[derive(uniffi::Record)]
pub struct ConnectInfo {
    pub user_id: String,
    pub collection_id: String,
    pub auth_mode: String,
}

/// Per-`sync_now` tallies.
#[derive(uniffi::Record)]
pub struct SyncSummary {
    pub uploaded: u32,
    pub downloaded: u32,
    pub deleted: u32,
    pub conflicts: u32,
}

/// Snapshot of the client's connection state.
#[derive(uniffi::Record)]
pub struct SyncStatus {
    pub connected: bool,
    pub server_url: Option<String>,
    pub user_id: Option<String>,
    pub collection_id: Option<String>,
    pub max_version: u64,
    pub object_count: u32,
}

#[derive(Debug, uniffi::Error, thiserror::Error)]
pub enum SyncError {
    #[error("HTTP error: {0}")]
    Http(String),
    #[error("crypto error: {0}")]
    Crypto(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("auth error: {0}")]
    Auth(String),
    #[error("not connected")]
    NotConnected,
}

impl From<SyncErrorKind> for SyncError {
    fn from(k: SyncErrorKind) -> Self {
        match k {
            SyncErrorKind::Http(s) => SyncError::Http(s),
            SyncErrorKind::Crypto(s) => SyncError::Crypto(s),
            SyncErrorKind::Io(s) => SyncError::Io(s),
            SyncErrorKind::Auth(s) => SyncError::Auth(s),
            SyncErrorKind::NotConnected => SyncError::NotConnected,
        }
    }
}

impl From<SyncCounts> for SyncSummary {
    fn from(c: SyncCounts) -> Self {
        SyncSummary {
            uploaded: c.uploaded,
            downloaded: c.downloaded,
            deleted: c.deleted,
            conflicts: c.conflicts,
        }
    }
}

// ── SyncClient ───────────────────────────────────────────────────────────

/// The UniFFI-exported sync client. One instance per vault; holds the notes
/// root, the server URL, and the (optional) connected session behind an
/// async mutex.
#[derive(uniffi::Object)]
pub struct SyncClient {
    notes_root: std::path::PathBuf,
    server_url: String,
    inner: Mutex<Option<ConnectedState>>,
}

#[uniffi::export(async_runtime = "tokio")]
impl SyncClient {
    /// Build a client for the vault at `notes_root`, syncing against
    /// `server_url` (e.g. `http://127.0.0.1:3100`). Does no I/O.
    #[uniffi::constructor]
    pub fn new(notes_root: String, server_url: String) -> Arc<Self> {
        Arc::new(Self {
            notes_root: std::path::PathBuf::from(notes_root),
            server_url,
            inner: Mutex::new(None),
        })
    }

    /// Connect: probe auth mode, log in, pick/create the collection, fetch or
    /// mint the vault key, unwrap it with `password`, and load the persisted
    /// object map. Replaces any existing session.
    pub async fn connect(&self, password: String) -> Result<ConnectInfo, SyncError> {
        let (connected, result) =
            orchestrator::connect(&self.notes_root, &self.server_url, &password).await?;
        let info = ConnectInfo {
            user_id: result.user_id,
            collection_id: result.collection_id,
            auth_mode: result.auth_mode.to_owned(),
        };
        *self.inner.lock().await = Some(connected);
        Ok(info)
    }

    /// Run one full sync cycle: pull peer changes, then push local changes.
    ///
    /// Pull runs first so a fresh client populates its map from the server
    /// before push could re-POST anything. The returned summary aggregates
    /// both phases.
    pub async fn sync_now(&self) -> Result<SyncSummary, SyncError> {
        let mut guard = self.inner.lock().await;
        let snapshot = guard.clone().ok_or(SyncError::NotConnected)?;

        // Pull first (captures peer changes since our recorded cursor), then
        // push local edits against the freshly-updated map.
        let (pull_counts, after_pull) =
            orchestrator::run_pull(&snapshot, &self.notes_root, snapshot.max_version).await?;
        let (push_counts, after_push) =
            orchestrator::run_push(&after_pull, &self.notes_root).await?;

        let mut total = SyncCounts::default();
        total.add(&pull_counts);
        total.add(&push_counts);

        *guard = Some(after_push);
        Ok(total.into())
    }

    /// Synchronous status snapshot. Never blocks on I/O.
    pub fn status(&self) -> SyncStatus {
        // `blocking_lock` is safe here: `status` is a non-async UniFFI method
        // so it runs on a foreign thread, not inside the tokio runtime, and
        // the lock is only ever held briefly by the async methods.
        let guard = self.inner.blocking_lock();
        match guard.as_ref() {
            None => SyncStatus {
                connected: false,
                server_url: None,
                user_id: None,
                collection_id: None,
                max_version: 0,
                object_count: 0,
            },
            Some(c) => SyncStatus {
                connected: true,
                server_url: Some(c.base_url.clone()),
                user_id: Some(c.user_id.clone()),
                collection_id: Some(c.collection_id.clone()),
                max_version: c.max_version,
                object_count: c.object_map.len() as u32,
            },
        }
    }

    /// Disconnect: clear the in-memory session and delete the persisted
    /// `.e2ee-state.json`.
    pub async fn disconnect(&self) -> Result<(), SyncError> {
        *self.inner.lock().await = None;
        state::delete_state_file(&self.notes_root).map_err(SyncError::Io)?;
        Ok(())
    }
}
