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

/// Layer-2 inline categories. 07-tables has a dedicated interactive-widget
/// suite; 12-server and 13-adversarial are outside the adapter layer.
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
    @Test func fencedCodeUsesSharedSyntaxTokenRanges() throws {
        let core = TextKitEditorCore()
        core.setContent("```rust\nlet rocket = \"🚀\"; // launch\n```")
        let render = try #require(core.engine?.lineDecor(line: 1))
        let lineStart = (core.storage.string as NSString).range(of: "let rocket").location

        #expect(!render.syntaxSpans.isEmpty)
        for token in render.syntaxSpans {
            let actual = core.storage.attribute(
                .futoSyntaxClass,
                at: lineStart + Int(token.start),
                effectiveRange: nil) as? String
            #expect(actual == syntaxClassName(token.`class`))
        }
    }

    @Test func inlineCodeUsesRoundedCm6BackgroundWithoutChangingTextMapping() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
        core.setContent("before `inline code` after")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()
        let range = (core.storage.string as NSString).range(of: "inline code")
        let foreground = try #require(
            core.storage.attribute(.foregroundColor, at: range.location, effectiveRange: nil)
                as? UIColor)

        #expect(core.storage.attribute(.backgroundColor, at: range.location, effectiveRange: nil) == nil)
        #expect(foreground.resolvedColor(with: .init(userInterfaceStyle: .light))
            == UIColor(red: 0xF2 / 255, green: 0x6B / 255, blue: 0x1F / 255, alpha: 1))
        #expect(core.inlineCodeBackgroundFramesForTesting.count == 1)
        #expect(core.inlineCodeCornerRadiiForTesting == [4])
        #expect(core.inlineCodeBackgroundFramesForTesting[0].width > 11 * 8)
    }

    @Test func listGlyphOverlaysPreserveTheCm6MarkerGap() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
        core.setContent("- one\n  - nested")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()

        #expect(core.bulletLabelsForTesting == ["• ", "◦ "])
        let nestedWidget = try #require(core.engine?.lineDecor(line: 1).widgets.first)
        let nestedMarkerEnd = ("- one\n" as NSString).length + Int(nestedWidget.end) - 1
        let kern = core.storage.attribute(
            .kern, at: nestedMarkerEnd, effectiveRange: nil) as? NSNumber
        #expect((kern?.doubleValue ?? 0) >= 8)
    }

    @Test func fencedCodeUsesCm6BlockGeometryAndLanguageLabel() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
        core.setContent("```rust\nlet answer = 42\n```")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()
        let at = (core.storage.string as NSString).range(of: "let answer").location
        let style = try #require(
            core.storage.attribute(.paragraphStyle, at: at, effectiveRange: nil)
                as? NSParagraphStyle)

        #expect(style.firstLineHeadIndent == 24)
        #expect(style.headIndent == 24)
        #expect(style.paragraphSpacingBefore == 24)
        #expect(style.paragraphSpacing == 24)
        #expect(core.codeBackgroundFramesForTesting.count == 1)
        #expect(core.codeLanguageLabelsForTesting == ["Rust"])
    }

    @Test func wrappedFencedCodeKeepsOneContinuousBackground() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 220, height: 400)
        core.setContent("```rust\nprintln!(\"a deliberately long line that wraps\");\n```")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()

        let frame = try #require(core.codeBackgroundFramesForTesting.first)
        #expect(frame.height > 85)
    }

    @Test func nestedBlockquotesIndentAndDrawOneGutterPerDepth() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 300)
        core.setContent("> outer\n> > nested")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()

        let firstStyle = try #require(
            core.storage.attribute(.paragraphStyle, at: 2, effectiveRange: nil)
                as? NSParagraphStyle)
        let secondStyle = try #require(
            core.storage.attribute(.paragraphStyle, at: 12, effectiveRange: nil)
                as? NSParagraphStyle)
        #expect(firstStyle.headIndent == 16)
        #expect(secondStyle.headIndent == 32)
        #expect(core.quoteBarFramesForTesting(line: 0).count == 1)
        #expect(core.quoteBarFramesForTesting(line: 1).count == 2)
        #expect(core.quoteBarFramesForTesting(line: 1).allSatisfy { $0.width == 2 })
        #expect(core.quoteBarsUseAccentForTesting(line: 0))
        #expect(core.quoteBarsUseAccentForTesting(line: 1))
        let quoteObliqueness = try #require(
            core.storage.attribute(.obliqueness, at: 2, effectiveRange: nil) as? NSNumber)
        #expect(abs(quoteObliqueness.doubleValue - 0.2) < 0.01)
    }

    @Test func nativeTypographyAndReadingInsetsMatchTheEmbeddedEditor() throws {
        let core = TextKitEditorCore()
        core.setContent("body\n# h1\n## h2\n### h3\n#### h4\n##### h5\n###### h6")

        let body = try #require(core.storage.attribute(.font, at: 0, effectiveRange: nil) as? UIFont)
        #expect(body.pointSize == 18)
        #expect(body.familyName == "Barlow")
        #expect(core.textView.textContainerInset.left == 20)
        #expect(core.textView.textContainerInset.right == 20)
        let bodyStyle = try #require(
            core.storage.attribute(.paragraphStyle, at: 0, effectiveRange: nil)
                as? NSParagraphStyle)
        // CM6's unlayered default wins over the layered 1.7 declaration,
        // yielding the 18px x 1.4 line box visible in the embedded editor.
        #expect(abs(bodyStyle.minimumLineHeight - 25.2) < 0.01)
        #expect(abs(bodyStyle.maximumLineHeight - 25.2) < 0.01)
        #expect(bodyStyle.lineSpacing == 0)
        #expect(bodyStyle.paragraphSpacing == 0)

        let text = core.storage.string as NSString
        let expected: [(String, CGFloat, CGFloat)] = [
            ("h1", 28, 30.8), ("h2", 23, 26.45), ("h3", 20, 24),
            ("h4", 18, 22.5), ("h5", 16, 20.8), ("h6", 14, 19.6),
        ]
        for (label, size, lineHeight) in expected {
            let at = text.range(of: label).location
            let font = try #require(core.storage.attribute(.font, at: at, effectiveRange: nil) as? UIFont)
            #expect(font.pointSize == size, "\(label) font size")
            #expect(font.familyName == "Barlow", "\(label) font family")
            let style = try #require(
                core.storage.attribute(.paragraphStyle, at: at, effectiveRange: nil)
                    as? NSParagraphStyle)
            #expect(abs(style.minimumLineHeight - lineHeight) < 0.01, "\(label) line height")
            if label == "h1" {
                #expect(style.maximumLineHeight == 0, "h1 glyph must not be TextKit-clipped")
            } else {
                #expect(abs(style.maximumLineHeight - lineHeight) < 0.01, "\(label) line height")
            }
            #expect(style.paragraphSpacingBefore == 0, "\(label) has no CM6 margin before")
            #expect(style.paragraphSpacing == 0, "\(label) has no CM6 margin after")
        }
        let h4 = text.range(of: "h4").location
        let h5 = text.range(of: "h5").location
        let h4Color = try #require(
            core.storage.attribute(.foregroundColor, at: h4, effectiveRange: nil) as? UIColor)
        let h5Color = try #require(
            core.storage.attribute(.foregroundColor, at: h5, effectiveRange: nil) as? UIColor)
        #expect(h4Color != h5Color, "h5/h6 use CM6's muted heading color")

        core.setContent("body\n\nnext")
        let blankStyle = try #require(
            core.storage.attribute(.paragraphStyle, at: 5, effectiveRange: nil)
                as? NSParagraphStyle)
        #expect(abs(blankStyle.minimumLineHeight - 30.6) < 0.01)
        #expect(abs(blankStyle.maximumLineHeight - 30.6) < 0.01)
    }

    @Test func inlineTagsMatchCm6AccentTextWithoutAnExtraBackgroundPill() throws {
        let core = TextKitEditorCore()
        core.setContent("hello #project")
        let tag = (core.storage.string as NSString).range(of: "#project")
        #expect(core.storage.attribute(.foregroundColor, at: tag.location, effectiveRange: nil) != nil)
        #expect(core.storage.attribute(.backgroundColor, at: tag.location, effectiveRange: nil) == nil)
    }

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
            // Interactive table rows have dedicated semantic and edit
            // round-trip tests instead of ordinary inline dump composition.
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

    @Test func wrappedNestedListKeepsContinuationAtTheLeftMargin() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 180, height: 300)
        core.setContent("  - a nested list item long enough to wrap onto another visual line")

        let style = try #require(
            core.storage.attribute(.paragraphStyle, at: 4, effectiveRange: nil)
                as? NSParagraphStyle)
        #expect(style.firstLineHeadIndent > 0, "nested marker line should retain its nesting indent")
        #expect(style.headIndent == 0, "wrapped continuation must return to the editor's left margin")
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
