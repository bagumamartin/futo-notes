package com.futo.notes.ui

import android.annotation.SuppressLint
import android.webkit.JavascriptInterface
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.viewinterop.AndroidView
import org.json.JSONObject

/**
 * Compose host for the embedded markdown editor — the Android counterpart of
 * the iOS `EditorWebView.swift`. Loads the SAME `editor.html` bundle (staged
 * into assets) and speaks the identical `futoBridge` contract:
 *
 *   - editor → host: messages posted to `window.futoBridge.postMessage(json)`
 *     (the injected `@JavascriptInterface`) — `ready` / `change` / `focus`.
 *   - host → editor: `window.FutoEditor.setContent/getContent/focus/setTheme`
 *     via `evaluateJavascript`.
 */
@SuppressLint("SetJavaScriptEnabled")
@Composable
fun EditorWebView(
    content: String,
    theme: String,
    autoFocus: Boolean,
    onChange: (String) -> Unit,
    modifier: Modifier = Modifier,
    onReady: () -> Unit = {},
) {
    val context = LocalContext.current
    // Holds the editor↔host state across recompositions.
    val state = remember { EditorState(theme, content, autoFocus, onChange, onReady) }
    state.desiredContent = content
    state.desiredTheme = theme

    AndroidView(
        modifier = modifier,
        factory = {
            WebView(context).apply {
                settings.javaScriptEnabled = true
                settings.domStorageEnabled = true
                settings.allowFileAccess = true
                setBackgroundColor(android.graphics.Color.TRANSPARENT)
                WebView.setWebContentsDebuggingEnabled(true)
                addJavascriptInterface(state.bridge, "futoBridge")
                webViewClient = WebViewClient()
                state.webView = this
                loadUrl("file:///android_asset/editor.html")
            }
        },
        update = { webView ->
            state.webView = webView
            state.pushIfReady()
        },
    )
}

/** Mirrors the iOS Coordinator: tracks readiness + last-pushed content so we
 *  don't re-push our own change echoes, and marshals bridge callbacks to the
 *  main thread. */
private class EditorState(
    var desiredTheme: String,
    var desiredContent: String,
    val autoFocus: Boolean,
    val onChange: (String) -> Unit,
    val onReady: () -> Unit,
) {
    var webView: WebView? = null
    private var isReady = false
    private var currentTheme: String? = null
    private var lastPushedContent: String? = null
    private val main = android.os.Handler(android.os.Looper.getMainLooper())

    val bridge = object {
        @JavascriptInterface
        fun postMessage(json: String) {
            val msg = runCatching { JSONObject(json) }.getOrNull() ?: return
            main.post { handle(msg) }
        }
    }

    private fun handle(msg: JSONObject) {
        when (msg.optString("type")) {
            "ready" -> {
                isReady = true
                pushTheme(desiredTheme)
                pushContent(desiredContent)
                onReady()
                if (autoFocus) eval("window.FutoEditor && window.FutoEditor.focus();")
            }
            "change" -> {
                val c = msg.optString("content")
                lastPushedContent = c
                onChange(c)
            }
            "focus" -> { /* keyboard handled natively by adjustResize */ }
        }
    }

    fun pushIfReady() {
        if (!isReady) return
        if (desiredTheme != currentTheme) pushTheme(desiredTheme)
        if (desiredContent != lastPushedContent) pushContent(desiredContent)
    }

    private fun pushContent(content: String) {
        lastPushedContent = content
        eval("window.FutoEditor && window.FutoEditor.setContent(${JSONObject.quote(content)});")
    }

    private fun pushTheme(theme: String) {
        currentTheme = theme
        eval("window.FutoEditor && window.FutoEditor.setTheme(${JSONObject.quote(theme)});")
    }

    private fun eval(js: String) {
        webView?.post { webView?.evaluateJavascript(js, null) }
    }
}
