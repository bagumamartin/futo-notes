package com.futo.notes

import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.BackHandler
import androidx.activity.compose.setContent
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.runtime.*
import com.futo.notes.ui.NoteEditorScreen
import com.futo.notes.ui.NoteListScreen
import com.futo.notes.ui.SyncScreen
import java.io.File

/** A screen in the manual nav stack. Note ids/folders contain `/`, which would
 *  break Navigation-Compose string routes, so the stack holds typed entries. */
sealed interface Screen {
    data class List(val folder: String) : Screen
    data class Editor(val noteId: String, val autoFocus: Boolean) : Screen
    data object Sync : Screen
}

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)

        // Vault under app-private storage: /data/data/com.futo.notes/files/futo-notes.
        val notesRoot = File(filesDir, "futo-notes")
        val store = NotesStore(notesRoot)
        val sync = SyncManager()

        setContent {
            MaterialTheme {
                Surface {
                    val stack = remember { mutableStateListOf<Screen>(Screen.List("")) }
                    fun push(s: Screen) = stack.add(s)
                    fun pop() { if (stack.size > 1) stack.removeAt(stack.lastIndex) }

                    BackHandler(enabled = stack.size > 1) { pop() }

                    when (val top = stack.last()) {
                        is Screen.List -> NoteListScreen(
                            store = store,
                            folder = top.folder,
                            syncConnected = sync.connected,
                            onOpenNote = { push(Screen.Editor(it, autoFocus = false)) },
                            onOpenFolder = { push(Screen.List(it)) },
                            onOpenSync = { push(Screen.Sync) },
                        )
                        is Screen.Editor -> NoteEditorScreen(
                            store = store,
                            initialNoteId = top.noteId,
                            autoFocus = top.autoFocus,
                            onBack = { pop() },
                        )
                        Screen.Sync -> SyncScreen(store = store, sync = sync, onBack = { pop() })
                    }
                }
            }
        }
    }
}
