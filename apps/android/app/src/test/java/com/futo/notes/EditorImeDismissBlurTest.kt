package com.futo.notes

import com.futo.notes.ui.components.imeJustHid
import com.futo.notes.ui.shouldBlurEditorOnImeChange
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * Regression for #24: the system back gesture/button hides the soft keyboard
 * WITHOUT dropping focus, so a functionless caret kept blinking on screen —
 * CodeMirror's in the editor WebView, a native field's anywhere else. The
 * app must drop focus exactly on the IME visible→hidden transition (the
 * shared `imeJustHid`, driving the app-root + per-dialog
 * ClearFocusOnImeDismiss), and the editor screen must additionally blur the
 * editor's DOM over the bridge while it still holds focus — and only then.
 */
class EditorImeDismissBlurTest {
    // ── imeJustHid (app-wide ClearFocusOnImeDismiss) ──

    @Test
    fun imeJustHidOnlyOnVisibleToHiddenTransition() {
        assertTrue(imeJustHid(wasImeVisible = true, imeVisible = false))
        assertFalse(imeJustHid(wasImeVisible = false, imeVisible = true))
        assertFalse(imeJustHid(wasImeVisible = false, imeVisible = false))
        assertFalse(imeJustHid(wasImeVisible = true, imeVisible = true))
    }

    // ── shouldBlurEditorOnImeChange (editor DOM blur) ──

    @Test
    fun blursWhenImeHidesWhileEditorFocused() {
        assertTrue(shouldBlurEditorOnImeChange(wasImeVisible = true, imeVisible = false, editorFocused = true))
    }

    @Test
    fun noBlurWhenImeShows() {
        assertFalse(shouldBlurEditorOnImeChange(wasImeVisible = false, imeVisible = true, editorFocused = true))
    }

    @Test
    fun noBlurWhenEditorNotFocused() {
        // Title field owned the keyboard, or the dismiss chevron already blurred.
        assertFalse(shouldBlurEditorOnImeChange(wasImeVisible = true, imeVisible = false, editorFocused = false))
    }

    @Test
    fun noBlurWithoutATransition() {
        assertFalse(shouldBlurEditorOnImeChange(wasImeVisible = false, imeVisible = false, editorFocused = true))
        assertFalse(shouldBlurEditorOnImeChange(wasImeVisible = true, imeVisible = true, editorFocused = true))
    }
}
