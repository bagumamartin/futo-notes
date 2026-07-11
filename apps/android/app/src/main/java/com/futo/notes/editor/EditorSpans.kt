package com.futo.notes.editor

import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.text.TextPaint
import android.text.style.AbsoluteSizeSpan
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.text.style.ReplacementSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan
import uniffi.futo_notes_ffi.TextAlign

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

class FutoMonoSpan : TypefaceSpan("monospace"), FutoSpan

class FutoFgSpan(color: Int) : ForegroundColorSpan(color), FutoSpan

class FutoBgSpan(color: Int) : BackgroundColorSpan(color), FutoSpan

class FutoSizeSpan(proportion: Float) : RelativeSizeSpan(proportion), FutoSpan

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
    val totalWidth: Float,
    val headerBg: Int,
    val border: Int,
    val bodyPaint: TextPaint,
    val headerPaint: TextPaint,
)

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
) : ReplacementSpan(), FutoSpan {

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
        return metrics.totalWidth.toInt()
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
    }
}
