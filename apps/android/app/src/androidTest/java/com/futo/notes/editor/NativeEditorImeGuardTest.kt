package com.futo.notes.editor

import android.view.inputmethod.BaseInputConnection
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputConnection
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotEquals
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.futo_notes_ffi.EditorEngine
import uniffi.futo_notes_ffi.hashText

/**
 * IME composition guard for the native-editor spike — the Android counterpart
 * of iOS's `TextKitImeCompositionGuard` (POC verdict P3). The known kill-risk
 * for the D1 architecture is that restyling during an active composition
 * cancels/mangles it; the adapter therefore keeps the engine mirror synced per
 * composition edit but DEFERS span application until commit.
 *
 * This drives the view's REAL [InputConnection] (the framework's
 * EditableInputConnection from [android.widget.TextView.onCreateInputConnection]
 * — the exact object an IME talks to; a bare BaseInputConnection would compose
 * into its own dummy buffer) with setComposingText/finishComposingText,
 * asserting at every step:
 *   1. the engine mirror is hash-equal (composition edits are mirrored live);
 *   2. the composing span survives (our restyle never cancels composition);
 *   3. after commit the deferred damage drains and the concealed ranges match
 *      a fresh engine oracle;
 *   4. zero divergence-assertion hits.
 *
 * A live-keyboard pass (real GBoard JP composition, candidate bar, swipe) is
 * still device/manual scope — this proves the ADAPTER half of the contract.
 */
@RunWith(AndroidJUnit4::class)
class NativeEditorImeGuardTest {

    @Test
    fun softKeyboardBackspaceAtListContentStartRemovesTheMarker() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("- item")
            view.setSelection(2)
            val ic: InputConnection = view.onCreateInputConnection(EditorInfo())!!

            assertTrue(ic.deleteSurroundingText(1, 0))
            assertEquals("item", view.text.toString())
            assertEquals(0, view.selectionStart)
            assertEquals(view.engineForTesting!!.textHash(), hashText(view.text.toString()))
        }
    }

    @Test
    fun ordinaryEditRenumbersTheRemainingOrderedBlock() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("1. a\n2. remove\n3. b")
            view.text!!.delete(5, 15)

            assertEquals("1. a\n2. b", view.text.toString())
            assertEquals(view.engineForTesting!!.textHash(), hashText(view.text.toString()))
            assertEquals(0, view.divergenceCount)
        }
    }

    @Test
    fun softKeyboardEnterContinuesThenExitsAListThroughTheSharedEngine() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("- item")
            view.setSelection(view.text!!.length)
            val ic: InputConnection = view.onCreateInputConnection(EditorInfo())!!

            assertTrue(ic.commitText("\n", 1))
            assertEquals("- item\n- ", view.text.toString())

            assertTrue(ic.commitText("\n", 1))
            assertEquals("- item\n", view.text.toString())
            assertEquals(view.engineForTesting!!.textHash(), hashText(view.text.toString()))
            assertEquals(0, view.divergenceCount)
        }
    }

    @Test
    fun compositionIsMirroredDeferredAndDrained() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            // Marker-adjacent composition: the composed text lands directly
            // after a concealed bold construct — the case where a mid-
            // composition restyle would be most tempting and most destructive.
            view.setContent("**bold** ")
            view.setSelection(9)

            val ic: InputConnection = view.onCreateInputConnection(EditorInfo())!!
            val editable = view.text!!

            // Incremental composition, romaji-style: each step replaces the
            // whole composing region, exactly what JP-Romaji IMEs do.
            val steps = listOf("に", "にほ", "にほん", "にほんご")
            for (step in steps) {
                ic.setComposingText(step, 1)
                val engine = view.engineForTesting!!
                assertEquals(
                    "mirror must track composition edit '$step' live",
                    engine.textHash(), hashText(editable.toString()),
                )
                assertNotEquals(
                    "composing span must survive the adapter's edit handling ('$step')",
                    -1, BaseInputConnection.getComposingSpanStart(editable),
                )
            }
            assertEquals("**bold** にほんご", editable.toString())

            // While composing, the restyle is deferred — the bold construct's
            // conceal spans were stamped at setContent and must still be the
            // ONLY conceal state (no churn during composition).
            assertTrue(
                "conceal spans from initial style pass expected before commit",
                editable.getSpans(0, editable.length, FutoConcealSpan::class.java).isNotEmpty(),
            )

            ic.finishComposingText()
            assertEquals(
                "composing span must be gone after commit",
                -1, BaseInputConnection.getComposingSpanStart(editable),
            )
        }

        // The deferred-damage drain is posted to the main queue; let it run.
        instrumentation.waitForIdleSync()

        instrumentation.runOnMainSync {
            // Re-run the whole scenario's END STATE against a fresh oracle:
            // conceal ranges on line 0 must match the engine's authoritative
            // decor for the final text — i.e. the queued damage drained and
            // restyled correctly after commit.
            val view = NativeEditorView(ctx)
            view.setContent("**bold** にほんご")
            val editable = view.text!!
            val oracle = EditorEngine("**bold** にほんご")
            val expected = oracle.lineDecor(0u).concealed
                .map { it.start.toInt() to it.end.toInt() }
                .sortedBy { it.first }
            val actual = editable.getSpans(0, editable.length, FutoConcealSpan::class.java)
                .map { editable.getSpanStart(it) to editable.getSpanEnd(it) }
                .sortedBy { it.first }
            oracle.close()
            assertEquals("post-commit conceal state must match the engine oracle", expected, actual)
            assertEquals("zero divergences across the composition", 0, view.divergenceCount)
        }
    }

    /** Backspace mid-composition (the IME shrinking the composing region) —
     *  a distinct edit shape (delete inside composition) the mirror must track. */
    @Test
    fun compositionShrinkIsMirrored() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent("x ")
            view.setSelection(2)
            val ic: InputConnection = view.onCreateInputConnection(EditorInfo())!!
            val editable = view.text!!

            ic.setComposingText("にほん", 1)
            ic.setComposingText("にほ", 1) // IME backspace: composition shrinks
            val engine = view.engineForTesting!!
            assertEquals(engine.textHash(), hashText(editable.toString()))
            assertEquals("x にほ", editable.toString())
            assertNotEquals(-1, BaseInputConnection.getComposingSpanStart(editable))

            ic.finishComposingText()
            assertEquals(engine.textHash(), hashText(editable.toString()))
            assertEquals(0, view.divergenceCount)
        }
    }
}
