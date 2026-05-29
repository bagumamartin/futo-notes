import SwiftUI

@main
struct FutoNotesApp: App {
    @StateObject private var store = NotesStore()
    @StateObject private var sync = SyncManager()

    var body: some Scene {
        WindowGroup {
            NoteListView()
                .environmentObject(store)
                .environmentObject(sync)
                .tint(Theme.primary)
        }
    }
}
