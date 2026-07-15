import Testing
import UIKit

@testable import FutoNotesNative

// ═══════════════════════════════════════════════════════════════════════════
//  Layer-2 EDITING conformance (docs/plan/ios-textkit2-editor-poc.md §6,
//  milestone P3). Three suites on top of the P2 render-only harness:
//
//  1. Positioned-cursor cases — the fixture cursor is set through the REAL
//     selection path (textView.selectedRange → delegate → engine.setSelection
//     → reveal damage → restyle), then the adapter dump is diffed against an
//     independent engine oracle in the same focused state.
//  2. Movement cases — start cursor via the real selection path, then each
//     move replays through `engine.applyMove` (the engine's MonoLayout
//     40-column wrap governs visual rows — fixture motion semantics cannot
//     be reproduced with UITextView caret APIs) with the resulting caret
//     mirrored back into the text view. Checkpoints assert the engine
//     cursor's (line, ch) and visible text; `vertical` needs the visual-row
//     index (not exposed over FFI) and is asserted by layer 1.
//  3. Editing round-trip property test — seeded random edit scripts typed
//     through the real path (UITextView.insertText / deleteBackward and
//     direct NSTextStorage.replaceCharacters), asserting the mirror hash
//     after every op and the full semantic dump against an oracle at the
//     end. The editing-loop analogue of the Rust mirror fuzz (editor.rs).
// ═══════════════════════════════════════════════════════════════════════════

// ── Case sets ──

private let allCases = loadSpecCorpus().cases

private let positionedCursorCases: [SpecCase] = allCases.filter {
    renderScopeCategories.contains($0.category) && $0.positionedCursor != nil
}

private let movementCases: [SpecCase] = allCases.filter {
    renderScopeCategories.contains($0.category) && $0.isMovementCase
}

// ── Fixture coordinate conversion ──
// Fixture (line, ch) is in CHARS (Unicode scalars — the engine's
// `line_ch_to_byte` convention); the platform boundary is UTF-16 code units.
// `ch: 999` clamps to the line's content end.

func fixtureUtf16Offset(markdown: String, line: Int, ch: Int) -> Int {
    let lines = markdown.components(separatedBy: "\n")
    let lineIndex = min(max(line, 0), lines.count - 1)
    var offset = 0
    for i in 0..<lineIndex {
        offset += lines[i].utf16.count + 1  // + the "\n"
    }
    let scalars = Array(lines[lineIndex].unicodeScalars)
    for scalar in scalars.prefix(min(ch, scalars.count)) {
        offset += scalar.value > 0xFFFF ? 2 : 1
    }
    return offset
}

func fixtureLineCh(markdown: String, utf16Offset: Int) -> (line: Int, ch: Int) {
    var remaining = max(0, utf16Offset)
    let lines = markdown.components(separatedBy: "\n")
    for (index, lineText) in lines.enumerated() {
        let length = lineText.utf16.count
        if remaining <= length {
            var units = 0
            var ch = 0
            for scalar in lineText.unicodeScalars {
                if units >= remaining { break }
                units += scalar.value > 0xFFFF ? 2 : 1
                ch += 1
            }
            return (index, ch)
        }
        remaining -= length + 1
    }
    return (lines.count - 1, lines.last.map { $0.unicodeScalars.count } ?? 0)
}

private func moveCommand(named name: String) -> MoveCommand? {
    switch name {
    case "ArrowUp": return .up
    case "ArrowDown": return .down
    case "ArrowLeft": return .left
    case "ArrowRight": return .right
    case "Home": return .home
    case "End": return .end
    default: return nil
    }
}

// ── Shared assertion: adapter dump vs engine oracle ──

/// Diff one full semantic dump against an oracle engine's `lineDecor` for
/// every line — the same comparison the render-only suite makes, extracted
/// so the cursor/movement/property suites reuse it. Any diff = adapter bug.
@MainActor
func expectDumpMatchesOracle(
    dump: [LineSemantics], oracle: EditorEngine, markdown: String, context: String
) {
    let lineCount = Int(oracle.lineCount())
    let sourceLines = markdown.components(separatedBy: "\n")
    #expect(dump.count == lineCount, "\(context): dump has \(dump.count)/\(lineCount) lines")
    guard dump.count == lineCount, sourceLines.count == lineCount else { return }
    for line in 0..<lineCount {
        let render = oracle.lineDecor(line: UInt32(line))
        // Table-region lines use the interactive overlay's dedicated semantic
        // and round-trip tests instead of ordinary inline dump composition.
        let isTableLine =
            render.blockRole == .tableFirst || render.blockRole == .tableCont
            || render.widgets.contains { widgetKindName($0.kind) == "Table" }
        if isTableLine { continue }
        let expected = expectedSemantics(render: render, sourceLine: sourceLines[line])
        #expect(dump[line] == expected, "\(context) line \(line): \(sourceLines[line])")
    }
}

/// Build a core with the REAL adapter machinery, off-screen. Shared with
/// the P4 command suite (TextKitCommandConformanceTests).
@MainActor
func makeCore(content: String) -> TextKitEditorCore {
    let core = TextKitEditorCore()
    core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
    core.setContent(content)
    core.forceLayout()
    return core
}

/// Set the caret through the real selection path. Programmatic
/// `selectedRange` sets do not reliably dispatch the UIKit delegate for an
/// off-window view, so the production delegate handler is invoked explicitly
/// — it is documented idempotent (re-setting the same selection restyles the
/// same lines to the same values), so a double dispatch is harmless.
@MainActor
func setSelectionThroughRealPath(_ core: TextKitEditorCore, _ range: NSRange) {
    core.textView.selectedRange = range
    core.handleSelectionChanged()
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 1 — positioned-cursor cases (reveal active at the caret)
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
struct TextKitPositionedCursorConformance {
    /// Guard against a silently-empty filter. 20 at the time of writing.
    @Test func corpusIsPopulated() {
        #expect(positionedCursorCases.count >= 15)
    }

    @Test("adapter applies engine decor at the fixture cursor", arguments: positionedCursorCases)
    func adapterMatchesEngineAtCursor(_ specCase: SpecCase) throws {
        let position = try #require(specCase.positionedCursor)
        let core = makeCore(content: specCase.markdown)
        let offset = fixtureUtf16Offset(
            markdown: specCase.markdown, line: position.line, ch: position.ch)
        setSelectionThroughRealPath(core, NSRange(location: offset, length: 0))

        // Independent oracle in the same focused state.
        let oracle = EditorEngine(markdown: specCase.markdown)
        _ = oracle.setSelection(anchor: UInt64(offset), head: UInt64(offset))

        core.forceLayout()
        expectDumpMatchesOracle(
            dump: core.semanticDump(), oracle: oracle, markdown: specCase.markdown,
            context: "\(specCase.category)/\(specCase.name) cursor(\(position.line),\(position.ch))"
        )
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 2 — movement cases (engine motion replayed through the adapter)
// ═══════════════════════════════════════════════════════════════════════════

@MainActor
struct TextKitMovementConformance {
    /// Guard against a silently-empty filter. 9 at the time of writing.
    @Test func corpusIsPopulated() {
        #expect(movementCases.count >= 5)
    }

    @Test("movement replays fixture motion through the adapter", arguments: movementCases)
    func movementMatchesFixture(_ specCase: SpecCase) throws {
        let start = try #require(specCase.startCursor)
        let core = makeCore(content: specCase.markdown)
        let startOffset = fixtureUtf16Offset(
            markdown: specCase.markdown, line: start.line, ch: start.ch)
        setSelectionThroughRealPath(core, NSRange(location: startOffset, length: 0))
        // NOTE: `require_wrapped_start_line` needs the engine's row count
        // (not exposed over FFI); layer 1 validates the fixture precondition.

        let oracle = EditorEngine(markdown: specCase.markdown)
        _ = oracle.setSelection(anchor: UInt64(startOffset), head: UInt64(startOffset))

        let moveNames = specCase.moves ?? []
        let checkpoints = specCase.checkpoints ?? []
        let caseName = "\(specCase.category)/\(specCase.name)"

        for (index, name) in moveNames.enumerated() {
            let mv = try #require(moveCommand(named: name), "unknown move \(name)")
            core.applyMove(mv)
            _ = oracle.applyMove(mv: mv)

            let engine = try #require(core.engine)
            for cp in checkpoints where cp.after == index + 1 {
                let head = Int(engine.selection().end)
                let (line, ch) = fixtureLineCh(markdown: specCase.markdown, utf16Offset: head)
                #expect(
                    line == cp.line,
                    "\(caseName) after move \(index + 1): line \(line) != \(cp.line)")
                if let wantCh = cp.ch {
                    #expect(
                        ch == wantCh,
                        "\(caseName) after move \(index + 1): ch \(ch) != \(wantCh)")
                }
                // cp.vertical: visual-row direction — asserted by layer 1
                // (needs the row index, not exposed over FFI).
                let dump = core.semanticDump()
                let visible = dump.map(\.visibleText).joined(separator: "\n")
                if let sub = cp.visibleTextContains {
                    #expect(
                        visible.contains(sub),
                        "\(caseName) after move \(index + 1): visible text missing \(sub)")
                }
                if let sub = cp.visibleTextExcludes {
                    #expect(
                        !visible.contains(sub),
                        "\(caseName) after move \(index + 1): visible text contains \(sub)")
                }
                expectDumpMatchesOracle(
                    dump: dump, oracle: oracle, markdown: specCase.markdown,
                    context: "\(caseName) after move \(index + 1)")
            }
        }

        let engine = try #require(core.engine)
        if let fin = specCase.expectFinal {
            let head = Int(engine.selection().end)
            let (line, ch) = fixtureLineCh(markdown: specCase.markdown, utf16Offset: head)
            #expect(line == fin.line, "\(caseName) final: line \(line) != \(fin.line)")
            if let wantCh = fin.ch {
                #expect(ch == wantCh, "\(caseName) final: ch \(ch) != \(wantCh)")
            }
        }
        // The platform caret must mirror the engine caret exactly.
        #expect(core.textView.selectedRange.location == Int(engine.selection().end))
        expectDumpMatchesOracle(
            dump: core.semanticDump(), oracle: oracle, markdown: specCase.markdown,
            context: "\(caseName) final")
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 3 — IME composition guard (plan §8)
// ═══════════════════════════════════════════════════════════════════════════
//  Drives the REAL UITextInput marked-text path — `setMarkedText` /
//  `unmarkText` are exactly the calls the JP-Romaji IME makes. Asserts the
//  P3 contract: the MIRROR tracks every composition edit immediately, but
//  attribute application is deferred until the composition ends (restyling
//  under marked text cancels/mangles it), then the queued union flushes.
//  Live keyboard composition itself stays on the manual/device checklist —
//  this covers the adapter's half of the interaction deterministically.

@MainActor
struct TextKitImeCompositionGuard {
    @Test func compositionDefersRestyleButMirrorsEveryEdit() throws {
        let core = makeCore(content: "hello **bold** world")
        var divergences: [String] = []
        core.onDivergence = { divergences.append($0) }
        setSelectionThroughRealPath(core, NSRange(location: 5, length: 0))
        core.flushPendingDamage()
        let textView = core.textView

        // Romaji-style composition session: grow/replace the marked text.
        textView.setMarkedText("ni", selectedRange: NSRange(location: 2, length: 0))
        try #require(textView.markedTextRange != nil, "marked text did not activate")
        var engine = try #require(core.engine)
        #expect(engine.textHash() == hashText(text: core.storage.string))
        #expect(engine.text().contains("ni"), "mirror missed the marked text")
        // Deferral: a flush attempt while composing must keep the queue.
        core.flushPendingDamage()
        #expect(core.hasQueuedDamage, "restyle was not deferred during composition")

        textView.setMarkedText("にほ", selectedRange: NSRange(location: 2, length: 0))
        textView.setMarkedText("にほんご", selectedRange: NSRange(location: 4, length: 0))
        engine = try #require(core.engine)
        #expect(engine.textHash() == hashText(text: core.storage.string))

        // Commit: marked text ends, the queued union flushes.
        textView.unmarkText()
        #expect(textView.markedTextRange == nil)
        core.flushPendingDamage()
        #expect(!core.hasQueuedDamage, "queued damage did not drain on commit")
        core.forceLayout()

        let finalText = core.storage.string
        #expect(finalText.contains("にほんご"), "composition was lost on commit")
        engine = try #require(core.engine)
        #expect(engine.text() == finalText)
        let selection = engine.selection()
        let oracle = EditorEngine(markdown: finalText)
        _ = oracle.setSelection(anchor: selection.start, head: selection.end)
        expectDumpMatchesOracle(
            dump: core.semanticDump(), oracle: oracle, markdown: finalText,
            context: "ime commit")
        #expect(divergences.isEmpty, "\(divergences)")
    }

    @Test func dictationObjectReplacementCharacterIsNotPersisted() throws {
        let core = makeCore(content: "DSTART\n")
        var changes: [String] = []
        var divergences: [String] = []
        core.onChange = { changes.append($0) }
        core.onDivergence = { divergences.append($0) }

        let insertion = "Device dictation isolation \u{FFFC}\nDEND"
        core.storage.replaceCharacters(
            in: NSRange(location: core.storage.length, length: 0),
            with: insertion)
        core.flushPendingDamage()

        let emitted = try #require(changes.last)
        let engine = try #require(core.engine)
        #expect(core.storage.string.contains("\u{FFFC}") == false)
        #expect(engine.text().contains("\u{FFFC}") == false)
        #expect(emitted.contains("\u{FFFC}") == false)
        #expect(emitted == "DSTART\nDevice dictation isolation \nDEND")
        #expect(divergences.isEmpty, "\(divergences)")
    }
}

// ═══════════════════════════════════════════════════════════════════════════
//  Suite 4 — editing round-trip property test (Rust mirror-fuzz analogue)
// ═══════════════════════════════════════════════════════════════════════════

/// Deterministic SplitMix64 (seeded; failures reproduce exactly).
private struct SplitMix64 {
    var state: UInt64
    mutating func next() -> UInt64 {
        state &+= 0x9E37_79B9_7F4A_7C15
        var z = state
        z = (z ^ (z >> 30)) &* 0xBF58_476D_1CE4_E5B9
        z = (z ^ (z >> 27)) &* 0x94D0_49BB_1331_11EB
        return z ^ (z >> 31)
    }
    mutating func below(_ n: Int) -> Int {
        n <= 0 ? 0 : Int(next() % UInt64(n))
    }
}

/// Structurally loaded fragments, mirroring the Rust fuzz FRAGMENTS
/// (crates/futo-notes-ffi/src/editor.rs): multi-code-unit chars (emoji, ZWJ
/// family, astral clef, combining mark), newlines, and block constructs.
/// CRLF is omitted — iOS keyboards never produce "\r\n"; the Rust fuzz
/// covers that class.
private let editFragments: [String] = [
    "hello world ",
    "😀",
    "👨‍👩‍👧‍👦",
    "𝄞 clef ",
    "e\u{301} mark ",
    "# ",
    "## Heading\n",
    "**bold** ",
    "*ital* ",
    "`code` ",
    "- [ ] task\n",
    "- item\n",
    "1. one\n",
    "> quote\n",
    "```\n",
    "[[Projects/Roadmap]] ",
    "#tag ",
    "\n",
    "text line\n",
]

/// Snap a UTF-16 offset off a low surrogate: a range endpoint that splits a
/// pair cannot come from real text input (the engine floors such offsets;
/// the storage would do the literal broken edit — a guaranteed divergence
/// that no user path can trigger).
private func snapToScalarBoundary(_ text: NSString, _ offset: Int) -> Int {
    var o = min(max(offset, 0), text.length)
    while o > 0 && o < text.length {
        let unit = text.character(at: o)
        let previous = text.character(at: o - 1)
        if (unit & 0xFC00) == 0xDC00 && (previous & 0xFC00) == 0xD800 {
            o -= 1
            continue
        }
        break
    }
    return o
}

@MainActor
struct TextKitEditingRoundTrip {
    @Test(
        "seeded random edits through the real path keep the mirror in sync",
        arguments: Array(0..<50))
    func editingRoundTrip(seed: Int) throws {
        var rng = SplitMix64(state: UInt64(seed) &* 0x2545_F491_4F6C_DD1D &+ 1)
        var doc = ""
        for _ in 0..<(3 + rng.below(8)) {
            doc += editFragments[rng.below(editFragments.count)]
        }

        let core = makeCore(content: doc)
        var divergences: [String] = []
        core.onDivergence = { divergences.append($0) }
        // Focus the engine once through the real selection path (every
        // subsequent op keeps it focused, so the oracle state below is
        // deterministic).
        setSelectionThroughRealPath(core, NSRange(location: 0, length: 0))

        for op in 0..<20 {
            let storage = core.storage
            let text = storage.string as NSString
            let fragment = editFragments[rng.below(editFragments.count)]
            switch rng.below(4) {
            case 0:
                // Type at a random caret (replaces any selection) — the
                // UIKeyInput path autocorrect/IME commits also use.
                let at = snapToScalarBoundary(text, rng.below(text.length + 1))
                setSelectionThroughRealPath(core, NSRange(location: at, length: 0))
                core.textView.insertText(fragment)
            case 1:
                // Backspace at a random caret.
                let at = snapToScalarBoundary(text, rng.below(text.length + 1))
                setSelectionThroughRealPath(core, NSRange(location: at, length: 0))
                core.textView.deleteBackward()
            case 2:
                // Direct storage replacement (paste/autocorrect-shaped: a
                // ranged replace that never goes through UIKeyInput).
                let a = snapToScalarBoundary(text, rng.below(text.length + 1))
                let b = snapToScalarBoundary(text, rng.below(text.length + 1))
                let range = NSRange(location: min(a, b), length: abs(a - b))
                storage.replaceCharacters(in: range, with: fragment)
            default:
                // Selection move (reveal churn between edits).
                let a = snapToScalarBoundary(text, rng.below(text.length + 1))
                let b = snapToScalarBoundary(text, rng.below(text.length + 1))
                setSelectionThroughRealPath(
                    core, NSRange(location: min(a, b), length: abs(a - b)))
            }
            // Off-window there is no reliable textViewDidChange dispatch;
            // production covers this timing with the coalesced async flush —
            // the harness drains synchronously to stay deterministic.
            core.flushPendingDamage()

            // The divergence assertion is the invariant under test: the
            // hook must never have fired, and the hashes must agree NOW.
            #expect(divergences.isEmpty, "seed \(seed) op \(op): \(divergences)")
            let engine = try #require(core.engine)
            #expect(
                engine.textHash() == hashText(text: storage.string),
                "seed \(seed) op \(op): mirror hash mismatch")
        }

        // Sequence end: the full semantic dump against a fresh oracle in the
        // same text + selection state.
        core.forceLayout()
        let engine = try #require(core.engine)
        let finalText = core.storage.string
        #expect(engine.text() == finalText, "seed \(seed): mirror text mismatch")
        let selection = engine.selection()
        let oracle = EditorEngine(markdown: finalText)
        _ = oracle.setSelection(anchor: selection.start, head: selection.end)
        expectDumpMatchesOracle(
            dump: core.semanticDump(), oracle: oracle, markdown: finalText,
            context: "seed \(seed) final")
        #expect(divergences.isEmpty, "seed \(seed): \(divergences)")
    }
}
