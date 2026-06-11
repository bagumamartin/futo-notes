import XCTest

final class BriefingLabsUITests: XCTestCase {
    override func setUpWithError() throws {
        continueAfterFailure = false
    }

    func testSettingsLabsDailyBriefingEntryOpensRunSheet() {
        let app = XCUIApplication()
        app.launch()

        XCTAssertTrue(app.buttons["Settings"].waitForExistence(timeout: 10))
        app.buttons["Settings"].tap()

        XCTAssertTrue(app.staticTexts["Labs"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Generate Daily Briefing"].waitForExistence(timeout: 5))
        app.staticTexts["Generate Daily Briefing"].tap()

        XCTAssertTrue(app.navigationBars["Labs"].waitForExistence(timeout: 5))
        XCTAssertTrue(app.staticTexts["Daily briefing"].waitForExistence(timeout: 5))

        let deadline = Date().addingTimeInterval(15)
        while Date() < deadline {
            if app.buttons["Open briefing"].exists {
                app.buttons["Open briefing"].tap()
                let title = "Daily Briefing \(Self.todayString())"
                XCTAssertTrue(app.navigationBars[title].waitForExistence(timeout: 8))
                XCTAssertTrue(app.webViews["MarkdownEditorWebView"].waitForExistence(timeout: 8))
                XCTAssertTrue(app.staticTexts["3 things that matter most today"].waitForExistence(timeout: 8))
                XCTAssertTrue(app.staticTexts["Run stats"].waitForExistence(timeout: 8))
                XCTAssertFalse(app.staticTexts["Total: 0ms"].exists)
                let attachment = XCTAttachment(screenshot: XCUIScreen.main.screenshot())
                attachment.name = "Daily briefing editor"
                attachment.lifetime = .keepAlways
                add(attachment)
                return
            }
            RunLoop.current.run(until: Date().addingTimeInterval(0.1))
        }
        XCTFail("Expected generated briefing to be openable")
    }

    private static func todayString() -> String {
        let formatter = DateFormatter()
        formatter.calendar = Calendar(identifier: .gregorian)
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd"
        return formatter.string(from: Date())
    }
}
