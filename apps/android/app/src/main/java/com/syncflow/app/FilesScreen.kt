package com.syncflow.app

import androidx.activity.compose.BackHandler
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.syncflow.engine.DeviceSummary
import com.syncflow.engine.Entry
import com.syncflow.engine.FileKind
import java.io.File

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun FilesScreen(model: AppViewModel, withAccess: Access) {
    val view = model.fileView

    fun goTo(directory: String) {
        model.fileView = view.copy(directory = directory, query = "", extension = "", device = null)
    }
    BackHandler(enabled = view.directory.isNotEmpty()) { goTo(view.directory.substringBeforeLast('/', "")) }

    val overview = model.overview
    val listing = remember(overview, view) { overview?.files?.list(view) }
    val filters = listOf(view.extension.isNotEmpty(), view.device != null).count { it }
    LazyColumn(
        Modifier.fillMaxSize().navigationBarsPadding(),
        contentPadding = PaddingValues(start = 16.dp, end = 16.dp, top = 4.dp, bottom = 130.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        item { NeedsAccess(withAccess, model) }
        item { PathBar(File(model.folder).name, view.directory, ::goTo) }
        item { Field(view.query, "Search by name") { model.fileView = view.copy(query = it) } }
        item {
            FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                ToolChip(
                    if (filters == 0) "Filter" else "Filtered ($filters)",
                    selected = filters > 0,
                    icon = Glyphs.filter,
                ) { model.open(Sheet.Filter) }
                ToolChip("Sort: ${view.sort.label}", icon = Glyphs.sort) { model.open(Sheet.Sort) }
            }
        }
        if (listing != null && listing.entries.isEmpty()) {
            item { Note(if (listing.filtered) "Nothing matches." else "This folder is empty.") }
        }
        items(listing?.entries.orEmpty(), key = { it.path }) { entry ->
            EntryRow(entry, overview?.devices.orEmpty()) {
                if (entry.isFolder) {
                    goTo(entry.path)
                } else {
                    withAccess { model.open(Sheet.Preview(entry.path)) }
                }
            }
        }
    }
}

/** Where you are; every step can be tapped. No background, to set it apart. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PathBar(root: String, directory: String, goTo: (String) -> Unit) {
    val palette = LocalPalette.current
    val parts = directory.split('/').filter(String::isNotEmpty)
    FlowRow(Modifier.fillMaxWidth()) {
        (listOf(root) + parts).forEachIndexed { index, name ->
            val current = index == parts.size
            if (index > 0) Note("›", Modifier.align(Alignment.CenterVertically))
            Box(
                Modifier
                    .heightIn(min = 36.dp)
                    .bounce(corner = 10.dp, linger = true) { goTo(parts.take(index).joinToString("/")) }
                    .padding(horizontal = 6.dp),
                Alignment.Center,
            ) {
                Label(
                    name,
                    size = 13.sp,
                    weight = FontWeight.SemiBold,
                    color = if (current) palette.text else palette.accentText,
                    lines = 1,
                )
            }
        }
    }
}

private fun icon(entry: Entry) = when {
    entry.isFolder -> Glyphs.folder

    else -> when (entry.kind) {
        FileKind.PHOTOS -> Glyphs.image
        FileKind.MUSIC -> Glyphs.music
        else -> Glyphs.file
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EntryRow(entry: Entry, devices: List<DeviceSummary>, onOpen: () -> Unit) {
    val palette = LocalPalette.current
    ItemRow(onOpen, folder = entry.isFolder, linger = entry.isFolder) {
        if (entry.isFolder) {
            Box(Modifier.size(46.dp).clip(RoundedCornerShape(16.dp)).background(ButtonBrush), Alignment.Center) {
                Symbol(Glyphs.folder, color = Color.White)
            }
        } else {
            IconTile(icon(entry))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Label(entry.name)
            val size = formatBytes(entry.size.toLong())
            val date = day(entry.mtime)
            Note(if (entry.isFolder) "${count(entry.files.toInt(), "file")} · $size · $date" else "$size · $date")
            if (devices.isEmpty()) return@Column
            FlowRow(
                Modifier.padding(top = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                if (entry.synced.isEmpty()) {
                    Chip("Only here")
                } else {
                    devices.forEach { device ->
                        val have = entry.synced[device.id] ?: 0uL
                        when {
                            have == entry.files -> Chip("✓ ${device.name}", palette.ok)
                            have > 0uL -> Chip("$have of ${entry.files} on ${device.name}", palette.warn)
                            else -> Chip("Not on ${device.name}", palette.warn)
                        }
                    }
                }
            }
        }
        if (entry.isFolder) Label("›", color = palette.accentText, size = 18.sp)
    }
}
