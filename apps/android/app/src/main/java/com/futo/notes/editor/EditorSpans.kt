package com.futo.notes.editor

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Typeface
import android.text.TextPaint
import android.text.style.MetricAffectingSpan
import android.text.style.AbsoluteSizeSpan
import android.text.style.BackgroundColorSpan
import android.text.style.CharacterStyle
import android.text.style.ForegroundColorSpan
import android.text.style.LeadingMarginSpan
import android.text.style.LineBackgroundSpan
import android.text.style.LineHeightSpan
import android.text.style.RelativeSizeSpan
import android.text.style.ReplacementSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan
import android.text.style.UnderlineSpan
import uniffi.futo_notes_ffi.TextAlign
import uniffi.futo_notes_ffi.SyntaxClass
import uniffi.futo_notes_ffi.CodePos

/**
 * Marker interface for every span the native editor adapter applies. The
 * restyle pass (NativeEditorView.flush) removes ALL [FutoSpan]s overlapping a
 * damaged line before reapplying the engine's decor for that line — so the
 * line's attributes are always recomputed from scratch (the direct analog of
 * iOS's `applyLine` resetting attributes per line). Every span the adapter
 * adds MUST be one of these subclasses, or it will leak across restyles.
 *
 * These are trivial subclasses of the platform spans; the marker interface is
 * the only addition (Android's built-in spans are final-ish value types with
 * no shared tag we could filter on otherwise).
 */
interface FutoSpan

class FutoStyleSpan(style: Int) : StyleSpan(style), FutoSpan

class FutoStrikeSpan : StrikethroughSpan(), FutoSpan

class FutoUnderlineSpan : UnderlineSpan(), FutoSpan

class FutoMonoSpan : TypefaceSpan("monospace"), FutoSpan

class FutoFgSpan(color: Int) : ForegroundColorSpan(color), FutoSpan

class FutoBgSpan(color: Int) : BackgroundColorSpan(color), FutoSpan

/** Paint-plan marker for CM6 inline-code geometry. NativeEditorView draws the
 * rounded, padded background before TextView draws glyphs, so source offsets
 * and caret movement remain fully native (unlike a ReplacementSpan). */
class FutoInlineCodeSpan(
    val backgroundColor: Int,
    val horizontalPaddingPx: Float,
    val verticalPaddingPx: Float,
    val radiusPx: Float,
) : CharacterStyle(), FutoSpan {
    override fun updateDrawState(tp: TextPaint) = Unit
}

/** Exact CM6 visual line box. This is paragraph-scoped (including the newline)
 * so blank Markdown rows retain the same rhythm as visible body rows. */
class FutoExactLineHeightSpan(val heightPx: Int) : LineHeightSpan.WithDensity, FutoSpan {
    override fun chooseHeight(
        text: CharSequence,
        start: Int,
        end: Int,
        spanstartv: Int,
        lineHeight: Int,
        fm: Paint.FontMetricsInt,
        paint: TextPaint,
    ) = adjust(fm)

    override fun chooseHeight(
        text: CharSequence,
        start: Int,
        end: Int,
        spanstartv: Int,
        lineHeight: Int,
        fm: Paint.FontMetricsInt,
    ) = adjust(fm)

    private fun adjust(fm: Paint.FontMetricsInt) {
        val target = heightPx.coerceAtLeast(1)
        val center = (fm.ascent + fm.descent) / 2
        fm.ascent = center - target / 2
        fm.descent = fm.ascent + target
        fm.top = fm.ascent
        fm.bottom = fm.descent
        fm.leading = 0
    }
}

class FutoSyntaxSpan(
    val tokenClass: SyntaxClass,
    color: Int,
) : ForegroundColorSpan(color), FutoSpan

class FutoSizeSpan(proportion: Float) : RelativeSizeSpan(proportion), FutoSpan

class FutoTypefaceSpan(val font: Typeface) : MetricAffectingSpan(), FutoSpan {
    override fun updateDrawState(tp: TextPaint) { tp.typeface = font }
    override fun updateMeasureState(tp: TextPaint) { tp.typeface = font }
}

/** CM6-equivalent fenced-code geometry: 0-height fence rows; a 0.88em,
 * 1.55-line-height content block inset 24dp; 24dp cap padding; rounded block
 * background; and the language label painted into the first row's cap. */
class FutoCodeBlockSpan(
    val position: CodePos,
    private val backgroundColor: Int,
    private val markerColor: Int,
    val languageLabel: String?,
    density: Float,
    private val bodyTextSizePx: Float,
) : LeadingMarginSpan, LineHeightSpan.WithDensity, LineBackgroundSpan, FutoSpan {
    val topPaddingPx: Float =
        if (position == CodePos.SINGLE || position == CodePos.FIRST) 24f * density else 0f
    val bottomPaddingPx: Float =
        if (position == CodePos.SINGLE || position == CodePos.LAST) 24f * density else 0f
    val isCollapsedFence: Boolean =
        position == CodePos.OPENING_FENCE || position == CodePos.CLOSING_FENCE
    private val indentPx = (24f * density).toInt()
    private val radiusPx = 6f * density
    private val labelInsetPx = 20f * density
    private val labelTopPx = 16f * density

    override fun getLeadingMargin(first: Boolean): Int = if (isCollapsedFence) 0 else indentPx

    override fun drawLeadingMargin(
        canvas: Canvas,
        paint: Paint,
        x: Int,
        dir: Int,
        top: Int,
        baseline: Int,
        bottom: Int,
        text: CharSequence,
        start: Int,
        end: Int,
        first: Boolean,
        layout: android.text.Layout,
    ) = Unit

    override fun chooseHeight(
        text: CharSequence,
        start: Int,
        end: Int,
        spanstartv: Int,
        lineHeight: Int,
        fm: Paint.FontMetricsInt,
        paint: TextPaint,
    ) = adjustHeight(fm)

    override fun chooseHeight(
        text: CharSequence,
        start: Int,
        end: Int,
        spanstartv: Int,
        lineHeight: Int,
        fm: Paint.FontMetricsInt,
    ) = adjustHeight(fm)

    private fun adjustHeight(fm: Paint.FontMetricsInt) {
        if (isCollapsedFence) {
            fm.top = 0
            fm.ascent = 0
            fm.descent = 0
            fm.bottom = 0
            fm.leading = 0
            return
        }
        val current = fm.descent - fm.ascent
        val target = (bodyTextSizePx * 0.88f * 1.55f).toInt().coerceAtLeast(1)
        val extra = (target - current).coerceAtLeast(0)
        fm.ascent -= extra / 2 + topPaddingPx.toInt()
        fm.top = fm.ascent
        fm.descent += extra - extra / 2 + bottomPaddingPx.toInt()
        fm.bottom = fm.descent
    }

    override fun drawBackground(
        canvas: Canvas,
        paint: Paint,
        left: Int,
        right: Int,
        top: Int,
        baseline: Int,
        bottom: Int,
        text: CharSequence,
        start: Int,
        end: Int,
        lineNumber: Int,
    ) {
        if (isCollapsedFence) return
        val oldColor = paint.color
        val oldStyle = paint.style
        val oldTextSize = paint.textSize
        val oldTypeface = paint.typeface
        paint.color = backgroundColor
        paint.style = Paint.Style.FILL
        val l = left.toFloat()
        val r = right.toFloat()
        val t = top.toFloat()
        val b = bottom.toFloat()
        when (position) {
            CodePos.SINGLE -> canvas.drawRoundRect(l, t, r, b, radiusPx, radiusPx, paint)
            CodePos.FIRST -> {
                canvas.drawRoundRect(l, t, r, b, radiusPx, radiusPx, paint)
                canvas.drawRect(l, (t + b) / 2f, r, b, paint)
            }
            CodePos.LAST -> {
                canvas.drawRoundRect(l, t, r, b, radiusPx, radiusPx, paint)
                canvas.drawRect(l, t, r, (t + b) / 2f, paint)
            }
            else -> canvas.drawRect(l, t, r, b, paint)
        }
        if ((position == CodePos.SINGLE || position == CodePos.FIRST) && !languageLabel.isNullOrEmpty()) {
            paint.color = markerColor
            paint.textSize = 14f * resourcesDensity(bodyTextSizePx)
            paint.typeface = Typeface.create(Typeface.DEFAULT, Typeface.BOLD)
            val width = paint.measureText(languageLabel)
            canvas.drawText(languageLabel, r - labelInsetPx - width, t + labelTopPx, paint)
        }
        paint.color = oldColor
        paint.style = oldStyle
        paint.textSize = oldTextSize
        paint.typeface = oldTypeface
    }

    private fun resourcesDensity(bodySize: Float): Float = bodySize / 18f
}

enum class FutoLinkKind { EXTERNAL, WIKILINK }

/** Semantic tap target stamped from the engine's data-url/data-wikilink
 * attributes. Paint remains owned by the ordinary foreground/underline
 * spans; this span only keeps activation data aligned with the text. */
class FutoLinkTargetSpan(
    val target: String,
    val kind: FutoLinkKind,
) : CharacterStyle(), FutoSpan {
    override fun updateDrawState(textPaint: TextPaint) = Unit
}

/** Indent only the marker-bearing first visual row of a nested list item.
 * Wrapped continuation rows deliberately return to the editor's left edge,
 * matching the shared editor contract instead of Android's usual hanging
 * list indent. */
class FutoListIndentSpan(private val firstLineMargin: Int) : LeadingMarginSpan, FutoSpan {
    override fun getLeadingMargin(first: Boolean): Int = if (first) firstLineMargin else 0

    override fun drawLeadingMargin(
        canvas: Canvas,
        paint: Paint,
        x: Int,
        dir: Int,
        top: Int,
        baseline: Int,
        bottom: Int,
        text: CharSequence,
        start: Int,
        end: Int,
        first: Boolean,
        layout: android.text.Layout,
    ) = Unit
}

/** Nested blockquote indentation plus one 2dp gutter bar for each level. */
class FutoQuoteSpan(
    val depth: Int,
    private val step: Int,
    val barColor: Int,
) : LeadingMarginSpan, FutoSpan {
    val margin: Int = depth * step

    override fun getLeadingMargin(first: Boolean): Int = margin

    override fun drawLeadingMargin(
        canvas: Canvas,
        paint: Paint,
        x: Int,
        dir: Int,
        top: Int,
        baseline: Int,
        bottom: Int,
        text: CharSequence,
        start: Int,
        end: Int,
        first: Boolean,
        layout: android.text.Layout,
    ) {
        val oldColor = paint.color
        val oldStyle = paint.style
        paint.color = barColor
        paint.style = Paint.Style.FILL
        val barWidth = (step * 2f / 16f).coerceAtLeast(1f)
        val barInset = step * 4f / 16f
        repeat(depth) { level ->
            val left = x.toFloat() + dir * (level * step + barInset)
            val right = left + dir * barWidth
            canvas.drawRect(
                minOf(left, right),
                top.toFloat(),
                maxOf(left, right),
                bottom.toFloat(),
                paint,
            )
        }
        paint.color = oldColor
        paint.style = oldStyle
    }
}

/**
 * Concealment (plan D5.1): the direct analog of iOS's 0.01pt concealed font.
 * The concealed characters STAY in the text (source == display), so caret math
 * needs no display map; they are shrunk to ~1px and painted transparent.
 * Whether this behaves acceptably around the caret/selection is one of the
 * experiment's open questions.
 */
class FutoConcealSpan : AbsoluteSizeSpan(1, /* dip = */ false), FutoSpan

// ════════════════════════════════════════════════════════════════════════
//  Widget ReplacementSpans (E4 — table + inline image, criterion P0-5)
//
//  Widgets render as ReplacementSpans, NOT overlay views: iOS learned the hard
//  way that overlay UIViews cost 1.5s/keystroke repositioning (POC verdict P5).
//  A ReplacementSpan draws inside the line's own vertical band, scrolls with the
//  text for free, and — crucially — the concealed source characters STAY in the
//  Editable (source == display), so caret math, editing, and the engine mirror
//  all operate on the raw markdown underneath. When the engine reveals the
//  widget's line (caret enters), the FutoSpan reset drops the span and the raw
//  `![](...)` / `| a | b |` source shows through for editing.
// ════════════════════════════════════════════════════════════════════════

/**
 * A block image: draws a pre-decoded, pre-scaled [bitmap] over the widget's
 * source range (`![alt](src)`). One line, top-aligned, its own height. The
 * bitmap is decoded + scaled by the view (off the draw path) and cached; a
 * missing file never reaches here (the view falls back to raw source instead).
 */
class FutoImageSpan(private val bitmap: Bitmap) : ReplacementSpan(), FutoSpan {
    override fun getSize(
        paint: Paint,
        text: CharSequence?,
        start: Int,
        end: Int,
        fm: Paint.FontMetricsInt?,
    ): Int {
        fm?.let {
            it.ascent = -bitmap.height
            it.top = it.ascent
            it.descent = 0
            it.bottom = 0
        }
        return bitmap.width
    }

    override fun draw(
        canvas: Canvas,
        text: CharSequence?,
        start: Int,
        end: Int,
        x: Float,
        top: Int,
        y: Int,
        bottom: Int,
        paint: Paint,
    ) {
        canvas.drawBitmap(bitmap, x, top.toFloat(), null)
    }
}

/**
 * A short text glyph drawn over an inline list/label marker range: the bullet
 * dot (`•`/`◦`/`▪`), the ordered-list number label (`N. `), or a fenced-code
 * language label (`JavaScript`). The concealed source (`-`, `2. `, ` ```js `)
 * stays in the Editable underneath — revealing the line (caret enters) drops
 * the widget and shows the raw marker for editing. The engine chooses the glyph
 * string ([WidgetKind.display_text]); Kotlin only paints it (D1).
 */
class FutoGlyphSpan(
    val glyph: String,
    private val color: Int,
    private val bold: Boolean = false,
) : ReplacementSpan(), FutoSpan {
    // Derived paint is built once (text size is constant for the lines these
    // appear on) and reused — getSize/draw are on the scroll hot path, so they
    // must not allocate per call.
    private var derived: TextPaint? = null

    private fun paintFor(base: Paint): TextPaint =
        derived ?: TextPaint(base).apply {
            color = this@FutoGlyphSpan.color
            if (bold) typeface = Typeface.create(typeface, Typeface.BOLD)
        }.also { derived = it }

    override fun getSize(
        paint: Paint,
        text: CharSequence?,
        start: Int,
        end: Int,
        fm: Paint.FontMetricsInt?,
    ): Int = paintFor(paint).measureText(glyph).toInt().coerceAtLeast(1)

    override fun draw(
        canvas: Canvas,
        text: CharSequence?,
        start: Int,
        end: Int,
        x: Float,
        top: Int,
        y: Int,
        bottom: Int,
        paint: Paint,
    ) {
        canvas.drawText(glyph, x, y.toFloat(), paintFor(paint))
    }
}

/** The shared engine's collapsed wikilink label substitution. A resolved
 * `[[Roadmap]]` can display `Projects/Roadmap` when that is the shortest
 * unique suffix, while the raw target remains in the Editable underneath. */
class FutoWikilinkDisplaySpan(
    val display: String,
    private val color: Int,
) : ReplacementSpan(), FutoSpan {
    val usesDashedUnderline: Boolean = true
    private var dashEffect: DashPathEffect? = null
    override fun getSize(
        paint: Paint,
        text: CharSequence?,
        start: Int,
        end: Int,
        fm: Paint.FontMetricsInt?,
    ): Int = paint.measureText(display).toInt().coerceAtLeast(1)

    override fun draw(
        canvas: Canvas,
        text: CharSequence?,
        start: Int,
        end: Int,
        x: Float,
        top: Int,
        y: Int,
        bottom: Int,
        paint: Paint,
    ) {
        val original = paint.color
        val originalUnderline = paint.isUnderlineText
        val originalEffect = paint.pathEffect
        val originalStrokeWidth = paint.strokeWidth
        paint.color = color
        paint.isUnderlineText = false
        canvas.drawText(display, x, y.toFloat(), paint)
        paint.color = (color and 0x00FF_FFFF) or (0x59 shl 24)
        paint.strokeWidth = maxOf(1f, paint.textSize * 0.055f)
        paint.pathEffect = dashEffect ?: DashPathEffect(
            floatArrayOf(paint.textSize * 0.22f, paint.textSize * 0.16f), 0f,
        ).also { dashEffect = it }
        val underlineY = y + paint.textSize * 0.12f
        canvas.drawLine(x, underlineY, x + paint.measureText(display), underlineY, paint)
        paint.color = original
        paint.isUnderlineText = originalUnderline
        paint.pathEffect = originalEffect
        paint.strokeWidth = originalStrokeWidth
    }
}

/**
 * A task checkbox drawn over the whole `- [ ] `/`- [x] ` marker run: a rounded
 * square, filled + ticked when checked. Its width reserves the box plus a gap
 * so the task text starts just after it (the analog of the engine's `paint_text`
 * "    " reservation). Drawn, not a Unicode glyph, so it renders identically on
 * every device font. The source markers stay in the Editable (reveal → raw).
 */
class FutoCheckboxSpan(
    private val checked: Boolean,
    private val boxColor: Int,
    private val checkColor: Int,
) : ReplacementSpan(), FutoSpan {
    // Paints/geometry objects are reused across draws (scroll hot path) — only
    // their size-dependent fields are set per draw.
    private val boxPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = if (checked) Paint.Style.FILL else Paint.Style.STROKE
        color = boxColor
    }
    private val tickPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = checkColor
        strokeCap = Paint.Cap.ROUND
    }
    private val rect = android.graphics.RectF()
    private val tick = android.graphics.Path()

    override fun getSize(
        paint: Paint,
        text: CharSequence?,
        start: Int,
        end: Int,
        fm: Paint.FontMetricsInt?,
    ): Int {
        val fmi = paint.fontMetrics
        val box = (fmi.descent - fmi.ascent) * BOX_FRACTION
        return (box + box * GAP_FRACTION).toInt().coerceAtLeast(1)
    }

    override fun draw(
        canvas: Canvas,
        text: CharSequence?,
        start: Int,
        end: Int,
        x: Float,
        top: Int,
        y: Int,
        bottom: Int,
        paint: Paint,
    ) {
        val fmi = paint.fontMetrics
        val box = (fmi.descent - fmi.ascent) * BOX_FRACTION
        // Vertically center the box on the line's text band.
        val bt = top + (bottom - top - box) / 2f
        val r = box * 0.2f
        rect.set(x, bt, x + box, bt + box)
        if (checked) {
            boxPaint.strokeWidth = maxOf(2f, box * 0.08f)
            canvas.drawRoundRect(rect, r, r, boxPaint)
            tickPaint.strokeWidth = maxOf(2.5f, box * 0.12f)
            tick.rewind()
            tick.moveTo(x + box * 0.24f, bt + box * 0.52f)
            tick.lineTo(x + box * 0.42f, bt + box * 0.70f)
            tick.lineTo(x + box * 0.76f, bt + box * 0.30f)
            canvas.drawPath(tick, tickPaint)
        } else {
            boxPaint.strokeWidth = maxOf(2f, box * 0.08f)
            canvas.drawRoundRect(rect, r, r, boxPaint)
        }
    }

    private companion object {
        const val BOX_FRACTION = 0.72f
        const val GAP_FRACTION = 0.55f
    }
}

/**
 * A horizontal rule drawn over a whole thematic-break line (`---`/`***`). The
 * source stays in the Editable (reveal → raw markers); a thin centered rule is
 * painted across the content width.
 */
class FutoHrSpan(private val width: Float, private val color: Int) : ReplacementSpan(), FutoSpan {
    private val rule = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        color = this@FutoHrSpan.color
    }

    override fun getSize(
        paint: Paint,
        text: CharSequence?,
        start: Int,
        end: Int,
        fm: Paint.FontMetricsInt?,
    ): Int = width.toInt().coerceAtLeast(1)

    override fun draw(
        canvas: Canvas,
        text: CharSequence?,
        start: Int,
        end: Int,
        x: Float,
        top: Int,
        y: Int,
        bottom: Int,
        paint: Paint,
    ) {
        val mid = (top + bottom) / 2f
        rule.strokeWidth = maxOf(2f, (bottom - top) * 0.05f)
        canvas.drawLine(x, mid, x + width, mid, rule)
    }
}

/** Which grid row a [FutoTableRowSpan] paints. */
enum class TableRowKind { HEADER, SEPARATOR, BODY }

/**
 * Per-table geometry, measured ONCE from the TableFirst line's full `TableData`
 * and shared by every row span of the table (the "per-table measure object keyed
 * by the TableFirst line" — one measure pass, not one per row). Column widths are
 * the max measured cell width per column (header + all body rows), so the grid
 * lines up even though each row is a separate one-line span.
 */
class TableMetrics(
    val colWidths: FloatArray,
    val alignments: List<TextAlign>,
    val rowHeight: Float,
    val separatorHeight: Float,
    val cellPadH: Float,
    val viewportWidth: Float,
    val totalWidth: Float,
    val headerBg: Int,
    val alternateRowBg: Int,
    val border: Int,
    val bodyPaint: TextPaint,
    val headerPaint: TextPaint,
) {
    var scrollOffset: Float = 0f
        private set

    val scrollRange: Float get() = (totalWidth - viewportWidth).coerceAtLeast(0f)

    fun scrollBy(distance: Float) = scrollTo(scrollOffset + distance)

    fun scrollTo(offset: Float) {
        scrollOffset = offset.coerceIn(0f, scrollRange)
    }
}

/**
 * One row of a rendered table grid. Each covers exactly ONE document line
 * (header, the `|---|` separator, or a body row), sidestepping Android's broken
 * multi-line ReplacementSpan behaviour. Cells, borders, and per-column alignment
 * are drawn onto the canvas; the header row is shaded + bold.
 */
class FutoTableRowSpan(
    private val metrics: TableMetrics,
    private val cells: List<String>,
    private val kind: TableRowKind,
    val bodyRowIndex: Int = -1,
) : ReplacementSpan(), FutoSpan {

    val isEditableRow: Boolean get() = kind != TableRowKind.SEPARATOR
    val columnCount: Int get() = metrics.colWidths.size
    val hasHorizontalOverflow: Boolean get() = metrics.scrollRange > 0f
    val naturalWidthForTesting: Float get() = metrics.totalWidth
    val viewportWidthForTesting: Float get() = metrics.viewportWidth
    val scrollRangeForTesting: Float get() = metrics.scrollRange
    val scrollOffsetForTesting: Float get() = metrics.scrollOffset

    fun scrollBy(distance: Float) = metrics.scrollBy(distance)
    fun scrollTo(offset: Float) = metrics.scrollTo(offset)
    fun scrollByForTesting(distance: Float) = scrollBy(distance)

    fun columnAt(localX: Float): Int? {
        if (!isEditableRow || localX < 0f || localX > metrics.viewportWidth) return null
        val contentX = localX + metrics.scrollOffset
        var edge = 0f
        for (column in metrics.colWidths.indices) {
            edge += metrics.colWidths[column]
            if (contentX <= edge) return column
        }
        return null
    }

    fun columnLeft(column: Int): Float =
        metrics.colWidths.take(column).sum() - metrics.scrollOffset

    fun columnWidth(column: Int): Float = metrics.colWidths.getOrNull(column) ?: 0f

    fun alignmentAt(column: Int): TextAlign =
        metrics.alignments.getOrNull(column) ?: TextAlign.LEFT

    override fun getSize(
        paint: Paint,
        text: CharSequence?,
        start: Int,
        end: Int,
        fm: Paint.FontMetricsInt?,
    ): Int {
        val h = if (kind == TableRowKind.SEPARATOR) metrics.separatorHeight else metrics.rowHeight
        fm?.let {
            it.ascent = -h.toInt()
            it.top = it.ascent
            it.descent = 0
            it.bottom = 0
        }
        return metrics.viewportWidth.toInt()
    }

    override fun draw(
        canvas: Canvas,
        text: CharSequence?,
        start: Int,
        end: Int,
        x: Float,
        top: Int,
        y: Int,
        bottom: Int,
        paint: Paint,
    ) {
        val t = top.toFloat()
        val b = bottom.toFloat()
        val checkpoint = canvas.save()
        canvas.clipRect(x, t, x + metrics.viewportWidth, b)
        canvas.translate(-metrics.scrollOffset, 0f)
        val stroke = Paint().apply {
            color = metrics.border
            style = Paint.Style.STROKE
            strokeWidth = 1f
            isAntiAlias = true
        }
        if (kind == TableRowKind.SEPARATOR) {
            // A thin full-width rule between the header and the body rows.
            val mid = (t + b) / 2f
            canvas.drawLine(x, mid, x + metrics.totalWidth, mid, stroke)
            canvas.restoreToCount(checkpoint)
            return
        }
        val cellPaint = if (kind == TableRowKind.HEADER) metrics.headerPaint else metrics.bodyPaint
        val fmi = cellPaint.fontMetrics
        val baseline = t + (b - t - (fmi.descent - fmi.ascent)) / 2f - fmi.ascent
        var cx = x
        for (i in metrics.colWidths.indices) {
            val w = metrics.colWidths[i]
            if (kind == TableRowKind.HEADER) {
                val bg = Paint().apply { color = metrics.headerBg; style = Paint.Style.FILL }
                canvas.drawRect(cx, t, cx + w, b, bg)
            } else if (bodyRowIndex % 2 == 1) {
                val bg = Paint().apply { color = metrics.alternateRowBg; style = Paint.Style.FILL }
                canvas.drawRect(cx, t, cx + w, b, bg)
            }
            canvas.drawRect(cx, t, cx + w, b, stroke)
            val cell = cells.getOrNull(i).orEmpty()
            if (cell.isNotEmpty()) {
                val textW = cellPaint.measureText(cell)
                val tx = when (metrics.alignments.getOrNull(i)) {
                    TextAlign.RIGHT -> cx + w - metrics.cellPadH - textW
                    TextAlign.CENTER -> cx + (w - textW) / 2f
                    else -> cx + metrics.cellPadH
                }
                canvas.drawText(cell, tx, baseline, cellPaint)
            }
            cx += w
        }
        canvas.restoreToCount(checkpoint)
    }
}
