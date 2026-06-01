package com.futo.notes.ui

import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.padding
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.filled.Edit
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.isSystemInDarkTheme
import com.futo.notes.NotesStore
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import uniffi.futo_notes_ffi.makeId
import uniffi.futo_notes_ffi.sanitizeTitle
import uniffi.futo_notes_ffi.splitId

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NoteEditorScreen(
    store: NotesStore,
    initialNoteId: String,
    autoFocus: Boolean,
    onBack: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    var noteId by remember { mutableStateOf(initialNoteId) }
    var title by remember { mutableStateOf(splitId(initialNoteId).title) }
    var content by remember { mutableStateOf(store.read(initialNoteId)) }
    var savedContent by remember { mutableStateOf(content) }
    var showRename by remember { mutableStateOf(false) }
    var renameField by remember { mutableStateOf(title) }
    val theme = if (isSystemInDarkTheme()) "dark" else "light"
    var saveJob by remember { mutableStateOf<Job?>(null) }

    // Flush a pending save when leaving (only if changed + still exists).
    DisposableEffect(noteId) {
        onDispose {
            saveJob?.cancel()
            if (content != savedContent && store.exists(noteId)) {
                store.write(noteId, content)
            }
        }
    }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title) },
                navigationIcon = {
                    IconButton(onClick = onBack) {
                        Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back")
                    }
                },
                actions = {
                    IconButton(onClick = { renameField = splitId(noteId).title; showRename = true }) {
                        Icon(Icons.Filled.Edit, contentDescription = "Rename")
                    }
                },
            )
        },
    ) { padding ->
        EditorWebView(
            content = content,
            theme = theme,
            autoFocus = autoFocus,
            modifier = Modifier.fillMaxSize().padding(padding),
            onChange = { newContent ->
                content = newContent
                // 400 ms debounce, mirroring the iOS scheduleSave.
                saveJob?.cancel()
                val id = noteId
                saveJob = scope.launch {
                    delay(400)
                    store.write(id, newContent)
                    savedContent = newContent
                }
            },
        )
    }

    if (showRename) {
        AlertDialog(
            onDismissRequest = { showRename = false },
            title = { Text("Rename note") },
            text = {
                OutlinedTextField(
                    value = renameField,
                    onValueChange = { renameField = it },
                    singleLine = true,
                    label = { Text("Title") },
                )
            },
            confirmButton = {
                TextButton(onClick = {
                    showRename = false
                    commitRename(store, noteId, renameField) { finalId ->
                        noteId = finalId
                        title = splitId(finalId).title
                    }
                }) { Text("Rename") }
            },
            dismissButton = { TextButton(onClick = { showRename = false }) { Text("Cancel") } },
        )
    }
}

private fun commitRename(
    store: NotesStore,
    noteId: String,
    rawTitle: String,
    onRenamed: (String) -> Unit,
) {
    val parts = splitId(noteId)
    val trimmed = rawTitle.trim()
    if (trimmed.isEmpty()) return
    val clean = sanitizeTitle(trimmed)
    if (clean == parts.title) return
    val finalId = store.rename(noteId, makeId(parts.folder, clean))
    onRenamed(finalId)
}
