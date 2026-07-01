import SwiftUI

/// The Search tab: a dedicated cross-folder search surface (the old inline
/// `.searchable` overlay on the note list, promoted to its own tab). Engine
/// query logic is unchanged — Rust BM25 off-main with a substring fallback while
/// the index warms.
struct SearchScreen: View {
    @EnvironmentObject private var store: NotesStore
    @Binding var navPath: [Route]

    @State private var search = ""
    /// Rust BM25 results for the current query, or nil while the engine warms /
    /// the query is blank — then the substring fallback below applies.
    @State private var engineHits: [NoteItem]?
    /// Note ids pending the search-results delete confirmation.
    @State private var searchDeleteIds: [String] = []
    @State private var showSearchDelete = false

    private var trimmed: String {
        search.trimmingCharacters(in: .whitespacesAndNewlines)
    }

    private var filtered: [NoteItem] {
        let q = trimmed.lowercased()
        guard !q.isEmpty else { return [] }
        if let engineHits { return engineHits }
        return store.notes.filter { note in
            note.title.lowercased().contains(q)
                || note.preview.lowercased().contains(q)
                || note.tags.contains { $0.lowercased().contains(q) }
        }
    }

    var body: some View {
        NavigationStack(path: $navPath) {
            Group {
                if trimmed.isEmpty {
                    idlePrompt
                } else if filtered.isEmpty {
                    noMatches
                } else {
                    results
                }
            }
            .background(Theme.background)
            .navigationTitle("Search")
            .searchable(text: $search, prompt: "Search notes")
            .task(id: search) {
                // Engine-backed search (Rust BM25, off-main). Re-runs per query
                // edit; .task(id:) cancels the stale run.
                await runEngineSearch()
            }
            .confirmationDialog(
                "Delete this note? This action cannot be undone.",
                isPresented: $showSearchDelete, titleVisibility: .visible
            ) {
                Button("Delete Note", role: .destructive) {
                    for id in searchDeleteIds { store.delete(id) }
                    searchDeleteIds = []
                }
                Button("Cancel", role: .cancel) { searchDeleteIds = [] }
            }
            .noteDestinations(navPath: $navPath)
        }
    }

    private var results: some View {
        List {
            ForEach(filtered) { note in
                NavigationLink(value: Route.note(note.id)) {
                    NoteRow(note: note, showFolder: true)
                }
                .listRowBackground(Theme.surface)
            }
            .onDelete(perform: deleteSearchRows)
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
        .contentMargins(.bottom, TabBarMetrics.reserve, for: .scrollContent)
    }

    private var idlePrompt: some View {
        VStack(spacing: 16) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 48))
                .foregroundStyle(Theme.primary)
            Text("Search your notes")
                .font(.title3.bold())
            Text("Find notes by title, text, or #tag.")
                .foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private var noMatches: some View {
        VStack(spacing: 16) {
            Image(systemName: "magnifyingglass")
                .font(.system(size: 48))
                .foregroundStyle(Theme.primary)
            Text("No matches")
                .font(.title3.bold())
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func deleteSearchRows(_ offsets: IndexSet) {
        // Destructive: stash the ids and confirm before deleting (list.md).
        searchDeleteIds = offsets.map { filtered[$0].id }
        showSearchDelete = true
    }

    /// Query the Rust engine when it's warm; otherwise leave `engineHits` nil so
    /// `filtered` falls back to the in-memory substring scan.
    private func runEngineSearch() async {
        let q = trimmed
        guard !q.isEmpty else {
            engineHits = nil
            return
        }
        guard await store.search.keywordReady() else {
            engineHits = nil
            return
        }
        let hits = await store.search.query(q, limit: 50)
        // Map hits back to live NoteItems; drop ids the store doesn't know
        // (stale index entries disappear instead of rendering ghosts).
        let byId = Dictionary(store.notes.map { ($0.id, $0) }) { first, _ in first }
        let items = hits.compactMap { byId[$0.noteId] }
        // The query may have moved on while we were off-main — don't show stale
        // hits (.task(id:) cancellation usually catches this; belt-and-braces).
        guard q == trimmed else { return }
        engineHits = items
    }
}
