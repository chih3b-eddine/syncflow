package com.syncflow.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File

/** Browse directories by real path, which is what the engine needs. */
@Composable
fun FolderPicker(start: String, onPick: (String) -> Unit, onDismiss: () -> Unit) {
    var current by remember {
        mutableStateOf(File(start).takeIf { it.isDirectory } ?: File("/storage"))
    }
    val entries = remember(current) {
        current.listFiles()?.sortedWith(compareBy({ !it.isDirectory }, { it.name.lowercase() }))
            ?: emptyList()
    }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text(current.path) },
        text = {
            LazyColumn(Modifier.heightIn(max = 400.dp)) {
                item {
                    TextButton(onClick = { current.parentFile?.let { current = it } }) {
                        Text("Up")
                    }
                }
                items(entries) { file ->
                    Text(
                        if (file.isDirectory) "${file.name}/" else file.name,
                        Modifier
                            .fillMaxWidth()
                            .clickable(enabled = file.isDirectory) { current = file }
                            .padding(vertical = 10.dp),
                    )
                }
            }
        },
        confirmButton = { TextButton({ onPick(current.path) }) { Text("Use this folder") } },
        dismissButton = { TextButton(onDismiss) { Text("Cancel") } },
    )
}
