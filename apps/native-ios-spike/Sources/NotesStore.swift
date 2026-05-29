import Foundation
import Combine

/// Owns the notes root on disk and the in-memory note index.
/// Ports the filename/path/tag rules from the TS app.
@MainActor
final class NotesStore: ObservableObject {
    @Published private(set) var notes: [NoteItem] = []
    /// All folder paths relative to root (e.g. "Specs", "Specs/Drafts").
    /// Includes empty folders that exist on disk plus any folder implied by
    /// a note id. Sorted lexicographically.
    @Published private(set) var folders: [String] = []

    /// Documents/futo-notes, created on init.
    let notesRoot: URL

    private let fm = FileManager.default

    init() {
        let docs = fm.urls(for: .documentDirectory, in: .userDomainMask)[0]
        let root = docs.appendingPathComponent("futo-notes", isDirectory: true)
        self.notesRoot = root
        ensureRoot()
        seedIfEmpty()
        reload()
    }

    // MARK: - Filename / path rules

    /// Characters that are forbidden anywhere in a title/path component.
    /// < > : " / \ | ? * plus control chars 0x00-0x1F and 0x7F.
    private static let forbidden = CharacterSet(charactersIn: "<>:\"/\\|?*")

    private static func stripForbidden(_ s: String) -> String {
        let scalars = s.unicodeScalars.filter { scalar in
            if scalar.value <= 0x1F || scalar.value == 0x7F { return false }
            if forbidden.contains(scalar) { return false }
            return true
        }
        return String(String.UnicodeScalarView(scalars))
    }

    /// Strip forbidden chars, trim, fall back to "Untitled", clamp to 200.
    static func sanitizeTitle(_ raw: String) -> String {
        var t = stripForbidden(raw).trimmingCharacters(in: .whitespacesAndNewlines)
        if t.isEmpty { t = "Untitled" }
        if t.count > 200 { t = String(t.prefix(200)) }
        return t
    }

    /// Sanitize a single path component (no "/" or "\" allowed within it).
    private static func sanitizeComponent(_ raw: String) -> String {
        sanitizeTitle(raw)
    }

    /// Extract inline #tags. First char a letter, up to 50 chars total.
    static func extractTags(_ content: String) -> [String] {
        let pattern = "(?:^|\\s)#([A-Za-z][\\w-]{0,49})"
        guard let re = try? NSRegularExpression(pattern: pattern) else { return [] }
        let ns = content as NSString
        let matches = re.matches(in: content, range: NSRange(location: 0, length: ns.length))
        // Canonical tag form is lowercase (matches the TS reference), so
        // #Demo and #demo dedupe to a single chip. Returned without the '#'
        // prefix; callers prepend it for display.
        var seen = Set<String>()
        var out: [String] = []
        for m in matches where m.numberOfRanges > 1 {
            let tag = ns.substring(with: m.range(at: 1)).lowercased()
            if !seen.contains(tag) {
                seen.insert(tag)
                out.append(tag)
            }
        }
        return out
    }

    // MARK: - Path helpers

    private func fileURL(for id: String) -> URL {
        notesRoot.appendingPathComponent(id + ".md")
    }

    /// On-disk URL for a folder path relative to root.
    private func folderURL(for path: String) -> URL {
        notesRoot.appendingPathComponent(path, isDirectory: true)
    }

    /// Sanitize a folder path component-by-component, dropping empties.
    /// "Specs//Drafts " -> "Specs/Drafts".
    static func sanitizeFolderPath(_ raw: String) -> String {
        raw.split(separator: "/", omittingEmptySubsequences: true)
            .map { sanitizeComponent(String($0)) }
            .joined(separator: "/")
    }

    /// Split an id into (folder, title-leaf).
    static func split(id: String) -> (folder: String, title: String) {
        if let idx = id.lastIndex(of: "/") {
            let folder = String(id[id.startIndex..<idx])
            let title = String(id[id.index(after: idx)...])
            return (folder, title)
        }
        return ("", id)
    }

    /// Compose an id from a sanitized folder + title.
    static func makeId(folder: String, title: String) -> String {
        let cleanTitle = sanitizeTitle(title)
        let folderClean = folder
            .split(separator: "/", omittingEmptySubsequences: true)
            .map { sanitizeComponent(String($0)) }
            .joined(separator: "/")
        return folderClean.isEmpty ? cleanTitle : folderClean + "/" + cleanTitle
    }

    /// Produce an id not already on disk: "Foo", "Foo-2", "Foo-3", ...
    private func uniqueId(base: String) -> String {
        if !fm.fileExists(atPath: fileURL(for: base).path) { return base }
        var n = 2
        while true {
            let candidate = "\(base)-\(n)"
            if !fm.fileExists(atPath: fileURL(for: candidate).path) { return candidate }
            n += 1
        }
    }

    // MARK: - Setup / seeding

    private func ensureRoot() {
        if !fm.fileExists(atPath: notesRoot.path) {
            try? fm.createDirectory(at: notesRoot, withIntermediateDirectories: true)
        }
    }

    private func seedIfEmpty() {
        // Empty = no .md files anywhere under root.
        let existing = (try? scanFiles()) ?? []
        guard existing.isEmpty else { return }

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

        try? writeRaw(id: "Welcome", content: welcome)
        try? writeRaw(id: "Markdown demo", content: demo)
        try? writeRaw(id: "Specs/Folder support", content: spec)
    }

    // MARK: - Scan / reload

    /// Recursively find all .md files; return their relative-id paths.
    private func scanFiles() throws -> [URL] {
        guard let en = fm.enumerator(
            at: notesRoot,
            includingPropertiesForKeys: [.isRegularFileKey, .contentModificationDateKey],
            options: [.skipsHiddenFiles]
        ) else { return [] }
        var out: [URL] = []
        for case let url as URL in en where url.pathExtension.lowercased() == "md" {
            out.append(url)
        }
        return out
    }

    /// Recursively find all directories under root; return their URLs.
    /// This surfaces empty folders (created on disk) in the browser.
    private func scanDirs() throws -> [URL] {
        guard let en = fm.enumerator(
            at: notesRoot,
            includingPropertiesForKeys: [.isDirectoryKey],
            options: [.skipsHiddenFiles]
        ) else { return [] }
        var out: [URL] = []
        for case let url as URL in en {
            let isDir = (try? url.resourceValues(forKeys: [.isDirectoryKey]).isDirectory) ?? false
            if isDir { out.append(url) }
        }
        return out
    }

    func reload() {
        let urls = (try? scanFiles()) ?? []
        var items: [NoteItem] = []
        var folderSet = Set<String>()
        for url in urls {
            let rel = relativeId(for: url)
            let (folder, title) = NotesStore.split(id: rel)
            // Record the folder implied by this note id, plus every ancestor.
            registerAncestors(of: folder, into: &folderSet)
            let content = (try? String(contentsOf: url, encoding: .utf8)) ?? ""
            let modified = (try? url.resourceValues(forKeys: [.contentModificationDateKey]).contentModificationDate) ?? Date.distantPast
            items.append(NoteItem(
                id: rel,
                title: title,
                folder: folder,
                modified: modified,
                preview: makePreview(content),
                tags: NotesStore.extractTags(content)
            ))
        }
        items.sort { $0.modified > $1.modified }
        notes = items

        // Empty folders that exist on disk but contain no .md files.
        let dirUrls = (try? scanDirs()) ?? []
        for url in dirUrls {
            let rel = relativeFolderPath(for: url)
            registerAncestors(of: rel, into: &folderSet)
        }
        folderSet.remove("")
        folders = folderSet.sorted()
    }

    /// Insert `path` and every ancestor folder into the set ("" is ignored).
    private func registerAncestors(of path: String, into set: inout Set<String>) {
        guard !path.isEmpty else { return }
        let parts = path.split(separator: "/", omittingEmptySubsequences: true)
        var acc = ""
        for part in parts {
            acc = acc.isEmpty ? String(part) : acc + "/" + String(part)
            set.insert(acc)
        }
    }

    private func relativeId(for url: URL) -> String {
        let rootPath = notesRoot.standardizedFileURL.path
        var p = url.standardizedFileURL.path
        if p.hasPrefix(rootPath) {
            p = String(p.dropFirst(rootPath.count))
            if p.hasPrefix("/") { p = String(p.dropFirst()) }
        }
        if p.lowercased().hasSuffix(".md") {
            p = String(p.dropLast(3))
        }
        return p
    }

    /// Relative path of a directory URL under root (no leading slash).
    /// Returns "" for the root itself.
    private func relativeFolderPath(for url: URL) -> String {
        let rootPath = notesRoot.standardizedFileURL.path
        var p = url.standardizedFileURL.path
        if p.hasPrefix(rootPath) {
            p = String(p.dropFirst(rootPath.count))
            if p.hasPrefix("/") { p = String(p.dropFirst()) }
        }
        return p
    }

    private func makePreview(_ content: String) -> String {
        let collapsed = content
            .replacingOccurrences(of: "\r\n", with: " ")
            .replacingOccurrences(of: "\n", with: " ")
            .replacingOccurrences(of: "\t", with: " ")
            .trimmingCharacters(in: .whitespaces)
        return String(collapsed.prefix(100))
    }

    // MARK: - CRUD

    func read(_ id: String) -> String {
        (try? String(contentsOf: fileURL(for: id), encoding: .utf8)) ?? ""
    }

    /// Whether a note file currently exists on disk.
    func exists(_ id: String) -> Bool {
        fm.fileExists(atPath: fileURL(for: id).path)
    }

    private func writeRaw(id: String, content: String) throws {
        let url = fileURL(for: id)
        let dir = url.deletingLastPathComponent()
        if !fm.fileExists(atPath: dir.path) {
            try fm.createDirectory(at: dir, withIntermediateDirectories: true)
        }
        try content.write(to: url, atomically: true, encoding: .utf8)
    }

    func write(_ id: String, content: String) {
        do {
            try writeRaw(id: id, content: content)
            // Update the in-memory note in place instead of a full rescan +
            // resort. Reassigning the whole `notes` array (with new struct
            // instances, re-sorted by mtime) on every keystroke churns the
            // List's diffing and pops the pushed editor out from under the
            // user. In-place keeps row identity and order stable while still
            // refreshing the preview/tags shown in the list. Structural
            // changes (create/delete/rename) still call reload().
            if let idx = notes.firstIndex(where: { $0.id == id }) {
                let old = notes[idx]
                notes[idx] = NoteItem(
                    id: old.id,
                    title: old.title,
                    folder: old.folder,
                    modified: Date(),
                    preview: makePreview(content),
                    tags: NotesStore.extractTags(content)
                )
            } else {
                reload()
            }
        } catch {
            print("write failed for \(id): \(error)")
        }
    }

    /// Create a new note. Returns its id, or nil on failure.
    @discardableResult
    func createNote(title: String, folder: String = "") -> String? {
        let base = NotesStore.makeId(folder: folder, title: title)
        let id = uniqueId(base: base)
        do {
            try writeRaw(id: id, content: "")
            reload()
            return id
        } catch {
            print("createNote failed: \(error)")
            return nil
        }
    }

    func delete(_ id: String) {
        let url = fileURL(for: id)
        try? fm.removeItem(at: url)
        reload()
    }

    /// Move a note file from oldId to newId (same root). Returns the final id.
    @discardableResult
    func rename(oldId: String, newId: String) -> String {
        guard oldId != newId else { return oldId }
        let finalId = uniqueId(base: newId)
        let src = fileURL(for: oldId)
        let dst = fileURL(for: finalId)
        do {
            let dir = dst.deletingLastPathComponent()
            if !fm.fileExists(atPath: dir.path) {
                try fm.createDirectory(at: dir, withIntermediateDirectories: true)
            }
            try fm.moveItem(at: src, to: dst)
            reload()
            return finalId
        } catch {
            print("rename failed \(oldId) -> \(newId): \(error)")
            return oldId
        }
    }

    // MARK: - Folders

    /// Create a folder (and any missing intermediate folders) on disk, then
    /// reload so it appears in the browser. Path components are sanitized.
    /// No-ops on an effectively-empty path.
    func createFolder(_ path: String) {
        let clean = NotesStore.sanitizeFolderPath(path)
        guard !clean.isEmpty else { return }
        let url = folderURL(for: clean)
        do {
            try fm.createDirectory(at: url, withIntermediateDirectories: true)
            reload()
        } catch {
            print("createFolder failed for \(clean): \(error)")
        }
    }

    /// Move a note into `folder` (use "" for root), keeping its title leaf.
    /// Resolves name collisions in the destination ("Foo" -> "Foo-2"), moves
    /// the file (creating the destination folder if needed), reloads, and
    /// returns the note's final id. No-op if already in the target folder.
    @discardableResult
    func moveNote(_ id: String, toFolder folder: String) -> String {
        let (_, leaf) = NotesStore.split(id: id)
        let cleanFolder = NotesStore.sanitizeFolderPath(folder)
        let newId = cleanFolder.isEmpty ? leaf : cleanFolder + "/" + leaf
        // Already there — nothing to do (rename() would also short-circuit,
        // but this avoids an unnecessary reload).
        guard newId != id else { return id }
        return rename(oldId: id, newId: newId)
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
}
