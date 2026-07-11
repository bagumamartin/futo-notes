import Foundation

/// Pure save-state transition shared by every editor persistence path.
/// A failed write must never advance the on-disk baseline: the attempted
/// content remains a pending draft so a later retry can persist it.
struct EditorSaveTransition: Equatable {
    let savedContent: String
    let pendingDraft: String?

    static func afterWrite(
        previousSavedContent: String,
        attemptedContent: String,
        succeeded: Bool
    ) -> EditorSaveTransition {
        if succeeded {
            return EditorSaveTransition(savedContent: attemptedContent, pendingDraft: nil)
        }
        return EditorSaveTransition(
            savedContent: previousSavedContent,
            pendingDraft: attemptedContent
        )
    }
}

enum ExternalEditDecision: Equatable {
    case keepLocal
    case adoptExternal
    case markConverged
    case preserveConflict
}

enum ExternalEditTransition {
    static func decide(
        content: String,
        savedContent: String,
        diskContent: String
    ) -> ExternalEditDecision {
        if content == savedContent {
            return diskContent == savedContent ? .keepLocal : .adoptExternal
        }
        if diskContent == savedContent { return .keepLocal }
        if diskContent == content { return .markConverged }
        return .preserveConflict
    }
}
