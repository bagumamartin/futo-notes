package com.futo.notes.ui.components

import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.imeAnimationTarget
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.platform.LocalFocusManager

/**
 * Drops Compose focus when the soft keyboard is dismissed by the system back
 * gesture/button — Android hides the IME WITHOUT clearing focus, leaving a
 * functionless caret blinking in whatever field owned the keyboard (#24).
 *
 * Installed once at the app root (MainActivity), which covers every screen in
 * the Activity window. A Dialog is its OWN window with its own focus manager
 * and IME insets, so a dialog hosting a text field installs its own copy
 * inside its content (NewFolderDialog, CrashReportDialog). The editor WebView
 * needs more than this — its DOM caret survives a view-level clearFocus — so
 * NoteEditorScreen additionally blurs over the bridge on the same transition
 * (`shouldBlurEditorOnImeChange`).
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ClearFocusOnImeDismiss() {
    val focusManager = LocalFocusManager.current
    val imeVisible = imeTargetVisible()
    var wasVisible by remember { mutableStateOf(imeVisible) }
    LaunchedEffect(imeVisible) {
        if (imeJustHid(wasVisible, imeVisible)) focusManager.clearFocus()
        wasVisible = imeVisible
    }
}

/**
 * Whether the IME is — or is animating to be — visible. `imeAnimationTarget`
 * flips to the end state the moment the hide animation STARTS; gating on the
 * live `ime` inset (isImeVisible) would leave the caret up through the whole
 * slide-down, which reads as lag.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun imeTargetVisible(): Boolean =
    WindowInsets.imeAnimationTarget.getBottom(LocalDensity.current) > 0

/** The IME visible→hidden transition — the moment a lingering caret must drop. */
internal fun imeJustHid(wasImeVisible: Boolean, imeVisible: Boolean): Boolean =
    wasImeVisible && !imeVisible
