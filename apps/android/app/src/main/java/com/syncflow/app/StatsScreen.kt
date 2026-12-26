package com.syncflow.app

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.animateDpAsState
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A file on some device: what the cards count. */
private data class Held(val path: String, val size: Long)

@Composable
fun StatsScreen(model: AppViewModel) = ScreenColumn {
    val overview = model.overview
    if (overview == null) {
        Note("Nothing to show yet.")
        return@ScreenColumn
    }
    DeviceStats(model.deviceName, "now", overview.files.map { Held(it.path, it.size.toLong()) }, 0)
    overview.devices.forEachIndexed { index, device ->
        val never = device.syncedAt.isEmpty()
        DeviceStats(
            device.name,
            if (never) "never synced" else "last sync ${ago(device.syncedAt)}",
            device.contents.map { Held(it.path, it.size.toLong()) },
            index + 1,
        )
    }
    Note("Other devices show what they held at their last sync. Tap a colour for details.")
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DeviceStats(name: String, whenSeen: String, files: List<Held>, index: Int) {
    var chosen by remember { mutableStateOf<Category?>(null) }
    val byType = remember(files) { files.groupBy { Category.of(it.path) } }
    val total = files.sumOf { it.size }
    val folders = remember(files) {
        files.flatMap { file -> file.path.indices.filter { file.path[it] == '/' }.map { file.path.take(it) } }
            .toSet().size
    }

    GlassCard(index, Modifier.animateContentSize()) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Heading(name, Modifier.weight(1f))
            Note(whenSeen)
        }
        Row(Modifier.fillMaxWidth()) {
            Figure("%,d".format(files.size), "files", Modifier.weight(1f))
            Figure("%,d".format(folders), "folders", Modifier.weight(1f))
            Figure(formatBytes(total), "total", Modifier.weight(1f))
        }
        if (files.isEmpty()) return@GlassCard
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(3.dp)) {
            Category.entries.forEach { category ->
                val inside = byType[category] ?: return@forEach
                val share = if (total == 0L) 0f else inside.sumOf { it.size }.toFloat() / total
                val picked = chosen == category
                val height by animateDpAsState(if (picked) 30.dp else 16.dp, label = "segment")
                Box(
                    Modifier
                        // Small groups keep enough width to be tapped.
                        .weight(maxOf(share, 0.05f))
                        .height(44.dp)
                        .semantics { contentDescription = "${category.label} on $name" }
                        .bounce(corner = 8.dp) { chosen = if (picked) null else category },
                    Alignment.Center,
                ) {
                    val shape = RoundedCornerShape(6.dp)
                    val outline = if (picked) Modifier.border(2.dp, LocalPalette.current.text, shape) else Modifier
                    Box(
                        Modifier.fillMaxWidth().height(height).clip(shape)
                            .background(Color(category.color)).then(outline),
                    )
                }
            }
        }
        chosen?.let { category ->
            val inside = byType[category] ?: return@let
            val size = inside.sumOf { it.size }
            ItemRow {
                Dot(category)
                Label(category.label, Modifier.weight(1f), weight = FontWeight.SemiBold)
                val percent = if (total == 0L) 0 else size * 100 / total
                Note("${count(inside.size, "file")} · ${formatBytes(size)} · $percent%")
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            Category.entries.filter { it in byType }.forEach { category ->
                Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(5.dp)) {
                    Dot(category)
                    Note(category.label)
                }
            }
        }
    }
}

@Composable
private fun Dot(category: Category) {
    Box(Modifier.size(9.dp).clip(RoundedCornerShape(3.dp)).background(Color(category.color)))
}

@Composable
private fun Figure(value: String, name: String, modifier: Modifier) {
    Column(modifier) {
        Label(value, size = 20.sp, weight = FontWeight.Bold)
        Note(name)
    }
}
