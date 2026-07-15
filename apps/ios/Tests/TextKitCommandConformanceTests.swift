import Testing
import UIKit

@testable import FutoNotesNative

// ═══════════════════════════════════════════════════════════════════════════
//  Layer-2 COMMAND conformance (docs/plan/ios-textkit2-editor-poc.md §3 D1
//  "commands invert the flow" / D2 / D6, milestone P4).
//
//  Every case drives the REAL native command path — the shared toolbar sink
//  (`TextKitEditorCore.perform`, the exact closure the accessory bar calls),
//  the return-key delegate intercept, or the checkbox tap handler — and
//  asserts, against an independent engine oracle:
//    (a) the storage text equals the engine mirror (hash — plan D1),
//    (b) the semantic dump equals the engine's lineDecor in the post state,
//    (c) the platform selection equals the plan's post-edit selection.
//  Expected TEXT always comes from applying the ORACLE's own EditPlan, so
//  the editing semantics are never hardcoded here — they stay engine-owned.
//
//  Undo/redo (plan D2): command plans register an inverse with the text
//  view's UndoManager; undo/redo replay through the same storage path, so
//  the mirror stays hash-equal by construction — asserted explicitly.
// ═══════════════════════════════════════════════════════════════════════════

// ── Oracle-side plan application ──

/// Apply an engine `EditPlan`'s replacements to `doc` — pre-edit ascending,
/// so back-to-front application keeps earlier offsets valid (the same order
/// the production `applyEdits` uses).
private func applied(_ plan: EditPlan, to doc: String) -> String {
    let text = NSMutableString(string: doc)
    for r in plan.replacements.reversed() {
        text.replaceCharacters(
            in: NSRange(location: Int(r.start), length: Int(r.end - r.start)),
            with: r.text)
    }
    return text as String
}

/// Look up one manifest item by id (the toolbar taps hand exactly these).
private func toolbarItem(_ id: String) -> ToolbarItemSpec? {
    ToolbarSpec.groups.flatMap { $0 }.first { $0.id == id }
}

/// Independent engine oracle focused at `selection`.
@MainActor
private func focusedOracle(_ doc: String, _ selection: NSRange) -> EditorEngine {
    let oracle = EditorEngine(markdown: doc)
    _ = oracle.setSelection(
        anchor: UInt64(selection.location),
        head: UInt64(selection.location + selection.length))
    return oracle
}

/// The shared (a)/(b)/(c) post-command assertion block. `checkSelection` is
/// off for keyboard-down (blurred) commands, where the caret has no meaning
/// (and the engine mirror's caret legitimately sits at the echo position).
@MainActor
private func expectCommandOutcome(
    _ core: TextKitEditorCore, expectedText: String, expectedSelection: Utf16Range,
    engineFocused: Bool = true, checkSelection: Bool = true, context: String
) throws {
    core.forceLayout()
    let engine = try #require(core.engine)
    #expect(core.storage.string == expectedText, "\(context): storage text")
    // (a) storage == engine mirror.
    #expect(
        engine.textHash() == hashText(text: core.storage.string),
        "\(context): mirror hash")
    // (c) platform selection == plan selection.
    if checkSelection {
        let expectedRange = NSRange(
            location: Int(expectedSelection.start),
            length: Int(expectedSelection.end - expectedSelection.start))
        #expect(core.textView.selectedRange == expectedRange, "\(context): selection")
    }
    // (b) semantic dump == engine lineDecor oracle in the post state.
    let oracle = EditorEngine(markdown: expectedText)
    if engineFocused {
        _ = oracle.setSelection(anchor: expectedSelection.start, head: expectedSelection.end)
    }
    expectDumpMatchesOracle(
        dump: core.semanticDump(), oracle: oracle, markdown: expectedText,
        context: context)
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 1 — the 10 manifest `.exec` ids through the shared toolbar sink
// ═══════════════════════════════════════════════════════════════════════════

struct ExecCase: CustomTestStringConvertible {
    let id: String
    let doc: String
    let selection: NSRange
    var testDescription: String { id }
}

/// One case per manifest exec id, on a doc/selection where the engine plan
/// is non-vacuous (asserted in the test).
private let execCases: [ExecCase] = [
    ExecCase(id: "bold", doc: "hello world", selection: NSRange(location: 6, length: 5)),
    ExecCase(id: "italic", doc: "hello world", selection: NSRange(location: 6, length: 5)),
    ExecCase(
        id: "strikethrough", doc: "hello world", selection: NSRange(location: 6, length: 5)),
    ExecCase(
        id: "heading", doc: "hello world\nsecond", selection: NSRange(location: 3, length: 0)),
    ExecCase(
        id: "quote", doc: "hello world\nsecond", selection: NSRange(location: 3, length: 0)),
    ExecCase(id: "bullet-list", doc: "alpha\nbeta", selection: NSRange(location: 2, length: 0)),
    ExecCase(id: "ordered-list", doc: "alpha\nbeta", selection: NSRange(location: 2, length: 0)),
    ExecCase(id: "task-list", doc: "alpha\nbeta", selection: NSRange(location: 2, length: 0)),
    ExecCase(id: "indent", doc: "- one\n- two", selection: NSRange(location: 8, length: 0)),
    ExecCase(id: "outdent", doc: "- one\n  - two", selection: NSRange(location: 10, length: 0)),
]

@MainActor
struct TextKitToolbarCommandConformance {
    /// Manifest↔engine drift guard: every `.exec` id in the generated spec
    /// must map to an engine command (a new toolbar.ts id without one would
    /// otherwise become a silently dead native button).
    @Test func everyManifestExecIdMapsToAnEngineCommand() {
        let execItems = ToolbarSpec.groups.flatMap { $0 }.filter { $0.action == .exec }
        #expect(execItems.count == execCases.count, "exec id count drifted — extend execCases")
        for item in execItems {
            #expect(
                TextKitEditorCore.editorCommand(forExecId: item.id) != nil,
                "unmapped exec id \(item.id)")
        }
    }

    @Test("toolbar exec applies the engine plan through the storage", arguments: execCases)
    func execCommandAppliesEnginePlan(_ execCase: ExecCase) throws {
        let item = try #require(toolbarItem(execCase.id), "\(execCase.id) not in ToolbarSpec")
        let core = makeCore(content: execCase.doc)
        setSelectionThroughRealPath(core, execCase.selection)

        // Oracle-computed expectation (the engine owns the semantics).
        let oracle = focusedOracle(execCase.doc, execCase.selection)
        let cmd = try #require(TextKitEditorCore.editorCommand(forExecId: execCase.id))
        let plan = oracle.command(cmd: cmd)
        #expect(!plan.replacements.isEmpty, "\(execCase.id): vacuous case — plan is empty")
        let expectedText = applied(plan, to: execCase.doc)

        core.perform(item)  // the REAL sink → command → storage path

        try expectCommandOutcome(
            core, expectedText: expectedText, expectedSelection: plan.selection,
            context: execCase.id)
    }

    @Test func pickerFilenameInsertionUsesTheNativeStorageAndMirrorLoop() throws {
        let core = makeCore(content: "hello")
        setSelectionThroughRealPath(core, NSRange(location: 5, length: 0))

        core.insertImage(filename: "image-20260714.png")

        try expectCommandOutcome(
            core,
            expectedText: "hello![](image-20260714.png)\n",
            expectedSelection: Utf16Range(start: 29, end: 29),
            context: "image insertion")
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 2 — return key (list continuation) through the delegate intercept
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
struct TextKitReturnKeyConformance {
    @Test func backspaceAtListContentStartRemovesTheMarker() throws {
        let doc = "- item"
        let core = makeCore(content: doc)
        let caret = NSRange(location: 2, length: 0)
        setSelectionThroughRealPath(core, caret)

        let intercepted = core.textView(
            core.textView, shouldChangeTextIn: NSRange(location: 1, length: 1),
            replacementText: "")

        #expect(intercepted == false, "list-aware Backspace was not intercepted")
        try expectCommandOutcome(
            core,
            expectedText: "item",
            expectedSelection: Utf16Range(start: 0, end: 0),
            context: "list marker Backspace")
    }

    @Test func ordinaryEditRenumbersTheRemainingOrderedBlock() {
        let core = makeCore(content: "1. a\n2. remove\n3. b")
        setSelectionThroughRealPath(core, NSRange(location: 5, length: 0))

        core.storage.replaceCharacters(in: NSRange(location: 5, length: 10), with: "")
        core.flushPendingOrderedRenumberForTesting()

        #expect(core.storage.string == "1. a\n2. b")
        #expect(core.engine?.text() == core.storage.string)
    }

    /// "- item⏎" continues the list; a second ⏎ on the now-empty item exits
    /// it. Expected text/selection derive from the oracle's own plans.
    @Test func returnContinuesThenExitsAList() throws {
        let doc = "- item"
        let core = makeCore(content: doc)
        let end = NSRange(location: (doc as NSString).length, length: 0)
        setSelectionThroughRealPath(core, end)

        // ⏎ 1: continuation.
        var oracle = focusedOracle(doc, end)
        var plan = oracle.command(cmd: .insertNewline)
        let continued = applied(plan, to: doc)
        // Sanity that the ORACLE really continued the list (guards a vacuous
        // oracle; the marker glyph itself stays engine-owned).
        #expect(continued.components(separatedBy: "\n").count == 2)
        #expect(continued.count > doc.count + 1, "continuation added more than a bare newline")
        let intercepted = core.textView(
            core.textView, shouldChangeTextIn: end, replacementText: "\n")
        #expect(intercepted == false, "return key was not intercepted")
        try expectCommandOutcome(
            core, expectedText: continued, expectedSelection: plan.selection,
            context: "list continuation")

        // ⏎ 2: the new item is empty — the engine plan exits the list.
        let selection = core.textView.selectedRange
        oracle = focusedOracle(continued, selection)
        plan = oracle.command(cmd: .insertNewline)
        let exited = applied(plan, to: continued)
        #expect(exited != continued + "\n", "empty item ⏎ should not just add a newline")
        let intercepted2 = core.textView(
            core.textView, shouldChangeTextIn: selection, replacementText: "\n")
        #expect(intercepted2 == false)
        try expectCommandOutcome(
            core, expectedText: exited, expectedSelection: plan.selection,
            context: "list exit")
    }

    /// Off a list, the engine plan is its own plain-"\n" fallback.
    @Test func returnFallsBackToPlainNewline() throws {
        let doc = "hello"
        let core = makeCore(content: doc)
        let caret = NSRange(location: 3, length: 0)
        setSelectionThroughRealPath(core, caret)
        let plan = focusedOracle(doc, caret).command(cmd: .insertNewline)
        let expected = applied(plan, to: doc)
        let intercepted = core.textView(
            core.textView, shouldChangeTextIn: caret, replacementText: "\n")
        #expect(intercepted == false)
        try expectCommandOutcome(
            core, expectedText: expected, expectedSelection: plan.selection,
            context: "plain newline")
    }

    /// IME guard: while marked text is active the intercept must stand down
    /// (IMEs commit newlines through the composition — plan §8).
    @Test func returnPassesThroughDuringComposition() throws {
        let core = makeCore(content: "hello")
        setSelectionThroughRealPath(core, NSRange(location: 5, length: 0))
        core.textView.setMarkedText("か", selectedRange: NSRange(location: 1, length: 0))
        try #require(core.textView.markedTextRange != nil)
        let passedThrough = core.textView(
            core.textView, shouldChangeTextIn: core.textView.selectedRange,
            replacementText: "\n")
        #expect(passedThrough == true, "intercept must not fire during IME composition")
        core.textView.unmarkText()
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 3 — undo/redo through the platform UndoManager (plan D2)
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
struct TextKitCommandUndoRedo {
    @Test func toolbarBoldUndoesAndRedoesThroughTheMirror() throws {
        let doc = "hello world"
        let core = makeCore(content: doc)
        let selection = NSRange(location: 6, length: 5)
        setSelectionThroughRealPath(core, selection)
        let undoManager = try #require(core.textView.undoManager, "text view has no UndoManager")
        undoManager.removeAllActions()

        let plan = focusedOracle(doc, selection).command(cmd: .bold)
        let bolded = applied(plan, to: doc)
        core.perform(try #require(toolbarItem("bold")))
        try expectCommandOutcome(
            core, expectedText: bolded, expectedSelection: plan.selection, context: "bold")
        #expect(undoManager.canUndo, "command did not register undo")

        // Undo: the inverse plan replays through the storage delegate →
        // mirror, restoring the original text AND the pre-command selection.
        undoManager.undo()
        core.flushPendingDamage()
        try expectCommandOutcome(
            core, expectedText: doc,
            expectedSelection: Utf16Range(
                start: UInt64(selection.location),
                end: UInt64(selection.location + selection.length)),
            context: "undo")

        // Redo: back to the bolded state, mirror still hash-equal.
        #expect(undoManager.canRedo, "undo did not register redo")
        undoManager.redo()
        core.flushPendingDamage()
        try expectCommandOutcome(
            core, expectedText: bolded, expectedSelection: plan.selection, context: "redo")
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 4 — checkbox tap path (the gesture handler's exact call)
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
struct TextKitCheckboxTap {
    /// Keyboard-UP tap (caret parked elsewhere in the note): the full
    /// (a)/(b)/(c) contract holds — the plan keeps the selection in place.
    @Test func checkboxTapWhileEditingKeepsSelection() throws {
        let doc = "- [ ] task\nplain"
        let core = makeCore(content: doc)
        let caret = NSRange(location: 8, length: 0)  // inside "task"
        setSelectionThroughRealPath(core, caret)

        let oracle = focusedOracle(doc, caret)
        let plan = oracle.command(cmd: .toggleCheckbox(line: 0))
        let checked = applied(plan, to: doc)
        #expect(checked != doc, "toggle plan was vacuous")

        core.toggleCheckbox(line: 0)  // exactly what the overlay tap calls
        try expectCommandOutcome(
            core, expectedText: checked, expectedSelection: plan.selection,
            context: "checkbox while editing")
    }

    /// Keyboard-DOWN tap (no focus): the text flips and the mirror stays
    /// hash-equal, the engine stays BLURRED (no permanent reveal), and a
    /// second tap round-trips. The caret is meaningless without focus, so
    /// the selection clause is not asserted here.
    @Test func checkboxTapFlipsBothWaysWhileBlurred() throws {
        let doc = "- [ ] task\nplain"
        let core = makeCore(content: doc)
        let oracle = EditorEngine(markdown: doc)
        let plan = oracle.command(cmd: .toggleCheckbox(line: 0))
        let checked = applied(plan, to: doc)
        #expect(checked != doc, "toggle plan was vacuous")

        core.toggleCheckbox(line: 0)
        try expectCommandOutcome(
            core, expectedText: checked, expectedSelection: plan.selection,
            engineFocused: false, checkSelection: false, context: "checkbox on")

        let oracle2 = EditorEngine(markdown: checked)
        let plan2 = oracle2.command(cmd: .toggleCheckbox(line: 0))
        core.toggleCheckbox(line: 0)
        try expectCommandOutcome(
            core, expectedText: applied(plan2, to: checked),
            expectedSelection: plan2.selection, engineFocused: false,
            checkSelection: false, context: "checkbox off")
        #expect(core.storage.string == doc, "double toggle must round-trip")
    }

    /// The tap-routing geometry: a point on the checkbox glyph resolves to
    /// the toggle action (executing it flips the text); a point in the
    /// line's plain text resolves to nothing (falls through to the caret).
    @Test func tapHitTestResolvesTheCheckboxOverlay() throws {
        let doc = "- [ ] task"
        let core = makeCore(content: doc)
        let checkboxFrame = try #require(
            core.checkboxFrameForTesting(line: 0), "checkbox overlay not rendered")
        let onCheckbox = CGPoint(x: checkboxFrame.midX, y: checkboxFrame.midY)
        let action = try #require(core.tapAction(at: onCheckbox), "checkbox not hit")
        action()
        core.flushPendingDamage()
        #expect(core.storage.string.contains("[x]"), "hit-tested tap did not toggle")
        // Far right of the line: no overlay, no wikilink → no action.
        #expect(core.tapAction(at: CGPoint(x: 300, y: 22)) == nil)
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 5 — wikilinks (setNoteIds → target stamps → tap resolution) and
//  the cursorContext → toolbar-state feed
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
struct TextKitWikilinkAndToolbarState {
    @Test func externalSyncAdoptPreservesSelectionAndScroll() throws {
        let core = makeCore(content: (0..<40).map { "line \($0)" }.joined(separator: "\n"))
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 160)
        setSelectionThroughRealPath(core, NSRange(location: 12, length: 3))
        core.textView.contentOffset = CGPoint(x: 0, y: 90)

        let updated = "prefix\n" + core.storage.string
        core.applyExternalContent(updated)

        #expect(core.textView.selectedRange == NSRange(location: 12, length: 3))
        #expect(core.textView.contentOffset.y == 90)
        #expect(core.engine?.text() == updated)
    }

    @Test func tableCellEditsAndReturnRowsUseSharedPlans() throws {
        let core = makeCore(content: "| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()
        #expect(core.tableCellIdentifiersForTesting.count == 6)
        #expect(core.tableCellIdentifiersForTesting.contains("futo-table-cell-0--1-0"))
        #expect(core.tableCellIdentifiersForTesting.contains("futo-table-cell-0-1-1"))

        #expect(
            core.commitTableCellForTesting(
                headerLine: 0, row: 0, col: 1, text: "rocket | 🚀"))
        #expect(core.storage.string.contains("| 1 | rocket \\| 🚀 |"))

        #expect(core.insertTableRowForTesting(headerLine: 0, index: 1))
        #expect(
            core.storage.string
                == "| A | B |\n| --- | --- |\n| 1 | rocket \\| 🚀 |\n|  |  |\n| 3 | 4 |"
        )
        #expect(core.engine?.text() == core.storage.string)
    }

    @Test func clipboardImagePasteSavesThenUsesSharedInsertionPlan() async throws {
        let core = makeCore(content: "before")
        setSelectionThroughRealPath(core, NSRange(location: 6, length: 0))
        core.imageSaver = { data, ext in
            #expect(data == Data([1, 2, 3]))
            #expect(ext == "png")
            return "image-paste.png"
        }

        await core.handleImagePasteForTesting(
            data: Data([1, 2, 3]), preferredExtension: "png")
        #expect(core.storage.string == "before![](image-paste.png)\n")
        #expect(core.engine?.text() == core.storage.string)
    }

    @Test func typingOpenWikilinkShowsNativeRowsAndCommitsFullPath() throws {
        let core = makeCore(content: "see [[road")
        core.setNoteIds(["Projects/Roadmap", "Inbox"])
        setSelectionThroughRealPath(core, NSRange(location: 10, length: 0))

        #expect(core.completionLabelsForTesting == ["Roadmap"])
        #expect(core.commitWikilinkCompletionForTesting(at: 0))
        #expect(core.storage.string == "see [[Projects/Roadmap]]")
        #expect(core.engine?.text() == core.storage.string)
    }

    @Test func externalLinksCarryTheirURLAndActivateTheShellCallback() throws {
        let core = makeCore(content: "visit [FUTO](https://futo.org) or https://example.com")
        core.forceLayout()

        let futo = (core.storage.string as NSString).range(of: "FUTO").location
        let bare = (core.storage.string as NSString).range(of: "https://example.com").location
        #expect(core.storage.attribute(.futoURLTarget, at: futo, effectiveRange: nil) as? String == "https://futo.org")
        #expect(core.storage.attribute(.futoURLTarget, at: bare, effectiveRange: nil) as? String == "https://example.com")

        var opened: [String] = []
        core.onOpenURL = { opened.append($0) }
        core.openExternalURL("https://futo.org")
        #expect(opened == ["https://futo.org"])
    }

    @Test func noteIdsResolveStampsAndTapCallback() throws {
        let core = makeCore(content: "see [[Roadmap]] and [[Missing]]")
        core.setNoteIds(["Projects/Roadmap", "Other/Note"])
        core.forceLayout()

        // The RESOLVED link's text carries the target stamp; the broken one
        // must not (it must never navigate).
        let storage = core.storage
        let resolved =
            storage.attribute(.futoWikilinkTarget, at: 6, effectiveRange: nil) as? String
        #expect(resolved == "Roadmap")
        let underline = storage.attribute(.underlineStyle, at: 6, effectiveRange: nil) as? Int
        #expect(
            underline == (NSUnderlineStyle.single.union(.patternDash)).rawValue,
            "wikilinks use CM6's dashed underline")
        #expect(storage.attribute(.futoWikilinkTarget, at: 22, effectiveRange: nil) == nil)

        // Tap activation resolves through the engine (canonical model rule)
        // and hands the shell the RESOLVED id.
        var opened: [String] = []
        core.onOpenNote = { opened.append($0) }
        core.openWikilink(target: "Roadmap")
        #expect(opened == ["Projects/Roadmap"])
        core.openWikilink(target: "Missing")
        #expect(opened == ["Projects/Roadmap"], "broken target must not navigate")
    }

    @Test func cursorContextDrivesListLineToolbarState() {
        let core = makeCore(content: "- item\nplain")
        setSelectionThroughRealPath(core, NSRange(location: 2, length: 0))
        #expect(core.toolbarState.onListLine, "caret on a list line")
        setSelectionThroughRealPath(core, NSRange(location: 9, length: 0))
        #expect(!core.toolbarState.onListLine, "caret on a plain line")
    }
}
