package com.syncflow.app

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.*
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import java.io.File

/** SyncFlow's own metadata, hidden at the root as the engine ignores it. */
private val METADATA = setOf("SyncFlow", ".syncflow")

/** Lists are capped so a huge folder cannot freeze the screen. */
private const val MAX_ROWS = 300

@Composable
private fun FileRow(
    model: AppViewModel,
    path: String,
    title: String,
    onOpen: (() -> Unit)? = null,
) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Checkbox(checked = path in model.selected, onCheckedChange = { model.toggle(path) })
        Text(
            title,
            Modifier
                .weight(1f)
                .clickable { if (onOpen != null) onOpen() else model.toggle(path) }
                .padding(vertical = 10.dp),
        )
    }
}

@Composable
private fun Truncated(total: Int) {
    if (total > MAX_ROWS) Text("Showing $MAX_ROWS of $total. Search to narrow the list.")
}

@Composable
fun FilesScreen(model: AppViewModel, access: Access) {
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Side.entries.forEach { side ->
            FilterChip(
                selected = model.side == side,
                onClick = { access { model.show(side) } },
                label = { Text(if (side == Side.PHONE) "Phone folder" else "SSD folder") },
            )
        }
    }
    OutlinedTextField(
        value = model.query,
        onValueChange = { model.query = it },
        label = { Text("Search by name") },
        singleLine = true,
        modifier = Modifier.fillMaxWidth(),
    )
    Row {
        TextButton(enabled = !model.busy, onClick = { access { model.search() } }) {
            Text("Search")
        }
        TextButton(enabled = !model.busy, onClick = { access { model.findDuplicates() } }) {
            Text("Find duplicates")
        }
        if (model.results != null || model.duplicates != null) {
            TextButton(onClick = model::clearResults) { Text("Close") }
        }
    }
    if (model.selected.isNotEmpty()) {
        Button(onClick = { access { model.copySelected() } }) {
            val target = if (model.side == Side.PHONE) "SSD" else "phone"
            Text("Copy ${model.selected.size} to $target")
        }
    }
    val results = model.results
    val duplicates = model.duplicates
    when {
        results != null -> {
            results.take(MAX_ROWS).forEach { FileRow(model, it.path, it.path) }
            Truncated(results.size)
        }
        duplicates != null -> {
            Text("Files in one group have identical content. SyncFlow does not delete them.")
            duplicates.take(MAX_ROWS).forEach { group ->
                Section("${group.paths.size} copies, ${group.size} bytes each") {
                    group.paths.forEach { FileRow(model, it, it) }
                }
            }
            Truncated(duplicates.size)
        }
        else -> Browser(model)
    }
}

@Composable
private fun Browser(model: AppViewModel) {
    val root = model.browseRoot
    val directory = if (model.browsing.isEmpty()) root else File(root, model.browsing)
    val entries = remember(directory, model.busy, model.running == null) {
        directory.listFiles()
            ?.filterNot { model.browsing.isEmpty() && it.name in METADATA }
            ?.sortedWith(compareBy({ !it.isDirectory }, { it.name.lowercase() }))
            .orEmpty()
    }
    Text(directory.path, style = MaterialTheme.typography.bodySmall)
    if (model.browsing.isNotEmpty()) {
        TextButton(onClick = { model.open(model.browsing.substringBeforeLast('/', "")) }) {
            Text("Up")
        }
    }
    if (entries.isEmpty()) Text("Nothing here, or SyncFlow cannot read this folder.")
    entries.take(MAX_ROWS).forEach { file ->
        val relative = file.relativeTo(root).invariantSeparatorsPath
        if (file.isDirectory) {
            FileRow(model, relative, "${file.name}/") { model.open(relative) }
        } else {
            FileRow(model, relative, file.name)
        }
    }
    Truncated(entries.size)
}
