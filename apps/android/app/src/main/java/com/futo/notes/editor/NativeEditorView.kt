package com.futo.notes.editor

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.text.Editable
import android.text.Spannable
import android.text.TextPaint
import android.text.TextWatcher
import android.text.style.CharacterStyle
import android.util.Log
import android.view.GestureDetector
import android.view.MotionEvent
import android.view.inputmethod.BaseInputConnection
import android.widget.OverScroller
import androidx.appcompat.widget.AppCompatEditText
import com.futo.notes.BuildConfig
import java.io.File
import org.json.JSONObject
import uniffi.futo_notes_ffi.BlockRole
import uniffi.futo_notes_ffi.EditorCommand
import uniffi.futo_notes_ffi.EditorEngine
import uniffi.futo_notes_ffi.LineRender
import uniffi.futo_notes_ffi.LineStyle
import uniffi.futo_notes_ffi.StyleKind
import uniffi.futo_notes_ffi.TableData
import uniffi.futo_notes_ffi.WidgetKind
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
 * Widgets: images and tables render as ReplacementSpans (E4 / criterion P0-5),
 * NOT overlay views (iOS's hard-learned 1.5s/keystroke lesson). The concealed
 * source stays in the Editable, so tapping a widget line reveals its raw
 * markdown for editing through the ordinary mirror loop (the engine's reveal
 * semantics do the omission — Kotlin parses no pipes or `![](...)`). Bullets and
 * checkboxes still render as raw source markers in this spike.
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

    /** Vault root for resolving vault-relative image `src` (E4). Set by the
     *  shell from `store.rootPath`; empty until then (images fall back to raw). */
    var imageBasePath: String = ""

    /** Decoded + width-scaled bitmaps keyed by `src@availWidth`. A note's images
     *  are decoded once, not per restyle (reveal/blur re-runs applyLine). */
    private val bitmapCache = HashMap<String, Bitmap?>()

    /** Per-flush map: table CONTINUATION line index → the row it renders, built
     *  when the TableFirst line is styled (its widget carries the whole table).
     *  Region-scoped reveal damage keeps a table's lines in one restyle pass. */
    private val tablePlans = HashMap<Int, TableRowPlan>()

    private var palette = EditorPalette.of(dark = false)

    /** DIAGNOSTIC (ship-gate-1 Part 1): skip ALL span application when set, to
     *  isolate span cost from intrinsic EditText/Layout cost. Re-read per
     *  setContent so an A/B leg can flip it via run-as without a rebuild. */
    private var diagDisableSpans = false

    /** Viewport-scoped styling (ship-gate-1 Part 2). Styling all 10k lines up
     *  front is a ~7s main-thread block (span application + layout reflow, NOT
     *  the µs-cheap engine call), which blows the open gate. Instead we style a
     *  contiguous prefix [0..styledThrough] — an initial batch at open, extended
     *  on scroll as new lines approach the viewport, and NEVER un-styled (so
     *  scrolling back up never reflows). `-1` = nothing styled yet. */
    private var styledThrough = -1

    /** Cached line-start UTF-16 offsets (null = rebuild on next use). Scroll
     *  maps a pixel offset → visual line → char offset → document line via this;
     *  invalidated on every user edit (offsets shift). */
    private var lineStartsCache: IntArray? = null

    // ── touch ownership (momentum scroll + tap disambiguation) ──
    // TextView's built-in movement-method scrolling has no OverScroller fling
    // (uniformly-slower flings, the ~7% travel bug) and repositions the caret on
    // a swipe's ACTION_DOWN (the caret-drift-on-scroll bug). We take vertical
    // scroll + fling ourselves against the SAME `scrollY` the styled-prefix and
    // the debug provider read, and disambiguate: a swipe scrolls with momentum
    // and never touches the selection; a tap is delegated to super (caret + IME)
    // or, on a checkbox glyph, toggles the task. Long-press still reaches super
    // (text selection) because our detector only classifies scroll/fling/tap.
    private val scroller = OverScroller(context).apply { setFriction(FLING_FRICTION) }
    private val gestureDetector = GestureDetector(context, ScrollGestureListener())

    /** True once the current gesture has been classified as a scroll/fling — we
     *  own it and super never sees it (so it can't scroll the caret into view,
     *  which reset scrollY to the top-anchored caret during a multi-swipe fling). */
    private var scrolling = false

    /** The gesture's ACTION_DOWN, held back from super until we know the gesture
     *  is a tap or long-press (not a scroll). A scroll never reaches super. */
    private var bufferedDown: MotionEvent? = null

    /** True once this gesture was handed to super (tap-on-UP or long-press) — the
     *  remaining events forward straight through for caret/IME/selection. */
    private var forwardingToSuper = false

    /** True once a single tap hit a checkbox glyph and toggled it — the tap is
     *  then fully consumed (no caret placement / IME). */
    private var tapConsumed = false

    /** Set on a genuine caret change (tap/edit) and consumed by the next
     *  [bringPointIntoView], so only real caret moves auto-scroll — never a
     *  relayout while the user has scrolled the caret off-screen. */
    private var caretIntoViewAllowed = false

    /** Signed velocity of a still-decaying fling, captured at ACTION_DOWN so a
     *  rapid same-direction repeat swipe compounds. Zero when idle/dragging. */
    private var carriedVelocityY = 0f

    /** Direction (+1/-1) of the active fling, so [carriedVelocityY] (a magnitude)
     *  can be re-signed. */
    private var flingDir = 1f

    /** A touch pad past the checkbox glyph's right edge: taps within the box (or
     *  just past it) toggle; further right places the caret to edit the task. */
    private val checkboxTouchSlopPx = 8f * resources.displayMetrics.density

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
        if (BuildConfig.DEBUG) {
            diagDisableSpans = context
                .getSharedPreferences("futo_prefs", Context.MODE_PRIVATE)
                .getBoolean("editor_diag_disable_spans", false)
        }
        val tBuild = android.os.SystemClock.elapsedRealtime()
        runCatching { engine?.close() }
        val engine = EditorEngine(markdown)
        if (BuildConfig.DEBUG && markdown.length > 1000) {
            Log.d(TAG, "engine build: ${markdown.length} chars in ${android.os.SystemClock.elapsedRealtime() - tBuild}ms")
        }
        this.engine = engine
        pendingDamage.clear()
        tablePlans.clear()
        bitmapCache.clear()
        lineStartsCache = null
        styledThrough = -1
        suppressWatcher = true
        setText(markdown)
        suppressWatcher = false
        // Style only an initial prefix — enough to fill any phone viewport at the
        // top-anchored open. The rest styles on scroll (advanceStylingTo). This is
        // what turns the ~7s full-doc block into an <100ms open.
        val initial = minOf(engine.lineCount().toInt() - 1, INITIAL_STYLE_LINES)
        if (BuildConfig.DEBUG) {
            val t0 = android.os.SystemClock.elapsedRealtime()
            advanceStylingTo(initial)
            Log.d(TAG, "initial styling: ${styledThrough + 1}/${engine.lineCount()} lines in ${android.os.SystemClock.elapsedRealtime() - t0}ms")
        } else {
            advanceStylingTo(initial)
        }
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
        lineStartsCache = null // offsets shifted; scroll mapping must rebuild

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
        // A genuine caret move (tap/edit): the next relayout may scroll it into
        // view. Cleared unless another real move re-arms it.
        caretIntoViewAllowed = true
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
        tablePlans.clear()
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

    /** Line-start UTF-16 offsets, cached until the next user edit (offsets shift
     *  on edit). Scroll maps pixel → visual line → char offset → document line
     *  through this, so it must not be an O(doc) scan per scroll event. */
    private fun lineStarts(s: CharSequence): IntArray {
        lineStartsCache?.let { return it }
        val starts = ArrayList<Int>()
        starts.add(0)
        for (i in s.indices) if (s[i] == '\n') starts.add(i + 1)
        return starts.toIntArray().also { lineStartsCache = it }
    }

    /** Extend the styled prefix up to (and including) [targetLine], styling only
     *  the not-yet-styled lines (styledThrough+1 .. target), capped per call so a
     *  giant jump can't reintroduce a long block. Contiguous-from-0 by
     *  construction, so scrolling back up never restyles (no reflow). */
    private fun advanceStylingTo(targetLine: Int) {
        val engine = engine ?: return
        val lineCount = engine.lineCount().toInt()
        val target = targetLine.coerceAtMost(lineCount - 1)
        if (target <= styledThrough) return
        val from = styledThrough + 1
        val to = target.coerceAtMost(from + MAX_ADVANCE_LINES - 1)
        applyStyles(from..to)
        styledThrough = to
    }

    /** The document line at the bottom of the current viewport (scroll pos +
     *  height), or -1 pre-layout. Uses the wrapped Layout for the visual→char
     *  mapping, then the cached line starts for char→document line. */
    private fun visibleBottomDocLine(): Int {
        val layout = layout ?: return -1
        val editable = text ?: return -1
        val visualLine = layout.getLineForVertical(scrollY + height)
        val charOffset = layout.getLineEnd(visualLine)
        val starts = lineStarts(editable)
        // Largest start <= charOffset (binary search).
        var lo = 0
        var hi = starts.size - 1
        while (lo < hi) {
            val mid = (lo + hi + 1) / 2
            if (starts[mid] <= charOffset) lo = mid else hi = mid - 1
        }
        return lo
    }

    override fun onScrollChanged(l: Int, t: Int, oldl: Int, oldt: Int) {
        super.onScrollChanged(l, t, oldl, oldt)
        if (styledThrough < 0) return
        val bottom = visibleBottomDocLine()
        if (bottom >= 0) advanceStylingTo(bottom + SCROLL_MARGIN_LINES)
    }

    // ── momentum scroll + tap disambiguation ──

    /** Furthest the content can scroll: total laid-out text height minus the
     *  visible content band. Zero pre-layout / for a doc shorter than the view. */
    private fun maxScrollY(): Int {
        val lay = layout ?: return 0
        return (lay.height + paddingTop + paddingBottom - height).coerceAtLeast(0)
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                scrolling = false
                forwardingToSuper = false
                tapConsumed = false
                // Preserve a still-decaying fling's momentum so a rapid repeat
                // swipe in the same direction COMPOUNDS (like every native
                // scroller) instead of restarting cold — without this the second
                // of two quick flings can't finish returning to a boundary.
                carriedVelocityY = if (scroller.isFinished) 0f else scroller.currVelocity * flingDir
                scroller.forceFinished(true)
                bufferedDown?.recycle()
                bufferedDown = MotionEvent.obtain(event)
                gestureDetector.onTouchEvent(event) // onDown
                return true // hold the DOWN back until the gesture is classified
            }
            MotionEvent.ACTION_MOVE -> {
                gestureDetector.onTouchEvent(event) // may onScroll / onLongPress
                if (forwardingToSuper) return super.onTouchEvent(event)
                return true // scrolling or undecided — never reaches super
            }
            MotionEvent.ACTION_UP -> {
                gestureDetector.onTouchEvent(event) // may onSingleTapUp / onLongPress
                if (scrolling || tapConsumed) return true
                if (forwardingToSuper) return super.onTouchEvent(event)
                // A plain tap: replay the buffered DOWN then this UP to super, so
                // it places the caret + raises the IME (and double-taps select).
                bufferedDown?.let { super.onTouchEvent(it) }
                return super.onTouchEvent(event)
            }
            MotionEvent.ACTION_CANCEL -> {
                gestureDetector.onTouchEvent(event)
                if (forwardingToSuper) return super.onTouchEvent(event)
                return true
            }
        }
        return true
    }

    /** Hand the gesture to super for selection (long-press): replay the buffered
     *  DOWN once, then forward subsequent events. */
    private fun beginForwardingToSuper() {
        if (forwardingToSuper || scrolling) return
        forwardingToSuper = true
        bufferedDown?.let { super.onTouchEvent(it) }
    }

    override fun bringPointIntoView(offset: Int): Boolean {
        // Only auto-scroll to the caret when it actually MOVED (a tap or an
        // edit sets [caretIntoViewAllowed]). Otherwise this is a relayout-driven
        // call — e.g. a styled-prefix batch finishing after a fling settles —
        // and honouring it yanks scrollY back to the top-anchored caret (the
        // multi-swipe fling reset). Never auto-scroll while WE own the scroll.
        if (scrolling || !scroller.isFinished) return false
        if (!caretIntoViewAllowed) return false
        caretIntoViewAllowed = false
        return super.bringPointIntoView(offset)
    }

    override fun computeScroll() {
        if (!scroller.computeScrollOffset()) return
        val max = maxScrollY()
        val y = scroller.currY.coerceIn(0, max)
        if (y != scrollY) scrollTo(scrollX, y)
        if (y == 0 || y == max) scroller.forceFinished(true)
        postInvalidateOnAnimation()
    }

    private inner class ScrollGestureListener : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(e: MotionEvent): Boolean = true

        override fun onScroll(
            e1: MotionEvent?,
            e2: MotionEvent,
            distanceX: Float,
            distanceY: Float,
        ): Boolean {
            scrolling = true
            carriedVelocityY = 0f // a finger drag is not a fling continuation
            scroller.forceFinished(true)
            // distanceY > 0 when the finger moved up (content scrolls down).
            val target = (scrollY + distanceY).toInt().coerceIn(0, maxScrollY())
            if (target != scrollY) scrollTo(scrollX, target)
            return true
        }

        override fun onFling(
            e1: MotionEvent?,
            e2: MotionEvent,
            velocityX: Float,
            velocityY: Float,
        ): Boolean {
            scrolling = true
            scroller.forceFinished(true)
            // Scroller position increases with positive velocity; a finger flung
            // up (velocityY < 0) must scroll the content down, so negate. Boost
            // it: Android's VelocityTracker reads a given gesture ~4x slower than
            // the CM6 webview's, so an un-boosted fling glides far less than the
            // oracle for the identical swipe (velocity-limited, not friction-).
            var v = -velocityY * FLING_VELOCITY_BOOST
            // Compound with a still-decaying same-direction fling (captured at
            // ACTION_DOWN): rapid repeated swipes accelerate.
            if (carriedVelocityY != 0f && (v > 0f) == (carriedVelocityY > 0f)) v += carriedVelocityY
            carriedVelocityY = 0f
            flingDir = if (v >= 0f) 1f else -1f
            scroller.fling(scrollX, scrollY, 0, v.toInt(), 0, 0, 0, maxScrollY())
            postInvalidateOnAnimation()
            return true
        }

        override fun onSingleTapUp(e: MotionEvent): Boolean {
            carriedVelocityY = 0f // a tap ends the fling; it must not compound
            if (toggleCheckboxAt(e.x, e.y)) {
                tapConsumed = true
                return true
            }
            return false // a plain tap: super places the caret and raises the IME
        }

        override fun onLongPress(e: MotionEvent) {
            // Held without scrolling → hand the gesture to super for text
            // selection (word select + drag handles).
            beginForwardingToSuper()
        }
    }

    // ── checkbox tap → toggle (mirror-loop safe) ──

    /** If the tap at view-space (`x`,`y`) landed on a task line's checkbox glyph,
     *  toggle it and return true. The engine is the semantic authority: it
     *  reports the checkbox widget ([WidgetKind.Checkbox]) and computes the edit
     *  ([EditorCommand.ToggleCheckbox]); Kotlin only hit-tests the glyph's pixel
     *  box and applies the plan through the ordinary mirror loop. */
    private fun toggleCheckboxAt(x: Float, y: Float): Boolean {
        val engine = engine ?: return false
        val lay = layout ?: return false
        val editable = text ?: return false
        val starts = lineStarts(editable)
        val layoutY = (y - paddingTop + scrollY).toInt().coerceAtLeast(0)
        val docLine = docLineForOffset(starts, lay.getLineStart(lay.getLineForVertical(layoutY)))
        if (docLine < 0 || docLine >= starts.size) return false
        val checkbox = engine.lineDecor(docLine.toUInt()).widgets
            .firstOrNull { it.kind is WidgetKind.Checkbox } ?: return false
        val lineStart = starts[docLine]
        // Glyph spans the concealed `- [ ] ` marker run; its right edge is where
        // the task text begins. A tap right of it (plus slop) edits, not toggles.
        val spanEnd = (lineStart + checkbox.end.toInt()).coerceAtMost(editable.length)
        val boxRight = paddingLeft + lay.getPrimaryHorizontal(spanEnd) - scrollX
        if (x > boxRight + checkboxTouchSlopPx) return false
        return applyCheckboxToggle(docLine)
    }

    /** Apply the engine's checkbox-toggle plan for `docLine` to the Editable.
     *  The `[ ]`↔`[x]` swap is length-preserving, so applying it via
     *  [Editable.replace] routes through the TextWatcher mirror loop exactly like
     *  a keystroke — engine sync, onChange save, and restyle all follow — without
     *  shifting offsets or the caret. Returns false if the line has no checkbox. */
    private fun applyCheckboxToggle(docLine: Int): Boolean {
        val engine = engine ?: return false
        val editable = text ?: return false
        val plan = engine.command(EditorCommand.ToggleCheckbox(docLine.toUInt()))
        if (plan.replacements.isEmpty()) return false
        // Back-to-front so earlier PRE-edit offsets stay valid as we apply.
        for (r in plan.replacements.sortedByDescending { it.start }) {
            val s = r.start.toInt().coerceIn(0, editable.length)
            val e = r.end.toInt().coerceIn(s, editable.length)
            editable.replace(s, e, r.text)
        }
        return true
    }

    /** Test seam for the checkbox-toggle path (instrumented tests can't inject a
     *  real tap): applies the same engine plan the tap handler would. */
    fun toggleCheckboxOnLineForTesting(docLine: Int): Boolean = applyCheckboxToggle(docLine)

    private fun applyStyles(lines: IntRange) {
        if (diagDisableSpans) return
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
                applyLine(editable, engine.lineDecor(line.toUInt()), lineStart, lineEnd, line)
            }
        } finally {
            isApplyingSpans = false
        }
    }

    private fun applyLine(editable: Editable, render: LineRender, lineStart: Int, lineEnd: Int, line: Int) {
        // Reset: drop every FutoSpan overlapping this line, then reapply from
        // scratch (idempotent per line — a conceal↔reveal swap can't leave a
        // stale span behind). Our spans are line-local, so they never cross a
        // newline into a neighbouring line.
        for (span in editable.getSpans(lineStart, lineEnd, FutoSpan::class.java)) {
            editable.removeSpan(span)
        }
        if (lineEnd <= lineStart) return

        // Table lines are whole-line grid-row widgets (E4): they own the line,
        // so short-circuit the normal styling/conceal path.
        if (applyTableLine(editable, render, lineStart, lineEnd, line)) return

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

        // Widgets (E4 + ship-gate-1): each is a ReplacementSpan over the
        // engine's line-local source range — bullet/number/checkbox/code-label
        // glyphs, HR rules, and inline/block images. The concealed source stays
        // in the Editable, so revealing the line (caret enters) drops the widget
        // and the raw marker shows for editing (the engine's reveal semantics do
        // the omission — Kotlin renders exactly what lineDecor reports, D1).
        for (widget in render.widgets) {
            val s = (lineStart + widget.start.toInt()).coerceIn(lineStart, lineEnd)
            val e = (lineStart + widget.end.toInt()).coerceIn(s, lineEnd)
            if (e <= s) continue
            when (val kind = widget.kind) {
                is WidgetKind.Image -> loadBitmap(kind.src)?.let { add(editable, FutoImageSpan(it), s, e) }
                is WidgetKind.Bullet ->
                    add(editable, FutoGlyphSpan(bulletGlyph(kind.depth.toInt()), palette.text), s, e)
                is WidgetKind.Number ->
                    add(editable, FutoGlyphSpan("${kind.n}. ", palette.text), s, e)
                is WidgetKind.Checkbox ->
                    add(editable, FutoCheckboxSpan(kind.checked, palette.accent, palette.checkboxTick), s, e)
                is WidgetKind.CodeLangLabel ->
                    add(editable, FutoGlyphSpan(kind.label, palette.marker, bold = false), s, e)
                is WidgetKind.Hr ->
                    add(editable, FutoHrSpan(contentWidth(), palette.tableBorder), s, e)
                // Table handled by applyTableLine; wikilink display substitution
                // is out of this spike's scope (brackets are concealed instead).
                is WidgetKind.Table, is WidgetKind.WikilinkDisplay -> {}
            }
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
    }

    /**
     * Table widget (E4): the engine emits ONE `WidgetKind.Table` (with the whole
     * `TableData`) on the TableFirst line and marks the rest TableCont. We render
     * a per-line grid: measure column widths once from the TableFirst data, stamp
     * a header-row span here, and register each continuation line's row (separator
     * + body rows) in [tablePlans] for when the flush loop reaches it (region
     * damage keeps the whole table in one restyle pass, ascending). Returns true
     * when this line was a table line (styling short-circuits).
     */
    private fun applyTableLine(
        editable: Editable,
        render: LineRender,
        lineStart: Int,
        lineEnd: Int,
        line: Int,
    ): Boolean {
        when (render.blockRole) {
            BlockRole.TABLE_FIRST -> {
                val table = render.widgets.firstNotNullOfOrNull { it.kind as? WidgetKind.Table }?.table
                    ?: return false
                val metrics = buildTableMetrics(table)
                tablePlans[line + 1] = TableRowPlan(metrics, emptyList(), TableRowKind.SEPARATOR)
                for (i in table.rows.indices) {
                    tablePlans[line + 2 + i] = TableRowPlan(metrics, table.rows[i], TableRowKind.BODY)
                }
                add(editable, FutoTableRowSpan(metrics, table.headers, TableRowKind.HEADER), lineStart, lineEnd)
                return true
            }
            BlockRole.TABLE_CONT -> {
                val plan = tablePlans[line]
                if (plan != null) {
                    add(editable, FutoTableRowSpan(plan.metrics, plan.cells, plan.kind), lineStart, lineEnd)
                    return true
                }
                // TableFirst wasn't in this restyle range (shouldn't happen given
                // region-scoped reveal damage). Fall back to raw concealed text.
                if (BuildConfig.DEBUG) Log.w(TAG, "table cont line $line without metrics; raw fallback")
                return false
            }
            else -> return false
        }
    }

    /** Measure a table's shared geometry once (column widths = max cell width per
     *  column across header + all body rows), capped to the content width. */
    private fun buildTableMetrics(table: TableData): TableMetrics {
        val density = resources.displayMetrics.density
        val padH = 10f * density
        val padV = 6f * density
        val bodyPaint = TextPaint(paint).apply {
            textSize = this@NativeEditorView.textSize
            color = palette.text
        }
        val headerPaint = TextPaint(bodyPaint).apply {
            typeface = Typeface.create(bodyPaint.typeface, Typeface.BOLD)
        }
        val cols = table.headers.size.coerceAtLeast(1)
        val widths = FloatArray(cols)
        fun consider(cells: List<String>, p: TextPaint) {
            for (i in 0 until cols) {
                val w = p.measureText(cells.getOrNull(i).orEmpty()) + 2 * padH
                if (w > widths[i]) widths[i] = w
            }
        }
        consider(table.headers, headerPaint)
        for (r in table.rows) consider(r, bodyPaint)
        for (i in widths.indices) widths[i] = widths[i].coerceAtLeast(24f * density)
        var total = widths.sum()
        val avail = (width - paddingLeft - paddingRight).toFloat()
        if (avail > 0 && total > avail) {
            val k = avail / total
            for (i in widths.indices) widths[i] *= k
            total = avail
        }
        val fm = bodyPaint.fontMetrics
        return TableMetrics(
            colWidths = widths,
            alignments = table.alignments,
            rowHeight = (fm.descent - fm.ascent) + 2 * padV,
            separatorHeight = 2f * density,
            cellPadH = padH,
            totalWidth = total,
            headerBg = palette.tableHeaderBg,
            border = palette.tableBorder,
            bodyPaint = bodyPaint,
            headerPaint = headerPaint,
        )
    }

    /** Decode + width-scale a vault-relative image `src`, cached by `src@width`.
     *  Returns null (→ raw-source fallback) for a blank src or a missing/
     *  undecodable file. Decode is synchronous on the flush (spike simplicity);
     *  the per-note cache keeps it off the per-keystroke path. */
    private fun loadBitmap(src: String): Bitmap? {
        if (src.isBlank()) return null
        val avail = (width - paddingLeft - paddingRight)
            .let { if (it > 0) it else resources.displayMetrics.widthPixels }
        val key = "$src@$avail"
        bitmapCache[key]?.let { return it }
        if (bitmapCache.containsKey(key)) return null
        val file = File(imageBasePath, src)
        if (imageBasePath.isBlank() || !file.isFile) {
            bitmapCache[key] = null
            return null
        }
        val decoded = runCatching { BitmapFactory.decodeFile(file.absolutePath) }.getOrNull()
        val scaled = decoded?.let { scaleToWidth(it, avail) }
        bitmapCache[key] = scaled
        return scaled
    }

    private fun scaleToWidth(bmp: Bitmap, avail: Int): Bitmap {
        val maxH = (resources.displayMetrics.heightPixels * 0.5f)
        val w = bmp.width.toFloat()
        val h = bmp.height.toFloat()
        if (w <= 0f || h <= 0f) return bmp
        var scale = 1f
        if (w > avail) scale = avail / w
        if (h * scale > maxH) scale = maxH / h
        if (scale >= 1f) return bmp
        return Bitmap.createScaledBitmap(
            bmp,
            (w * scale).toInt().coerceAtLeast(1),
            (h * scale).toInt().coerceAtLeast(1),
            true,
        )
    }

    /** A table's shared geometry + one row's cells (a [tablePlans] entry). */
    private class TableRowPlan(
        val metrics: TableMetrics,
        val cells: List<String>,
        val kind: TableRowKind,
    )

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

    private fun bulletGlyph(depth: Int): String =
        when (depth % 3) {
            0 -> "•" // •
            1 -> "◦" // ◦
            else -> "▪" // ▪
        }

    /** The editable's content width (view width minus padding); falls back to
     *  the display width pre-layout. Used to size whole-line widgets (HR). */
    private fun contentWidth(): Float =
        (width - paddingLeft - paddingRight)
            .let { if (it > 0) it else resources.displayMetrics.widthPixels }
            .toFloat()

    private fun headingScale(level: Int): Float =
        when (level.coerceIn(1, 6)) {
            1 -> 1.65f
            2 -> 1.4f
            3 -> 1.22f
            4 -> 1.1f
            5 -> 1.0f
            else -> 0.95f
        }

    /** Widget geometry depends on the view width (image scale, table column
     *  cap). The initial restyle runs pre-layout (width 0), so re-run the full
     *  restyle the first time we get a real width, and on width changes. */
    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
        super.onSizeChanged(w, h, oldw, oldh)
        engine ?: return
        if (w > 0 && w != oldw && (text?.isNotEmpty() == true)) {
            // Widget geometry (image scale, HR/table widths) depends on width, so
            // re-run the styled PREFIX only — never the whole doc (that was the
            // ~7s block). Newly-exposed lines still style on scroll. Then top up
            // the viewport in case the real height exposed more than the pre-
            // layout initial batch.
            bitmapCache.clear()
            post {
                tablePlans.clear()
                val prefix = styledThrough
                styledThrough = -1
                if (prefix >= 0) advanceStylingTo(prefix)
                val bottom = visibleBottomDocLine()
                if (bottom >= 0) advanceStylingTo(bottom + SCROLL_MARGIN_LINES)
            }
        }
    }

    override fun onAttachedToWindow() {
        super.onAttachedToWindow()
        // Publish to the interaction-judge state hook (debug only — the
        // provider that reads this exists only in the debug source set).
        if (BuildConfig.DEBUG) EditorDebugRegistry.current = this
    }

    override fun onDetachedFromWindow() {
        super.onDetachedFromWindow()
        if (BuildConfig.DEBUG && EditorDebugRegistry.current === this) {
            EditorDebugRegistry.current = null
        }
        runCatching { engine?.close() }
        engine = null
        bufferedDown?.recycle()
        bufferedDown = null
    }

    /** Test hook: the raw engine, for the layer-2 conformance runner's oracle. */
    val engineForTesting: EditorEngine? get() = engine

    /** Test hooks for the viewport-scoped styling (ship-gate-1 Part 2). */
    val styledThroughForTesting: Int get() = styledThrough

    fun advanceStylingToForTesting(line: Int) = advanceStylingTo(line)

    // ── interaction-judge state hook (debug only) ──
    // Read on the main thread by EditorStateProvider (src/debug) so the host
    // harness can compare the native editor's interaction outcomes against the
    // CM6 webview leg. Everything here is derived, read-only view/engine state.

    /** Document line containing the visual line at pixel `y` (content coords). */
    private fun docLineForVertical(y: Int): Int {
        val lay = layout ?: return -1
        val editable = text ?: return -1
        return docLineForOffset(lineStarts(editable), lay.getLineStart(lay.getLineForVertical(y)))
    }

    /** Largest document line whose start offset is <= `charOffset` (binary
     *  search over the cached line starts). */
    private fun docLineForOffset(starts: IntArray, charOffset: Int): Int {
        var lo = 0
        var hi = starts.size - 1
        while (lo < hi) {
            val mid = (lo + hi + 1) / 2
            if (starts[mid] <= charOffset) lo = mid else hi = mid - 1
        }
        return lo
    }

    private fun lineRectJson(line: Int, loc: IntArray, lay: android.text.Layout): JSONObject {
        val starts = lineStarts(text ?: return JSONObject().put("docLine", line).put("valid", false))
        if (line < 0 || line >= starts.size) {
            return JSONObject().put("docLine", line).put("valid", false)
        }
        val vLine = lay.getLineForOffset(starts[line])
        val top = loc[1] + paddingTop + lay.getLineTop(vLine) - scrollY
        val bottom = loc[1] + paddingTop + lay.getLineBottom(vLine) - scrollY
        val left = loc[0] + paddingLeft
        val right = loc[0] + width - paddingRight
        return JSONObject()
            .put("docLine", line)
            .put("valid", true)
            .put("left", left)
            .put("top", top)
            .put("right", right)
            .put("bottom", bottom)
            // On-screen iff the line's band intersects the view's screen band.
            .put("visible", bottom > loc[1] && top < loc[1] + height)
    }

    /**
     * Full native-editor state for the interaction judge. `line >= 0` also
     * resolves that document line's on-screen rect (semantic tap target). All
     * coordinates are absolute SCREEN pixels so the host can feed them straight
     * to `adb shell input tap/swipe`. Must be called on the main thread.
     */
    fun debugStateJson(line: Int): String {
        val loc = IntArray(2)
        getLocationOnScreen(loc)
        val o = JSONObject()
        o.put(
            "container",
            JSONObject()
                .put("kind", "native")
                .put("x", loc[0])
                .put("y", loc[1])
                .put("width", width)
                .put("height", height),
        )
        o.put("scrollY", scrollY)
        o.put("selStart", selectionStart)
        o.put("selEnd", selectionEnd)
        val eng = engine
        if (eng == null) return o.put("hasEngine", false).toString()
        o.put("hasEngine", true)
        o.put("textHash", eng.textHash().toString())
        val sel = eng.selection()
        o.put("engAnchor", sel.start.toLong())
        o.put("engHead", sel.end.toLong())
        o.put("lineCount", eng.lineCount().toLong())
        o.put("styledThrough", styledThrough)
        o.put("divergenceCount", divergenceCount)
        val lay = layout
        if (lay != null) {
            o.put("firstVisibleDocLine", docLineForVertical(scrollY))
            o.put("lastVisibleDocLine", visibleBottomDocLine())
            val pos = selectionStart.coerceIn(0, length())
            val caretVisual = lay.getLineForOffset(pos)
            o.put(
                "caret",
                JSONObject()
                    .put("x", (loc[0] + paddingLeft + lay.getPrimaryHorizontal(pos)).toInt())
                    .put("top", loc[1] + paddingTop + lay.getLineTop(caretVisual) - scrollY)
                    .put("bottom", loc[1] + paddingTop + lay.getLineBottom(caretVisual) - scrollY),
            )
            if (line >= 0) o.put("lineRect", lineRectJson(line, loc, lay))
        }
        return o.toString()
    }

    private companion object {
        const val TAG = "FutoNativeEditor"
        const val BODY_SP = 17f

        /** Lines styled at open — comfortably more than any phone viewport of
         *  document lines, so the top-anchored open shows fully-styled content
         *  without needing the layout (which doesn't exist pre-measure). */
        const val INITIAL_STYLE_LINES = 150

        /** Lines styled ahead of the viewport bottom on scroll, so lines are
         *  styled (and reflowed) in the off-screen margin before they appear. */
        const val SCROLL_MARGIN_LINES = 40

        /** Max lines styled in a single advance call, so a giant jump (e.g. a
         *  programmatic far-scroll) can't reintroduce a multi-hundred-ms block. */
        const val MAX_ADVANCE_LINES = 400

        /** OverScroller fling friction. Kept near the Android default so a fling
         *  SETTLES promptly (~1s) instead of gliding for many seconds — a very
         *  low friction reaches far but never completes inside a scroll-back
         *  window, stranding the caret off-screen (caret-scroll reanchor). Travel
         *  to match the CM6 oracle comes from [FLING_VELOCITY_BOOST] instead. */
        const val FLING_FRICTION = 0.015f

        /** Multiplier on the gesture's fling velocity. Android's VelocityTracker
         *  reads a swipe far slower than the CM6 webview, and near-default
         *  friction is stiff, so a large boost is needed to match the oracle's
         *  fling travel while still settling promptly (distance ∝ v^1.736). */
        const val FLING_VELOCITY_BOOST = 2.5f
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
    val tableHeaderBg: Int,
    val tableBorder: Int,
    val checkboxTick: Int,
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
                tableHeaderBg = if (dark) Color.argb(0x24, 0xFF, 0xFF, 0xFF) else Color.argb(0x14, 0x00, 0x00, 0x00),
                tableBorder = if (dark) Color.rgb(0x55, 0x55, 0x55) else Color.rgb(0xC8, 0xC8, 0xC8),
                // Tick drawn on the accent-filled checkbox; near-white in both
                // themes for contrast against the orange fill.
                checkboxTick = if (dark) Color.rgb(0x1A, 0x1A, 0x1A) else Color.rgb(0xFF, 0xFF, 0xFF),
            )
        }
    }
}
