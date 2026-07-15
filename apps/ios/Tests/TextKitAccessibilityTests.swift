import Testing
import UIKit

@testable import FutoNotesNative

@MainActor
struct TextKitAccessibilityTests {
    private let markdown = """
        # VoiceOver heading

        A **bold** line with [[another note]].

        - [ ] unchecked task
        - [x] checked task
        """

    @Test func blurredEditorExposesRenderedSemanticsInsteadOfRawMarkdown() throws {
        let core = makeCore(content: markdown)
        let elements = try #require(
            core.textView.accessibilityElements as? [UIAccessibilityElement])

        #expect(
            elements.map(\.accessibilityLabel) == [
                "VoiceOver heading",
                "A bold line with another note.",
                "unchecked task",
                "checked task",
            ])
        #expect(elements[0].accessibilityTraits.contains(.header))
        #expect(elements[1].accessibilityTraits.contains(.staticText))
        #expect(elements[2].accessibilityTraits.contains(.button))
        #expect(elements[2].accessibilityValue == "Unchecked")
        #expect(elements[3].accessibilityTraits.contains(.button))
        #expect(elements[3].accessibilityValue == "Checked")
    }

    @Test func checkboxAccessibilityElementTogglesThroughTheEngine() throws {
        let core = makeCore(content: markdown)
        let elements = try #require(
            core.textView.accessibilityElements as? [UIAccessibilityElement])
        let unchecked = try #require(
            elements.first { $0.accessibilityLabel == "unchecked task" })

        #expect(unchecked.accessibilityActivate())
        #expect(core.engine?.text().contains("- [x] unchecked task") == true)
    }

    @Test func renderedWidgetsHaveOneSemanticAccessibilityRepresentation() throws {
        let core = TextKitEditorCore()
        core.textView.frame = CGRect(x: 0, y: 0, width: 390, height: 844)
        core.imageLoader = { _ in
            UIGraphicsImageRenderer(size: CGSize(width: 120, height: 80)).image { context in
                UIColor.systemOrange.setFill()
                context.fill(CGRect(x: 0, y: 0, width: 120, height: 80))
            }
        }
        core.setContent(
            """
            | Name | Score |
            | --- | ---: |
            | Ada | 10 |

            ![FUTO Notes icon](image-test.png)
            """)
        core.forceLayout()
        core.refreshVisibleOverlaysForTesting()

        let elements = try #require(
            core.textView.accessibilityElements as? [UIAccessibilityElement])
        #expect(
            elements.map(\.accessibilityLabel) == [
                "Name Score",
                "Ada 10",
                "FUTO Notes icon",
            ])
        let image = try #require(
            elements.first { $0.accessibilityLabel == "FUTO Notes icon" })
        #expect(image.accessibilityTraits.contains(.image))
        let header = try #require(elements.first { $0.accessibilityLabel == "Name Score" })
        let row = try #require(elements.first { $0.accessibilityLabel == "Ada 10" })
        #expect(header.accessibilityTraits.contains(.button))
        #expect(row.accessibilityTraits.contains(.button))

        let widgetOverlays = core.textView.subviews.filter {
            $0.accessibilityIdentifier == "futo-table-row"
                || $0.accessibilityIdentifier == "futo-image-widget"
        }
        #expect(!widgetOverlays.isEmpty)
        #expect(widgetOverlays.allSatisfy { $0.accessibilityElementsHidden })
    }
}
