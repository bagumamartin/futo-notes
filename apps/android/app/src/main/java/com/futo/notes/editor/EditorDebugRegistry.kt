package com.futo.notes.editor

import android.view.View

/**
 * Debug-only bridge between the currently-mounted editor View and the
 * interaction-judge state hook (`EditorStateProvider`, src/debug). The active
 * editor — either [NativeEditorView] (native leg) or the CM6 `WebView` (oracle
 * leg) — publishes itself here on attach and clears on detach; the debug
 * ContentProvider reads it to answer `content://…/editor` queries.
 *
 * Kept in the MAIN source set (the provider lives in `src/debug` and can see
 * main, but not vice-versa) but written to ONLY under `BuildConfig.DEBUG`, so
 * in release builds `current` stays null and nothing reads it. Holds a plain
 * `View` so the harness can resolve on-screen geometry for BOTH editor kinds;
 * native-specific state (engine hash, selection, line rects) is read by the
 * provider after an `is NativeEditorView` check.
 */
object EditorDebugRegistry {
    @Volatile
    var current: View? = null
}
