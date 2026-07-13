import Testing
import UIKit

@testable import FutoNotesNative

@MainActor
struct TextKitLargeNotePerformanceTests {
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

    @Test func largeNotesUseRawMarkersInsteadOfOverlayViews() {
        let markdown = (0..<10_000)
            .map { "- [ ] task item \($0)" }
            .joined(separator: "\n")
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        core.setContent(markdown)
        core.refreshVisibleOverlaysForTesting()

        #expect(core.overlayLinesForTesting.isEmpty)
        let firstGlyphColor =
            core.storage.attribute(.foregroundColor, at: 0, effectiveRange: nil) as? UIColor
        #expect(firstGlyphColor != .clear)

        core.storage.replaceCharacters(in: NSRange(location: 0, length: 0), with: "x")
        core.flushPendingDamage()
        core.refreshVisibleOverlaysForTesting()

        #expect(core.overlayLinesForTesting.isEmpty)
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
