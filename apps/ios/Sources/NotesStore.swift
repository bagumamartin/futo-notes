import Foundation
import Combine

/// Reactive shell around the Rust note domain (`NoteStore`, UniFFI). Owns the
/// `@Published` note/folder state the SwiftUI views observe; ALL business
/// logic (filename/tag/title rules, scan/preview, CRUD, folder ops) lives in
/// `futo-notes-model` and is reached through `core`. This type is presentation
/// glue only — like `SyncManager` for sync.
@MainActor
final class NotesStore: ObservableObject {
    @Published private(set) var notes: [NoteItem] = []
    /// All folder paths relative to root (e.g. "Specs", "Specs/Drafts"),
    /// including empty folders on disk + folders implied by note ids. Sorted.
    @Published private(set) var folders: [String] = []

    /// Documents/futo-notes, created on init.
    let notesRoot: URL

    /// Invoked after every local mutation (write/create/delete/rename/move/
    /// createFolder) that touches the vault on disk. The app wires this to
    /// `SyncManager.noteChanged` so a connected live session debounces and
    /// auto-pushes the edit to peers. Mirrors Android's `NotesStore.onLocalChange`.
    var onLocalChange: (() -> Void)?

    /// The Rust-owned note vault. The single source of truth for the rules.
    private let core: NoteStore

    init() {
        let docs = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let root = docs.appendingPathComponent("futo-notes", isDirectory: true)
        self.notesRoot = root
        try? FileManager.default.createDirectory(at: root, withIntermediateDirectories: true)
        self.core = NoteStore(notesRoot: root.path)
        seedIfEmpty()
        reload()
    }

    // MARK: - Scan / reload (delegates to Rust)

    func reload() {
        notes = core.scanNotes().map { Self.item(from: $0) }
        folders = core.scanFolders()
    }

    /// Map a Rust `NoteMetadata` to the SwiftUI `NoteItem` (ms → Date).
    private static func item(from meta: NoteMetadata) -> NoteItem {
        NoteItem(
            id: meta.id,
            title: meta.title,
            folder: meta.folder,
            modified: Date(timeIntervalSince1970: Double(meta.modifiedMs) / 1000.0),
            preview: meta.preview,
            tags: meta.tags
        )
    }

    // MARK: - CRUD (delegates to Rust)

    func read(_ id: String) -> String { core.read(id: id) }

    /// Whether a note file currently exists on disk.
    func exists(_ id: String) -> Bool { core.exists(id: id) }

    func write(_ id: String, content: String) {
        do {
            try core.write(id: id, content: content)
            // Update the in-memory note in place instead of a full rescan +
            // resort. Reassigning the whole `notes` array on every keystroke
            // churns the List's diffing and pops the pushed editor out from
            // under the user. In-place keeps row identity/order stable while
            // refreshing the preview/tags. Structural changes (create / delete
            // / rename) still call reload(). Preview + tags come from the same
            // Rust rules the scan uses.
            if let idx = notes.firstIndex(where: { $0.id == id }) {
                let old = notes[idx]
                notes[idx] = NoteItem(
                    id: old.id,
                    title: old.title,
                    folder: old.folder,
                    modified: Date(),
                    preview: makePreview(content: content),
                    tags: extractTags(content: content)
                )
            } else {
                reload()
            }
            onLocalChange?()
        } catch {
            print("write failed for \(id): \(error)")
        }
    }

    /// Create a new note. Returns its id, or nil on failure.
    @discardableResult
    func createNote(title: String, folder: String = "") -> String? {
        do {
            let id = try core.createNote(title: title, folder: folder)
            reload()
            onLocalChange?()
            return id
        } catch {
            print("createNote failed: \(error)")
            return nil
        }
    }

    func delete(_ id: String) {
        do { try core.delete(id: id); onLocalChange?() } catch { print("delete failed for \(id): \(error)") }
        reload()
    }

    /// Move/rename a note from oldId to newId. Returns the final id.
    @discardableResult
    func rename(oldId: String, newId: String) -> String {
        do {
            let finalId = try core.rename(oldId: oldId, newId: newId)
            reload()
            onLocalChange?()
            return finalId
        } catch {
            print("rename failed \(oldId) -> \(newId): \(error)")
            return oldId
        }
    }

    // MARK: - Folders

    /// Move a note into `folder` (use "" for root), keeping its title leaf.
    /// Returns the note's final id.
    @discardableResult
    func moveNote(_ id: String, toFolder folder: String) -> String {
        do {
            let finalId = try core.moveNote(id: id, folder: folder)
            reload()
            onLocalChange?()
            return finalId
        } catch {
            print("moveNote failed \(id) -> \(folder): \(error)")
            return id
        }
    }

    /// Create a folder (and any missing intermediate folders) on disk, then
    /// reload so it appears in the browser.
    func createFolder(_ path: String) {
        do {
            _ = try core.createFolder(path: path)
            reload()
            onLocalChange?()
        } catch {
            print("createFolder failed for \(path): \(error)")
        }
    }

    /// Immediate child folder paths of `folder` ("" = root). Sorted.
    func subfolders(of folder: String) -> [String] {
        let prefix = folder.isEmpty ? "" : folder + "/"
        return folders.filter { path in
            guard path.hasPrefix(prefix) else { return false }
            let tail = String(path.dropFirst(prefix.count))
            // Immediate child: non-empty and no further "/".
            return !tail.isEmpty && !tail.contains("/")
        }
    }

    /// Notes whose parent folder is exactly `folder` ("" = root).
    func notes(in folder: String) -> [NoteItem] {
        notes.filter { $0.folder == folder }
    }

    // MARK: - Seeding

    private func seedIfEmpty() {
        // Empty = no .md files anywhere under root.
        guard core.scanNotes().isEmpty else { return }

        let welcome = """
        # Welcome to FUTO Notes

        This is a **native iOS** spike. The note list, folders, and navigation \
        are all native SwiftUI — only the editor below is a web view.

        - Offline-first markdown
        - Tap a note to edit it
        - Swipe a row to delete

        Try the #welcome and #spike tags.
        """

        let demo = """
        # Markdown demo

        Some **bold**, some *italic*, and `inline code`.

        ## A list
        - First
        - Second
        - Third

        ## Checkboxes
        - [x] Build native list
        - [ ] Ship it

        ## A table
        | Feature | Status |
        | ------- | ------ |
        | List    | done   |
        | Editor  | wip    |

        Tagged #demo #markdown.
        """

        let spec = """
        # Folder support

        Notes can live in folders. This note lives under `Specs/`.

        The note id is its path relative to the root, without `.md`.

        #spec
        """

        try? core.write(id: "Welcome", content: welcome)
        try? core.write(id: "Markdown demo", content: demo)
        try? core.write(id: "Specs/Folder support", content: spec)
    }
}
