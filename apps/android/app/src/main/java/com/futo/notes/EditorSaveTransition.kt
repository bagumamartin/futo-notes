package com.futo.notes

/**
 * Pure save-state transition shared by every editor persistence path.
 * A failed write must never advance the on-disk baseline: the attempted
 * content remains a pending draft so a later retry can persist it.
 */
internal data class EditorSaveTransition(
    val savedContent: String,
    val pendingDraft: String?,
) {
    companion object {
        fun afterWrite(
            previousSavedContent: String,
            attemptedContent: String,
            succeeded: Boolean,
        ): EditorSaveTransition = if (succeeded) {
            EditorSaveTransition(savedContent = attemptedContent, pendingDraft = null)
        } else {
            EditorSaveTransition(
                savedContent = previousSavedContent,
                pendingDraft = attemptedContent,
            )
        }
    }
}

internal enum class ExternalEditDecision {
    KEEP_LOCAL,
    ADOPT_EXTERNAL,
    MARK_CONVERGED,
    PRESERVE_CONFLICT,
}

internal object ExternalEditTransition {
    fun decide(
        content: String,
        savedContent: String,
        diskContent: String,
    ): ExternalEditDecision = when {
        content == savedContent && diskContent != savedContent ->
            ExternalEditDecision.ADOPT_EXTERNAL
        content == savedContent -> ExternalEditDecision.KEEP_LOCAL
        diskContent == savedContent -> ExternalEditDecision.KEEP_LOCAL
        diskContent == content -> ExternalEditDecision.MARK_CONVERGED
        else -> ExternalEditDecision.PRESERVE_CONFLICT
    }
}
