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
import androidx.compose.ui.unit.sp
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
        FolderPath(model.folder) { withAccess { model.open(Sheet.Folder(model.folder)) } }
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

    val conflicts = overview?.conflicts?.size ?: 0
    if (conflicts > 0) {
        GlassCard(index = 1) {
            Heading(if (conflicts == 1) "1 file has two versions" else "${count(conflicts, "file")} have two versions")
            Note("Changed on two devices before they synced. Choose which version to keep on all of them.")
            PillButton("Choose", Modifier.fillMaxWidth()) { withAccess { model.open(Sheet.Conflicts) } }
        }
    }

    overview?.devices?.forEachIndexed { index, device ->
        DeviceCard(model, device, index + 1, withAccess)
    }

    if (overview != null && overview.devices.isEmpty()) {
        GlassCard(index = 1) {
            Heading("Add your first device")
            Note(
                "Tap + at the top to pair your Mac, or to add an SSD. Everything in your sync folder is then kept the same on both.",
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
private fun FolderPath(path: String, onChange: (() -> Unit)?) {
    val shown = path.replace("/storage/emulated/0", "Internal storage")
    ItemRow(onChange) {
        Symbol(Glyphs.folder, size = 18.dp)
        Label(shown.ifEmpty { "Shown after the first sync" }, Modifier.weight(1f), size = 13.sp, lines = 2)
        if (onChange != null) Note("Change", color = LocalPalette.current.accentText)
    }
}

@Composable
private fun DeviceCard(model: AppViewModel, device: DeviceSummary, index: Int, withAccess: Access) {
    val palette = LocalPalette.current
    val online = device.id in model.connected
    val isDrive = device.kind == DeviceKind.DRIVE
    val running = model.running?.takeIf { it.deviceId == device.id }
    val waiting = device.waiting.toInt()
    val paused = device.id in model.paused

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
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(12.dp)) {
            Column(Modifier.weight(1f)) {
                val (text, color) = when {
                    running != null && running.progress == null -> "Comparing folders" to palette.accentText
                    running != null -> "Copying files" to palette.accentText
                    paused -> "Paused" to palette.warn
                    device.syncedAt.isEmpty() -> "Never synced" to palette.warn
                    waiting > 0 -> "${count(waiting, "change")} to sync" to palette.warn
                    else -> "Synced" to palette.ok
                }
                Note(text, color = color)
                Note("Last sync: ${ago(device.syncedAt)}")
            }
            if (running != null) {
                PillButton("Pause", primary = false, icon = Glyphs.sync, spinning = true) { model.pause(device) }
            } else if (isDrive && !online) {
                Chip("Plug in to sync")
            } else {
                PillButton(if (paused) "Resume" else "Sync", enabled = model.running == null, icon = Glyphs.sync) {
                    withAccess { model.sync(device) }
                }
            }
        }
        running?.progress?.let { Bar(it) }
        // A folder is changed on the device that owns it.
        FolderPath(device.folder, null)
        ItemRow(if (running == null) ({ model.open(Sheet.Mode(device)) }) else null) {
            Label(
                modeName(device.mode, device.source, "this phone", device.name),
                Modifier.weight(1f),
                size = 13.sp,
                lines = 2,
            )
            Note("Change", color = palette.accentText)
        }
    }
}
