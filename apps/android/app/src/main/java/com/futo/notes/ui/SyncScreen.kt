package com.futo.notes.ui

import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.futo.notes.NotesStore
import com.futo.notes.SyncManager
import kotlinx.coroutines.launch

/**
 * E2EE sync screen — the Android counterpart of `SyncView.swift`. All sync
 * logic lives in the Rust `SyncClient` behind `SyncManager`.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SyncScreen(store: NotesStore, sync: SyncManager, onBack: () -> Unit) {
    val scope = rememberCoroutineScope()
    var password by remember { mutableStateOf("") }

    Scaffold(
        topBar = { TopAppBar(title = { Text("Sync") }) },
    ) { padding ->
        Column(
            Modifier.padding(padding).padding(16.dp).fillMaxWidth(),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                value = sync.serverUrl,
                onValueChange = { sync.serverUrl = it },
                label = { Text("Server URL") },
                singleLine = true,
                enabled = !sync.connected,
                modifier = Modifier.fillMaxWidth(),
            )
            if (!sync.connected) {
                OutlinedTextField(
                    value = password,
                    onValueChange = { password = it },
                    label = { Text("Password") },
                    singleLine = true,
                    modifier = Modifier.fillMaxWidth(),
                )
            }
            Text(sync.status, style = MaterialTheme.typography.bodyMedium)
            sync.lastError?.let { Text(it, color = MaterialTheme.colorScheme.error) }

            Row(horizontalArrangement = Arrangement.spacedBy(12.dp)) {
                if (!sync.connected) {
                    Button(
                        enabled = !sync.busy && password.isNotEmpty(),
                        onClick = { scope.launch { sync.connectAndSync(store.rootPath, password) } },
                    ) { Text("Connect & Sync") }
                } else {
                    Button(enabled = !sync.busy, onClick = { scope.launch { sync.syncNow() } }) {
                        Text("Sync now")
                    }
                    OutlinedButton(onClick = { scope.launch { sync.disconnect() } }) { Text("Disconnect") }
                }
            }
            if (sync.busy) LinearProgressIndicator(Modifier.fillMaxWidth())
            TextButton(onClick = onBack) { Text("Done") }
        }
    }
}
