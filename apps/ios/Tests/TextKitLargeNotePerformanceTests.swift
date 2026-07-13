import Testing
import UIKit

@testable import FutoNotesNative

@MainActor
struct TextKitLargeNotePerformanceTests {
    /// A 10k-line note where EVERY line carries a widget (task checkbox) — the
    /// widgets-on stress shape for ship-gate 1.
    private static func tenKTaskNote() -> String {
        (0..<10_000).map { "- [ ] task item \($0)" }.joined(separator: "\n")
    }

    private static func makeLargeCore(_ markdown: String) -> TextKitEditorCore {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        core.setContent(markdown)
        core.forceLayout()
        return core
    }

    @Test(
        "scroll hitch classification ignores ProMotion throttling",
        arguments: [8.3, 16.7, 24.9, 25.0])
    func normalFrameCadenceIsNotAHitch(deltaMs: Double) {
        #expect(EditorLatencyProbe.isScrollHitch(deltaSeconds: deltaMs / 1_000) == false)
    }

    @Test(
        "scroll hitch classification flags visibly late frames",
        arguments: [25.1, 29.1, 50.0])
    func lateFrameIsAHitch(deltaMs: Double) {
        #expect(EditorLatencyProbe.isScrollHitch(deltaSeconds: deltaMs / 1_000))
    }

    /// Ship-gate 1: widgets render at ANY size, but only the viewport band is
    /// materialized. The proof of viewport-scoping is that a 10k note whose
    /// every line bears a checkbox materializes only a few hundred overlays —
    /// not 10k — and the first line's marker is painted clear (widget on),
    /// where the old >2k fallback kept a visible raw marker.
    @Test func largeNotesMaterializeViewportBoundedOverlays() {
        let core = Self.makeLargeCore(Self.tenKTaskNote())
        core.refreshVisibleOverlaysForTesting()

        let materialized = core.overlayLinesForTesting
        #expect(!materialized.isEmpty)  // widgets now render at 10k
        // Viewport band (~visible + 2×padding), nowhere near the 10k widget
        // lines — this is the whole point of viewport-scoping.
        #expect(materialized.count <= 400)

        // The checkbox widget's "- [ ] " source range is painted clear, i.e.
        // the widget renders instead of a raw marker (fallback inverted).
        let firstGlyphColor =
            core.storage.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? UIColor
        #expect(firstGlyphColor == .clear)

        // An edit + flush must not balloon the materialized set (the P5
        // per-keystroke whole-document reposition regression).
        core.storage.replaceCharacters(in: NSRange(location: 0, length: 0), with: "x")
        core.flushPendingDamage()
        core.refreshVisibleOverlaysForTesting()
        #expect(!core.overlayLinesForTesting.isEmpty)
        #expect(core.overlayLinesForTesting.count <= 400)
    }

    /// Ship-gate 1 budget: the cold-open full style pass and a scroll-window
    /// overlay materialization must stay cheap on the 10k note. The pre-fix
    /// disaster was ~1.56 s of main-thread work per reposition; a
    /// viewport-scoped pass is orders of magnitude below these budgets, which
    /// are deliberately loose so they only fire on an O(doc) regression.
    @Test func largeNoteSetContentAndScrollMaterializationStayUnderBudget() {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)

        let openStart = Date()
        core.setContent(Self.tenKTaskNote())
        core.forceLayout()
        let openMs = Date().timeIntervalSince(openStart) * 1000
        #expect(openMs < 5_000)

        // Jump the viewport deep into the note and re-materialize: a
        // viewport-scoped pass touches only the band, so it is fast regardless
        // of the 10k widget lines behind it. (~22pt per body line is close
        // enough to land the fallback band near line 5,000.)
        core.textView.contentOffset = CGPoint(x: 0, y: 22 * 5_000)
        let scrollStart = Date()
        core.refreshVisibleOverlaysForTesting()
        let scrollMs = Date().timeIntervalSince(scrollStart) * 1000
        #expect(scrollMs < 500)
        #expect(core.overlayLinesForTesting.count <= 400)
    }

    @Test func normalNotesStillMaterializeWidgetOverlays() {
        let markdown = (0..<20)
            .map { "- [ ] task item \($0)" }
            .joined(separator: "\n")
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        core.setContent(markdown)
        core.refreshVisibleOverlaysForTesting()

        #expect(!core.overlayLinesForTesting.isEmpty)
        #expect(core.overlayLinesForTesting.count <= 20)
    }
}
