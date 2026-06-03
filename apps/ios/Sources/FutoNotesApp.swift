import SwiftUI

@main
struct FutoNotesApp: App {
    @StateObject private var store = NotesStore()
    @StateObject private var sync = SyncManager()
    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            NoteListView()
                .environmentObject(store)
                .environmentObject(sync)
                .tint(Theme.primary)
                // Refresh the note list when a live pull brings in remote
                // changes (sync + note store are separate objects), then
                // cold-launch auto-reconnect from the stored password so live
                // sync resumes after a force-quit without re-entering it.
                .task {
                    sync.onLivePull = { store.reload() }
                    // Auto-push local edits: every NotesStore mutation signals
                    // the live loop, which debounces and pushes to peers (no-op
                    // when not connected). Mirrors Android's MainActivity wiring.
                    store.onLocalChange = { sync.noteChanged() }
                    await sync.restoreSession(notesRoot: store.notesRoot.path)
                }
        }
        // Pause the SSE stream while backgrounded and re-open it on foreground —
        // a fresh `ready` then drives a catch-up pull. Mirrors Android's
        // onStart/onStop.
        .onChange(of: scenePhase) { _, newPhase in
            switch newPhase {
            case .active: sync.resumeLiveAsync()
            case .background: sync.pauseLive()
            default: break
            }
        }
    }
}
