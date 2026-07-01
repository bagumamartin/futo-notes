import SwiftUI

/// App root: a bottom tab bar (the Figma "App Concepts" floating navbar) over
/// four destinations — Search, Home, Recents, Settings — plus a compose FAB.
///
/// Each tab keeps its own `NavigationStack` path here so switching tabs restores
/// where you were. The floating bar + FAB hide while a note editor is pushed
/// (the editor is full-screen), and switching tabs fires a selection haptic.
struct RootTabView: View {
    @EnvironmentObject private var store: NotesStore
    @EnvironmentObject private var sync: SyncManager

    @State private var tab: Tab = .home
    // Per-tab navigation paths, owned here so tab switches don't lose position.
    @State private var homeNav: [Route] = []
    @State private var searchNav: [Route] = []
    @State private var recentsNav: [Route] = []

    // Create dialogs, hoisted from the folder browser so the global compose FAB
    // drives them (the per-folder toolbar "+" is gone — the FAB owns create).
    @State private var showNewNote = false
    @State private var newNoteTitle = "Untitled"
    @State private var showNewFolder = false
    @State private var newFolderName = ""

    var body: some View {
        content
            .overlay(alignment: .bottom) {
                if !editorOpen {
                    FloatingTabBar(
                        selection: $tab,
                        onNewNote: startNewNote,
                        onNewFolder: startNewFolder
                    )
                    .padding(.bottom, 10)
                    .transition(.move(edge: .bottom).combined(with: .opacity))
                }
            }
            .animation(.easeInOut(duration: 0.22), value: editorOpen)
            // Haptic on every tab switch (the user's explicit ask).
            .sensoryFeedback(.selection, trigger: tab)
            .alert("New Note", isPresented: $showNewNote) {
                TextField("Title", text: $newNoteTitle)
                Button("Cancel", role: .cancel) {}
                Button("Create") { createNote() }
            } message: {
                Text("Create a note in \(currentFolderName).")
            }
            .alert("New Folder", isPresented: $showNewFolder) {
                TextField("Folder name", text: $newFolderName)
                Button("Cancel", role: .cancel) {}
                // Mirror the old browser guard: disabled on an empty or
                // case-insensitive-duplicate sibling name (list.md:152).
                Button("Create") { createFolder() }
                    .disabled(newFolderClean.isEmpty || newFolderIsDuplicate)
            } message: {
                Text(newFolderIsDuplicate
                    ? "A folder with this name already exists"
                    : "Create a folder in \(currentFolderName).")
            }
    }

    @ViewBuilder private var content: some View {
        switch tab {
        case .home:
            HomeStack(navPath: $homeNav)
        case .search:
            SearchScreen(navPath: $searchNav)
        case .recents:
            RecentsScreen(navPath: $recentsNav)
        case .settings:
            SettingsView()
        }
    }

    /// True when the active tab has a note editor pushed on top — the bar + FAB
    /// hide so the editor is full-screen (and no tab switch can churn the shared
    /// editor WebView mid-edit).
    private var editorOpen: Bool {
        let path: [Route]
        switch tab {
        case .home: path = homeNav
        case .search: path = searchNav
        case .recents: path = recentsNav
        case .settings: return false
        }
        switch path.last {
        case .note, .newNote: return true
        default: return false
        }
    }

    // MARK: - Current folder (context for FAB create)

    /// The folder currently shown on the Home tab ("" == root) — the deepest
    /// `.folder` entry in the Home nav path. New notes/folders land here.
    private var currentHomeFolder: String {
        for route in homeNav.reversed() {
            if case .folder(let path) = route { return path }
        }
        return ""
    }

    private var currentFolderName: String {
        currentHomeFolder.isEmpty
            ? "Notes"
            : (currentHomeFolder.split(separator: "/").last.map(String.init) ?? currentHomeFolder)
    }

    /// The new-folder name run through the SAME Rust filename rules a note title
    /// uses (a folder name is a path segment).
    private var newFolderClean: String {
        sanitizeTitle(title: newFolderName.trimmingCharacters(in: .whitespacesAndNewlines))
    }

    private var newFolderIsDuplicate: Bool {
        !newFolderClean.isEmpty && store.subfolders(of: currentHomeFolder).contains { child in
            (child.split(separator: "/").last.map(String.init) ?? child)
                .lowercased() == newFolderClean.lowercased()
        }
    }

    // MARK: - Create actions (raised by the FAB)

    private func startNewNote() {
        Haptics.impact()
        newNoteTitle = "Untitled"
        showNewNote = true
    }

    private func startNewFolder() {
        Haptics.impact()
        newFolderName = ""
        showNewFolder = true
    }

    private func createNote() {
        let folder = currentHomeFolder
        Task {
            if let id = await store.createNote(title: newNoteTitle, folder: folder) {
                // Jump to Home and open the new note focused (keyboard up).
                tab = .home
                homeNav.append(.newNote(id))
            }
        }
    }

    private func createFolder() {
        // Hard guard behind the disabled Create button: never call through to the
        // idempotent Rust create_dir_all on an empty name or a case-insensitive
        // sibling collision — that would silently MERGE folders (list.md:152).
        let clean = newFolderClean
        guard !clean.isEmpty, !newFolderIsDuplicate else { return }
        let folder = currentHomeFolder
        store.createFolder(folder.isEmpty ? clean : folder + "/" + clean)
        tab = .home
    }
}

/// The Home tab: the folder browser in its own NavigationStack.
struct HomeStack: View {
    @Binding var navPath: [Route]

    var body: some View {
        NavigationStack(path: $navPath) {
            FolderContentsView(folder: "")
                .noteDestinations(navPath: $navPath)
        }
    }
}
