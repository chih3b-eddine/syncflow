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
import com.syncflow.engine.FileKind
import com.syncflow.engine.KeepRule
import com.syncflow.engine.Usage

@Composable
fun StatsScreen(model: AppViewModel) = ScreenColumn {
    val overview = model.overview
    if (overview == null) {
        Note("Nothing to show yet.")
        return@ScreenColumn
    }
    // Each folder once, with what removing its extra copies would free.
    val duplicates = remember(overview) {
        overview.rules.filter { it.folder.isNotEmpty() && model.cleanedElsewhere(it) == null }
            .distinctBy { it.folder }
            .map { rule ->
                rule to rule.files.duplicates(KeepRule.Newest).groups
                    .sumOf { it.size.toLong() * (it.copies.size - 1) }
            }
            .filter { it.second > 0 }
    }
    CompactGrid {
        DeviceStats(model.deviceName, "now", overview.usage, 0) {
            duplicates.forEach { (rule, bytes) ->
                ItemRow(onClick = { model.browse(rule, BrowseTab.DUPLICATES) }) {
                    Symbol(Glyphs.copies, size = 18.dp)
                    Column(Modifier.weight(1f)) {
                        Label("Duplicates in ${rule.name}")
                        Note("${formatBytes(bytes)} to free up")
                    }
                    Note("Review", color = LocalPalette.current.accentText)
                }
            }
        }
        overview.devices.forEachIndexed { index, device ->
            val never = device.syncedAt.isEmpty()
            DeviceStats(
                device.name,
                if (never) "never synced" else "last sync ${ago(device.syncedAt)}",
                device.usage,
                index + 1,
            )
        }
    }
    Note("Other devices show what they held at their last sync. Tap a colour for details.")
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun DeviceStats(name: String, whenSeen: String, usage: Usage, index: Int, more: @Composable () -> Unit = {}) {
    var chosen by remember { mutableStateOf<FileKind?>(null) }
    val total = usage.bytes.toLong()

    GlassCard(Modifier.animateContentSize(), index) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Heading(name, Modifier.weight(1f))
            Note(whenSeen)
        }
        Row(horizontalArrangement = Arrangement.spacedBy(18.dp)) {
            Figure("%,d".format(usage.files.toLong()), "files")
            Figure("%,d".format(usage.folders.toLong()), "folders")
            Figure(formatBytes(total), "total")
        }
        if (usage.kinds.isEmpty()) return@GlassCard
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            usage.kinds.forEach { slice ->
                val kind = slice.kind
                val share = if (total == 0L) 0f else slice.bytes.toFloat() / total
                val picked = chosen == kind
                val height by animateDpAsState(if (picked) 18.dp else 8.dp, label = "segment")
                Box(
                    Modifier
                        // Small groups keep enough width to be tapped.
                        .weight(maxOf(share, 0.05f))
                        .height(32.dp)
                        .semantics { contentDescription = "${kind.label} on $name" }
                        .bounce(corner = 8.dp) { chosen = if (picked) null else kind },
                    Alignment.Center,
                ) {
                    val shape = RoundedCornerShape(2.dp)
                    val outline = if (picked) Modifier.border(2.dp, LocalPalette.current.text, shape) else Modifier
                    Box(
                        Modifier.fillMaxWidth().height(height).clip(shape)
                            .background(Color(kind.color)).then(outline),
                    )
                }
            }
        }
        usage.kinds.firstOrNull { it.kind == chosen }?.let { slice ->
            val size = slice.bytes.toLong()
            ItemRow {
                Dot(slice.kind)
                Label(slice.kind.label, Modifier.weight(1f), weight = FontWeight.SemiBold)
                val percent = if (total == 0L) 0 else size * 100 / total
                Note("${count(slice.files.toInt(), "file")} · ${formatBytes(size)} · $percent%")
            }
        }
        FlowRow(horizontalArrangement = Arrangement.spacedBy(10.dp)) {
            usage.kinds.forEach { (kind) ->
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(5.dp),
                ) {
                    Dot(kind)
                    Note(kind.label)
                }
            }
        }
        more()
    }
}

@Composable
private fun Dot(kind: FileKind) {
    Box(Modifier.size(8.dp).clip(RoundedCornerShape(2.dp)).background(Color(kind.color)))
}

@Composable
private fun Figure(value: String, name: String) {
    Row(horizontalArrangement = Arrangement.spacedBy(4.dp), verticalAlignment = Alignment.Bottom) {
        Label(value, size = 17.sp, weight = FontWeight.Bold)
        Note(name, Modifier.padding(bottom = 2.dp))
    }
}
