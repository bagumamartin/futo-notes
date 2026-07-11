package com.futo.notes.editor

import android.text.style.AbsoluteSizeSpan
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan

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
