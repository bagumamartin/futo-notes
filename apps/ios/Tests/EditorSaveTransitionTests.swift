import Testing
@testable import FutoNotesNative

struct EditorSaveTransitionTests {
    @Test("Failed writes keep the previous saved baseline and dirty draft")
    func failedWriteKeepsDraftDirty() {
        let next = EditorSaveTransition.afterWrite(
            previousSavedContent: "on disk",
            attemptedContent: "unsaved draft",
            succeeded: false
        )

        #expect(next.savedContent == "on disk")
        #expect(next.pendingDraft == "unsaved draft")
    }

    @Test("Successful writes advance the baseline and clear the pending draft")
    func successfulWriteCleansDraft() {
        let next = EditorSaveTransition.afterWrite(
            previousSavedContent: "on disk",
            attemptedContent: "saved draft",
            succeeded: true
        )

        #expect(next.savedContent == "saved draft")
        #expect(next.pendingDraft == nil)
    }
}

struct ExternalEditTransitionTests {
    @Test(arguments: [
        ("base", "base", "remote", ExternalEditDecision.adoptExternal),
        ("draft", "base", "base", ExternalEditDecision.keepLocal),
        ("same", "base", "same", ExternalEditDecision.markConverged),
        ("draft", "base", "remote", ExternalEditDecision.preserveConflict),
    ])
    func classifiesThreeWayState(
        content: String,
        savedContent: String,
        diskContent: String,
        expected: ExternalEditDecision
    ) {
        #expect(
            ExternalEditTransition.decide(
                content: content,
                savedContent: savedContent,
                diskContent: diskContent
            ) == expected
        )
    }
}
