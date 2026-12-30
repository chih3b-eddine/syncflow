package com.syncflow.app

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun SettingsScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    val palette = LocalPalette.current
    val context = LocalContext.current

    GlassCard {
        Heading("Appearance")
        Segments(listOf("Light", "Dark", "System"), model.theme.ordinal) {
            model.chooseTheme(ThemeChoice.entries[it])
        }
        Note("Tap, or drag the highlight.")
        Note("Device name")
        Field(model.deviceName, "Name other devices see", model::rename)
        Toggle("Vibrate on tap", "A short buzz when you press something", model.vibrate, model::updateVibrate)
    }

    GlassCard(index = 1) {
        Heading("Syncing")
        Toggle(
            "Reachable while open",
            "Paired devices can start a sync with this phone",
            model.reachable,
            model::updateReachable,
        )
        if (model.reachable) {
            Toggle(
                "Reachable in the background",
                "Also while hidden; shows a notification",
                model.stayReachable,
                model::updateStayReachable,
            )
        }
        Toggle(
            "Sync automatically",
            "Soon after a file changes on this phone; deletions still ask",
            model.autoSync,
            model::updateAutoSync,
        )
        Toggle(
            "Delete in mirrors without asking",
            "Except the first time, and when many files are gone",
            model.mirrorDeletes,
            model::updateMirrorDeletes,
        )
        Toggle("Wi-Fi only", "Never use mobile data", model.wifiOnly, model::updateWifiOnly)
        Toggle("Daily SSD sync", "While charging, if plugged in", model.dailyDriveSync, model::updateDaily)
        Toggle("Check for updates", "Once a day", model.checkUpdates, model::updateCheckUpdates)
        Fact("Encryption", "Set up by the pairing code", "Always on")
        Fact(
            "Deletions",
            "You approve them at each sync",
            if (model.mirrorDeletes) "Ask, except in mirrors" else "Always ask",
        )
    }

    GlassCard(index = 2) {
        Heading("Storage and app")
        Note("Ignored files, for example *.tmp, *.part")
        Field(model.ignored, "Nothing is ignored", model::updateIgnored)
        Label("Space for old copies")
        Note("Deleted and replaced files, on this phone and on drives it syncs. The oldest go first.")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            copyLimits.forEach { limit ->
                ToolChip(limitName(limit), selected = model.copies?.let { it.limit == limit } ?: false) {
                    withAccess { model.chooseLimit(limit) }
                }
            }
        }
        model.copies?.let { copies ->
            Note("They use ${formatBytes((copies.deleted + copies.replaced).toLong())} on this phone.")
            copies.limit?.let { Note("A deleted file larger than ${limitName(it)} cannot be restored.") }
            if (copies.deleted + copies.replaced > 0uL) {
                PillButton("Delete old copies now", Modifier.fillMaxWidth(), primary = false, color = palette.bad) {
                    withAccess { model.open(Sheet.DeleteCopies) }
                }
            }
        }
        ItemRow(onClick = { withAccess { model.showDeleted() } }) {
            Label("Recently deleted", Modifier.weight(1f))
            Note("Kept up to 30 days", color = palette.accentText)
        }
        ItemRow(onClick = { withAccess { model.showReplaced() } }) {
            Label("Earlier versions", Modifier.weight(1f))
            Note("Kept up to 30 days", color = palette.accentText)
        }
        ItemRow(onClick = { model.lookForUpdate() }) {
            Label("Check for updates now", Modifier.weight(1f))
            if (model.checking) InfinitySpinner(36.dp)
            Note("v${model.version}")
        }
        ItemRow(onClick = { model.open(Sheet.Reset) }) { Label("Reset settings to default") }
        model.update?.let { update ->
            PillButton("Get version ${update.version}", Modifier.fillMaxWidth()) {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(update.page)))
            }
        }
    }
}

@Composable
private fun Fact(name: String, help: String, value: String) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Label(name)
            Note(help)
        }
        Chip(value)
    }
}
