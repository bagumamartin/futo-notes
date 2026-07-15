package com.futo.notes.editor

import android.graphics.Bitmap
import android.content.ClipData
import android.content.ClipDescription
import android.net.Uri
import android.text.style.LeadingMarginSpan
import android.view.View
import android.view.ViewGroup
import androidx.core.content.res.ResourcesCompat
import androidx.core.view.ViewCompat
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import com.futo.notes.R
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.futo_notes_ffi.BlockRole
import uniffi.futo_notes_ffi.WidgetKind
import uniffi.futo_notes_ffi.hashText
import java.io.File
import java.io.FileOutputStream

/**
 * Widget-fidelity + editing round-trip for the full-native editor: the Kotlin
 * adapter renders image + table widgets as native spans
 * exactly where the engine reports them, and does tapping a widget line reveal
 * its raw source so it can be edited through the ordinary mirror loop?
 *
 * The engine remains the semantic authority: Kotlin parses no pipes or
 * `![](...)`. Reveal is the engine's doing (region-scoped for tables) — these
 * tests prove the adapter honours it, not that the adapter re-implements it.
 */
@RunWith(AndroidJUnit4::class)
class NativeEditorWidgetTest {

    @Test
    fun externalSyncAdoptPreservesSelection() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("one two three\nfour")
            view.setSelection(4, 7)
            view.applyExternalContent("prefix\none two three\nfour")

            assertEquals(4, view.selectionStart)
            assertEquals(7, view.selectionEnd)
            assertEquals(view.engineForTesting!!.text(), view.text.toString())
        }
    }

    @Test
    fun talkBackReadsRenderedSemanticsAndCanToggleACheckbox() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("# Heading\n- [ ] task")
            val provider = ViewCompat.getAccessibilityNodeProvider(view)
                ?: throw AssertionError("native editor has no semantic accessibility provider")
            val heading = view.accessibilityNodeForTesting(0)
            val task = view.accessibilityNodeForTesting(1)

            assertEquals("Heading", heading.contentDescription)
            assertTrue(heading.isHeading)
            assertEquals("task", task.contentDescription)
            assertTrue(task.isCheckable)
            assertTrue(!task.isChecked)
            assertTrue(view.performAccessibilityClickForTesting(1))
            assertTrue(view.text.toString().contains("- [x] task"))
        }
    }

    @Test
    fun tableCellEditorUsesSharedCellAndRowPlans() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("| A | B |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |")

            assertTrue(view.commitTableCellForTesting(0, 0, 1, "rocket | 🚀"))
            assertTrue(view.text.toString().contains("| 1 | rocket \\| 🚀 |"))
            assertTrue(view.insertTableRowForTesting(0, 1))
            assertEquals(
                "| A | B |\n| --- | --- |\n| 1 | rocket \\| 🚀 |\n|  |  |\n| 3 | 4 |",
                view.text.toString(),
            )
            assertEquals(view.engineForTesting!!.text(), view.text.toString())
        }
    }

    @Test
    fun wideTableKeepsCm6NaturalWidthAndScrollsEveryRowTogether() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.layoutParams = ViewGroup.LayoutParams(320, 600)
            view.measure(
                View.MeasureSpec.makeMeasureSpec(320, View.MeasureSpec.EXACTLY),
                View.MeasureSpec.makeMeasureSpec(600, View.MeasureSpec.EXACTLY),
            )
            view.layout(0, 0, 320, 600)
            view.setContent(
                "| A very long first column | Another very long column | Third wide column |\n" +
                    "| --- | --- | --- |\n" +
                    "| alpha alpha alpha | beta beta beta | gamma gamma gamma |",
            )

            val rows = view.text!!.getSpans(0, view.text!!.length, FutoTableRowSpan::class.java)
            assertEquals(3, rows.size)
            assertTrue(rows.first().naturalWidthForTesting > rows.first().viewportWidthForTesting)
            assertTrue(rows.first().scrollRangeForTesting > 0f)

            rows.first().scrollByForTesting(96f)
            assertEquals(1, rows.map { it.scrollOffsetForTesting }.distinct().size)
            assertTrue(rows.all { it.scrollOffsetForTesting > 0f })
        }
    }

    @Test
    fun typingOpenWikilinkShowsNativeRowsAndCommitsFullPath() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("see [[road")
            view.setNoteIds(listOf("Projects/Roadmap", "Inbox"))
            view.setSelection(10)

            assertEquals(listOf("Roadmap"), view.completionLabelsForTesting)
            assertTrue(view.commitWikilinkCompletionForTesting(0))
            assertEquals("see [[Projects/Roadmap]]", view.text.toString())
            assertEquals(view.engineForTesting!!.textHash(), hashText(view.text.toString()))
        }
    }

    @Test
    fun resolvedWikilinkUsesEngineDisplaySubstitutionAndRemainsClickable() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("see [[Projects/Roadmap]]")
            view.setNoteIds(listOf("Projects/Roadmap", "Inbox"))

            val editable = view.text!!
            val widget = view.engineForTesting!!.lineDecor(0u).widgets.single {
                it.kind is WidgetKind.WikilinkDisplay
            }
            val start = widget.start.toInt()
            val end = widget.end.toInt()
            val substitutions = editable.getSpans(
                start,
                end,
                FutoWikilinkDisplaySpan::class.java,
            )
            assertEquals(1, substitutions.size)
            assertEquals("Roadmap", substitutions.single().display)
            assertTrue(substitutions.single().usesDashedUnderline)
            assertEquals(start, editable.getSpanStart(substitutions.single()))
            assertEquals(end, editable.getSpanEnd(substitutions.single()))

            var opened: String? = null
            view.onOpenNote = { opened = it }
            assertTrue(view.activateLinkAtOffsetForTesting(start))
            assertEquals("Projects/Roadmap", opened)
        }
    }

    @Test
    fun fencedCodeUsesSharedSyntaxTokenRanges() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("```rust\nlet rocket = \"🚀\"; // launch\n```")
            val editable = view.text!!
            val render = view.engineForTesting!!.lineDecor(1u)
            val start = lineStarts(editable)[1]

            assertTrue(render.syntaxSpans.isNotEmpty())
            for (token in render.syntaxSpans) {
                val spans = editable.getSpans(
                    start + token.start.toInt(),
                    start + token.end.toInt(),
                    FutoSyntaxSpan::class.java,
                ).filter { it.tokenClass == token.`class` }
                assertEquals("${token.`class`} has one matching paint span", 1, spans.size)
                assertEquals(start + token.start.toInt(), editable.getSpanStart(spans.single()))
                assertEquals(start + token.end.toInt(), editable.getSpanEnd(spans.single()))
            }
        }
    }

    @Test
    fun fencedCodeUsesCm6GeometryAndLanguageLabelInsteadOfAPlainTextLine() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("```rust\nlet answer = 42\n```")
            val editable = view.text!!
            val starts = lineStarts(editable)
            val opening = editable.getSpans(
                starts[0], starts[1] - 1, FutoCodeBlockSpan::class.java,
            ).single()
            val content = editable.getSpans(
                starts[1], starts[2] - 1, FutoCodeBlockSpan::class.java,
            ).single()

            assertTrue("opening fence collapses", opening.isCollapsedFence)
            assertEquals("Rust", content.languageLabel)
            assertEquals(24f * ctx.resources.displayMetrics.density, content.topPaddingPx, 0.01f)
            assertEquals(24f * ctx.resources.displayMetrics.density, content.bottomPaddingPx, 0.01f)
            assertTrue(
                "language is painted by the block span, not laid out as a source-line glyph",
                editable.getSpans(0, editable.length, FutoGlyphSpan::class.java)
                    .none { it.glyph == "Rust" },
            )
        }
    }

    @Test
    fun inlineTagsMatchCm6AccentTextWithoutAnExtraBackgroundPill() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("hello #project")
            val editable = view.text!!
            val tag = editable.toString().indexOf("#project")
            assertTrue(editable.getSpans(tag, tag + 8, FutoFgSpan::class.java).isNotEmpty())
            assertTrue(editable.getSpans(tag, tag + 8, FutoBgSpan::class.java).isEmpty())
        }
    }

    @Test
    fun inlineCodeUsesRoundedCm6GeometryWithoutBecomingAReplacementSpan() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("before `inline code` after")
            val editable = view.text!!
            val start = editable.toString().indexOf("inline code")
            val spans = editable.getSpans(start, start + 11, FutoInlineCodeSpan::class.java)
            assertEquals(1, spans.size)
            val density = view.resources.displayMetrics.density
            assertEquals(6f * density, spans.single().horizontalPaddingPx, 0.01f)
            assertEquals(2f * density, spans.single().verticalPaddingPx, 0.01f)
            assertEquals(4f * density, spans.single().radiusPx, 0.01f)
            assertTrue(!android.text.style.ReplacementSpan::class.java.isInstance(spans.single()))
            assertTrue(editable.getSpans(start, start + 11, FutoBgSpan::class.java).isEmpty())
            assertEquals(
                android.graphics.Color.rgb(0xF2, 0x6B, 0x1F),
                editable.getSpans(start, start + 11, FutoFgSpan::class.java).single().foregroundColor,
            )
        }
    }

    @Test
    fun nestedBlockquotesIndentAndDrawOneGutterPerDepth() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("> outer\n> > nested")
            val editable = view.text!!
            val starts = lineStarts(editable)

            for ((line, depth) in listOf(0 to 1, 1 to 2)) {
                val end = if (line + 1 < starts.size) starts[line + 1] - 1 else editable.length
                val spans = editable.getSpans(starts[line], end, FutoQuoteSpan::class.java)
                assertEquals(1, spans.size)
                assertEquals(depth, spans.single().depth)
                assertEquals(
                    depth * (16 * view.resources.displayMetrics.density).toInt().toFloat(),
                    spans.single().margin.toFloat(),
                )
                assertEquals(android.graphics.Color.rgb(0xF2, 0x6B, 0x1F), spans.single().barColor)
                assertTrue(
                    editable.getSpans(starts[line], end, FutoStyleSpan::class.java)
                        .any { it.style == android.graphics.Typeface.ITALIC },
                )
            }
        }
    }

    @Test
    fun nativeTypographyAndReadingInsetsMatchTheEmbeddedEditor() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            val density = ctx.resources.displayMetrics.density
            val scaledDensity = density * ctx.resources.configuration.fontScale
            assertEquals(18f, view.textSize / scaledDensity, 0.01f)
            assertEquals((20 * density).toInt(), view.paddingLeft)
            assertEquals((20 * density).toInt(), view.paddingRight)
            assertEquals(ResourcesCompat.getFont(ctx, R.font.barlow_regular), view.typeface)

            view.setContent("body\n# h1\n## h2\n### h3\n#### h4\n##### h5\n###### h6")
            val editable = view.text!!
            val bodyHeight = editable.getSpans(
                0, 1, FutoExactLineHeightSpan::class.java,
            ).single()
            assertEquals((18f * 1.4f * scaledDensity).toInt(), bodyHeight.heightPx)
            val expected = mapOf("h1" to 28f / 18f, "h2" to 23f / 18f, "h3" to 20f / 18f,
                "h4" to 1f, "h5" to 16f / 18f, "h6" to 14f / 18f)
            for ((label, scale) in expected) {
                val at = editable.toString().indexOf(label)
                val span = editable.getSpans(at, at + 1, FutoSizeSpan::class.java).single()
                assertEquals("$label scale", scale, span.sizeChange, 0.001f)
                val lineHeight = editable.getSpans(
                    at, at + 1, FutoExactLineHeightSpan::class.java,
                ).single()
                val level = label.last().digitToInt()
                val expectedHeight = listOf(30.8f, 26.45f, 24f, 22.5f, 20.8f, 19.6f)[level - 1]
                assertEquals((expectedHeight * scaledDensity).toInt(), lineHeight.heightPx)
                assertEquals(
                    "$label uses the bundled CM6 heading face",
                    1,
                    editable.getSpans(at, at + 1, FutoTypefaceSpan::class.java).size,
                )
            }
            val h5 = editable.toString().indexOf("h5")
            val h6 = editable.toString().indexOf("h6")
            assertTrue(editable.getSpans(h5, h5 + 1, FutoFgSpan::class.java).isNotEmpty())
            assertTrue(editable.getSpans(h6, h6 + 1, FutoFgSpan::class.java).isNotEmpty())

            view.setContent("body\n\nnext")
            val blankHeight = view.text!!.getSpans(
                5, 6, FutoExactLineHeightSpan::class.java,
            ).single()
            assertEquals((18f * 1.7f * scaledDensity).toInt(), blankHeight.heightPx)
        }
    }

    @Test
    fun externalLinksCarryTheirUrlAndActivateTheShellCallback() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("visit [FUTO](https://futo.org) or https://example.com")
            val editable = view.text!!
            val spans = editable.getSpans(0, editable.length, FutoLinkTargetSpan::class.java)
            assertEquals(setOf("https://futo.org", "https://example.com"), spans.map { it.target }.toSet())
            assertEquals(
                2,
                editable.getSpans(0, editable.length, FutoUnderlineSpan::class.java).size,
            )

            val opened = mutableListOf<String>()
            view.onOpenUrl = { opened += it }
            assertTrue(view.activateLinkAtOffsetForTesting(editable.indexOf("FUTO")))
            assertEquals(listOf("https://futo.org"), opened)
        }
    }

    @Test
    fun contextMenuPasteRoutesClipboardImageUriToTheVaultCallback() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("before")
            val uri = Uri.parse("content://com.futo.notes.test/pasted.png")
            val clip = ClipData(
                ClipDescription("pasted image", arrayOf("image/png")),
                ClipData.Item(uri),
            )
            var received: Uri? = null
            view.onPasteImageUri = {
                received = it
                true
            }

            assertTrue(view.handleClipboardImageForTesting(clip))
            assertEquals(uri, received)
            assertEquals("before", view.text.toString())
        }
    }

    @Test
    fun nestedListIndentsOnlyItsFirstVisualLine() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("  - a nested list item long enough to wrap onto another visual line")
            val editable = view.text!!
            val spans = editable.getSpans(0, editable.length, LeadingMarginSpan::class.java)

            assertEquals("one paragraph indent", 1, spans.size)
            assertTrue("nested marker line keeps an indent", spans[0].getLeadingMargin(true) > 0)
            assertEquals("wrapped continuation returns to the left margin", 0, spans[0].getLeadingMargin(false))
        }
    }

    @Test
    fun headingScaleIsAppliedExactlyOnce() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("# Heading")
            val editable = view.text!!
            val heading = editable.toString().indexOf("Heading")
            val spans = editable.getSpans(heading, heading + 1, FutoSizeSpan::class.java)

            assertEquals("heading size must not compound line and inline scales", 1, spans.size)
        }
    }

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
                        widget.kind is WidgetKind.Number
                    val wantCheckbox = widget.kind is WidgetKind.Checkbox
                    if (wantGlyph) {
                        val spans = editable.getSpans(s, e, FutoGlyphSpan::class.java)
                        if (spans.size != 1 || editable.getSpanStart(spans[0]) != s || editable.getSpanEnd(spans[0]) != e) {
                            failures.append("line $line ${widget.kind}: glyph span mismatch over [$s,$e)\n")
                        } else if (widget.kind is WidgetKind.Bullet && !spans[0].glyph.endsWith(" ")) {
                            failures.append("line $line bullet: CM6 marker gap missing\n")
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
