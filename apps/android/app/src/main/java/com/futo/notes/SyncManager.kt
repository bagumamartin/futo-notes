package com.futo.notes

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.futo_notes_ffi.SyncClient
import uniffi.futo_notes_ffi.SyncException
import uniffi.futo_notes_ffi.SyncSummary

/**
 * Thin wrapper over the Rust `SyncClient` (UniFFI) — the counterpart of the iOS
 * `SyncManager.swift`. All sync/auth/E2EE logic lives in Rust; this drives it
 * and surfaces status to Compose.
 */
class SyncManager {
    var serverUrl by mutableStateOf("http://10.0.2.2:3005") // emulator → host loopback
    var connected by mutableStateOf(false)
        private set
    var status by mutableStateOf("Not connected")
        private set
    var busy by mutableStateOf(false)
        private set
    var lastError by mutableStateOf<String?>(null)

    private var client: SyncClient? = null

    private fun summarize(s: SyncSummary) =
        "Synced — ↑${s.uploaded} ↓${s.downloaded} ✕${s.deleted} ⚠${s.conflicts}"

    /** Connect (login + unwrap vault key) then run an initial sync. */
    suspend fun connectAndSync(notesRoot: String, password: String) {
        busy = true; lastError = null; status = "Connecting…"
        try {
            val c = SyncClient(notesRoot, serverUrl)
            val info = c.connect(password)
            client = c
            connected = true
            status = "Connected (${info.authMode}) · syncing…"
            status = summarize(c.syncNow())
        } catch (e: Exception) {
            connected = client != null
            lastError = describe(e)
            status = "Error"
        } finally {
            busy = false
        }
    }

    suspend fun syncNow() {
        val c = client ?: return
        busy = true; lastError = null; status = "Syncing…"
        try {
            status = summarize(c.syncNow())
        } catch (e: Exception) {
            lastError = describe(e); status = "Error"
        } finally {
            busy = false
        }
    }

    suspend fun disconnect() {
        try { client?.disconnect() } catch (_: Exception) {}
        client = null
        connected = false
        status = "Not connected"
        lastError = null
    }

    private fun describe(e: Exception): String = when (e) {
        is SyncException.Http -> "HTTP: ${e.message}"
        is SyncException.Crypto -> "Crypto: ${e.message}"
        is SyncException.Io -> "IO: ${e.message}"
        is SyncException.Auth -> "Auth: ${e.message}"
        is SyncException.NotConnected -> "Not connected"
        else -> e.message ?: e.toString()
    }
}
