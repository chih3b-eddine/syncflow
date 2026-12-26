package com.syncflow.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.syncflow.engine.DeviceSummary
import com.syncflow.engine.OverviewFile

/** A file or folder as listed, with where it has been synced. */
private data class Entry(
    val name: String,
    val path: String,
    val folder: Boolean,
    val files: List<OverviewFile>,
)

private fun entries(files: List<OverviewFile>, directory: String, query: String): List<Entry> {
    if (query.isNotBlank()) {
        return files
            .filter { it.path.substringAfterLast('/').contains(query.trim(), ignoreCase = true) }
            .map { Entry(it.path.substringAfterLast('/'), it.path, false, listOf(it)) }
    }
    val prefix = if (directory.isEmpty()) "" else "$directory/"
    return files
        .filter { it.path.startsWith(prefix) }
        .groupBy { it.path.removePrefix(prefix).substringBefore('/') }
        .map { (name, inside) ->
            val path = prefix + name
            Entry(name, path, inside.first().path != path, inside)
        }
        .sortedWith(compareBy({ !it.folder }, { it.name.lowercase() }))
}

@Composable
fun FilesScreen(model: AppViewModel, withAccess: Access) {
    var directory by remember { mutableStateOf("") }
    var query by remember { mutableStateOf("") }
    BackHandler(enabled = directory.isNotEmpty()) { directory = directory.substringBeforeLast('/', "") }

    val overview = model.overview
    val listed = remember(overview, directory, query) {
        entries(overview?.files.orEmpty(), directory, query)
    }
    LazyColumn(
        Modifier.fillMaxSize().navigationBarsPadding(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 120.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item { NeedsAccess(withAccess, model) }
        item { Field(query, "Search in your sync folder") { query = it } }
        item {
            val crumbs = listOf("Sync folder") + directory.split('/').filter(String::isNotEmpty)
            if (directory.isEmpty()) {
                Note(crumbs.first())
            } else {
                ItemRow(onClick = { directory = directory.substringBeforeLast('/', "") }) {
                    Note("‹  " + crumbs.joinToString(" › "))
                }
            }
        }
        if (overview != null && listed.isEmpty()) {
            item { Note(if (query.isBlank()) "This folder is empty." else "Nothing matches.") }
        }
        items(listed, key = { it.path }) { entry ->
            EntryRow(entry, overview?.devices.orEmpty()) {
                if (entry.folder) directory = entry.path
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EntryRow(entry: Entry, devices: List<DeviceSummary>, onOpen: () -> Unit) {
    val palette = LocalPalette.current
    ItemRow(if (entry.folder) onOpen else null) {
        IconTile(if (entry.folder) Glyphs.folder else Glyphs.file)
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Label(entry.name)
            val size = formatBytes(entry.files.sumOf { it.size.toLong() })
            Note(if (entry.folder) "${count(entry.files.size, "file")} · $size" else size)
            if (devices.isEmpty()) return@Column
            FlowRow(
                Modifier.padding(top = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (entry.files.all { it.syncedTo.isEmpty() }) {
                    Chip("Only here")
                } else {
                    devices.forEach { device ->
                        val have = entry.files.count { device.id in it.syncedTo }
                        when {
                            have == entry.files.size -> Chip("✓ ${device.name}", palette.ok)
                            have > 0 -> Chip("$have of ${entry.files.size} on ${device.name}", palette.warn)
                            else -> Chip("Not on ${device.name}", palette.warn)
                        }
                    }
                }
            }
        }
    }
}
