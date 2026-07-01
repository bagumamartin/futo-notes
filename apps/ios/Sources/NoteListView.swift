import SwiftUI

/// A navigation destination in the folder browser: either a folder to browse
/// into, or a note to open in the editor.
enum Route: Hashable {
    case folder(String)
    case note(String)
    /// A just-created note — opens with the editor focused + keyboard up.
    case newNote(String)
}

/// The shared editor/folder navigation destinations for a tab's
/// `NavigationStack`. Home, Search, and Recents all push notes (and Home pushes
/// subfolders) into these, so the routing lives in one place. Reads the store
/// from the environment and re-injects it into each destination (navigation
/// destinations don't always inherit `environmentObject`).
private struct NoteDestinations: ViewModifier {
    @EnvironmentObject private var store: NotesStore
    @Binding var navPath: [Route]

    func body(content: Content) -> some View {
        content.navigationDestination(for: Route.self) { route in
            switch route {
            case .folder(let path):
                FolderContentsView(folder: path)
                    .environmentObject(store)
            case .note(let id):
                // .id(id): a wikilink tap REPLACES the top path entry in place
                // (openLinkedNote), and without an explicit identity SwiftUI
                // reuses the destination view — @State (title, content, loaded)
                // would survive from the previous note.
                NoteEditorView(noteId: id, autoFocus: false, navPath: $navPath)
                    .environmentObject(store)
                    .id(id)
            case .newNote(let id):
                NoteEditorView(noteId: id, autoFocus: true, navPath: $navPath)
                    .environmentObject(store)
                    .id(id)
            }
        }
    }
}

extension View {
    /// Register the note/folder/newNote destinations for a tab's NavigationStack.
    func noteDestinations(navPath: Binding<[Route]>) -> some View {
        modifier(NoteDestinations(navPath: navPath))
    }
}

/// Lists the immediate subfolders and notes of a single folder. Recursive:
/// tapping a subfolder pushes another FolderContentsView via Route.folder.
struct FolderContentsView: View {
    @EnvironmentObject private var store: NotesStore
    /// The folder this view shows ("" = root).
    let folder: String

    /// Note being moved (drives the move sheet).
    @State private var moveTarget: NoteItem?
    /// Note pending the delete confirmation (swipe / context menu).
    @State private var deleteTarget: NoteItem?
    /// Subfolder pending the delete-folder confirmation.
    @State private var folderDeleteTarget: String?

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
        .background(backgroundView)
        .navigationTitle(title)
        .onAppear {
            // Resort the list when it re-appears — including when a pushed
            // editor pops back in this NavigationStack. `write` refreshes the
            // edited row's modified date in place (no resort) so editing doesn't
            // churn the list; we settle the order here, once, on return. Cheap
            // in-memory sort, no rescan; first-appear is already-sorted → no-op.
            // [list.md:24]
            store.resortInPlace()
        }
        .sheet(item: $moveTarget) { note in
            MoveToFolderSheet(note: note, currentFolder: folder)
                .environmentObject(store)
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
        // Reserve room so the last rows clear the floating tab bar.
        .contentMargins(.bottom, TabBarMetrics.reserve, for: .scrollContent)
    }

    /// Root Home background carries the concept's soft accent glow in the
    /// top-trailing corner; subfolders are plain.
    @ViewBuilder private var backgroundView: some View {
        if folder.isEmpty {
            Theme.background
                .overlay(alignment: .topTrailing) {
                    Circle()
                        .fill(RadialGradient(
                            colors: [Theme.accentGlow.opacity(0.22), .clear],
                            center: .center, startRadius: 0, endRadius: 190))
                        .frame(width: 380, height: 380)
                        .offset(x: 150, y: -170)
                        .allowsHitTesting(false)
                }
                .ignoresSafeArea()
        } else {
            Theme.background
        }
    }

    private var emptyState: some View {
        // Concept's Home / Empty copy: file glyph + "Nothing here yet…".
        VStack(spacing: 24) {
            Image(systemName: folder.isEmpty ? "doc.text" : "folder")
                .font(.system(size: 48))
                .foregroundStyle(Theme.primary)
            VStack(spacing: 8) {
                Text(folder.isEmpty ? "Nothing here yet…" : "Empty folder")
                    .font(.title3.bold())
                Text("Add something to get started")
                    .foregroundStyle(.secondary)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

}

/// Sheet for moving a note to a destination folder. Lists Root, every existing
/// folder, and a "New Folder…" option that creates a folder (under the note's
/// current folder) and moves the note into it.
struct MoveToFolderSheet: View {
    @EnvironmentObject private var store: NotesStore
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
            if !note.richPreview.isEmpty {
                Text(richPreview)
                    .font(.subheadline)
                    .foregroundStyle(.secondary)
                    .lineLimit(3)
            }
        }
        .padding(.vertical, 2)
    }

    /// The rich preview rendered as an `AttributedString`: inline `**bold**` /
    /// `*italic*` / `` `code` `` become real styling, and line breaks are kept
    /// (`.inlineOnlyPreservingWhitespace` parses only inline syntax — the block
    /// markdown was already rewritten into glyphs by `make_rich_preview`). Falls
    /// back to the raw string if markdown parsing ever fails.
    private var richPreview: AttributedString {
        let options = AttributedString.MarkdownParsingOptions(
            interpretedSyntax: .inlineOnlyPreservingWhitespace,
            failurePolicy: .returnPartiallyParsedIfPossible)
        return (try? AttributedString(markdown: note.richPreview, options: options))
            ?? AttributedString(note.richPreview)
    }
}
