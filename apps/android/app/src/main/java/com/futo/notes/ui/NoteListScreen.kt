package com.futo.notes.ui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.filled.Add
import androidx.compose.material.icons.filled.CloudOff
import androidx.compose.material.icons.filled.CloudDone
import androidx.compose.material.icons.filled.Folder
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.futo.notes.NoteItem
import com.futo.notes.NotesStore

/**
 * Folder browser + search — the Android counterpart of `NoteListView.swift`.
 * `folder` "" = root; tapping a subfolder navigates deeper. All rules + CRUD
 * go through `store` (Rust).
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun NoteListScreen(
    store: NotesStore,
    folder: String,
    syncConnected: Boolean,
    onOpenNote: (String) -> Unit,
    onOpenFolder: (String) -> Unit,
    onOpenSync: () -> Unit,
) {
    var search by remember { mutableStateOf("") }
    var showNewNote by remember { mutableStateOf(false) }
    var showNewFolder by remember { mutableStateOf(false) }
    var newName by remember { mutableStateOf("") }

    val q = search.trim().lowercase()
    val subfolders = store.subfolders(folder)
    val notesHere = if (q.isEmpty()) store.notesIn(folder) else store.notes.filter {
        it.title.lowercase().contains(q) || it.preview.lowercase().contains(q) ||
            it.tags.any { t -> t.lowercase().contains(q) }
    }
    val title = if (folder.isEmpty()) "Notes" else folder.substringAfterLast('/')

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(title) },
                navigationIcon = {
                    IconButton(onClick = onOpenSync) {
                        Icon(
                            if (syncConnected) Icons.Filled.CloudDone else Icons.Filled.CloudOff,
                            contentDescription = "Sync",
                        )
                    }
                },
                actions = {
                    IconButton(onClick = { newName = "Untitled"; showNewNote = true }) {
                        Icon(Icons.Filled.Add, contentDescription = "New")
                    }
                },
            )
        },
    ) { padding ->
        Column(Modifier.padding(padding).fillMaxSize()) {
            OutlinedTextField(
                value = search,
                onValueChange = { search = it },
                singleLine = true,
                label = { Text("Search notes") },
                modifier = Modifier.fillMaxWidth().padding(12.dp),
            )
            LazyColumn(Modifier.fillMaxSize()) {
                if (q.isEmpty()) {
                    items(subfolders, key = { "f:$it" }) { child ->
                        ListItem(
                            headlineContent = { Text(child.substringAfterLast('/')) },
                            leadingContent = { Icon(Icons.Filled.Folder, contentDescription = null) },
                            modifier = Modifier.clickable { onOpenFolder(child) },
                        )
                        HorizontalDivider()
                    }
                }
                items(notesHere, key = { "n:${it.id}" }) { note ->
                    NoteRow(note, showFolder = q.isNotEmpty()) { onOpenNote(note.id) }
                    HorizontalDivider()
                }
            }
        }
    }

    if (showNewNote) {
        NameDialog("New Note", newName, { newName = it }, { showNewNote = false }) {
            showNewNote = false
            store.createNote(newName, folder)?.let(onOpenNote)
        }
    }
    if (showNewFolder) {
        NameDialog("New Folder", newName, { newName = it }, { showNewFolder = false }) {
            showNewFolder = false
            val name = newName.trim()
            if (name.isNotEmpty()) store.createFolder(if (folder.isEmpty()) name else "$folder/$name")
        }
    }
}

@Composable
private fun NoteRow(note: NoteItem, showFolder: Boolean, onClick: () -> Unit) {
    ListItem(
        headlineContent = { Text(note.title, maxLines = 1, overflow = TextOverflow.Ellipsis) },
        supportingContent = {
            Column {
                if (showFolder && note.folder.isNotEmpty()) {
                    Text(note.folder, style = MaterialTheme.typography.labelSmall)
                }
                if (note.preview.isNotEmpty()) {
                    Text(note.preview, maxLines = 2, overflow = TextOverflow.Ellipsis)
                }
            }
        },
        modifier = Modifier.clickable(onClick = onClick),
    )
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun NameDialog(
    title: String,
    value: String,
    onValueChange: (String) -> Unit,
    onDismiss: () -> Unit,
    onConfirm: () -> Unit,
) {
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(title) },
        text = {
            OutlinedTextField(value = value, onValueChange = onValueChange, singleLine = true)
        },
        confirmButton = { TextButton(onClick = onConfirm) { Text("Create") } },
        dismissButton = { TextButton(onClick = onDismiss) { Text("Cancel") } },
    )
}
