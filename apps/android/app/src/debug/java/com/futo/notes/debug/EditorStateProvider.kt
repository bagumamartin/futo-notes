package com.futo.notes.debug

import android.content.ContentProvider
import android.content.ContentValues
import android.database.Cursor
import android.database.MatrixCursor
import android.net.Uri
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.util.Base64
import android.view.View
import com.futo.notes.editor.EditorDebugRegistry
import com.futo.notes.editor.NativeEditorView
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicReference
import org.json.JSONArray
import org.json.JSONObject

/**
 * Read-only debug hook for the Android interaction judge
 * (`factories/native-cm6-factory/`). Exposes the currently-mounted editor's
 * interaction state to the host harness over `adb shell content query`.
 *
 * Registered ONLY in the debug manifest (`src/debug/AndroidManifest.xml`), so
 * it never ships. It reports geometry, selection offsets, and content HASHES —
 * never note text — so nothing sensitive leaves the device.
 *
 *   content://<pkg>.debug/editor
 *       → native editor snapshot (selection, engine textHash, scrollY, first/
 *         last visible doc line, caret screen rect, container origin,
 *         divergenceCount). For the CM6 webview leg, only `container` is
 *         populated (its on-screen origin, for CDP-rect → screen-px mapping).
 *   content://<pkg>.debug/editor?line=N
 *       → the above plus line N's on-screen rect (a semantic tap target).
 *   content://<pkg>.debug/editor?scroll=1&ms=2000&interval=25
 *       → a burst of [t_ms, scrollY] samples taken on the main thread, so the
 *         host gets a high-resolution native scroll curve from ONE adb call
 *         (native leg only; CM6 scroll is sampled DOM-side via CDP).
 *
 * The result is base64 in a single `b64` column so `content query`'s line-
 * oriented output never mangles it.
 */
class EditorStateProvider : ContentProvider() {

    override fun onCreate(): Boolean = true

    override fun query(
        uri: Uri,
        projection: Array<out String>?,
        selection: String?,
        selectionArgs: Array<out String>?,
        sortOrder: String?,
    ): Cursor {
        val json =
            if (uri.getQueryParameter("scroll") == "1") {
                scrollSamples(
                    durationMs = uri.getQueryParameter("ms")?.toIntOrNull() ?: 2000,
                    intervalMs = uri.getQueryParameter("interval")?.toIntOrNull() ?: 25,
                )
            } else {
                val line = uri.getQueryParameter("line")?.toIntOrNull() ?: -1
                snapshot(line)
            }
        return MatrixCursor(arrayOf("b64")).apply {
            addRow(arrayOf(Base64.encodeToString(json.toByteArray(), Base64.NO_WRAP)))
        }
    }

    /** Snapshot the active editor on the main thread (view/layout access must
     *  not touch a binder thread). Blocks the caller up to 2s. */
    private fun snapshot(line: Int): String = onMain {
        when (val v = EditorDebugRegistry.current) {
            is NativeEditorView -> v.debugStateJson(line)
            is View -> containerOnly(v)
            else -> JSONObject().put("error", "no editor mounted").toString()
        }
    }

    /** The CM6 webview leg: only its on-screen origin + size (the harness maps
     *  CDP client rects → screen px via origin + client × devicePixelRatio). */
    private fun containerOnly(v: View): String {
        val loc = IntArray(2)
        v.getLocationOnScreen(loc)
        return JSONObject()
            .put("hasEngine", false)
            .put(
                "container",
                JSONObject()
                    .put("kind", "webview")
                    .put("x", loc[0])
                    .put("y", loc[1])
                    .put("width", v.width)
                    .put("height", v.height),
            )
            .toString()
    }

    /** Sample the active view's scrollY every `intervalMs` for `durationMs` on
     *  the main thread (postDelayed chain), then return the whole curve. */
    private fun scrollSamples(durationMs: Int, intervalMs: Int): String {
        val samples = JSONArray()
        val latch = CountDownLatch(1)
        val handler = Handler(Looper.getMainLooper())
        val t0 = SystemClock.elapsedRealtime()
        val tick = object : Runnable {
            override fun run() {
                val t = (SystemClock.elapsedRealtime() - t0).toInt()
                val sy = EditorDebugRegistry.current?.scrollY ?: 0
                samples.put(JSONArray().put(t).put(sy))
                if (t < durationMs) handler.postDelayed(this, intervalMs.toLong()) else latch.countDown()
            }
        }
        handler.post(tick)
        latch.await(durationMs + 2000L, TimeUnit.MILLISECONDS)
        return JSONObject().put("samples", samples).toString()
    }

    private fun onMain(block: () -> String): String {
        if (Looper.myLooper() == Looper.getMainLooper()) return block()
        val out = AtomicReference<String>()
        val latch = CountDownLatch(1)
        Handler(Looper.getMainLooper()).post {
            out.set(runCatching(block).getOrElse { JSONObject().put("error", it.toString()).toString() })
            latch.countDown()
        }
        return if (latch.await(2, TimeUnit.SECONDS)) out.get()
        else JSONObject().put("error", "main-thread timeout").toString()
    }

    override fun getType(uri: Uri): String = "vnd.android.cursor.item/futo-editor-state"

    override fun insert(uri: Uri, values: ContentValues?): Uri? = null

    override fun delete(uri: Uri, selection: String?, selectionArgs: Array<out String>?): Int = 0

    override fun update(
        uri: Uri,
        values: ContentValues?,
        selection: String?,
        selectionArgs: Array<out String>?,
    ): Int = 0
}
