import Foundation
import Testing
@testable import FutoNotesNative

// End-to-end exercise of the Swift ↔ Rust (UniFFI) note-domain wiring through
// `NoteVault` (the off-main actor that owns the Rust `NoteStore` handle) against
// a REAL on-disk vault — not a mock — so a binding/encoding regression that
// `tests/conformance` (TS↔Rust rule parity) can't see still fails here. Covers
// the seed/CRUD/rename-relink/move-relink/deleteFolder move-up primitives the
// app's list + editor depend on, plus the CONC-2 search-index ordering
// regression (renamed A→B, changed B, removed B → no resurrected A).
//
// Isolation: each test gets its OWN vault rooted at a unique temp directory
// (system temp + UUID), created in `init()` and removed in `deinit`. Swift
// Testing instantiates the suite type once per test, so this is per-test
// isolation with no shared mutable state and full parallel-safety. A `deinit` is
// required for the teardown, so the suite is a `final class` rather than a
// struct (the one core-rules exception that warrants a class). Each method
// builds its OWN `NoteVault` over `self.root` — the actor is cheap and does no
// I/O at construction (`NoteVault.init` only builds the Rust handle).
//
// The suite is `@MainActor` so, under complete strict concurrency, the
// non-`Sendable` class instance never crosses an isolation boundary (every test
// body, `self.root`, and `deinit` stay pinned to the main actor) — and the
// off-main `NoteVault`/`SearchService` actors are `await`ed from the main actor
// exactly as the app's `NotesStore` does, so the test exercises the real call
// shape. (The actors do the FS work off-main regardless of the caller's actor.)

extension Tag {
    /// End-to-end FFI/integration coverage that touches a real on-disk vault.
    /// Declared here (TEST-6 is the canonical — and only — user of this tag in
    /// the bundle); a second `@Tag static var integration` elsewhere in the same
    /// test bundle would be a redeclaration error (cf. `.security` /
    /// `.imageAllowList` declared in the EditorImages suites).
    @Tag static var integration: Self
}

@MainActor
@Suite(.tags(.integration), .timeLimit(.minutes(1)))
final class NoteVaultTests {
    /// A unique, empty vault root for THIS test instance. Lives under the system
    /// temp dir so it never collides with the app's real Documents sandbox or
    /// with another (parallel) test's root.
    let root: URL

    init() throws {
        root = FileManager.default.temporaryDirectory
            .appendingPathComponent("futo-notes-tests", isDirectory: true)
            .appendingPathComponent(UUID().uuidString, isDirectory: true)
        // Create eagerly so `bootstrap`/CRUD have a real dir to scan even before
        // the vault would lazily create one. `withIntermediateDirectories: true`
        // makes the nested "futo-notes-tests/<uuid>" path in one call.
        try FileManager.default.createDirectory(
            at: root, withIntermediateDirectories: true)
    }

    deinit {
        // Best-effort wipe of this instance's temp tree. `try?` — a teardown
        // failure must not mask a test result, and the OS reclaims temp anyway.
        try? FileManager.default.removeItem(at: root)
    }

    /// Build a fresh `NoteVault` over this instance's isolated root.
    private func makeVault() -> NoteVault {
        NoteVault(notesRoot: root.path)
    }

    /// Absolute path of a note's `.md` file under this instance's root — used to
    /// mutate the vault from UNDERNEATH the FFI (prove `exists()` reads live
    /// disk, not a cache).
    private func notePath(_ id: String) -> URL {
        root.appendingPathComponent(id + ".md")
    }

    // MARK: - Bootstrap (seed + idempotence)

    @Test("bootstrap seeds the 3 welcome notes when empty, then is idempotent")
    func bootstrapSeedsThenIdempotent() async throws {
        let vault = makeVault()

        // First bootstrap on an empty vault seeds the three welcome notes.
        let first = await vault.bootstrap(notesRoot: root.path)
        let firstIds = Set(first.notes.map(\.id))
        #expect(first.notes.count == 3)
        #expect(firstIds == ["Welcome", "Markdown demo", "Specs/Folder support"])
        // The seeded "Specs/Folder support" note implies a "Specs" folder.
        #expect(first.folders.contains("Specs"))

        // Second bootstrap must NOT re-seed (vault is no longer empty): same set,
        // same count — seeding is bootstrap-on-empty only.
        let second = await vault.bootstrap(notesRoot: root.path)
        #expect(second.notes.count == 3)
        #expect(Set(second.notes.map(\.id)) == firstIds)
    }

    // MARK: - CRUD round-trip

    @Test("createNote → read → write → read round-trips through the FFI")
    func createReadWriteRoundTrip() async throws {
        let vault = makeVault()

        // `createNote` returns a non-optional id (it throws on failure), so a
        // throwing `try` is the precondition — a failure stops this test early
        // exactly like a failed `#require`.
        let id = try await vault.createNote(title: "My Note", folder: "")
        // "The filename IS the title" — no case/dash transform, so the id is the
        // verbatim title at root.
        #expect(id == "My Note")
        #expect(await vault.exists(id) == true)

        // A freshly created note has empty content until written.
        let empty = await vault.read(id)
        #expect(empty.isEmpty)

        // Write content and confirm the preview/tags the write returns reflect
        // the Rust rules (so the caller never re-derives them).
        let (preview, tags) = try await vault.write(id, content: "Hello body #alpha #beta")
        #expect(preview.contains("Hello body"))
        #expect(tags == ["alpha", "beta"])

        // Read back the exact bytes that were written.
        let readBack = await vault.read(id)
        #expect(readBack == "Hello body #alpha #beta")
    }

    @Test("delete removes the note and exists() flips to false")
    func deleteFlipsExists() async throws {
        let vault = makeVault()
        let id = try await vault.createNote(title: "Doomed", folder: "")
        #expect(await vault.exists(id) == true)

        try await vault.delete(id)
        #expect(await vault.exists(id) == false)
    }

    @Test("exists() reads live disk: deleting the file underneath flips it")
    func existsReadsLiveDisk() async throws {
        let vault = makeVault()
        let id = try await vault.createNote(title: "Live", folder: "")
        #expect(await vault.exists(id) == true)

        // Remove the .md file from UNDER the FFI (not through the vault) — if
        // `exists` were cached this would still report true; it must report the
        // live disk state.
        try FileManager.default.removeItem(at: notePath(id))
        #expect(await vault.exists(id) == false)
    }

    // MARK: - Rename relinks wikilinks

    @Test("rename rewrites a wikilink in another note ([[Old]] → [[New]])")
    func renameRelinksWikilink() async throws {
        let vault = makeVault()

        let oldId = try await vault.createNote(title: "Old", folder: "")
        let linkerId = try await vault.createNote(title: "Linker", folder: "")
        _ = try await vault.write(linkerId, content: "See [[Old]] for context.")

        let finalId = try await vault.rename(oldId: oldId, newId: "New")
        #expect(finalId == "New")
        #expect(await vault.exists("New") == true)
        #expect(await vault.exists("Old") == false)

        // The relink pass (run inside the actor after the move) must have
        // rewritten the wikilink in the OTHER note.
        let linkerBody = await vault.read(linkerId)
        #expect(linkerBody.contains("[[New]]"))
        #expect(linkerBody.contains("[[Old]]") == false)
    }

    // MARK: - Move relinks + changes id

    @Test("moveNote relinks wikilinks and changes the id (folder prefix)")
    func moveNoteRelinksAndChangesId() async throws {
        let vault = makeVault()

        let noteId = try await vault.createNote(title: "Movable", folder: "")
        let linkerId = try await vault.createNote(title: "Pointer", folder: "")
        _ = try await vault.write(linkerId, content: "Jump to [[Movable]].")

        _ = try await vault.createFolder("Archive")
        let finalId = try await vault.moveNote(noteId, folder: "Archive")
        // The id gains the folder prefix; the leaf (title) is preserved.
        #expect(finalId == "Archive/Movable")
        #expect(await vault.exists("Archive/Movable") == true)
        #expect(await vault.exists("Movable") == false)

        // The wikilink in the other note is rewritten to the moved id.
        let linkerBody = await vault.read(linkerId)
        #expect(linkerBody.contains("[[Archive/Movable]]"))
    }

    // MARK: - deleteFolder move-up semantics

    @Test("deleteFolder returns the moved count and notes survive under the parent")
    func deleteFolderMovesNotesUp() async throws {
        let vault = makeVault()

        // Two notes inside a folder.
        let a = try await vault.createNote(title: "A", folder: "Box")
        let b = try await vault.createNote(title: "B", folder: "Box")
        #expect(a == "Box/A")
        #expect(b == "Box/B")

        let moved = try await vault.deleteFolder("Box")
        #expect(moved == 2)

        // Both notes survive, now at root (parent = "" since Box was top-level).
        #expect(await vault.exists("A") == true)
        #expect(await vault.exists("B") == true)
        #expect(await vault.exists("Box/A") == false)
        #expect(await vault.exists("Box/B") == false)
    }

    // MARK: - CONC-2: ordered search-index mutations (no resurrected A)

    /// Regression for the out-of-order search-index hazard CONC-2 fixed: the
    /// four `SearchService.note*` wrappers `yield` onto ONE ordered op stream
    /// consumed by a single task, so `renamed(A→B)`, `changed(B)`, `removed(B)`
    /// apply in submission order. If they raced (the old per-call fire-and-forget
    /// `Task {}`s), a stale `A` could survive in the index. Here we drive the FFI
    /// AND the matching disk truth: A is created + indexed, then renamed to B,
    /// B is edited, then B is removed — both through the vault (so disk reflects
    /// the moves) and through `SearchService` (so the index ops are submitted in
    /// that order). The end state on disk is "neither A nor B exists", so a
    /// correctly-ordered index must converge to finding NEITHER — most
    /// importantly, `A` must never be resurrected.
    @Test("ordered index ops (rename A→B, change B, remove B) never resurrect A")
    func searchIndexOrderingNeverResurrectsA() async throws {
        let vault = makeVault()
        let search = SearchService(notesRoot: root.path)

        // Distinctive token so the query can't accidentally match a seeded note.
        let token = "zzqqxx\(UInt32.random(in: 1000...9999))"

        // Create A on disk and index it.
        let aId = try await vault.createNote(title: "A", folder: "")
        _ = try await vault.write(aId, content: "alpha body \(token)")
        search.noteChanged(aId)

        // Submit the ordered op sequence, mirroring it on disk via the vault so
        // the engine's reconcile has real files to agree with:
        //   1. rename A → B  (A's file is gone; B carries the token)
        let bId = try await vault.rename(oldId: aId, newId: "B")
        #expect(bId == "B")
        search.noteRenamed(from: aId, to: bId)
        //   2. change B      (edit B in place — token still present)
        _ = try await vault.write(bId, content: "beta body \(token) edited")
        search.noteChanged(bId)
        //   3. remove B      (B's file is gone too)
        try await vault.delete(bId)
        search.noteRemoved(bId)

        // Sanity: disk truth is neither note exists.
        #expect(await vault.exists("A") == false)
        #expect(await vault.exists("B") == false)

        // The index is updated by a background indexer (debounced), so poll for
        // convergence rather than asserting a single instant. The required
        // property: `A` is NEVER among the hits (it was renamed away — a resurrected
        // A is the exact CONC-2 bug). We also expect the run to converge to no
        // hits at all (both files deleted). Bounded by the suite's 1-minute limit.
        var lastHitIds: [String] = []
        for _ in 0..<60 {
            let hits = await search.query(token, limit: 50)
            lastHitIds = hits.map(\.noteId)
            // The load-bearing assertion: A must never reappear.
            #expect(lastHitIds.contains("A") == false, "search resurrected renamed-away note A")
            if lastHitIds.isEmpty { break }
            try? await Task.sleep(for: .milliseconds(50))
        }
        // Converged: neither the renamed-away A nor the deleted B is findable.
        #expect(lastHitIds.contains("A") == false)
        #expect(lastHitIds.contains("B") == false)
    }
}
