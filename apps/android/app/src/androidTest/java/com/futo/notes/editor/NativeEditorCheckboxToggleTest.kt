package com.futo.notes.editor

import android.os.SystemClock
import android.view.MotionEvent
import android.view.View
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import uniffi.futo_notes_ffi.EditorEngine
import uniffi.futo_notes_ffi.WidgetKind
import uniffi.futo_notes_ffi.hashText

/**
 * Checkbox-toggle + touch-disambiguation coverage for the native-editor spike
 * (interaction-judge bugs 2 and 3). The engine stays the semantic authority:
 * it computes the toggle edit ([uniffi.futo_notes_ffi.EditorCommand.ToggleCheckbox])
 * and reports the checkbox widget; these tests prove the adapter applies the
 * plan through the ordinary mirror loop and that a swipe never moves the caret.
 *
 * A real tap / real fling velocity is device scope; these drive the same
 * [NativeEditorView.toggleCheckboxOnLineForTesting] the tap handler calls, and
 * dispatch a synthetic scroll gesture (distance-based, deterministic) through
 * the real [NativeEditorView.onTouchEvent].
 */
@RunWith(AndroidJUnit4::class)
class NativeEditorCheckboxToggleTest {

    private val md = "# Tasks\n\n- [ ] toggle me\n- [ ] second task\n\ntrailing\n"
    private val taskLine = 2 // 0-based document line of "- [ ] toggle me"

    @Test
    fun checkboxToggleAppliesEnginePlanThroughMirrorLoop() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            var lastChange: String? = null
            view.onChange = { lastChange = it }
            view.setContent(md)
            val editable = view.text!!

            val toggled = view.toggleCheckboxOnLineForTesting(taskLine)
            assertTrue("tap on a task line must toggle", toggled)

            // 1. Source flipped to checked, length-preserving.
            assertTrue(
                "checked marker present: <${editable}>",
                editable.toString().contains("- [x] toggle me"),
            )
            assertEquals("edit is length-preserving", md.length, editable.length)

            // 2. Engine mirror stayed hash-equal to the Editable (the plan routed
            //    through mirrorUserEdit, not a side channel).
            assertEquals(
                "engine mirror equals Editable after toggle",
                view.engineForTesting!!.textHash(),
                hashText(editable.toString()),
            )

            // 3. The save path fired with the new text.
            assertEquals("onChange delivered the toggled text", editable.toString(), lastChange)

            // 4. The engine now reports the checkbox as checked (semantic truth).
            val checked = view.engineForTesting!!.lineDecor(taskLine.toUInt()).widgets
                .firstNotNullOfOrNull { it.kind as? WidgetKind.Checkbox }
            assertTrue("engine widget reports checked", checked?.checked == true)

            // 5. Idempotent round-trip: toggling again returns to unchecked and
            //    matches a fresh engine oracle for the original source.
            view.toggleCheckboxOnLineForTesting(taskLine)
            assertEquals("round-trips back to source", md, editable.toString())
            val oracle = EditorEngine(md)
            assertEquals(
                "restored mirror matches a fresh engine",
                oracle.textHash(),
                view.engineForTesting!!.textHash(),
            )
            oracle.close()

            // 6. No divergence-assertion hits across the whole sequence.
            assertEquals("zero divergences", 0, view.divergenceCount)
        }
    }

    @Test
    fun toolbarCommandAndImageInsertionUseTheNativeMirrorLoop() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            val changes = mutableListOf<String>()
            view.onChange = { changes += it }
            view.setContent("hello world")
            view.setSelection(6, 11)

            assertTrue("bold is a native toolbar command", view.performToolbarCommand("bold"))
            assertEquals("hello **world**", view.text.toString())
            assertEquals(
                "toolbar command keeps the engine mirror equal",
                view.engineForTesting!!.textHash(),
                hashText(view.text.toString()),
            )

            view.setSelection(view.text!!.length)
            view.insertImage("image-20260714.png")
            assertEquals("hello **world**![](image-20260714.png)\n", view.text.toString())
            assertEquals("image insertion reaches the save path", view.text.toString(), changes.last())
            assertEquals("zero divergences", 0, view.divergenceCount)
        }
    }

    /** A tap far right of the checkbox glyph (on the task text) must NOT toggle —
     *  it should place a caret to edit. Exercised through the same hit-test the
     *  tap handler uses, via a laid-out view and a synthetic single tap. */
    @Test
    fun tapOnTaskTextDoesNotToggle() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            view.setContent(md)
            layOut(view, w = 1000, h = 600)
            val hashBefore = view.engineForTesting!!.textHash()

            // Resolve the task line's vertical center, tap near the RIGHT edge.
            val lay = view.layout!!
            val vLine = lay.getLineForOffset(md.indexOf("- [ ] toggle me"))
            val y = (lay.getLineTop(vLine) + lay.getLineBottom(vLine)) / 2f + view.paddingTop
            singleTap(view, x = (view.width - 40).toFloat(), y = y)

            assertEquals(
                "tapping the task text must not mutate the doc",
                hashBefore,
                view.engineForTesting!!.textHash(),
            )
        }
    }

    /** A swipe (scroll gesture) must scroll the content and NEVER move the source
     *  selection — the caret-drift-on-scroll invariant (bug 3, invariant a). */
    @Test
    fun scrollGestureDoesNotMoveSelection() {
        val instrumentation = InstrumentationRegistry.getInstrumentation()
        val ctx = instrumentation.targetContext

        instrumentation.runOnMainSync {
            val view = NativeEditorView(ctx)
            // A tall doc so there is real scroll range.
            view.setContent((1..400).joinToString("\n") { "line $it body text here" } + "\n")
            layOut(view, w = 1000, h = 600)
            view.setSelection(10)
            assertEquals(0, view.scrollY)

            // Finger sweeps upward well past touch slop → onScroll fires.
            val down = SystemClock.uptimeMillis()
            dispatch(view, MotionEvent.ACTION_DOWN, 500f, 500f, down, down)
            var t = down
            for (yy in intArrayOf(430, 340, 220, 80)) {
                t += 16
                dispatch(view, MotionEvent.ACTION_MOVE, 500f, yy.toFloat(), down, t)
            }
            dispatch(view, MotionEvent.ACTION_UP, 500f, 80f, down, t + 16)

            assertTrue("content scrolled (scrollY=${view.scrollY})", view.scrollY > 0)
            assertEquals("scroll must not move the selection", 10, view.selectionStart)
        }
    }

    // ── helpers ──

    private fun layOut(view: View, w: Int, h: Int) {
        // A detached view has no LayoutParams; TextView.checkForResize() reads
        // them when the content scrolls, so give it some.
        view.layoutParams = android.view.ViewGroup.LayoutParams(w, h)
        view.measure(
            View.MeasureSpec.makeMeasureSpec(w, View.MeasureSpec.EXACTLY),
            View.MeasureSpec.makeMeasureSpec(h, View.MeasureSpec.EXACTLY),
        )
        view.layout(0, 0, w, h)
    }

    private fun dispatch(view: View, action: Int, x: Float, y: Float, downTime: Long, eventTime: Long) {
        val e = MotionEvent.obtain(downTime, eventTime, action, x, y, 0)
        view.onTouchEvent(e)
        e.recycle()
    }

    private fun singleTap(view: View, x: Float, y: Float) {
        val down = SystemClock.uptimeMillis()
        dispatch(view, MotionEvent.ACTION_DOWN, x, y, down, down)
        dispatch(view, MotionEvent.ACTION_UP, x, y, down, down + 30)
    }
}
