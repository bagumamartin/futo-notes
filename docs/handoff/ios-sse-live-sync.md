# Handoff: implement SSE live sync on iOS

**Audience:** the Claude Code instance picking this up on macOS.
**Goal:** bring the native iOS app (`apps/ios`) to parity with the native Android
app for **SSE-driven live sync** — when a peer changes a note, the app pulls it
automatically (no manual "Sync now"), reconnecting across drops.

The hard part is already done and **shared**: the Rust FFI core
(`crates/futo-notes-ffi`) exposes the live-sync surface, and Android
(`apps/android`) is a complete reference. **Your work is pure Swift** — mirror
Android's `SyncManager.kt` into `SyncManager.swift`. No Rust changes needed.

---

## Background (what already exists)

The sync server (`/home/justin/Developer/futo-notes-server`, separate repo) exposes
`GET /api/sync/events` — an authenticated SSE stream emitting:

- `ready` — once on (re)connect. "Pull now."
- `change` — `data: {collectionId, currentVersion}`. A **doorbell only** (no
  content, preserving E2EE). "Something changed; pull."
- `ping` — heartbeat (~25 s); ignore.

The stream is **lossy across disconnects** (the server replays nothing). The
recovery contract — *pull on every `ready`, plus a safety poll, plus
reconnect-with-backoff* — is **fully implemented in Rust** (`crates/futo-notes-sync/src/live.rs`),
so the client layer (Swift/Kotlin) does **not** re-implement any of it. The client
just: (1) implements a listener, (2) starts/stops the stream, (3) marshals callbacks
to the UI thread.

### The shared Rust FFI surface (already built — do not change)

In `crates/futo-notes-ffi/src/lib.rs`:

```rust
#[uniffi::export(callback_interface)]
pub trait SyncEventListener: Send + Sync {
    fn on_synced(&self, summary: SyncSummary); // a live pull completed (its counts)
    fn on_connected(&self);                    // stream (re)connected cleanly
    fn on_error(&self, message: String);       // non-fatal; loop is reconnecting
    fn on_stopped(&self);                       // loop stopped (cancel/disconnect/fatal-auth)
}

impl SyncClient {
    pub async fn start_live(self: Arc<Self>, listener: Box<dyn SyncEventListener>) -> Result<(), SyncError>;
    pub fn stop_live(&self);
    // (existing: connect, sync_now, status, disconnect)
}
```

After `build-rust-ios.sh` regenerates the Swift bindings, these surface as:

```swift
protocol SyncEventListener: AnyObject {
    func onSynced(summary: SyncSummary)
    func onConnected()
    func onError(message: String)
    func onStopped()
}
// on SyncClient:
func startLive(listener: SyncEventListener) async throws
func stopLive()
```

> ⚠️ **Threading contract (critical):** these listener callbacks fire on a **tokio
> worker thread**, NOT the main thread. Your listener must NOT touch SwiftUI/
> `@Published` state directly — hop to the main actor first (see code below).

---

## The Android reference (copy this behavior)

`apps/android/app/src/main/java/com/futo/notes/SyncManager.kt` is the model. Key points:

- A `live: Bool` state + a `LiveListener` implementing `SyncEventListener`, each
  callback hopping to the main thread (`scope.launch(Dispatchers.Main…)`) before
  updating Compose state.
- `connectAndSync(...)` calls `client.startLive(LiveListener())` **after** the
  initial `syncNow()`.
- `disconnect()` lets Rust stop the stream (Rust's `disconnect` calls `stop_live`
  internally); sets `live = false`.
- `pauseLive()` (`client.stopLive()`) and `resumeLiveAsync()` (re-`startLive` iff
  `connected && !live`), driven by the Activity lifecycle.
- `MainActivity.kt` `onStart`→`resumeLiveAsync()`, `onStop`→`pauseLive()`.
- `ui/SyncScreen.kt` shows a `● Live` / `○ Reconnecting…` indicator when connected.

---

## Your task — step by step

### 1. Regenerate the Swift bindings & confirm the new symbols

```bash
# from repo root, on the Mac:
bash scripts/build-rust-ios.sh        # regenerates apps/ios/Sources/Generated/futo_notes_ffi.swift
grep -n "SyncEventListener\|func startLive\|func stopLive" apps/ios/Sources/Generated/futo_notes_ffi.swift
```

You should see the `SyncEventListener` protocol and `startLive`/`stopLive` on
`SyncClient`. (The generated file is gitignored — that's expected; it's rebuilt
each run.) If they're absent, the Rust core wasn't rebuilt — re-run the script.

### 2. `apps/ios/Sources/SyncManager.swift` — add the live listener

`SyncManager` is already `@MainActor` `ObservableObject`. Add a `live` state, a
listener that hops to the main actor, and start/stop wiring. Mirror the Android
shape:

```swift
@MainActor
final class SyncManager: ObservableObject {
    // … existing: serverURL, connected, status, busy, lastError, client …
    @Published private(set) var live = false

    // Keep a strong ref so the listener isn't deallocated while Rust holds it.
    private var liveListener: LiveListener?

    func connectAndSync(notesRoot: String, password: String) async {
        // … existing connect + initial syncNow … then:
        await startLive()
    }

    private func startLive() async {
        guard let c = client else { return }
        let listener = LiveListener(manager: self)
        liveListener = listener
        do { try await c.startLive(listener: listener) }   // onConnected flips `live`
        catch { lastError = describe(error) }
    }

    /// Re-open the stream after returning to the foreground.
    func resumeLiveAsync() {
        guard connected, !live, let c = client else { return }
        let listener = LiveListener(manager: self)
        liveListener = listener
        Task { do { try await c.startLive(listener: listener) } catch { lastError = describe(error) } }
    }

    /// Pause the stream (app backgrounded). Keeps the session.
    func pauseLive() {
        client?.stopLive()
        live = false
    }

    func disconnect() async {
        client?.disconnect()   // Rust stops the live stream internally too
        // … existing teardown … then:
        live = false
        liveListener = nil
    }

    // Called by the listener (already on the main actor).
    func applyLiveSummary(_ s: SyncSummary) { status = summarize(s); lastError = nil }
    fileprivate func setLive(_ v: Bool) { live = v }
    fileprivate func setLastError(_ m: String) { lastError = m }
}

/// NOT @MainActor — UniFFI calls these from a tokio thread; we hop to main.
final class LiveListener: SyncEventListener {
    weak var manager: SyncManager?
    init(manager: SyncManager) { self.manager = manager }
    func onSynced(summary: SyncSummary) { Task { @MainActor in manager?.applyLiveSummary(summary) } }
    func onConnected()                  { Task { @MainActor in manager?.setLive(true) } }
    func onError(message: String)       { Task { @MainActor in manager?.setLastError(message) } }
    func onStopped()                    { Task { @MainActor in manager?.setLive(false) } }
}
```

Notes:
- `weak var manager` breaks the retain cycle (SyncManager → client → (Rust) listener → SyncManager).
- `summarize`/`describe` already exist in `SyncManager.swift` — reuse them.
- If the generated `startLive` is non-throwing/non-async in your binding version,
  adjust the `try await` accordingly (check the generated signature).

### 3. `apps/ios/Sources/FutoNotesApp.swift` — lifecycle pause/resume

Add a `scenePhase` observer (the iOS equivalent of Android `onStart`/`onStop`):

```swift
@Environment(\.scenePhase) private var scenePhase
// …
WindowGroup { … }
.onChange(of: scenePhase) { _, newPhase in
    switch newPhase {
    case .active:     sync.resumeLiveAsync()
    case .background: sync.pauseLive()
    default: break
    }
}
```

### 4. `apps/ios/Sources/SyncView.swift` — "Live" indicator

In the status area (shown when connected), mirror Android's indicator:

```swift
if sync.connected {
    Text(sync.live ? "● Live" : "○ Reconnecting…")
        .foregroundStyle(sync.live ? Theme.primary : .secondary)
}
```

---

## Build & run

```bash
just ios-native          # booted simulator (no signing)
just ios-native-device   # connected iPhone (signed; reuses the Tauri dev team, or FUTO_DEV_TEAM=…)
```

Prereqs: Xcode, `xcodegen` (`brew install xcodegen`), `pnpm`. `run.sh` does:
pnpm install → `build-rust-ios.sh` (FFI xcframework + Swift bindings) → vite editor
bundle → `xcodegen generate` → build/install/launch.

---

## Test it (verify auto-pull)

You need a running server + a peer to push a change.

1. **Server** (in `futo-notes-server`):
   ```bash
   docker compose up -d                                   # Postgres :5433
   AUTH_MODE=dev FUTO_NOTES_PASSWORD_HASH= pnpm start &    # :3005, auto-migrates
   ```
2. **Point the app at it.** iOS **simulator reaches the Mac's localhost directly**,
   so the default `http://localhost:3005` works (no `10.0.2.2` translation like
   Android). On a **physical iPhone**, set the Server URL field to the Mac's LAN IP
   (e.g. `http://192.168.x.x:3005`).
3. **Connect** in-app (Settings/Sync → enter a password → Connect). Confirm "● Live".
   ⚠️ The vault key is derived from the password and minted on first connect; **all
   clients sharing a vault must use the same password** or the unwrap fails.
4. **Peer-push a note** from a terminal (reusable CLI, already in the repo):
   ```bash
   cargo run -p futo-notes-sync --example peer_push -- \
     http://127.0.0.1:3005 <same-password> "iOS live test" "auto-pulled via SSE"
   ```
5. **Expect:** the note appears in the app within a couple of seconds with no manual
   sync, and the Sync status shows a `↓1`. Background → foreground should reconnect
   and catch up any change missed while backgrounded.

Automated reference (Rust, gated): `crates/futo-notes-sync/tests/sse_live.rs`
(`auto_pull_on_peer_push`, `reconnect_catches_missed_change`) — run with
`FUTO_TEST_SERVER=http://127.0.0.1:3005 cargo test -p futo-notes-sync --test sse_live -- --ignored`.

---

## Things to preserve / know

- **Don't re-implement** reconnect/backoff/safety-poll/event-parsing — they live in
  Rust (`live.rs`). The Swift side only relays callbacks.
- **In-memory session (known limit):** the native app holds the session (token +
  vault key) in memory only — no persistence. If the app process is killed/recreated
  (rotation isn't an issue on iOS, but a cold relaunch is), the user must reconnect.
  A normal background→foreground keeps it. Matching Android. (Persisting the session
  is a possible follow-up, out of scope here.)
- **Concurrent rename-vs-edit (pre-existing orchestrator limit):** if two clients
  concurrently rename and edit the same note, no body data is lost, but the rename
  can be reverted (the editor's path wins). Documented at
  `crates/futo-notes-sync/src/orchestrator.rs` (`TODO(spike)` ~line 22). Not your
  concern for this task; just don't be surprised by it in cross-client testing.

## Success criteria

- [ ] `build-rust-ios.sh` produces `SyncEventListener` + `startLive`/`stopLive` in the generated Swift.
- [ ] App builds & runs (`just ios-native`) with the new code.
- [ ] After connect, "● Live" shows; a `peer_push` note auto-appears within ~2 s (no manual sync).
- [ ] Background then foreground → stream reconnects; a change pushed while backgrounded is caught on resume.
- [ ] Callbacks never touch SwiftUI state off the main actor (no purple runtime warnings).

## Reference files

| Purpose | Path |
|---|---|
| **Edit:** iOS sync driver | `apps/ios/Sources/SyncManager.swift` |
| **Edit:** iOS app lifecycle | `apps/ios/Sources/FutoNotesApp.swift` |
| **Edit:** iOS sync UI | `apps/ios/Sources/SyncView.swift` |
| **Reference:** Android driver (the model) | `apps/android/app/src/main/java/com/futo/notes/SyncManager.kt` |
| **Reference:** Android lifecycle | `apps/android/app/src/main/java/com/futo/notes/MainActivity.kt` |
| **Reference:** Android UI indicator | `apps/android/app/src/main/java/com/futo/notes/ui/SyncScreen.kt` |
| Rust FFI surface (shared, no edit) | `crates/futo-notes-ffi/src/lib.rs` |
| Rust live loop (shared, no edit) | `crates/futo-notes-sync/src/live.rs` |
| Behavioral spec | `docs/spec/sync.md` ("Live sync (SSE)") |
| Peer CLI for testing | `crates/futo-notes-sync/examples/peer_push.rs` |
