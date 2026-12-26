package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp

@Composable
fun StatsScreen(model: AppViewModel) = ScreenColumn {
    val overview = model.overview
    if (overview == null) {
        Note("Nothing to show yet.")
        return@ScreenColumn
    }
    val files = overview.files
    val devices = overview.devices
    val total = files.size
    val everywhere = files.count { file -> devices.all { it.id in file.syncedTo } }

    GlassCard {
        Note("In your sync folder")
        Label(formatBytes(overview.totalBytes.toLong()), size = 34.sp, weight = FontWeight.Bold)
        Row(Modifier.fillMaxWidth()) {
            Figure("%,d".format(total), "files", Modifier.weight(1f))
            Figure("%,d".format(overview.folders.toInt()), "folders", Modifier.weight(1f))
            val share = if (total == 0 || devices.isEmpty()) "–" else "${everywhere * 100 / total}%"
            Figure(share, "on every device", Modifier.weight(1f))
        }
    }

    GlassCard(1) {
        Heading("Files per device")
        Meter(model.deviceName, "%,d".format(total), if (total == 0) 0f else 1f)
        devices.forEach { device ->
            val have = files.count { device.id in it.syncedTo }
            val missing = total - have
            val detail = if (missing == 0) "%,d".format(have) else "%,d · %,d missing".format(have, missing)
            Meter(device.name, detail, if (total == 0) 0f else have.toFloat() / total)
        }
        Note("As of each device's last sync.")
    }

    GlassCard(2) {
        Heading("What takes the space")
        val sizes = files.groupBy { category(it.path) }
            .mapValues { entry -> entry.value.sumOf { it.size.toLong() } }
        val bytes = overview.totalBytes.toLong()
        CATEGORIES.forEach { name ->
            val size = sizes[name] ?: 0L
            Meter(name, formatBytes(size), if (bytes == 0L) 0f else size.toFloat() / bytes)
        }
    }
}

@Composable
private fun Figure(value: String, name: String, modifier: Modifier) {
    Column(modifier) {
        Label(value, size = 20.sp, weight = FontWeight.Bold)
        Note(name)
    }
}
