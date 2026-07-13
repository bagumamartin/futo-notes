package com.futo.notes.editor

import android.graphics.Bitmap
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.futo_notes_ffi.BlockRole
import uniffi.futo_notes_ffi.WidgetKind
import java.io.File
import java.io.FileOutputStream

/**
 * Widget-fidelity + editing round-trip for the E4 native-editor spike (criterion
 * P0-5): does the Kotlin adapter render image + table widgets as ReplacementSpans
 * exactly where the engine reports them, and does tapping a widget line reveal
 * its raw source so it can be edited through the ordinary mirror loop?
 *
 * The engine remains the semantic authority: Kotlin parses no pipes or
 * `![](...)`. Reveal is the engine's doing (region-scoped for tables) — these
 * tests prove the adapter honours it, not that the adapter re-implements it.
 */
@RunWith(AndroidJUnit4::class)
class NativeEditorWidgetTest {

    // ── table widget fidelity (corpus) ───────────────────────────────────

    private data class Case(val name: String, val markdown: String)

    private fun loadTableCases(): List<Case> {
        val ctx = InstrumentationRegistry.getInstrumentation().context
        val json = ctx.assets.open("spec-cases.json").bufferedReader().use { it.readText() }
        val arr = JSONObject(json).getJSONArray("cases")
        val out = ArrayList<Case>()
        for (i in 0 until arr.length()) {
            val c = arr.getJSONObject(i)
            if (c.getString("category") != "07-tables") continue
            // render-only (blurred): cursor key present and literally null.
            if (!c.has("cursor") || !c.isNull("cursor")) continue
            out.add(Case(c.getString("name"), c.getString("markdown")))
        }
        return out
    }

    /**
     * For every render-only table corpus case: each document line the engine
     * marks TableFirst/TableCont carries EXACTLY ONE FutoTableRowSpan covering
     * that whole line, and no non-table line carries one. (The header line's
     * span thus also covers the engine's whole-line TableFirst WidgetAt range.)
     */
    @Test
    fun tableWidgetSpansCoverExactlyTheTableLines() {
        val cases = loadTableCases()
        assertTrue("expected table corpus cases", cases.isNotEmpty())
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        val failures = StringBuilder()

        instrumentation.runOnMainSync {
            for (case in cases) {
                val view = NativeEditorView(ctx)
                view.setContent(case.markdown) // blurred → widgets rendered
                val editable = view.text ?: continue
                val engine = view.engineForTesting!!
                val starts = lineStarts(editable)

                for (line in 0 until engine.lineCount().toInt()) {
                    val role = engine.lineDecor(line.toUInt()).blockRole
                    val isTable = role == BlockRole.TABLE_FIRST || role == BlockRole.TABLE_CONT
                    val lineStart = starts[line]
                    val lineEnd = if (line + 1 < starts.size) starts[line + 1] - 1 else editable.length
                    val spans = editable.getSpans(lineStart, lineEnd, FutoTableRowSpan::class.java)

                    if (isTable) {
                        if (spans.size != 1) {
                            failures.append("${case.name} line $line ($role): ${spans.size} row spans, want 1\n")
                        } else {
                            val s = editable.getSpanStart(spans[0])
                            val e = editable.getSpanEnd(spans[0])
                            if (s != lineStart || e != lineEnd) {
                                failures.append("${case.name} line $line: span [$s,$e) != line [$lineStart,$lineEnd)\n")
                            }
                        }
                    } else if (spans.isNotEmpty()) {
                        failures.append("${case.name} line $line ($role): unexpected ${spans.size} table span(s)\n")
                    }
                }
                view.setContent("")
            }
        }
        if (failures.isNotEmpty()) throw AssertionError("Table widget fidelity:\n$failures")
    }

    // ── image widget fidelity ────────────────────────────────────────────

    /** A real decodable PNG so the adapter actually stamps the image span
     *  (a missing file is the raw-source fallback, tested separately). */
    private fun writeTestPng(dir: File, name: String): File {
        dir.mkdirs()
        val f = File(dir, name)
        FileOutputStream(f).use {
            Bitmap.createBitmap(8, 8, Bitmap.Config.ARGB_8888).compress(Bitmap.CompressFormat.PNG, 100, it)
        }
        return f
    }

    @Test
    fun imageWidgetSpanCoversTheImageSourceRangeAndNothingElse() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        val dir = File(ctx.cacheDir, "widget-img-fidelity")
        writeTestPng(dir, "pic.png")

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.imageBasePath = dir.absolutePath
            // Inline image after text: only the `![...]( ...)` range is a widget;
            // the leading "see " is ordinary text and must NOT be spanned.
            view.setContent("see ![alt](pic.png) ok")
            val editable = view.text!!
            val engine = view.engineForTesting!!

            val widget = engine.lineDecor(0u).widgets.first { it.kind is WidgetKind.Image }
            val spans = editable.getSpans(0, editable.length, FutoImageSpan::class.java)
            assertEquals("exactly one image span", 1, spans.size)
            assertEquals("image span starts at widget start", widget.start.toInt(), editable.getSpanStart(spans[0]))
            assertEquals("image span ends at widget end", widget.end.toInt(), editable.getSpanEnd(spans[0]))
        }
    }

    @Test
    fun missingImageFileFallsBackToRawSourceNoSpan() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.imageBasePath = File(ctx.cacheDir, "does-not-exist").absolutePath
            view.setContent("![alt](missing.png)")
            val editable = view.text!!
            assertTrue("no image span for a missing file", editable.getSpans(0, editable.length, FutoImageSpan::class.java).isEmpty())
            assertEquals("raw source stays intact and editable", "![alt](missing.png)", editable.toString())
        }
    }

    // ── editing round-trip (table) ───────────────────────────────────────

    /**
     * Grid → tap into a cell's source line → raw pipes revealed (row spans gone)
     * → edit a cell through the Editable → move the caret out → grid re-renders
     * with the engine's TableData reflecting the edit. The whole loop rides the
     * engine's region-scoped reveal + the mirror; no markdown parsing in Kotlin.
     */
    @Test
    fun tableCellEditRoundTripsThroughRevealAndMirror() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        // A trailing paragraph gives the caret somewhere OUTSIDE the table region
        // to land so the region re-conceals (reveal is region-scoped).
        val md = "| A | B |\n|---|---|\n| 1 | 2 |\ntail"

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent(md)
            val editable = view.text!!
            val engine = view.engineForTesting!!
            val starts = lineStarts(editable)

            // 1. Rendered grid: a row span on each of the 3 table lines.
            for (line in 0..2) {
                val ls = starts[line]
                val le = starts[line + 1] - 1
                assertEquals("grid row span on line $line", 1, editable.getSpans(ls, le, FutoTableRowSpan::class.java).size)
            }

            // 2. Tap into the body row source (line 2): region reveals, spans go.
            val bodyStart = starts[2]
            view.setSelection(bodyStart + 2) // inside "| 1 | 2 |"
            for (line in 0..2) {
                val ls = starts[line]
                val le = starts[line + 1] - 1
                assertEquals("row span revealed away on line $line", 0, editable.getSpans(ls, le, FutoTableRowSpan::class.java).size)
            }
            // Raw pipes are present (source == display) for editing.
            assertTrue("raw table source visible when revealed", editable.toString().contains("| 1 | 2 |"))

            // 3. Edit the first body cell "1" → "9" through the Editable.
            val onePos = editable.toString().indexOf("| 1 |") + 2
            assertEquals('1', editable[onePos])
            editable.replace(onePos, onePos + 1, "9")

            // 4. Move the caret out to "tail": the region re-conceals + re-renders.
            view.setSelection(starts[3])

            // Engine TableData reflects the edit …
            val table = (engine.lineDecor(0u).widgets.first { it.kind is WidgetKind.Table }.kind as WidgetKind.Table).table
            assertEquals("edited cell in engine TableData", listOf("9", "2"), table.rows[0])
            // … and the grid row spans are back.
            for (line in 0..2) {
                val ls = starts[line]
                val le = starts[line + 1] - 1
                assertEquals("grid re-rendered on line $line", 1, editable.getSpans(ls, le, FutoTableRowSpan::class.java).size)
            }
            assertEquals("zero divergences across the round-trip", 0, view.divergenceCount)
            assertEquals("mirror equals editable", engine.text(), editable.toString())
        }
    }

    // ── inline marker widgets (ship-gate-1: bullet/number/checkbox/label/hr) ──

    /**
     * Each list marker the engine reports as a widget carries the matching
     * ReplacementSpan over EXACTLY the engine's line-local widget range:
     * bullet/number/code-label → [FutoGlyphSpan], task → [FutoCheckboxSpan].
     * The engine owns the ranges + kinds; the adapter only maps kind→span (D1).
     */
    @Test
    fun listMarkerWidgetsRenderAsSpansOverEngineRanges() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        val md = "- bullet one\n- [ ] pending\n- [x] done\n3. numbered\n```js\ncode()\n```"

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent(md)
            val editable = view.text!!
            val engine = view.engineForTesting!!
            val starts = lineStarts(editable)
            val failures = StringBuilder()

            for (line in 0 until engine.lineCount().toInt()) {
                val lineStart = starts[line]
                for (widget in engine.lineDecor(line.toUInt()).widgets) {
                    val s = lineStart + widget.start.toInt()
                    val e = lineStart + widget.end.toInt()
                    val wantGlyph = widget.kind is WidgetKind.Bullet ||
                        widget.kind is WidgetKind.Number ||
                        widget.kind is WidgetKind.CodeLangLabel
                    val wantCheckbox = widget.kind is WidgetKind.Checkbox
                    if (wantGlyph) {
                        val spans = editable.getSpans(s, e, FutoGlyphSpan::class.java)
                        if (spans.size != 1 || editable.getSpanStart(spans[0]) != s || editable.getSpanEnd(spans[0]) != e) {
                            failures.append("line $line ${widget.kind}: glyph span mismatch over [$s,$e)\n")
                        }
                    } else if (wantCheckbox) {
                        val spans = editable.getSpans(s, e, FutoCheckboxSpan::class.java)
                        if (spans.size != 1 || editable.getSpanStart(spans[0]) != s || editable.getSpanEnd(spans[0]) != e) {
                            failures.append("line $line ${widget.kind}: checkbox span mismatch over [$s,$e)\n")
                        }
                    }
                }
            }
            if (failures.isNotEmpty()) throw AssertionError("List-marker widget fidelity:\n$failures")
        }
    }

    /** A thematic break renders as one [FutoHrSpan] over the whole line. */
    @Test
    fun horizontalRuleRendersAsHrSpan() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("before\n\n---\n\nafter")
            val editable = view.text!!
            val engine = view.engineForTesting!!
            val hrLine = (0 until engine.lineCount().toInt())
                .firstOrNull { engine.lineDecor(it.toUInt()).blockRole == BlockRole.HR }
            assertTrue("engine reports an HR line", hrLine != null)
            val starts = lineStarts(editable)
            val ls = starts[hrLine!!]
            val le = if (hrLine + 1 < starts.size) starts[hrLine + 1] - 1 else editable.length
            assertEquals("one HR span on the rule line", 1, editable.getSpans(ls, le, FutoHrSpan::class.java).size)
        }
    }

    // ── viewport-scoped styling (ship-gate-1 Part 2) ─────────────────────────

    /**
     * A large note styles only an initial prefix at open (not all lines — that
     * was the ~7s block), then extends the contiguous styled prefix when the
     * viewport advances (the scroll path). Lines beyond the frontier carry no
     * FutoSpans until reached.
     */
    @Test
    fun viewportStylingStylesPrefixThenExtendsOnAdvance() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext
        val md = (1..400).joinToString("\n") { "- [ ] task $it" }

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent(md)
            val editable = view.text!!
            val starts = lineStarts(editable)

            // Initial batch is a bounded prefix, not the whole 400-line doc.
            val frontier = view.styledThroughForTesting
            assertTrue("initial prefix is bounded ($frontier)", frontier in 1 until 399)

            fun checkboxCountOnLine(line: Int): Int {
                val ls = starts[line]
                val le = if (line + 1 < starts.size) starts[line + 1] - 1 else editable.length
                return editable.getSpans(ls, le, FutoCheckboxSpan::class.java).size
            }
            assertEquals("styled line has its checkbox", 1, checkboxCountOnLine(0))
            assertEquals("beyond-frontier line is unstyled", 0, checkboxCountOnLine(399))

            // Advancing the viewport styles the newly-exposed lines.
            view.advanceStylingToForTesting(399)
            assertEquals("frontier extended to end", 399, view.styledThroughForTesting)
            assertEquals("previously-unstyled line now styled", 1, checkboxCountOnLine(399))
        }
    }

    private fun lineStarts(s: CharSequence): IntArray {
        val out = ArrayList<Int>()
        out.add(0)
        for (i in s.indices) if (s[i] == '\n') out.add(i + 1)
        return out.toIntArray()
    }
}
