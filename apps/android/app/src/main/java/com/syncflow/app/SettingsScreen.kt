package com.syncflow.app

import android.content.Intent
import android.net.Uri
import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.syncflow.engine.RetiredFolder
import com.syncflow.engine.RuleState

@Composable
fun SettingsScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    CompactGrid { Settings(model, withAccess) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Settings(model: AppViewModel, withAccess: Access) {
    val palette = LocalPalette.current
    val context = LocalContext.current
    val rules = model.overview?.rules.orEmpty()

    // Folders of removed rules that still have old copies.
    var retired by remember { mutableStateOf(emptyList<RetiredFolder>()) }
    LaunchedEffect(model.copiesChanged, rules.size) { retired = model.retired() }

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
        ItemRow(onClick = { model.show(Screen.RULES) }) {
            Column(Modifier.weight(1f)) {
                Label("Automatic sync")
                Note("Set on each rule")
            }
            val automatic = rules.count { it.automatic && it.state == RuleState.READY }
            Note("On for ${count(automatic, "rule")}", color = palette.accentText)
        }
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
            "Delete in mirrors without asking",
            "Except the first time, and when many files are gone",
            model.mirrorDeletes,
            model::updateMirrorDeletes,
        )
        Toggle("Wi-Fi only", "Never use mobile data", model.wifiOnly, model::updateWifiOnly)
        Toggle("Check for updates", "Once a day", model.checkUpdates, model::updateCheckUpdates)
        RowLine()
        Column {
            Label("Look for missed changes")
            Note("Changes are sent when they happen. This is a check in case one was missed.")
        }
        val chosen = safetyChoices.indexOf(model.safetyMinutes).coerceAtLeast(0)
        Segments(listOf("15 min", "1 hour", "6 hours", "Never"), chosen) {
            model.updateSafetyMinutes(safetyChoices[it])
        }
        Fact("Encryption", "Set up by the pairing code", "Always on")
        Fact(
            "Deletions",
            "You approve them at each sync",
            if (model.mirrorDeletes) "Ask, except in mirrors" else "Always ask",
        )
    }

    GlassCard(index = 2) {
        Heading("Storage and app")
        Note("Ignored files in all rules, for example *.tmp, *.part")
        Field(model.ignored, "Nothing is ignored", model::updateIgnored)
        RowLine()
        Label("Space for old copies")
        Note(
            "Deleted and replaced files of each sync folder, on this phone and on drives it syncs. The oldest go first.",
        )
        FlowRow(horizontalArrangement = Arrangement.spacedBy(6.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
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
        if (retired.isNotEmpty()) {
            ItemRow(onClick = { withAccess { model.open(Sheet.Retired(retired)) } }) {
                Column(Modifier.weight(1f)) {
                    Label("From removed rules")
                    Note("Old copies you can still restore")
                }
                Note(count(retired.size, "folder"), color = palette.accentText)
            }
        }
        ItemRow(onClick = { model.lookForUpdate() }) {
            Label("Check for updates now", Modifier.weight(1f))
            if (model.checking) InfinitySpinner(26.dp)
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

/** Minutes between looks for missed changes; 0 for never. */
private val safetyChoices = listOf(15, 60, 360, 0)

@Composable
private fun Fact(name: String, help: String, value: String) {
    RowLine()
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Label(name)
            Note(help)
        }
        Chip(value)
    }
}
