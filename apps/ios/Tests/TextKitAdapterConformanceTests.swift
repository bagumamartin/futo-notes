import Testing
import UIKit

@testable import FutoNotesNative

// ═══════════════════════════════════════════════════════════════════════════
//  Layer-2 adapter conformance (docs/plan/ios-textkit2-editor-poc.md §6).
//
//  Layer 1 (cargo, markdown-spec-conformance.rs) already proves the ENGINE's
//  markdown semantics against the 268-fixture corpus. This harness proves the
//  SWIFT layer faithfully applied what the engine computed: it renders each
//  case through the real TextKitEditorCore off-screen, dumps the semantic
//  state stamped into NSTextStorage (`semanticDump()`), and diffs it per line
//  against `EditorEngine.lineDecor(...)` DIRECTLY. Any diff is an adapter bug
//  by construction — the YAML expectations are never re-checked here.
//
//  P2 scope: render-only cases (cursor explicitly null, no moves) from the
//  categories that exercise the render adapter (plan §5).
// ═══════════════════════════════════════════════════════════════════════════

/// Plan §5 layer-2 categories. 07-tables stays out (the POC renders tables
/// as monospace source); 12-server and 13-adversarial are out of scope.
/// Shared with the P3 editing harness (TextKitEditingConformanceTests).
let renderScopeCategories: Set<String> = [
    "01-headings", "02-emphasis", "03-code", "04-links", "05-blockquotes",
    "06-lists", "08-wikilinks", "09-tags", "10-cursor-reveal",
    "11-interactions", "14-commonmark-extras",
]

/// The P2 case set: render-only cases in the layer-2 categories.
private let renderOnlyCases: [SpecCase] = loadSpecCorpus().cases.filter {
    renderScopeCategories.contains($0.category) && $0.isRenderOnly
}

@MainActor
struct TextKitAdapterConformance {
    /// Guard against a silently-empty corpus (a filter bug would otherwise
    /// pass 0 tests and look green). 152 at the time of writing.
    @Test func corpusIsPopulated() {
        #expect(renderOnlyCases.count > 100)
    }

    @Test("adapter applies engine decor", arguments: renderOnlyCases)
    func adapterMatchesEngine(_ specCase: SpecCase) throws {
        // The real adapter machinery, off-screen: engine mirror + storage
        // attribute pass + TextKit 2 layout.
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        core.setContent(specCase.markdown)  // engine starts BLURRED
        core.forceLayout()
        let dump = core.semanticDump()

        // Independent oracle instance, same blurred state.
        let oracle = EditorEngine(markdown: specCase.markdown)
        let lineCount = Int(oracle.lineCount())
        let sourceLines = specCase.markdown.components(separatedBy: "\n")
        try #require(dump.count == lineCount)
        try #require(sourceLines.count == lineCount)

        for line in 0..<lineCount {
            let render = oracle.lineDecor(line: UInt32(line))
            // SKIP: table-region lines. The POC renders them as raw monospace
            // source (plan §5 keeps 07-tables out of the adapter scope), a
            // deliberate divergence from the engine's cell substitution.
            let isTableLine =
                render.blockRole == .tableFirst || render.blockRole == .tableCont
                || render.widgets.contains { widgetKindName($0.kind) == "Table" }
            if isTableLine { continue }

            let expected = expectedSemantics(render: render, sourceLine: sourceLines[line])
            #expect(
                dump[line] == expected,
                "\(specCase.category)/\(specCase.name) line \(line): \(sourceLines[line])")
        }
    }
}

/// Project one engine `LineRender` into the `LineSemantics` shape the dump
/// produces, using the SAME naming/composition helpers the production style
/// pass uses — so the comparison isolates exactly what the adapter adds:
/// UTF-16 range→NSRange math, attribute application, and storage readback.
/// Shared with the P3 editing harness (TextKitEditingConformanceTests).
func expectedSemantics(render: LineRender, sourceLine: String) -> LineSemantics {
    let lineLength = (sourceLine as NSString).length
    func clamp(_ start: UInt32, _ end: UInt32) -> (Int, Int)? {
        let s = max(0, min(Int(start), lineLength))
        let e = max(s, min(Int(end), lineLength))
        return e > s ? (s, e) : nil
    }
    let runs: [StyledRun] = render.spans.compactMap { span in
        guard let (s, e) = clamp(span.start, span.end) else { return nil }
        return StyledRun(start: s, end: e, kinds: span.styles.map(styleKindName))
    }
    let concealed: [SemanticRange] = render.concealed.compactMap { span in
        guard let (s, e) = clamp(span.start, span.end) else { return nil }
        return SemanticRange(start: s, end: e)
    }
    return LineSemantics(
        visibleText: composeVisibleText(
            source: sourceLine, concealed: render.concealed, widgets: render.widgets),
        styledRuns: mergeAdjacentRuns(runs.sorted { $0.start < $1.start }),
        concealed: mergeAdjacentRanges(concealed.sorted { $0.start < $1.start }),
        widgets: render.widgets.map {
            WidgetMark(
                start: Int($0.start), end: Int($0.end),
                kind: widgetKindName($0.kind),
                displayText: widgetDisplayText($0.kind))
        })
}
