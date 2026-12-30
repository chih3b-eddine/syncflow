package com.syncflow.app

import android.content.ComponentName
import android.content.Intent
import androidx.compose.animation.animateContentSize
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.unit.dp
import com.syncflow.engine.DeviceKind
import com.syncflow.engine.DeviceSummary

/** Screens scroll under the floating dock, so they end with room for it. */
@Composable
fun ScreenColumn(content: @Composable ColumnScope.() -> Unit) {
    Column(
        Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(start = 16.dp, end = 16.dp, top = 8.dp, bottom = 130.dp)
            .navigationBarsPadding(),
        verticalArrangement = Arrangement.spacedBy(14.dp),
        content = content,
    )
}

fun platformIcon(device: DeviceSummary) = when {
    device.kind == DeviceKind.DRIVE -> Glyphs.drive
    device.platform == "android" -> Glyphs.phone
    else -> Glyphs.computer
}

@Composable
fun DevicesScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    CompactGrid { Devices(model, withAccess) }
}

@Composable
private fun Devices(model: AppViewModel, withAccess: Access) {
    val palette = LocalPalette.current
    NeedsAccess(withAccess, model)
    val overview = model.overview

    GlassCard {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            IconTile(Glyphs.phone)
            Column(Modifier.weight(1f)) {
                Heading(model.deviceName)
                Note("This phone")
            }
            Chip("This phone", palette.accentText)
        }
        overview?.usage?.let { usage ->
            Note(
                "${count(usage.files.toInt(), "file")} · ${count(usage.folders.toInt(), "folder")} · " +
                    formatBytes(usage.bytes.toLong()),
            )
        }
    }

    if (model.driveLocked) {
        GlassCard(index = 1) {
            Heading("Restart to use your drive")
            RestartForDrive()
        }
    }

    overview?.devices?.forEachIndexed { index, device ->
        DeviceCard(model, device, index + 1, withAccess)
    }

    if (overview != null && overview.devices.isEmpty()) {
        GlassCard(index = 1) {
            Heading("Add your first device")
            Note(
                "Tap + at the top to pair your Mac, or to add an SSD. Then add a rule to choose which folders are kept in sync.",
            )
        }
    }
}

/** Android opens USB drives only to apps started after they were allowed to use files. */
@Composable
fun RestartForDrive() {
    val context = LocalContext.current
    Note("Android lets SyncFlow use the drive once SyncFlow has been restarted.")
    PillButton("Restart SyncFlow", Modifier.fillMaxWidth()) {
        context.startActivity(Intent.makeRestartActivityTask(ComponentName(context, MainActivity::class.java)))
        Runtime.getRuntime().exit(0)
    }
}

@Composable
private fun DeviceCard(model: AppViewModel, device: DeviceSummary, index: Int, withAccess: Access) {
    val palette = LocalPalette.current
    val online = device.id in model.connected
    val isDrive = device.kind == DeviceKind.DRIVE
    val rules = model.overview?.rules.orEmpty().filter { it.device == device.id }

    GlassCard(Modifier.animateContentSize(), index) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            IconTile(platformIcon(device))
            Column(Modifier.weight(1f)) {
                Heading(device.name)
                val status = when {
                    online && isDrive -> "● Plugged in"
                    online && device.id in model.onUsb -> "● Connected over USB"
                    online -> "● Connected over Wi-Fi"
                    isDrive -> "○ Paired · not plugged in"
                    else -> "○ Paired · not reachable"
                }
                Note(status, color = if (online) palette.ok else palette.mute)
            }
            RoundButton(Glyphs.more, "Remove ${device.name}", filled = false) {
                model.open(Sheet.Remove(device))
            }
        }
        ItemRow(
            onClick = {
                if (rules.isEmpty()) {
                    withAccess { model.newRule(device.id) }
                } else {
                    model.deviceFilter = device.id
                    model.show(Screen.RULES)
                }
            },
        ) {
            Label(
                if (rules.isEmpty()) "No rules yet" else rules.joinToString { it.name },
                Modifier.weight(1f),
                lines = 2,
            )
            Note(
                if (rules.isEmpty()) "Add a rule" else count(rules.size, "rule"),
                color = palette.accentText,
            )
        }
    }
}
