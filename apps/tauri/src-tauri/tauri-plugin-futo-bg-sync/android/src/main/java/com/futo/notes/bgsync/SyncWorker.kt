package com.futo.notes.bgsync

import android.content.Context
import androidx.work.Worker
import androidx.work.WorkerParameters

/// WorkManager worker. WorkManager dispatches us on its own thread inside
/// the app process; the Rust .so is already loaded by the host activity,
/// so nativeTrigger() lands in the same Rust crate the rest of the app
/// uses.
class SyncWorker(context: Context, params: WorkerParameters) : Worker(context, params) {
    override fun doWork(): Result {
        return try {
            nativeTrigger()
            Result.success()
        } catch (e: Throwable) {
            Result.retry()
        }
    }

    private external fun nativeTrigger()

    companion object {
        init {
            // Loaded by the host app already, but the load is idempotent.
            try {
                System.loadLibrary("futo_notes_tauri_lib")
            } catch (_: Throwable) {
                // ignore — the symbol resolution at first call will fail loudly
            }
        }
    }
}
