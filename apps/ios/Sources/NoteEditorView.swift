import SwiftUI

struct NoteEditorView: View {
    @EnvironmentObject private var store: NotesStore
    @Environment(\.colorScheme) private var colorScheme

    /// Current note id. Mutable because renaming changes the file path.
    @State private var noteId: String
    /// Drives the (inline) nav-bar title; updated on rename.
    @State private var titleField: String
    @State private var content: String
    /// The content last written to disk. We only persist when `content` differs
    /// from this, so opening + closing a note WITHOUT editing never rewrites the
    /// file (which would bump its modified date to "now").
    @State private var savedContent = ""
    @State private var saveTask: Task<Void, Never>?
    /// Disk is read only once. Without this, a second onAppear (e.g. the view
    /// re-appearing) would reload from disk and discard unsaved in-memory edits.
    @State private var didLoadFromDisk = false
    // Rename is presented from the nav-bar menu (the big title header is gone
    // so the editor can be full-screen).
    @State private var showRename = false
    @State private var renameField = ""

    /// Auto-focus the editor (and raise the keyboard) on open — only for a
    /// brand-new note. Opening an existing note leaves the keyboard down until
    /// the user taps.
    let autoFocus: Bool

    init(noteId: String, autoFocus: Bool = false) {
        _noteId = State(initialValue: noteId)
        _titleField = State(initialValue: splitId(id: noteId).title)
        _content = State(initialValue: "")
        self.autoFocus = autoFocus
    }

    private var theme: String {
        colorScheme == .dark ? "dark" : "light"
    }

    var body: some View {
        // Full-screen editor: no native title header / tag bar / divider — the
        // note's heading and #tags already render inside the editor. Only the
        // standard (inline) nav bar remains for Back + the Rename menu.
        EditorWebView(
            content: content,
            theme: theme,
            autoFocus: autoFocus,
            onChange: { newContent in
                content = newContent
                scheduleSave(newContent)
            }
        )
        .ignoresSafeArea(.container, edges: .bottom)
        .background(Theme.background)
        .navigationTitle(titleField)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar {
            ToolbarItem(placement: .topBarTrailing) {
                Menu {
                    Button {
                        renameField = splitId(id: noteId).title
                        showRename = true
                    } label: {
                        Label("Rename", systemImage: "pencil")
                    }
                } label: {
                    Image(systemName: "ellipsis.circle")
                }
                .tint(Theme.primary)
            }
        }
        .alert("Rename note", isPresented: $showRename) {
            TextField("Title", text: $renameField)
            Button("Cancel", role: .cancel) {}
            Button("Rename") { commitRename() }
        } message: {
            Text("Enter a new name for this note.")
        }
        .onAppear {
            guard !didLoadFromDisk else { return }
            didLoadFromDisk = true
            let loaded = store.read(noteId)
            content = loaded
            savedContent = loaded
        }
        .onReceive(store.$notes) { _ in
            // Live-sync refresh for the OPEN note. A live pull rewrites the
            // file and reloads the store; without this, the open editor keeps
            // showing (and on exit, SAVES BACK) a stale base — silently
            // clobbering the remote edit. Adopt the on-disk content only when
            // the local draft is clean; a dirty draft still wins (same rule as
            // the desktop's external-change handling).
            guard didLoadFromDisk else { return }
            guard content == savedContent else { return } // unsaved edits win
            guard store.exists(noteId) else { return }
            let disk = store.read(noteId)
            if disk != savedContent {
                content = disk
                savedContent = disk
            }
        }
        .onDisappear {
            // Flush a pending save, but only if the content actually changed and
            // the note still exists (don't bump mtime on a no-edit open/close,
            // and don't resurrect a note deleted while open).
            saveTask?.cancel()
            if content != savedContent && store.exists(noteId) {
                store.write(noteId, content: content)
                savedContent = content
            }
        }
    }

    private func scheduleSave(_ newContent: String) {
        saveTask?.cancel()
        let id = noteId
        saveTask = Task { @MainActor in
            try? await Task.sleep(nanoseconds: 400_000_000) // 0.4s debounce
            if Task.isCancelled { return }
            store.write(id, content: newContent)
            savedContent = newContent
        }
    }

    private func commitRename() {
        let parts = splitId(id: noteId)
        let trimmed = renameField.trimmingCharacters(in: .whitespacesAndNewlines)
        // Reject empty (sanitizeTitle would coerce to "Untitled" and lose the
        // note's identity).
        guard !trimmed.isEmpty else { return }
        let sanitized = sanitizeTitle(title: trimmed)
        guard sanitized != parts.title else { return }
        let targetId = makeId(folder: parts.folder, title: sanitized)
        let finalId = store.rename(oldId: noteId, newId: targetId)
        noteId = finalId
        titleField = splitId(id: finalId).title
    }
}
