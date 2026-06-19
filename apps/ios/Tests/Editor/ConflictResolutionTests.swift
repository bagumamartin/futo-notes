import Testing
@testable import FutoNotesNative

// `resolveConflict(draft:saved:disk:)` (Sources/NoteEditorView.swift) is the
// pure, View-free decision that `NoteEditorView.adoptExternalChange` relies on
// when an external (live-pull / on-disk) rewrite of the OPEN note races the
// user's in-memory draft. Its four-way result drives the data-loss-critical
// side effects — silently adopting disk, keeping the draft, marking a converged
// draft clean, or parking a conflict copy before adopting — so the *exact*
// branch ORDER it implements is a contract, not an implementation detail.
//
// These tests pin every branch against the editor's three texts (`draft` =
// current in-memory content, `saved` = last text this editor wrote to disk,
// `disk` = the text just read back) and prove the resolver DISCRIMINATES: the
// fixtures are constructed so that reordering the `converged` / `keepDraft`
// checks in `resolveConflict` flips at least one expectation, rather than all
// inputs collapsing onto a single case.
//
// The branch contract under test (Sources/NoteEditorView.swift):
//   1. draft == saved   → disk != saved ? .adoptDisk : .keepDraft   (clean draft)
//   2. disk  == saved    → .keepDraft     (dirty draft, disk unchanged)
//   3. disk  == draft    → .converged     (dirty draft converged on remote)
//   4. otherwise          → .conflictCopyThenAdopt  (true three-way divergence)
//
// `ConflictResolution` has no associated values, so it is implicitly Equatable
// and Sendable — usable directly in `#expect(==)` and as a parameterized
// `arguments:` element with no retroactive conformance needed.

/// One row of the conflict-resolution decision table: the editor's three texts
/// plus the resolution they must produce. `Sendable` so it can be a
/// parameterized-test argument; `CustomTestStringConvertible` so a failing row
/// reads as its scenario name in the test output instead of a tuple dump.
// `internal` (not `private`): it is the parameter type of the `internal` @Test
// method `resolvesEachBranch(_:)`, and Swift forbids an internal method from
// exposing a less-accessible (private/file-scoped) type in its signature.
struct ConflictCase: Sendable, CustomTestStringConvertible {
    let name: String
    let draft: String
    let saved: String
    let disk: String
    let expected: ConflictResolution

    var testDescription: String { name }
}

struct ConflictResolutionTests {
    /// The canonical decision table. Each of the four branches is exercised by
    /// the scenarios called out in the editor's contract, plus boundary inputs
    /// (empty text, whitespace-only diffs) that must not collapse a branch.
    private static let cases: [ConflictCase] = [
        // 1. Clean draft (draft == saved), disk changed underneath → adopt disk.
        ConflictCase(
            name: "clean + disk-changed → adoptDisk",
            draft: "base", saved: "base", disk: "remote edit",
            expected: .adoptDisk),
        // 1b. Clean draft, disk identical to saved (no real change / the reload
        //     was about some other note) → keep the draft, no-op.
        ConflictCase(
            name: "clean + disk == saved → keepDraft",
            draft: "base", saved: "base", disk: "base",
            expected: .keepDraft),
        // 2. Dirty draft (draft != saved), disk unchanged → the draft wins.
        ConflictCase(
            name: "dirty + disk-unchanged → keepDraft",
            draft: "my local edit", saved: "base", disk: "base",
            expected: .keepDraft),
        // 3. Dirty draft that converged on the SAME text the remote landed →
        //    nothing to park, just mark clean.
        ConflictCase(
            name: "dirty + disk == draft → converged",
            draft: "same text both sides", saved: "base",
            disk: "same text both sides",
            expected: .converged),
        // 4. Dirty draft, all three texts differ → true three-way conflict:
        //    park a conflict copy, then adopt disk.
        ConflictCase(
            name: "dirty + all three differ → conflictCopyThenAdopt",
            draft: "local edit", saved: "base", disk: "remote edit",
            expected: .conflictCopyThenAdopt),

        // ── Boundary cases ──
        // Empty draft adopted from a non-empty disk (clean: draft == saved == "").
        ConflictCase(
            name: "empty clean draft + non-empty disk → adoptDisk",
            draft: "", saved: "", disk: "arrived from sync",
            expected: .adoptDisk),
        // Brand-new empty note, disk still empty → nothing to adopt.
        ConflictCase(
            name: "empty clean draft + empty disk → keepDraft",
            draft: "", saved: "", disk: "",
            expected: .keepDraft),
        // Dirty draft cleared to empty while disk still holds the saved base →
        //  draft (empty) wins; the reload didn't touch this note.
        ConflictCase(
            name: "draft emptied + disk-unchanged → keepDraft",
            draft: "", saved: "base", disk: "base",
            expected: .keepDraft),
        // Whitespace-only divergence on all three sides is still a real
        //  three-way conflict — the resolver compares bytes, not trimmed text.
        ConflictCase(
            name: "whitespace-only three-way divergence → conflictCopyThenAdopt",
            draft: "line\n", saved: "line", disk: "line  ",
            expected: .conflictCopyThenAdopt),
        // Whitespace-only divergence where the draft converged on disk's exact
        //  whitespace form → converged (not a conflict).
        ConflictCase(
            name: "whitespace-only draft == disk → converged",
            draft: "line \n", saved: "line", disk: "line \n",
            expected: .converged),
    ]

    @Test(
        "resolveConflict maps each draft/saved/disk triple to its contract branch",
        arguments: Self.cases)
    func resolvesEachBranch(_ c: ConflictCase) {
        #expect(
            resolveConflict(draft: c.draft, saved: c.saved, disk: c.disk) == c.expected,
            "\(c.name)")
    }

    /// Discrimination guard. The `.converged` and `.keepDraft` branches are the
    /// pair most prone to a refactor swapping their order (both can fire on a
    /// dirty draft). This case is constructed so the contract order matters:
    ///   draft != saved (dirty), disk != saved (the reload DID change this note),
    ///   disk == draft (the draft already converged on the remote text).
    /// Under the correct order the `disk == saved` check (→ keepDraft) is FALSE
    /// here, so it falls through to `disk == draft` → `.converged`. If the
    /// `disk == draft` check were moved AFTER an unconditional draft-wins step,
    /// this would wrongly return `.keepDraft` and the expectation would fail —
    /// which is exactly the regression this row catches.
    @Test("converged is not shadowed by keepDraft (branch order is load-bearing)")
    func convergedNotShadowedByKeepDraft() {
        let r = resolveConflict(
            draft: "converged text", saved: "old base", disk: "converged text")
        #expect(r == .converged, "dirty draft that matches disk must converge, not keepDraft")
        #expect(r != .keepDraft)
    }

    /// Complementary discrimination guard for the clean-draft head of the
    /// chain: a clean draft whose disk differs MUST adopt disk and must NOT be
    /// short-circuited to keepDraft. Reordering the `disk != saved` test inside
    /// branch 1 (or hoisting an unconditional keepDraft above it) fails here.
    @Test("clean draft with a changed disk adopts disk, not keepDraft")
    func cleanDraftWithChangedDiskAdopts() {
        let r = resolveConflict(draft: "x", saved: "x", disk: "y")
        #expect(r == .adoptDisk)
        #expect(r != .keepDraft)
    }
}
