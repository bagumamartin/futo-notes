package com.futo.notes

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class EditorSaveTransitionTest {
    @Test
    fun failedWriteKeepsDraftDirty() {
        val next = EditorSaveTransition.afterWrite(
            previousSavedContent = "on disk",
            attemptedContent = "unsaved draft",
            succeeded = false,
        )

        assertEquals("on disk", next.savedContent)
        assertEquals("unsaved draft", next.pendingDraft)
    }

    @Test
    fun successfulWriteCleansDraft() {
        val next = EditorSaveTransition.afterWrite(
            previousSavedContent = "on disk",
            attemptedContent = "saved draft",
            succeeded = true,
        )

        assertEquals("saved draft", next.savedContent)
        assertNull(next.pendingDraft)
    }
}

class ExternalEditTransitionTest {
    @Test
    fun classifiesThreeWayState() {
        assertEquals(
            ExternalEditDecision.ADOPT_EXTERNAL,
            ExternalEditTransition.decide("base", "base", "remote"),
        )
        assertEquals(
            ExternalEditDecision.KEEP_LOCAL,
            ExternalEditTransition.decide("draft", "base", "base"),
        )
        assertEquals(
            ExternalEditDecision.MARK_CONVERGED,
            ExternalEditTransition.decide("same", "base", "same"),
        )
        assertEquals(
            ExternalEditDecision.PRESERVE_CONFLICT,
            ExternalEditTransition.decide("draft", "base", "remote"),
        )
    }
}
