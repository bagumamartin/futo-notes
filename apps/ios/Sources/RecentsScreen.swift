import SwiftUI

/// The Recents tab: notes you've opened most recently, newest first. Backs the
/// concept's third "Tabs" slot — the native app has no open-tabs model, so this
/// is a recently-opened list (see NotesStore.recentIds / markOpened).
struct RecentsScreen: View {
    @EnvironmentObject private var store: NotesStore
    @Binding var navPath: [Route]

    /// Recent ids resolved to live notes, dropping any that no longer exist.
    private var recents: [NoteItem] {
        let byId = Dictionary(store.notes.map { ($0.id, $0) }) { first, _ in first }
        return store.recentIds.compactMap { byId[$0] }
    }

    var body: some View {
        NavigationStack(path: $navPath) {
            Group {
                if recents.isEmpty {
                    empty
                } else {
                    list
                }
            }
            .background(Theme.background)
            .navigationTitle("Recents")
            .noteDestinations(navPath: $navPath)
        }
    }

    private var list: some View {
        List {
            ForEach(recents) { note in
                NavigationLink(value: Route.note(note.id)) {
                    NoteRow(note: note, showFolder: true)
                }
                .listRowBackground(Theme.surface)
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .contentMargins(.bottom, TabBarMetrics.reserve, for: .scrollContent)
    }

    private var empty: some View {
        VStack(spacing: 16) {
            Image(systemName: "clock")
                .font(.system(size: 48))
                .foregroundStyle(Theme.primary)
            Text("No recent notes")
                .font(.title2.bold())
            Text("Notes you open will show up here.")
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}
