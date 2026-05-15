package com.futo.notes.bgsync

import android.app.Activity
import android.content.Context
import android.webkit.WebView
import androidx.work.Constraints
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.NetworkType
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import app.tauri.annotation.Command
import app.tauri.annotation.TauriPlugin
import app.tauri.plugin.Invoke
import app.tauri.plugin.Plugin
import java.util.concurrent.TimeUnit

@TauriPlugin
class BackgroundSyncPlugin(private val activity: Activity) : Plugin(activity) {
    override fun load(webView: WebView) {
        super.load(webView)
        // Side-effects deferred to enable_background_sync. WorkManager is
        // safe to schedule from anywhere; no per-launch registration needed.
    }

    @Command
    fun enable_background_sync(invoke: Invoke) {
        try {
            schedule(activity.applicationContext)
            invoke.resolve()
        } catch (e: Throwable) {
            invoke.reject("schedule failed: ${e.message}")
        }
    }

    @Command
    fun disable_background_sync(invoke: Invoke) {
        try {
            cancel(activity.applicationContext)
            invoke.resolve()
        } catch (e: Throwable) {
            invoke.reject("cancel failed: ${e.message}")
        }
    }

    companion object {
        private const val UNIQUE_WORK_NAME = "futo-notes-bg-sync"

        /// Called from Rust via JNI for direct enable/disable from native
        /// state-change paths (e.g. E2EE disconnect).
        @JvmStatic
        fun nativeControl(context: Context, action: String) {
            when (action) {
                "enable" -> schedule(context)
                "disable" -> cancel(context)
                else -> {}
            }
        }

        private fun schedule(context: Context) {
            val constraints = Constraints.Builder()
                .setRequiredNetworkType(NetworkType.CONNECTED)
                .build()
            val request = PeriodicWorkRequestBuilder<SyncWorker>(1, TimeUnit.HOURS)
                .setConstraints(constraints)
                .build()
            WorkManager.getInstance(context)
                .enqueueUniquePeriodicWork(
                    UNIQUE_WORK_NAME,
                    ExistingPeriodicWorkPolicy.KEEP,
                    request,
                )
        }

        private fun cancel(context: Context) {
            WorkManager.getInstance(context).cancelUniqueWork(UNIQUE_WORK_NAME)
        }
    }
}
