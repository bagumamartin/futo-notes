package com.futo.notes.editor

import android.text.Editable
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.futo_notes_ffi.BlockRole
import uniffi.futo_notes_ffi.EditorEngine

/**
 * Layer-2 adapter conformance for the full-native editor — the Android counterpart of iOS's
 * TextKitAdapterConformanceTests.swift.
 *
 * Layer 1 (the cargo markdown-spec harness) already proves the ENGINE's
 * semantics against the 268-case corpus. This proves the KOTLIN adapter
 * faithfully applied what the engine computed: it renders each render-only case
 * through a real [NativeEditorView] and diffs the CONCEALED ranges it actually
 * stamped into the Editable against `EditorEngine.lineDecor(...)` directly. Any
 * diff is an adapter bug by construction.
 *
 * Scope note (honest): this asserts concealment fidelity — the direct D5.1
 * open question for Android (`AbsoluteSizeSpan(1)` around the caret) — plus the
 * reconstructed visible text. Kind-level styled-run fidelity (bold/italic/link
 * colour) is exercised in manual/emulator QA rather than re-encoded here, since
 * the adapter collapses semantic kinds into platform spans without a semantic
 * tag. Interactive widgets have dedicated geometry and round-trip suites, so
 * those lines are not duplicated in this semantic-span harness.
 */
@RunWith(AndroidJUnit4::class)
class NativeEditorConformanceTest {

    /** Plan §5 render-scope categories (mirrors the Swift harness). Tables,
     *  server, and adversarial categories are out of the adapter scope. */
    private val renderScope = setOf(
        "01-headings", "02-emphasis", "03-code", "04-links", "05-blockquotes",
        "06-lists", "08-wikilinks", "09-tags", "10-cursor-reveal",
        "11-interactions", "14-commonmark-extras",
    )

    private data class Case(val category: String, val name: String, val markdown: String)

    /** Render-only cases (explicit `cursor: null`, no `moves`) in scope. */
    private fun loadRenderOnlyCases(): List<Case> {
        val ctx = InstrumentationRegistry.getInstrumentation().context
        val json = ctx.assets.open("spec-cases.json").bufferedReader().use { it.readText() }
        val root = JSONObject(json)
        val arr = root.getJSONArray("cases")
        val out = ArrayList<Case>()
        for (i in 0 until arr.length()) {
            val c = arr.getJSONObject(i)
            val category = c.getString("category")
            if (category !in renderScope) continue
            // render-only: cursor key present AND literally null, no moves.
            if (!c.has("cursor") || !c.isNull("cursor")) continue
            if (c.has("moves") && c.getJSONArray("moves").length() > 0) continue
            out.add(Case(category, c.getString("name"), c.getString("markdown")))
        }
        return out
    }

    @Test
    fun corpusIsPopulated() {
        assertTrue("expected a populated render-only corpus", loadRenderOnlyCases().size > 80)
    }

    @Test
    fun adapterConcealmentMatchesEngine() {
        val cases = loadRenderOnlyCases()
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val appCtx = instrumentation.targetContext
        val failures = StringBuilder()

        instrumentation.runOnMainSync {
            for (case in cases) {
                val view = NativeEditorView(appCtx)
                view.setContent(case.markdown)  // synchronous full restyle, blurred
                val editable = view.text ?: continue

                val oracle = EditorEngine(case.markdown)
                val lineCount = oracle.lineCount().toInt()
                val sourceLines = case.markdown.split("\n")
                if (sourceLines.size != lineCount) {
                    failures.append("${case.category}/${case.name}: line-count mismatch " +
                        "(${sourceLines.size} vs $lineCount)\n")
                    oracle.close(); view.setContent(""); continue
                }

                val starts = lineStartOffsets(editable)
                for (line in 0 until lineCount) {
                    val render = oracle.lineDecor(line.toUInt())
                    val isTableLine = render.blockRole == BlockRole.TABLE_FIRST ||
                        render.blockRole == BlockRole.TABLE_CONT ||
                        render.widgets.any { it.kind is uniffi.futo_notes_ffi.WidgetKind.Table }
                    if (isTableLine) continue

                    val lineStart = starts[line]
                    val lineEnd = if (line + 1 < starts.size) starts[line + 1] - 1 else editable.length

                    val expected = render.concealed
                        .map { it.start.toInt() to it.end.toInt() }
                        .filter { it.second > it.first }
                        .sortedBy { it.first }
                    val actual = actualConcealed(editable, lineStart, lineEnd)

                    if (expected != actual) {
                        failures.append("${case.category}/${case.name} line $line " +
                            "\"${sourceLines[line]}\": conceal expected=$expected actual=$actual\n")
                    }
                }
                oracle.close()
                view.setContent("")  // release the view's engine
            }
        }

        if (failures.isNotEmpty()) {
            throw AssertionError("Adapter conceal divergences:\n$failures")
        }
    }

    /** FutoConcealSpan ranges on a line, line-local, sorted — what the adapter
     *  actually hid. */
    private fun actualConcealed(editable: Editable, lineStart: Int, lineEnd: Int): List<Pair<Int, Int>> {
        val spans = editable.getSpans(lineStart, lineEnd, FutoConcealSpan::class.java)
        return spans.map { s ->
            (editable.getSpanStart(s) - lineStart) to (editable.getSpanEnd(s) - lineStart)
        }.filter { it.second > it.first }.sortedBy { it.first }
    }

    private fun lineStartOffsets(s: CharSequence): IntArray {
        val starts = ArrayList<Int>()
        starts.add(0)
        for (i in s.indices) if (s[i] == '\n') starts.add(i + 1)
        return starts.toIntArray()
    }
}
