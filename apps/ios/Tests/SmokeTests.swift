import Testing
@testable import FutoNotesNative

// Trivial smoke test proving the FutoNotesNativeTests target compiles and the
// scheme's test action discovers + runs a suite (instead of "no test action")
// before the real TEST-2..8 suites land in Tests/Editor and Tests/EditorImages.
// Replace/expand — do not delete the target — as those suites arrive.
struct SmokeTests {
    @Test func targetRuns() {
        #expect(true)
    }
}
