import SwiftUI

/// A navigation destination in the folder browser: either a folder to browse
/// into, or a note to open in the editor.
enum Route: Hashable {
    case folder(String)
    case note(String)
    /// A just-created note — opens with the editor focused + keyboard up.
    case newNote(String)
}

struct NoteListView: View {
    @Environment(NotesStore.self) private var store
    @Environment(SyncManager.self) private var sync
    @State private var search = ""
    @State private var navPath: [Route] = []
    @State private var showSync = false
    @State private var showSettings = false
    /// Note ids pending the search-results delete confirmation.
    @State private var searchDeleteIds: [String] = []
    @State private var showSearchDelete = false
    /// Rust BM25 results for the current query, or nil while the engine warms /
    /// the query is blank — then the substring fallback below applies.
    @State private var engineHits: [NoteItem]?
    /// Bumped on a search-results delete to drive declarative haptic feedback
    /// (`.sensoryFeedback` fires on each change). Compile-only verifiable in the
    /// simulator (no haptics there); real feedback on device.
    @State private var deleteFeedback = 0

    private var filtered: [NoteItem] {
        let q = search.trimmingCharacters(in: .whitespacesAndNewlines).lowercased()
        guard !q.isEmpty else { return store.notes }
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
                if !search.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty {
                    // Search bypasses the folder browser: a flat, cross-folder
                    // list of matching notes.
                    searchResults
                } else {
                    // Root folder browser.
                    FolderContentsView(folder: "", navPath: $navPath)
                }
            }
            .background(Theme.background)
            .navigationTitle("Notes")
            .searchable(text: $search, prompt: "Search notes")
            .task(id: search) {
                // Engine-backed search (Rust BM25, off-main). Re-runs per query
                // edit; .task(id:) cancels the stale run. Substring stays the
                // fallback while the index warms; blank queries never hit it.
                await runEngineSearch()
            }
            .toolbar { leadingToolbar }
            .sheet(isPresented: $showSync) {
                // No re-injection needed: @Environment(_:) values propagate to
                // sheets presented from within this NavigationStack.
                SyncView()
            }
            .sheet(isPresented: $showSettings) {
                SettingsView()
            }
            .confirmationDialog(
                "Delete this note? This action cannot be undone.",
                isPresented: $showSearchDelete, titleVisibility: .visible
            ) {
                Button("Delete Note", role: .destructive) {
                    for id in searchDeleteIds { store.delete(id) }
                    searchDeleteIds = []
                    deleteFeedback += 1
                }
                Button("Cancel", role: .cancel) { searchDeleteIds = [] }
            }
            .navigationDestination(for: Route.self) { route in
                // @Environment propagates down the NavigationStack automatically,
                // so destinations need no per-route re-injection.
                switch route {
                case .folder(let path):
                    FolderContentsView(folder: path, navPath: $navPath)
                case .note(let id):
                    // .id(id): a wikilink tap REPLACES the top path entry in
                    // place (openLinkedNote), and without an explicit identity
                    // SwiftUI reuses the destination view — @State (title,
                    // content, loaded) would survive from the previous note.
                    NoteEditorView(noteId: id, autoFocus: false, navPath: $navPath)
                        .id(id)
                case .newNote(let id):
                    NoteEditorView(noteId: id, autoFocus: true, navPath: $navPath)
                        .id(id)
                }
            }
        }
    }

    /// The two leading bar icons (Settings + Sync).
    @ToolbarContentBuilder
    private var leadingToolbar: some ToolbarContent {
        ToolbarItem(placement: .topBarLeading) {
            Button {
                showSettings = true
            } label: {
                Image(systemName: "gearshape")
            }
            .tint(Theme.primary)
        }
        ToolbarItem(placement: .topBarLeading) {
            Button {
                showSync = true
            } label: {
                Image(systemName: sync.connected ? "checkmark.icloud" : "icloud")
            }
            .tint(Theme.primary)
        }
    }

    /// Query the Rust engine when it's warm; otherwise leave `engineHits` nil so
    /// `filtered` falls back to the in-memory substring scan.
    private func runEngineSearch() async {
        let q = search.trimmingCharacters(in: .whitespacesAndNewlines)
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
        guard q == search.trimmingCharacters(in: .whitespacesAndNewlines) else { return }
        engineHits = items
    }

    private var searchResults: some View {
        Group {
            if filtered.isEmpty {
                ContentUnavailableView.search(text: search)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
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
            }
        }
        // Declarative delete haptic — fires when a search-results row is
        // removed (bumped in deleteSearchRows' confirmation path).
        .sensoryFeedback(.impact, trigger: deleteFeedback)
    }

    private func deleteSearchRows(_ offsets: IndexSet) {
        // Destructive: stash the ids and confirm before deleting (list.md).
        searchDeleteIds = offsets.map { filtered[$0].id }
        showSearchDelete = true
    }
}

/// Lists the immediate subfolders and notes of a single folder. Recursive:
/// tapping a subfolder pushes another FolderContentsView via Route.folder.
struct FolderContentsView: View {
    @Environment(NotesStore.self) private var store
    /// The folder this view shows ("" = root).
    let folder: String
    @Binding var navPath: [Route]

    @State private var showingNewFolder = false
    @State private var newFolderName = ""
    @State private var showingNewNote = false
    @State private var newNoteTitle = "Untitled"
    /// Bumped when a note is created here, driving a success haptic via
    /// `.sensoryFeedback` (declarative; compile-only verifiable in the sim).
    @State private var createFeedback = 0

    /// Note being moved (drives the move sheet).
    @State private var moveTarget: NoteItem?
    /// Note pending the delete confirmation (swipe / context menu).
    @State private var deleteTarget: NoteItem?
    /// Subfolder pending the delete-folder confirmation.
    @State private var folderDeleteTarget: String?

    /// Subfolder path pending deletion (drives the destructive confirmation).

    private var subfolders: [String] { store.subfolders(of: folder) }
    private var notes: [NoteItem] { store.notes(in: folder) }

    private var title: String {
        folder.isEmpty ? "Notes" : (folder.split(separator: "/").last.map(String.init) ?? folder)
    }

    private var isEmpty: Bool { subfolders.isEmpty && notes.isEmpty }

    /// Only show the "No notes yet" empty state once the first scan has landed.
    /// On a cold start the list is momentarily empty just because `bootstrap`
    /// hasn't completed; flashing the empty state then reads as data loss.
    /// (Subfolders are only reachable after bootstrap, so this only affects the
    /// root view's first frames.) See NotesStore.hasBootstrapped.
    private var showEmptyState: Bool { store.hasBootstrapped && isEmpty }

    var body: some View {
        Group {
            if showEmptyState {
                emptyState
            } else {
                list
            }
        }
        .background(Theme.background)
        // Declarative create haptic — fires when a note is created in this
        // folder (bumped in createNote()).
        .sensoryFeedback(.success, trigger: createFeedback)
        .navigationTitle(title)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button {
                        newNoteTitle = "Untitled"
                        showingNewNote = true
                    } label: {
                        Label("New Note", systemImage: "square.and.pencil")
                    }
                    Button {
                        newFolderName = ""
                        showingNewFolder = true
                    } label: {
                        Label("New Folder", systemImage: "folder.badge.plus")
                    }
                } label: {
                    Image(systemName: "plus")
                }
                .tint(Theme.primary)
            }
        }
        .alert("New Note", isPresented: $showingNewNote) {
            TextField("Title", text: $newNoteTitle)
            Button("Cancel", role: .cancel) {}
            Button("Create") { createNote() }
        } message: {
            Text("Create a note in \(folder.isEmpty ? "Notes" : title).")
        }
        .alert("New Folder", isPresented: $showingNewFolder) {
            TextField("Folder name", text: $newFolderName)
            Button("Cancel", role: .cancel) {}
            Button("Create") { createFolder() }
        } message: {
            Text("Create a folder in \(folder.isEmpty ? "Notes" : title).")
        }
        .sheet(item: $moveTarget) { note in
            // @Environment propagates to the sheet; no re-injection needed.
            MoveToFolderSheet(note: note, currentFolder: folder)
        }
        .confirmationDialog(
            "Delete this note? This action cannot be undone.",
            isPresented: Binding(
                get: { deleteTarget != nil },
                set: { if !$0 { deleteTarget = nil } }),
            titleVisibility: .visible
        ) {
            Button("Delete Note", role: .destructive) {
                if let note = deleteTarget { store.delete(note.id) }
                deleteTarget = nil
            }
            Button("Cancel", role: .cancel) { deleteTarget = nil }
        }
        .confirmationDialog(
            "Delete this folder? Notes inside it will be moved to the parent folder.",
            isPresented: Binding(
                get: { folderDeleteTarget != nil },
                set: { if !$0 { folderDeleteTarget = nil } }),
            titleVisibility: .visible
        ) {
            Button("Delete Folder", role: .destructive) {
                if let target = folderDeleteTarget { store.deleteFolder(target) }
                folderDeleteTarget = nil
            }
            Button("Cancel", role: .cancel) { folderDeleteTarget = nil }
        }
    }

    private var list: some View {
        List {
            if !subfolders.isEmpty {
                Section {
                    ForEach(subfolders, id: \.self) { child in
                        NavigationLink(value: Route.folder(child)) {
                            Label {
                                Text(child.split(separator: "/").last.map(String.init) ?? child)
                                    .font(.headline)
                            } icon: {
                                Image(systemName: "folder.fill")
                                    .foregroundStyle(Theme.primary)
                                    .accessibilityHidden(true)
                            }
                        }
                        .listRowBackground(Theme.surface)
                        // allowsFullSwipe off: a destructive full swipe animates
                        // the row away even though we only show a confirmation.
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            Button(role: .destructive) {
                                folderDeleteTarget = child
                            } label: {
                                Label("Delete Folder…", systemImage: "trash")
                            }
                        }
                        .contextMenu {
                            Button(role: .destructive) {
                                folderDeleteTarget = child
                            } label: {
                                Label("Delete Folder…", systemImage: "trash")
                            }
                        }
                    }
                }
            }
            if !notes.isEmpty {
                Section {
                    ForEach(notes) { note in
                        NavigationLink(value: Route.note(note.id)) {
                            NoteRow(note: note, showFolder: false)
                        }
                        .listRowBackground(Theme.surface)
                        // allowsFullSwipe off — see the folder rows above.
                        .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                            Button(role: .destructive) {
                                deleteTarget = note
                            } label: {
                                Label("Delete", systemImage: "trash")
                            }
                            Button {
                                moveTarget = note
                            } label: {
                                Label("Move", systemImage: "folder")
                            }
                            .tint(Theme.primary)
                        }
                        .contextMenu {
                            Button {
                                moveTarget = note
                            } label: {
                                Label("Move to Folder…", systemImage: "folder")
                            }
                            Button(role: .destructive) {
                                deleteTarget = note
                            } label: {
                                Label("Delete", systemImage: "trash")
                            }
                        }
                    }
                }
            }
        }
        .listStyle(.insetGrouped)
        .scrollContentBackground(.hidden)
    }

    private var emptyState: some View {
        ContentUnavailableView {
            Label(
                folder.isEmpty ? "No notes yet" : "Empty folder",
                systemImage: folder.isEmpty ? "note.text" : "folder")
        } description: {
            Text("Tap + to add a note or folder.")
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func createNote() {
        Task {
            if let id = await store.createNote(title: newNoteTitle, folder: folder) {
                // .newNote → editor opens focused with the keyboard up.
                createFeedback += 1
                navPath.append(.newNote(id))
            }
        }
    }

    private func createFolder() {
        let name = newFolderName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        store.createFolder(folder.isEmpty ? name : folder + "/" + name)
    }
}

/// Sheet for moving a note to a destination folder. Lists Root, every existing
/// folder, and a "New Folder…" option that creates a folder (under the note's
/// current folder) and moves the note into it.
struct MoveToFolderSheet: View {
    @Environment(NotesStore.self) private var store
    @Environment(\.dismiss) private var dismiss

    let note: NoteItem
    /// Folder currently being browsed — used as the parent for a brand-new
    /// folder created from this sheet.
    let currentFolder: String
    /// Invoked with the note's FINAL id once the move lands (a move changes the
    /// id). The open editor uses this to keep the note open under its new id.
    var onMoved: ((String) -> Void)? = nil

    @State private var showingNewFolder = false
    @State private var newFolderName = ""

    var body: some View {
        NavigationStack {
            List {
                Section {
                    Button {
                        move(to: "")
                    } label: {
                        rowLabel(text: "Root", system: "house.fill",
                                 isCurrent: note.folder.isEmpty)
                    }
                }
                if !store.folders.isEmpty {
                    Section("Folders") {
                        ForEach(store.folders, id: \.self) { path in
                            Button {
                                move(to: path)
                            } label: {
                                rowLabel(text: path, system: "folder.fill",
                                         isCurrent: note.folder == path)
                            }
                        }
                    }
                }
                Section {
                    Button {
                        newFolderName = ""
                        showingNewFolder = true
                    } label: {
                        Label("New Folder…", systemImage: "folder.badge.plus")
                            .foregroundStyle(Theme.primary)
                    }
                }
            }
            .navigationTitle("Move \"\(note.title)\"")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Cancel") { dismiss() }
                        .tint(Theme.primary)
                }
            }
            .alert("New Folder", isPresented: $showingNewFolder) {
                TextField("Folder name", text: $newFolderName)
                Button("Cancel", role: .cancel) {}
                Button("Create & Move") { createAndMove() }
            } message: {
                Text("Create a folder\(currentFolder.isEmpty ? "" : " in \(currentFolder)") and move the note into it.")
            }
        }
    }

    @ViewBuilder
    private func rowLabel(text: String, system: String, isCurrent: Bool) -> some View {
        HStack {
            Label {
                Text(text).foregroundStyle(.primary)
            } icon: {
                Image(systemName: system).foregroundStyle(Theme.primary)
            }
            Spacer()
            if isCurrent {
                Image(systemName: "checkmark")
                    .foregroundStyle(Theme.primary)
            }
        }
    }

    private func move(to folder: String) {
        Task {
            let finalId = await store.moveNote(note.id, toFolder: folder)
            onMoved?(finalId)
        }
        dismiss()
    }

    private func createAndMove() {
        let name = newFolderName.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !name.isEmpty else { return }
        let dest = currentFolder.isEmpty ? name : currentFolder + "/" + name
        // Create the folder then move into it — ordered so the destination
        // exists before the move. createFolder is fire-and-forget (Task-wrapped
        // internally); the move must observe its result, so chain explicitly.
        Task {
            let finalId = await store.moveNoteCreatingFolder(note.id, folder: dest)
            onMoved?(finalId)
        }
        dismiss()
    }
}

struct NoteRow: View {
    let note: NoteItem
    /// Whether to show the folder label (true in flat search results).
    var showFolder: Bool = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Text(note.title)
                    .font(.headline)
                    .lineLimit(1)
                Spacer()
                Text(note.modified, format: .relative(presentation: .named))
                    .font(.caption2)
                    .foregroundStyle(.secondary)
            }
            if showFolder && !note.folder.isEmpty {
                Label(note.folder, systemImage: "folder")
                    .font(.caption2)
                    .foregroundStyle(Theme.primary)
            }
            if !note.preview.isEmpty {
                Text(note.preview)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
            }
        }
        .padding(.vertical, 2)
        // VoiceOver reads the whole row (title, relative date, folder, preview)
        // as one element instead of focusing each Text/icon separately.
        .accessibilityElement(children: .combine)
    }
}
