//! `SyncController` — the reactive owner of the E2EE sync lifecycle (the GPUI
//! port of `syncManager.svelte.ts` + `syncServiceE2ee.ts`'s coordination
//! layer). The sync LOOP itself lives in the Rust `futo-notes-sync` crate,
//! driven through [`SyncBridge`]; this entity holds the bridge, drains its
//! [`SyncUiEvent`]s on the GPUI foreground, and turns them into:
//!
//! - **reactive status** ([`SyncUiStatus`]) for the Settings sync section +
//!   the connect blocking overlay ([`ConnectOverlay`]);
//! - **store side effects**: for each peer change in a `Synced` summary it
//!   refreshes [`NotesStore`], reindexes search, and hands the OPEN note's peer
//!   update to the [`EditorSession`] for a clean adopt (a dirty draft is never
//!   overwritten — the session enforces that);
//! - **credential persistence** into `.app-state.json` (via [`SettingsState`]);
//! - **healing**: a `CollectionGone` (the pinned vault was collapsed by the
//!   single-vault migration) triggers exactly one silent reconnect to the
//!   survivor before surfacing the error — the `ensureConnected`/`syncE2eeAuto`
//!   re-point port.
//!
//! Tab/`loaded_note` remapping (which is workspace state) is delegated to the
//! [`Workspace`](crate::ui::workspace::Workspace) via [`SyncControllerEvent`],
//! exactly as the watcher drain does.

use std::collections::HashSet;

use futures::channel::mpsc::UnboundedReceiver;
use futures::StreamExt;
use gpui::{prelude::*, Context, Entity, EventEmitter};

use futo_notes_core::files::now_ms;
use futo_notes_model::NoteMetadata;

use crate::services::search::SearchService;
use crate::services::sync_bridge::{ConnectSuccess, SyncBridge, SyncCreds, SyncSummaryLite, SyncUiEvent};
use crate::services::vault;
use crate::store::editor_session::EditorSession;
use crate::store::notes::NotesStore;
use crate::store::settings::SettingsState;

/// Reactive snapshot the Settings sync section renders from. Pure: the
/// transition methods (`begin_sync`/`on_synced`/…) are unit-tested headlessly.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SyncUiStatus {
    /// Has a persisted auth token (server configured) — the connected-state UI.
    pub connected: bool,
    /// A password is saved on this device (hides the "Vault password" field).
    pub has_password: bool,
    /// A manual "Sync now" is in flight ("Working..." + disabled).
    pub syncing: bool,
    /// Epoch-ms of the last successful sync, or `None` (never).
    pub last_synced_at: Option<i64>,
    /// Last surfaced error ("Sync failed: …"), cleared on the next success.
    pub last_error: Option<String>,
}

impl SyncUiStatus {
    /// A manual sync started: mark busy, clear the stale error.
    pub fn begin_sync(&mut self) {
        self.syncing = true;
        self.last_error = None;
    }
    /// A sync cycle succeeded at `at` (epoch ms).
    pub fn on_synced(&mut self, at: i64) {
        self.syncing = false;
        self.last_synced_at = Some(at);
        self.last_error = None;
    }
    /// A sync failed.
    pub fn on_sync_failed(&mut self, message: String) {
        self.syncing = false;
        self.last_error = Some(message);
    }
    /// A connect/resume landed in the connected state.
    pub fn on_connected(&mut self, has_password: bool) {
        self.connected = true;
        self.has_password = has_password;
    }
    /// Reset connection / full reset: back to fully disconnected.
    pub fn on_disconnected(&mut self) {
        self.connected = false;
        self.has_password = false;
        self.syncing = false;
        self.last_error = None;
    }
}

/// The in-panel connect blocking overlay (settings-visual.md → connect+sync
/// overlay). `Phase` shows a spinner + text and blocks dismissal; `Error` shows
/// the message + a "Close" button.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConnectOverlay {
    Phase(String),
    Error(String),
}

/// Emitted for the tab/`loaded_note` remapping the workspace owns (the sync
/// controller has already refreshed `NotesStore`/search/the session).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SyncControllerEvent {
    /// A peer renamed a note on disk (via sync): remap open tabs + `loaded_note`.
    PeerRenamed { from: String, to: String },
    /// A peer deleted a note: prune tabs pointing at it.
    PeerRemoved { id: String },
}

pub struct SyncController {
    bridge: SyncBridge,
    notes: Entity<NotesStore>,
    search: SearchService,
    session: Entity<EditorSession>,
    settings: Entity<SettingsState>,
    status: SyncUiStatus,
    /// The transient connect overlay (Settings), if a connect is showing.
    overlay: Option<ConnectOverlay>,
    /// `true` while a USER-initiated connect is up (drives the overlay). A
    /// silent resume / background heal leaves this `false` so no overlay shows.
    overlay_active: bool,
    /// Stored identity for `resume` + `CollectionGone` healing.
    creds: Option<SyncCreds>,
    /// One-shot guard so a `CollectionGone` re-point loop can't spin.
    healing: bool,
}

impl EventEmitter<SyncControllerEvent> for SyncController {}

impl SyncController {
    /// Build the controller and start draining `events` on the foreground.
    pub fn new(
        bridge: SyncBridge,
        events: UnboundedReceiver<SyncUiEvent>,
        notes: Entity<NotesStore>,
        search: SearchService,
        session: Entity<EditorSession>,
        settings: Entity<SettingsState>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut events = events;
        cx.spawn(async move |this, cx| {
            while let Some(event) = events.next().await {
                if this.update(cx, |c, cx| c.on_event(event, cx)).is_err() {
                    break; // controller dropped → stop draining
                }
            }
        })
        .detach();

        SyncController {
            bridge,
            notes,
            search,
            session,
            settings,
            status: SyncUiStatus::default(),
            overlay: None,
            overlay_active: false,
            creds: None,
            healing: false,
        }
    }

    // ── Reads (for the Settings sync section) ──

    pub fn status(&self) -> &SyncUiStatus {
        &self.status
    }

    pub fn connect_overlay(&self) -> Option<&ConnectOverlay> {
        self.overlay.as_ref()
    }

    /// A connect is mid-phase → suppress Settings dismissal (settings-visual.md).
    pub fn is_connect_blocking(&self) -> bool {
        matches!(self.overlay, Some(ConnectOverlay::Phase(_)))
    }

    // ── Public UI actions ──

    /// Connect (validated URL) + auto initial sync, behind the blocking overlay.
    pub fn connect(&mut self, server_url: String, password: String, cx: &mut Context<Self>) {
        self.overlay_active = true;
        self.overlay = Some(ConnectOverlay::Phase("Connecting to server...".to_string()));
        self.healing = false;
        self.status.syncing = false;
        cx.notify();
        self.bridge.connect(server_url, password);
    }

    /// Run a manual "Sync now". `entered_password` overrides a forgotten stored
    /// password (needed to re-establish the session after a restart).
    pub fn sync_now(&mut self, entered_password: Option<String>, cx: &mut Context<Self>) {
        self.status.begin_sync();
        cx.notify();
        let resume_creds = self.creds.clone().map(|mut c| {
            if let Some(pw) = entered_password {
                if !pw.is_empty() {
                    c.password = pw;
                }
            }
            c
        });
        self.bridge.sync_now(resume_creds);
    }

    /// "Reset connection": stop live, clear the session + persisted state +
    /// stored credentials, and return to the disconnected UI.
    pub fn disconnect(&mut self, cx: &mut Context<Self>) {
        self.bridge.disconnect();
        self.settings.update(cx, |s, cx| s.clear_sync_credentials(cx));
        self.creds = None;
        self.overlay = None;
        self.overlay_active = false;
        self.healing = false;
        self.status.on_disconnected();
        cx.notify();
    }

    /// "Forget password": drop the stored password but keep the connection
    /// config (server/token/collection). A restart then requires re-entry.
    pub fn forget_password(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.forget_sync_password(cx));
        if let Some(c) = self.creds.as_mut() {
            c.password.clear();
        }
        self.status.has_password = false;
        cx.notify();
    }

    /// Dismiss the connect overlay's error ("Close" button).
    pub fn dismiss_overlay(&mut self, cx: &mut Context<Self>) {
        self.overlay = None;
        self.overlay_active = false;
        cx.notify();
    }

    /// Forward a local-change signal (auto-push). No-op when not live.
    pub fn note_changed(&self) {
        self.bridge.note_changed();
    }

    /// Cold-boot resume: seed the status from `.app-state.json`, and if
    /// credentials (incl. a saved password) are present, resume the session +
    /// go live. With no saved password we stay in the connected UI but idle
    /// until the user re-enters it (Vault password + Sync now).
    pub fn boot(
        &mut self,
        creds: Option<SyncCreds>,
        last_synced_at: Option<i64>,
        last_error: String,
        cx: &mut Context<Self>,
    ) {
        self.status.last_synced_at = last_synced_at;
        self.status.last_error = if last_error.is_empty() {
            None
        } else {
            Some(last_error)
        };
        if let Some(creds) = creds {
            self.status.on_connected(!creds.password.is_empty());
            self.creds = Some(creds.clone());
            self.overlay_active = false; // silent resume — no overlay
            if !creds.password.is_empty() {
                self.bridge.resume(creds);
            }
        }
        cx.notify();
    }

    // ── Event handling (foreground drain) ──

    fn on_event(&mut self, event: SyncUiEvent, cx: &mut Context<Self>) {
        match event {
            SyncUiEvent::Progress(phase) => {
                // Only the connect overlay reflects progress; a manual sync_now
                // (no overlay) ignores it.
                if self.overlay_active {
                    self.overlay = Some(ConnectOverlay::Phase(phase));
                    cx.notify();
                }
            }
            SyncUiEvent::Synced(summary) => self.on_synced(summary, cx),
            SyncUiEvent::SyncFailed(message) => {
                self.status.on_sync_failed(message.clone());
                self.persist_last_error(message, cx);
                cx.notify();
            }
            SyncUiEvent::LiveConnected => {
                // sync.md removed the user-facing "Live" label; a clean
                // (re)connect just clears a prior transient live error.
                self.status.last_error = None;
                cx.notify();
            }
            SyncUiEvent::LiveError(message) => {
                self.status.last_error = Some(message.clone());
                self.persist_last_error(message, cx);
                cx.notify();
            }
            SyncUiEvent::LiveStopped => {
                // Terminal stop (cancel / disconnect / fatal auth). No status
                // change beyond what disconnect() already applied.
                cx.notify();
            }
            SyncUiEvent::CollectionGone(message) => self.on_collection_gone(message, cx),
            SyncUiEvent::ConnectDone(result) => self.on_connect_done(result, cx),
        }
    }

    fn on_connect_done(
        &mut self,
        result: Result<ConnectSuccess, String>,
        cx: &mut Context<Self>,
    ) {
        self.healing = false;
        match result {
            Ok(success) => {
                let creds = success.info.creds();
                let has_password = !creds.password.is_empty();
                self.creds = Some(creds.clone());
                self.settings.update(cx, |s, cx| {
                    s.set_sync_credentials(
                        &creds.server_url,
                        &creds.token,
                        &creds.user_id,
                        &creds.collection_id,
                        &creds.password,
                        cx,
                    )
                });
                self.status.on_connected(has_password);
                self.status.syncing = false;
                // Now connected → (re)start the live loop.
                self.bridge.start_live();

                match success.sync_error {
                    Some(err) => {
                        // Connected, but the initial sync failed: creds are
                        // persisted; surface the error (overlay keeps its Close).
                        if self.overlay_active {
                            self.overlay = Some(ConnectOverlay::Error(err.clone()));
                        }
                        self.status.last_error = Some(err.clone());
                        self.persist_last_error(err, cx);
                    }
                    None => {
                        if self.overlay_active {
                            self.overlay = None;
                            self.overlay_active = false;
                        }
                        if success.did_sync {
                            self.status.on_synced(now_ms());
                            self.persist_synced(cx);
                        } else {
                            // Bare resume — the live loop's catch-up pull will
                            // stamp last_synced_at when it lands.
                            self.status.last_error = None;
                        }
                        self.apply_peer_changes(&success.summary, cx);
                    }
                }
                cx.notify();
            }
            Err(message) => {
                self.status.syncing = false;
                if self.overlay_active {
                    self.overlay = Some(ConnectOverlay::Error(message.clone()));
                }
                self.status.last_error = Some(message.clone());
                self.persist_last_error(message, cx);
                cx.notify();
            }
        }
    }

    fn on_synced(&mut self, summary: SyncSummaryLite, cx: &mut Context<Self>) {
        self.status.on_synced(now_ms());
        self.persist_synced(cx);
        self.apply_peer_changes(&summary, cx);
        cx.notify();
    }

    /// The pinned vault is gone (404). Attempt exactly one silent reconnect to
    /// the surviving vault; a second `CollectionGone` (or missing creds)
    /// surfaces the error instead of spinning.
    fn on_collection_gone(&mut self, message: String, cx: &mut Context<Self>) {
        if self.healing {
            self.healing = false;
            self.surface_terminal_error(message, cx);
            return;
        }
        let Some(creds) = self.creds.clone() else {
            self.surface_terminal_error(message, cx);
            return;
        };
        if creds.password.is_empty() {
            // Can't reconnect without the password (forgotten) — surface it.
            self.surface_terminal_error(message, cx);
            return;
        }
        self.healing = true;
        // Tear down the loop bound to the dead vault, then re-point (silent —
        // connect() re-picks the survivor and re-uploads local notes).
        self.bridge.stop_live();
        self.bridge.connect(creds.server_url, creds.password);
        cx.notify();
    }

    fn surface_terminal_error(&mut self, message: String, cx: &mut Context<Self>) {
        self.status.syncing = false;
        if self.overlay_active {
            self.overlay = Some(ConnectOverlay::Error(message.clone()));
        }
        self.status.last_error = Some(message.clone());
        self.persist_last_error(message, cx);
        cx.notify();
    }

    // ── Peer-change application (Synced summary is authoritative) ──

    /// Apply a sync summary's peer changes to the store + search + open editor.
    /// The watcher ALSO sees these disk writes, but they were pre-write
    /// suppressed, so this summary is the authoritative refresh signal.
    fn apply_peer_changes(&mut self, summary: &SyncSummaryLite, cx: &mut Context<Self>) {
        // Deletions. If a peer-deleted note is the OPEN note WITH unsaved edits,
        // the session KEEPS the draft (and re-arms a save that re-creates +
        // re-uploads the file — a local edit wins over a peer delete). In that
        // case skip the store/search/tab teardown so a reload can't clobber it.
        for id in &summary.peer_deleted_ids {
            let kept = self.session.update(cx, |s, cx| s.note_unlinked(id, cx));
            if kept {
                continue;
            }
            self.notes.update(cx, |n, cx| n.remove(id, cx));
            self.search.notify_removed(format!("{id}.md"));
            cx.emit(SyncControllerEvent::PeerRemoved { id: id.clone() });
        }

        // Renames — background-read the new metadata, then remap.
        let renamed_to: HashSet<&str> = summary.renamed.iter().map(|(_, to)| to.as_str()).collect();
        for (from, to) in &summary.renamed {
            let from = from.clone();
            let to = to.clone();
            cx.spawn(async move |this, cx| {
                let read_to = to.clone();
                let meta = cx
                    .background_spawn(async move { vault::read_metadata(&read_to) })
                    .await;
                if let Ok(meta) = meta {
                    this.update(cx, |c, cx| c.apply_peer_rename(&from, meta, cx)).ok();
                }
            })
            .detach();
        }

        // Content updates — read metadata for all; also read the body for the
        // OPEN note so the session can clean-adopt it.
        let open = self.session.read(cx).current_note_id();
        for id in &summary.peer_updated_ids {
            if renamed_to.contains(id.as_str()) {
                continue; // already handled as a rename
            }
            let id = id.clone();
            let is_open = open.as_deref() == Some(id.as_str());
            cx.spawn(async move |this, cx| {
                let read_id = id.clone();
                let read = cx
                    .background_spawn(async move {
                        if is_open {
                            vault::read_note_and_meta(&read_id).map(|(m, c)| (m, Some(c)))
                        } else {
                            vault::read_metadata(&read_id).map(|m| (m, None))
                        }
                    })
                    .await;
                if let Ok((meta, content)) = read {
                    this.update(cx, |c, cx| c.apply_peer_update(id.clone(), meta, content, cx))
                        .ok();
                }
            })
            .detach();
        }
    }

    fn apply_peer_rename(&mut self, from: &str, meta: NoteMetadata, cx: &mut Context<Self>) {
        let to = meta.id.clone();
        self.notes.update(cx, |n, cx| n.rename(from, meta, cx));
        self.search
            .notify_renamed(format!("{from}.md"), format!("{to}.md"));
        // No-op unless `from` is the open note (its id follows the rename).
        self.session
            .update(cx, |s, cx| s.apply_external_rename(from, &to, cx));
        cx.emit(SyncControllerEvent::PeerRenamed {
            from: from.to_string(),
            to,
        });
    }

    fn apply_peer_update(
        &mut self,
        id: String,
        meta: NoteMetadata,
        content: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.notes.update(cx, |n, cx| n.upsert(meta, cx));
        self.search.notify_changed(format!("{id}.md"));
        // Clean-adopt into the open editor (the session refuses a dirty draft).
        if let Some(content) = content {
            self.session
                .update(cx, |s, cx| {
                    s.adopt_external(&id, &content, cx);
                });
        }
    }

    // ── Persistence helpers ──

    fn persist_synced(&mut self, cx: &mut Context<Self>) {
        let at = self.status.last_synced_at;
        self.settings
            .update(cx, |s, cx| s.set_last_synced(at, String::new(), cx));
    }

    fn persist_last_error(&mut self, error: String, cx: &mut Context<Self>) {
        let at = self.status.last_synced_at;
        self.settings
            .update(cx, |s, cx| s.set_last_synced(at, error, cx));
    }
}

/// A pure decision for the `ensureConnected` path (port of
/// `syncServiceE2ee.ts::ensureConnected`): given whether the session is live,
/// whether full credentials are present, and whether the effective password is
/// present, decide what to do before running a sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EnsureAction {
    /// Already connected and no password override → run the sync as-is.
    UseExisting,
    /// Session gone but creds+password present → resume first, then sync.
    Resume,
    /// Not configured (missing creds or password) → surface "not configured".
    NotConfigured,
}

/// Pure port of `ensureConnected`'s branch logic. `session_live` mirrors the
/// `e2ee_status.connected` check; `has_override` is a caller-supplied password.
pub fn ensure_connected_decision(
    session_live: bool,
    has_full_creds: bool,
    effective_password_present: bool,
    has_override: bool,
) -> EnsureAction {
    // `if (status.connected && passwordOverride == null) return;`
    if session_live && !has_override {
        return EnsureAction::UseExisting;
    }
    // `if (!creds || !password) throw 'not configured';`
    if !has_full_creds || !effective_password_present {
        return EnsureAction::NotConfigured;
    }
    EnsureAction::Resume
}

#[cfg(test)]
mod tests {
    use super::*;

    // ── SyncUiStatus reducer (pure) ──

    #[test]
    fn status_begin_sync_marks_busy_and_clears_error() {
        let mut s = SyncUiStatus {
            last_error: Some("old".into()),
            ..Default::default()
        };
        s.begin_sync();
        assert!(s.syncing);
        assert_eq!(s.last_error, None);
    }

    #[test]
    fn status_on_synced_stamps_time_and_clears_error() {
        let mut s = SyncUiStatus {
            syncing: true,
            last_error: Some("boom".into()),
            ..Default::default()
        };
        s.on_synced(1_700_000_000_000);
        assert!(!s.syncing);
        assert_eq!(s.last_synced_at, Some(1_700_000_000_000));
        assert_eq!(s.last_error, None);
    }

    #[test]
    fn status_on_sync_failed_records_error_and_stops_busy() {
        let mut s = SyncUiStatus {
            syncing: true,
            ..Default::default()
        };
        s.on_sync_failed("Sync failed: nope".into());
        assert!(!s.syncing);
        assert_eq!(s.last_error.as_deref(), Some("Sync failed: nope"));
    }

    #[test]
    fn status_connect_and_disconnect_transitions() {
        let mut s = SyncUiStatus::default();
        s.on_connected(true);
        assert!(s.connected);
        assert!(s.has_password);
        s.on_disconnected();
        assert!(!s.connected);
        assert!(!s.has_password);
        assert!(!s.syncing);
        assert_eq!(s.last_error, None);
    }

    // ── ensureConnected decision (pure) ──

    #[test]
    fn ensure_connected_uses_existing_when_live_no_override() {
        assert_eq!(
            ensure_connected_decision(true, true, true, false),
            EnsureAction::UseExisting
        );
    }

    #[test]
    fn ensure_connected_resumes_when_session_gone_but_configured() {
        assert_eq!(
            ensure_connected_decision(false, true, true, false),
            EnsureAction::Resume
        );
    }

    #[test]
    fn ensure_connected_resumes_with_override_even_when_live() {
        // A password override forces a re-derive (the `syncE2ee(password)` path).
        assert_eq!(
            ensure_connected_decision(true, true, true, true),
            EnsureAction::Resume
        );
    }

    #[test]
    fn ensure_connected_not_configured_without_creds_or_password() {
        assert_eq!(
            ensure_connected_decision(false, false, false, false),
            EnsureAction::NotConfigured
        );
        // Creds present but the password was forgotten and none entered.
        assert_eq!(
            ensure_connected_decision(false, true, false, false),
            EnsureAction::NotConfigured
        );
    }

    // ── ConnectOverlay ──

    #[test]
    fn connect_overlay_equality() {
        assert_eq!(
            ConnectOverlay::Phase("Connecting to server...".into()),
            ConnectOverlay::Phase("Connecting to server...".into())
        );
        assert_ne!(
            ConnectOverlay::Phase("x".into()),
            ConnectOverlay::Error("x".into())
        );
    }
}
