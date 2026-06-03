# Sync — Spec

E2EE sync. **All sync logic lives in the Rust `futo-notes-sync` crate**; every
shell only drives it. Native (iOS/Android) goes through the `futo-notes-ffi`
`SyncClient`; Tauri desktop goes through the `e2ee_*` Tauri commands (a thin
`sync.rs` wrapper) + `syncServiceE2ee` + coordinator — both now run the **same**
orchestrator (`connect`/`run_sync`/`run_pull`/`run_push`/`live::watch`). The
client uploads opaque encrypted blobs — note content is encrypted before upload.

## Connect / run

- Connecting requires a server URL + password; a successful connect auto-runs a
  first sync. → SyncScreen.kt
- Once connected, the server URL is locked. The user can "Sync now" or
  "Disconnect". → SyncScreen.kt
- Errors surface inline; a progress indicator shows while a sync is busy.
- An edit made on one device appears on another device after a sync cycle.

## Live sync (SSE)

- After connecting, the client opens the server's SSE stream
  (`GET /api/sync/events`) and pulls automatically on every `ready`/`change`
  event, so a remote edit appears **without a manual "Sync now"**. A "● Live"
  indicator shows while the stream is connected. → futo-notes-sync `live::watch`,
  `SyncClient::start_live` (native), `e2ee_start_live` + SyncStatusBar.svelte
  (desktop)
- The `change` event is a doorbell only (`{collectionId, currentVersion}`, no
  content); the client always pulls from its persisted `max_version` cursor, so
  it is robust to missed/duplicated events.
- The stream is lossy across disconnects (the server replays nothing), so the
  client also runs a ~45 s safety poll and reconnects with exponential backoff;
  a fresh `ready` drives a catch-up pull. This safety poll is also the only path
  that catches mutations the server emits no event for (collection
  create/delete, key rotation).
- The live stream is paused when the app is backgrounded and resumed on
  foreground (re-foregrounding gets a fresh `ready` → catch-up). → Android
  MainActivity `onStart`/`onStop`; iOS `FutoNotesApp` `scenePhase`
  (`SyncManager.pauseLive`/`resumeLiveAsync`).
- Live sync is wired on native **Android and iOS** — both implement the Rust FFI
  `SyncEventListener` callback over the same `start_live`/`stop_live`. → SyncScreen.kt
  (Android), SyncManager.swift + SyncView.swift (iOS)
- Live sync is also wired on **Tauri desktop** — Rust `e2ee_start_live` /
  `e2ee_stop_live` drive the same `futo-notes-sync` `live::watch`, emitting
  `sync:live-state` (drives the "● Live" indicator) and `sync:live-synced`
  (carries the per-note `SyncSummary`, which the JS routes through the normal
  `handleSyncComplete` reconciliation so the open note + list refresh live).
  `ensureLiveSync()` starts the stream after the first successful sync; the 15 s
  poll remains the fallback. → sync.rs, syncServiceE2ee.ts, syncManager.svelte.ts
- When a live pull (or the cold-launch / manual catch-up sync) brings in remote
  changes, the note list refreshes automatically so the pulled note appears
  without any user action — on **both** platforms. → `SyncManager.onLivePull` →
  `NotesStore.reload()`, wired in iOS `FutoNotesApp` and Android `MainActivity`.
- **Local edits auto-push on Tauri desktop, but not on the native shells.**
  - Desktop: a local save triggers a debounced push (`notifySavedV2` → `run_sync`),
    and the desktop live loop runs a full `run_sync` (push + pull) on each event,
    so a desktop edit propagates to peers automatically (debounce + SSE pull on the
    peer, well under a couple seconds). → autoSyncV2.ts, sync.rs `run_sync`
  - Native (iOS/Android): the live loop only *pulls*; a note edited on a native
    device reaches the server only on the next "Sync now" (or connect). Once on the
    server, peers receive it within ~1 s via SSE. So on native the receive path is
    live but the send path is manual. → futo-notes-sync `live::watch` (pull-only)
> **Gap:** No auto-push-on-edit on the **native** shells, so cross-device
> propagation of a *local native* edit waits for a manual "Sync now". A debounced
> push-after-write (as the desktop already does) would close the loop for
> fully-automatic bidirectional live sync on native too.
> **Gap:** The native session (auth token + vault key) is held in memory only.
> On **iOS** the password is persisted in the Keychain
> (`kSecAttrAccessibleWhenUnlocked`) and the app auto-reconnects on a cold launch
> (`SyncManager.restoreSession`), so live sync survives a force-quit — at the cost
> of storing the password on-device (device compromise → password → vault key).
> It is cleared on explicit disconnect. On **Android** the session is still
> in-memory only, so process death / Activity recreation drops it and the user
> must reconnect; a normal background→foreground resume keeps it.

## Conflict & data safety

- A dirty-merge (local edits plus a remote change to the same note) parks the
  local edits in a `note (conflict YYYY-MM-DD).md` copy rather than discarding
  them. → futo-notes-sync orchestrator (`resolve_update_conflict`)
- Renames are paired — a rename is not seen as delete + create. → migration plan
  Phase 5
- A push checkpoint is written every 50 objects. → migration plan Phase 5
- A legacy `.app-state.json` is migrated on first run. → migration plan Phase 5
- Concurrent moves of the same note dedup to a single winner
  (`pick_duplicate_move_losers`). → migration plan Phase 5

## Polling

- Desktop auto-sync poll interval is intentionally short (the SSE live stream is
  the push replacement; the poll remains the desktop fallback) — don't lengthen
  it. → project decision
- Native shells do not run a foreground poll loop; the SSE live stream plus its
  ~45 s safety poll cover liveness (see "Live sync (SSE)"). → futo-notes-sync
  `live::watch`
