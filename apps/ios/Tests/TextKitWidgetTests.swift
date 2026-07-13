import Testing
import UIKit

@testable import FutoNotesNative

@MainActor
struct TextKitWidgetTests {
    @Test func imageWidgetRendersAndSourceEditRoundTripsToEngineData() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        core.imageLoader = { _ in
            UIGraphicsImageRenderer(size: CGSize(width: 120, height: 80)).image { context in
                UIColor.systemOrange.setFill()
                context.fill(CGRect(x: 0, y: 0, width: 120, height: 80))
            }
        }
        core.setContent("![orange square](image-test.png)")
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()

        let images = core.textView.subviews.filter {
            $0.accessibilityIdentifier == "futo-image-widget"
        }
        #expect(images.count == 1)
        #expect((images.first as? UIImageView)?.image != nil)

        let sourceRange = (core.storage.string as NSString).range(of: "image-test.png")
        core.storage.replaceCharacters(in: sourceRange, with: "changed.png")
        core.flushPendingDamage()

        let engine = try #require(core.engine)
        let render = engine.lineDecor(line: 0)
        let editedSource = try #require(
            render.widgets.compactMap { widget -> String? in
                if case .image(_, let source) = widget.kind { return source }
                return nil
            }.first)
        #expect(editedSource == "changed.png")
        #expect(core.storage.string == "![orange square](changed.png)")
    }

    @Test func tableRendersGridRowsAndCellEditRoundTripsToEngineData() throws {
        let markdown = """
            | Name | Score |
            | --- | ---: |
            | Ada | 10 |
            """
        let core = makeCore(content: markdown)
        core.refreshVisibleOverlaysForTesting()
        #expect(core.tableRowsForTesting == Set([0, 1, 2]))

        let rows = core.textView.subviews.filter {
            $0.accessibilityIdentifier == "futo-table-row"
        }
        #expect(rows.count == 3)

        let scoreRange = (core.storage.string as NSString).range(of: "10")
        core.storage.replaceCharacters(in: scoreRange, with: "11")
        core.flushPendingDamage()
        core.refreshVisibleOverlaysForTesting()

        let engine = try #require(core.engine)
        let render = engine.lineDecor(line: 0)
        let table = try #require(
            render.widgets.compactMap { widget -> TableData? in
                if case .table(let data) = widget.kind { return data }
                return nil
            }.first)
        #expect(table.rows.first == ["Ada", "11"])
        #expect(core.storage.string.contains("| Ada | 11 |"))
    }
}
