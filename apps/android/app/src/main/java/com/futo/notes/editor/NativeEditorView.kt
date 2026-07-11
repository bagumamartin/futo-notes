package com.futo.notes.editor

import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.text.Editable
import android.text.Spannable
import android.text.TextWatcher
import android.text.style.CharacterStyle
import android.util.Log
import android.view.inputmethod.BaseInputConnection
import androidx.appcompat.widget.AppCompatEditText
import com.futo.notes.BuildConfig
import uniffi.futo_notes_ffi.BlockRole
import uniffi.futo_notes_ffi.EditorEngine
import uniffi.futo_notes_ffi.LineRender
import uniffi.futo_notes_ffi.LineStyle
import uniffi.futo_notes_ffi.StyleKind
import uniffi.futo_notes_ffi.hashText

/**
 * NativeEditorView — the Android arm of the full-native editor spike
 * (docs/plan/editor-decision.md experiment E1 / criterion P0-4). The Android
 * counterpart of iOS's `EditorTextKitView.swift`.
 *
 * D1 (plan): the platform text widget (this `AppCompatEditText`) OWNS the text
 * and input — keyboard, IME composition, autocorrect, selection handles. The
 * shared Rust engine (`EditorEngine`, futo-notes-ffi) is a reconciled MIRROR
 * and the semantic authority: it decides every decoration (styled spans, line
 * styles, concealed marker ranges). Kotlin applies exactly what the engine
 * computes as `Spannable` spans — NO markdown knowledge lives here. If this
 * file ever needs to know what a heading is, what conceals, or what Enter does
 * in a list, that is an architecture failure to report, not to work around.
 *
 * The editing loop:
 *   keystroke/IME/paste → Editable mutates
 *     → TextWatcher.onTextChanged (exact delta, no diffing)
 *         → engine.replaceRange(...)     [mirror sync — ALWAYS, even mid-IME]
 *         → divergence assertion (FNV hash) → resync on mismatch (debug)
 *         → damage queued; restyle deferred out of this callback (and past the
 *           whole IME composition — restyling mid-composition cancels it)
 *     → post → flush: for each damaged line, engine.lineDecor(line) → spans
 *   selection change → onSelectionChanged → engine.setSelection → reveal damage
 *
 * Widgets (bullets, checkboxes, images, tables) render as their RAW SOURCE
 * markers in this spike — no overlay views (iOS's hard-learned lesson; overlay
 * widgets are a later experiment). Only `concealed` ranges and styled `spans`
 * are applied.
 */
class NativeEditorView(context: Context) : AppCompatEditText(context) {

    /** Fired after every MIRRORED USER edit with the engine's full text
     *  (never for programmatic setContent). The shell debounces the save. */
    var onChange: ((String) -> Unit)? = null

    private var engine: EditorEngine? = null

    /** True while OUR code mutates the Editable text (setContent): the
     *  TextWatcher and the selection echo must not re-enter. */
    private var suppressWatcher = false

    /** True while the restyle pass applies spans: guards the selection echo
     *  the framework can fire when a span-driven layout re-clamps selection. */
    private var isApplyingSpans = false

    /** Damaged document line ranges awaiting a restyle, coalesced per frame.
     *  Deferred past an active IME composition (drained on commit). */
    private val pendingDamage = ArrayList<IntRange>()
    private var flushScheduled = false

    /** The last content pushed via [setContent] — dedupes external re-pushes
     *  (recomposition, sync adopt) so we don't rebuild the engine per frame. */
    private var lastPushedContent: String? = null

    /** Debug divergence assertion state (headline experiment result). */
    var divergenceCount = 0
        private set

    private var palette = EditorPalette.of(dark = false)

    init {
        setBackgroundColor(Color.TRANSPARENT)
        // Multi-line editing; keep autocorrect/suggestions ON so the IME
        // torture list (autocorrect acceptance, composition) is exercised.
        setSingleLine(false)
        setHorizontallyScrolling(false)
        gravity = android.view.Gravity.TOP or android.view.Gravity.START
        textSize = BODY_SP
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence, start: Int, count: Int, after: Int) {}
            override fun onTextChanged(s: CharSequence, start: Int, before: Int, count: Int) {
                if (suppressWatcher) return
                mirrorUserEdit(start, before, count)
            }
            override fun afterTextChanged(s: Editable) {}
        })
    }

    fun applyTheme(dark: Boolean) {
        palette = EditorPalette.of(dark)
        setTextColor(palette.text)
        setHintTextColor(palette.marker)
    }

    /**
     * Load `markdown`: rebuild the engine mirror (blurred — no selection), set
     * the raw source into the Editable, and run a full initial restyle. This
     * full pass is the initial-load exception to the damage-scoped rule. Deduped
     * so recomposition / an echo of our own change doesn't rebuild the engine.
     */
    fun setContent(markdown: String) {
        if (markdown == lastPushedContent) return
        lastPushedContent = markdown
        runCatching { engine?.close() }
        val engine = EditorEngine(markdown)
        this.engine = engine
        pendingDamage.clear()
        suppressWatcher = true
        setText(markdown)
        suppressWatcher = false
        applyStyles(0 until engine.lineCount().toInt())
    }

    fun setNoteIds(ids: List<String>) {
        val engine = engine ?: return
        queueDamage(engine.setNoteIds(ids))
        flush()
    }

    // ── mirror loop ──

    private fun mirrorUserEdit(start: Int, before: Int, count: Int) {
        val engine = engine ?: return
        val editable = text ?: return
        val replacement = editable.subSequence(start, start + count).toString()
        val damage = engine.replaceRange(start.toULong(), (start + before).toULong(), replacement)

        if (BuildConfig.DEBUG) {
            Log.d(TAG, "edit @$start del=$before ins=$count composing=${isComposing()} repl=${replacement.take(8).replace("\n", "\\n")}")
            verifyMirror(editable.toString())
        }

        queueDamage(damage)
        scheduleFlush()
        // The engine text is hash-verified equal to the Editable; after a
        // resync the engine was rebuilt FROM the Editable, so still equal.
        val newText = engine.text()
        // Record our own edit as the last pushed content so the recomposition
        // this change triggers (parent sets `content = newText`, whose update
        // block calls setContent(newText)) is deduped — otherwise every
        // keystroke would rebuild the engine and reset the Editable, clobbering
        // the caret and any active IME composition (the echo loop the WebView
        // host guards against).
        lastPushedContent = newText
        onChange?.invoke(newText)
    }

    override fun onSelectionChanged(selStart: Int, selEnd: Int) {
        super.onSelectionChanged(selStart, selEnd)
        if (suppressWatcher || isApplyingSpans) return
        val engine = engine ?: return
        if (selStart < 0 || selEnd < 0) return
        queueDamage(engine.setSelection(selStart.toULong(), selEnd.toULong()))
        // Reveal must feel instant; drain now (no-op while composing).
        flush()
    }

    /** Debug divergence assertion (plan D1): compare the platform text hash to
     *  the engine mirror hash. A hit is a P0 bug; the platform text is the
     *  source of truth, so the engine + caches are rebuilt from it. */
    private fun verifyMirror(snapshot: String) {
        val engine = engine ?: return
        if (engine.textHash() == hashText(snapshot)) return
        divergenceCount++
        Log.e(TAG, "MIRROR DIVERGED (#$divergenceCount) — resyncing. len=${snapshot.length}")
        runCatching { engine.close() }
        val fresh = EditorEngine(snapshot)
        this.engine = fresh
        val sel = selectionStart.coerceAtLeast(0)
        fresh.setSelection(sel.toULong(), selectionEnd.coerceAtLeast(0).toULong())
        queueDamage(fresh.setNoteIds(emptyList()))
        pendingDamage.add(0 until fresh.lineCount().toInt())
        scheduleFlush()
    }

    // ── coalesced restyle ──

    private fun queueDamage(damage: uniffi.futo_notes_ffi.DamagedLines) {
        for (r in damage.ranges) {
            if (r.end > r.start) pendingDamage.add(r.start.toInt() until r.end.toInt())
        }
    }

    private fun scheduleFlush() {
        if (flushScheduled) return
        flushScheduled = true
        post {
            flushScheduled = false
            flush()
        }
    }

    /** True while an IME composition is active (plan §8): the mirror still
     *  tracks every edit, but span application is deferred until commit. */
    private fun isComposing(): Boolean {
        val editable = text ?: return false
        return BaseInputConnection.getComposingSpanStart(editable) != -1
    }

    /** Drain the damage queue: restyle each damaged line from scratch. Skipped
     *  entirely while an IME composition is active (restyling mid-composition
     *  cancels/mangles it); the queue is RETAINED and drained on the next edit/
     *  selection change after commit — exactly the iOS `flushPendingDamage`
     *  guard. */
    private fun flush() {
        if (pendingDamage.isEmpty()) return
        if (isComposing()) {
            if (BuildConfig.DEBUG) Log.d(TAG, "flush DEFERRED (IME composing); pending=${pendingDamage.size}")
            return
        }
        val engine = engine ?: return
        val lineCount = engine.lineCount().toInt()
        val ranges = mergedRanges(pendingDamage, lineCount)
        pendingDamage.clear()
        if (BuildConfig.DEBUG) Log.d(TAG, "flush applied ${ranges.size} range(s); divergences=$divergenceCount")
        for (range in ranges) applyStyles(range)
    }

    private fun mergedRanges(ranges: List<IntRange>, limit: Int): List<IntRange> {
        val clamped = ranges
            .map { it.first..minOf(it.last, limit - 1) }
            .filter { it.first <= it.last }
            .sortedBy { it.first }
        val out = ArrayList<IntRange>()
        for (r in clamped) {
            val last = out.lastOrNull()
            if (last != null && r.first <= last.last + 1) {
                out[out.size - 1] = last.first..maxOf(last.last, r.last)
            } else {
                out.add(r)
            }
        }
        return out
    }

    // ── styling ──

    /** Line-start UTF-16 offsets recomputed per flush from the current text
     *  (spike simplicity; iOS maintains this incrementally for 10k-note perf —
     *  a named optimization to port if the perf leg needs it). */
    private fun lineStarts(s: CharSequence): IntArray {
        val starts = ArrayList<Int>()
        starts.add(0)
        for (i in s.indices) if (s[i] == '\n') starts.add(i + 1)
        return starts.toIntArray()
    }

    private fun applyStyles(lines: IntRange) {
        val engine = engine ?: return
        val editable = text ?: return
        val starts = lineStarts(editable)
        val lineCount = starts.size
        isApplyingSpans = true
        try {
            for (line in lines) {
                if (line < 0 || line >= lineCount) continue
                val lineStart = starts[line]
                val lineEnd = if (line + 1 < lineCount) starts[line + 1] - 1 else editable.length
                applyLine(editable, engine.lineDecor(line.toUInt()), lineStart, lineEnd)
            }
        } finally {
            isApplyingSpans = false
        }
    }

    private fun applyLine(editable: Editable, render: LineRender, lineStart: Int, lineEnd: Int) {
        // Reset: drop every FutoSpan overlapping this line, then reapply from
        // scratch (idempotent per line — a conceal↔reveal swap can't leave a
        // stale span behind). Our spans are line-local, so they never cross a
        // newline into a neighbouring line.
        for (span in editable.getSpans(lineStart, lineEnd, FutoSpan::class.java)) {
            editable.removeSpan(span)
        }
        if (lineEnd <= lineStart) return

        // Line-style base: heading size + weight over the whole line.
        for (style in render.lineStyles) {
            when (style) {
                is LineStyle.Heading -> {
                    add(editable, FutoSizeSpan(headingScale(style.level.toInt())), lineStart, lineEnd)
                    add(editable, FutoStyleSpan(Typeface.BOLD), lineStart, lineEnd)
                }
                is LineStyle.CodeBlock -> add(editable, FutoMonoSpan(), lineStart, lineEnd)
                is LineStyle.Quote -> add(editable, FutoFgSpan(palette.quote), lineStart, lineEnd)
                is LineStyle.List -> {}
            }
        }

        // Styled inline spans (flattened, atomic — each carries every style
        // covering it). Line-local UTF-16 offsets map to Editable offsets 1:1.
        for (span in render.spans) {
            val s = (lineStart + span.start.toInt()).coerceIn(lineStart, lineEnd)
            val e = (lineStart + span.end.toInt()).coerceIn(s, lineEnd)
            if (e <= s) continue
            for (kind in span.styles) applyKind(editable, kind, s, e)
        }

        // Concealed marker ranges (plan D5.1): ~1px + transparent, applied
        // LAST so the transparent foreground wins over any marker styling.
        for (span in render.concealed) {
            val s = (lineStart + span.start.toInt()).coerceIn(lineStart, lineEnd)
            val e = (lineStart + span.end.toInt()).coerceIn(s, lineEnd)
            if (e <= s) continue
            add(editable, FutoConcealSpan(), s, e)
            add(editable, FutoFgSpan(Color.TRANSPARENT), s, e)
        }
        // NOTE: widgets are intentionally left as raw source in this spike.
    }

    private fun applyKind(editable: Editable, kind: StyleKind, s: Int, e: Int) {
        when (kind) {
            is StyleKind.HeadingText ->
                add(editable, FutoSizeSpan(headingScale(kind.level.toInt())), s, e)
            is StyleKind.Strong -> add(editable, FutoStyleSpan(Typeface.BOLD), s, e)
            is StyleKind.Emphasis -> add(editable, FutoStyleSpan(Typeface.ITALIC), s, e)
            is StyleKind.Strikethrough -> add(editable, FutoStrikeSpan(), s, e)
            is StyleKind.InlineCode -> {
                add(editable, FutoMonoSpan(), s, e)
                add(editable, FutoBgSpan(palette.inlineCodeBg), s, e)
            }
            is StyleKind.Wikilink ->
                add(editable, FutoFgSpan(if (kind.broken) palette.marker else palette.accent), s, e)
            is StyleKind.Link, is StyleKind.Autolink ->
                add(editable, FutoFgSpan(palette.accent), s, e)
            is StyleKind.Tag -> {
                add(editable, FutoFgSpan(palette.accent), s, e)
                add(editable, FutoBgSpan(palette.tagBg), s, e)
            }
            // Revealed syntax markers render dimmed (concealment wins when the
            // marker is hidden, applied after this).
            is StyleKind.HeadingMarker, is StyleKind.EmphasisMarker,
            is StyleKind.StrongMarker, is StyleKind.StrikethroughMarker,
            is StyleKind.CodeMarker, is StyleKind.InlineMarker,
            is StyleKind.QuoteMarker -> add(editable, FutoFgSpan(palette.marker), s, e)
            // Structural kinds carry no inline paint in this spike.
            is StyleKind.UlItem, is StyleKind.OlItem, is StyleKind.TaskContent -> {}
        }
    }

    private fun add(editable: Editable, span: CharacterStyle, s: Int, e: Int) {
        editable.setSpan(span, s, e, Spannable.SPAN_EXCLUSIVE_EXCLUSIVE)
    }

    private fun headingScale(level: Int): Float =
        when (level.coerceIn(1, 6)) {
            1 -> 1.65f
            2 -> 1.4f
            3 -> 1.22f
            4 -> 1.1f
            5 -> 1.0f
            else -> 0.95f
        }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        runCatching { engine?.close() }
        engine = null
    }

    /** Test hook: the raw engine, for the layer-2 conformance runner's oracle. */
    val engineForTesting: EditorEngine? get() = engine

    private companion object {
        const val TAG = "FutoNativeEditor"
        const val BODY_SP = 17f
    }
}

/** Editor palette mirroring iOS `EditorPalette` (spike-hardcoded). */
private data class EditorPalette(
    val text: Int,
    val accent: Int,
    val marker: Int,
    val quote: Int,
    val inlineCodeBg: Int,
    val tagBg: Int,
) {
    companion object {
        fun of(dark: Boolean): EditorPalette {
            val accent = if (dark) Color.rgb(0xFF, 0x7A, 0x33) else Color.rgb(0xF2, 0x6B, 0x1F)
            return EditorPalette(
                text = if (dark) Color.rgb(0xEC, 0xEC, 0xEC) else Color.rgb(0x1A, 0x1A, 0x1A),
                accent = accent,
                marker = if (dark) Color.rgb(0x8A, 0x8A, 0x8A) else Color.rgb(0x9A, 0x9A, 0x9A),
                quote = if (dark) Color.rgb(0xA8, 0xA8, 0xA8) else Color.rgb(0x66, 0x66, 0x66),
                inlineCodeBg = if (dark) Color.argb(0x30, 0xFF, 0xFF, 0xFF) else Color.argb(0x18, 0x00, 0x00, 0x00),
                tagBg = Color.argb(0x26, Color.red(accent), Color.green(accent), Color.blue(accent)),
            )
        }
    }
}
