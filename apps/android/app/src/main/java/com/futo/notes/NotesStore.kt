package com.futo.notes

import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import uniffi.futo_notes_ffi.NoteStore
import uniffi.futo_notes_ffi.NoteMetadata
import java.io.File

/** A single note for the UI. Mirrors the iOS `NoteItem`; `tags` are canonical
 *  lowercase names WITHOUT the leading `#`. */
data class NoteItem(
    val id: String,
    val title: String,
    val folder: String,
    val modifiedMs: Long,
    val preview: String,
    val tags: List<String>,
)

/**
 * Reactive shell around the Rust note domain (`NoteStore`, UniFFI) — the exact
 * counterpart of the iOS `NotesStore.swift`. ALL business logic (filename/tag
 * rules, scan/preview, CRUD, folder ops) lives in `futo-notes-model` and is
 * reached through `core`; this class only holds Compose state and seeds.
 */
class NotesStore(notesRoot: File) {
    var notes by mutableStateOf<List<NoteItem>>(emptyList())
        private set
    var folders by mutableStateOf<List<String>>(emptyList())
        private set

    val rootPath: String = notesRoot.absolutePath

    /** Invoked after every local mutation (write/create/delete/rename/move/
     *  createFolder) that touches the vault on disk. The Activity wires this to
     *  [SyncManager.noteChanged] so a connected live session debounces and
     *  auto-pushes the edit to peers. Mirrors the iOS `NotesStore.onLocalChange`. */
    var onLocalChange: (() -> Unit)? = null

    /** The Rust-owned vault — the single source of truth for the rules. */
    private val core: NoteStore = NoteStore(notesRoot.absolutePath)

    init {
        notesRoot.mkdirs()
        seedIfEmpty()
        reload()
    }

    fun reload() {
        notes = core.scanNotes().map { it.toItem() }
        folders = core.scanFolders()
    }

    fun read(id: String): String = core.read(id)
    fun exists(id: String): Boolean = core.exists(id)

    /** Write a note, updating the in-memory row in place (no full rescan) so the
     *  list's identity/order stays stable while typing — mirrors the iOS
     *  in-place optimization. Preview + tags come from the same Rust rules. */
    fun write(id: String, content: String) {
        try {
            core.write(id, content)
            val idx = notes.indexOfFirst { it.id == id }
            if (idx >= 0) {
                val old = notes[idx]
                val updated = old.copy(
                    modifiedMs = System.currentTimeMillis(),
                    preview = uniffi.futo_notes_ffi.makePreview(content),
                    tags = uniffi.futo_notes_ffi.extractTags(content),
                )
                notes = notes.toMutableList().also { it[idx] = updated }
            } else {
                reload()
            }
            onLocalChange?.invoke()
        } catch (e: Exception) {
            android.util.Log.e("NotesStore", "write failed for $id", e)
        }
    }

    fun createNote(title: String, folder: String = ""): String? = try {
        val id = core.createNote(title, folder)
        reload()
        onLocalChange?.invoke()
        id
    } catch (e: Exception) {
        android.util.Log.e("NotesStore", "createNote failed", e); null
    }

    fun delete(id: String) {
        try { core.delete(id); onLocalChange?.invoke() } catch (e: Exception) { android.util.Log.e("NotesStore", "delete failed", e) }
        reload()
    }

    fun rename(oldId: String, newId: String): String = try {
        val finalId = core.rename(oldId, newId); reload(); onLocalChange?.invoke(); finalId
    } catch (e: Exception) {
        android.util.Log.e("NotesStore", "rename failed", e); oldId
    }

    fun moveNote(id: String, toFolder: String): String = try {
        val finalId = core.moveNote(id, toFolder); reload(); onLocalChange?.invoke(); finalId
    } catch (e: Exception) {
        android.util.Log.e("NotesStore", "moveNote failed", e); id
    }

    fun createFolder(path: String) {
        try { core.createFolder(path); reload(); onLocalChange?.invoke() } catch (e: Exception) {
            android.util.Log.e("NotesStore", "createFolder failed", e)
        }
    }

    /** Immediate child folders of `folder` ("" = root). */
    fun subfolders(of: String): List<String> {
        val prefix = if (of.isEmpty()) "" else "$of/"
        return folders.filter { path ->
            path.startsWith(prefix) && path.drop(prefix.length).let { it.isNotEmpty() && !it.contains('/') }
        }
    }

    /** Notes whose parent folder is exactly `folder`. */
    fun notesIn(folder: String): List<NoteItem> = notes.filter { it.folder == folder }

    private fun NoteMetadata.toItem() = NoteItem(id, title, folder, modifiedMs, preview, tags)

    private fun seedIfEmpty() {
        if (core.scanNotes().isNotEmpty()) return
        runCatching {
            core.write(
                "Welcome",
                """
                # Welcome to FUTO Notes

                This is a **native Android** shell. The note list, folders, and
                navigation are native Compose — only the editor below is a web view,
                the SAME editor.html the iOS and desktop apps use.

                Try the #welcome and #android tags.
                """.trimIndent(),
            )
            core.write("Specs/Folder support", "# Folder support\n\nNotes can live in folders.\n\n#spec")
        }
    }
}
