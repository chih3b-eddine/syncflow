package com.syncflow.app

import android.os.Environment
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.unit.dp
import com.google.zxing.BarcodeFormat
import com.journeyapps.barcodescanner.BarcodeEncoder
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import com.syncflow.engine.Decision
import com.syncflow.engine.DeviceKind
import com.syncflow.engine.PendingDeletion
import com.syncflow.engine.Side

private fun title(sheet: Sheet): String = when (sheet) {
    Sheet.Add -> "Add a device"
    Sheet.AddComputer -> "Computer or phone"
    is Sheet.ShowCode -> "Scan this code"
    is Sheet.TypeCode -> "Type a code"
    Sheet.AddDrive -> "SSD or USB drive"
    is Sheet.Remove -> "Remove ${sheet.device.name}?"
    is Sheet.Folder -> "Sync folder"
    is Sheet.Approve -> {
        val pending = sheet.outcome.report?.pendingDeletions?.size ?: 0
        "${count(pending, "deletion")} to approve"
    }
    is Sheet.Deleted -> "Recently deleted"
}

@Composable
fun Sheets(model: AppViewModel) {
    // Keeps the content while the sheet slides away.
    var last by remember { mutableStateOf<Sheet?>(null) }
    model.sheet?.let { last = it }
    val scan = rememberLauncherForActivityResult(ScanContract()) { result ->
        result.contents?.let(model::scanned)
    }
    BottomSheet(model.sheet?.let(::title), model::close) {
        val sheet = last ?: return@BottomSheet
        key(sheet) {
            when (sheet) {
                Sheet.Add -> {
                    Choice("Computer or phone", "Scan its code, or show yours") {
                        model.open(Sheet.AddComputer)
                    }
                    Choice("SSD or USB drive", "Plug it in and choose a folder on it") {
                        model.open(Sheet.AddDrive)
                    }
                }
                Sheet.AddComputer -> {
                    Choice("Scan its QR code", "Shown by SyncFlow on the other device") {
                        scan.launch(
                            ScanOptions()
                                .setDesiredBarcodeFormats(ScanOptions.QR_CODE)
                                .setPrompt("Scan the SyncFlow code on the other device")
                                .setBeepEnabled(false),
                        )
                    }
                    Choice("Show my QR code", "Let the other device scan this phone", model::showCode)
                    Choice("Type a code", "If there is no camera to scan with") {
                        model.open(Sheet.TypeCode())
                    }
                }
                is Sheet.ShowCode -> CodeSheet(sheet)
                is Sheet.TypeCode -> TypeSheet(model)
                Sheet.AddDrive -> {
                    val volumes = remember { model.volumes() }
                    if (volumes.isEmpty()) Note("Plug in a drive, then open this again.")
                    volumes.forEach { volume ->
                        Choice(volume.name, "Choose a folder on it") {
                            model.open(Sheet.Folder(volume.path, volume.name))
                        }
                    }
                }
                is Sheet.Remove -> {
                    val drive = sheet.device.kind == DeviceKind.DRIVE
                    Note("It stops syncing with this ${if (drive) "drive" else "device"}. No files are deleted on either side.")
                    PillButton(
                        "Remove ${if (drive) "drive" else "device"}",
                        Modifier.fillMaxWidth(),
                        primary = false,
                        color = LocalPalette.current.bad,
                    ) { model.forget(sheet.device) }
                }
                is Sheet.Folder -> {
                    val drive = sheet.drive
                    val root = if (drive != null) sheet.start else Environment.getExternalStorageDirectory().path
                    FolderPicker(sheet.start, root) { path ->
                        if (drive != null) model.addDrive(drive, path) else model.chooseFolder(path)
                    }
                }
                is Sheet.Approve -> ApproveSheet(model, sheet.outcome)
                is Sheet.Deleted -> {
                    if (sheet.files.isEmpty()) Note("Nothing was deleted in the last 30 days.")
                    sheet.files.take(100).forEach { file ->
                        ItemRow {
                            Column(Modifier.weight(1f)) {
                                Label(file.path)
                                Note(formatBytes(file.size.toLong()))
                            }
                            PillButton("Restore", primary = false) { model.restore(file) }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun Choice(name: String, help: String, onClick: () -> Unit) {
    ItemRow(onClick) {
        Column(Modifier.weight(1f)) {
            Heading(name)
            Note(help)
        }
    }
}

@Composable
private fun CodeSheet(sheet: Sheet.ShowCode) {
    val image = remember(sheet.link) {
        BarcodeEncoder().encodeBitmap(sheet.link, BarcodeFormat.QR_CODE, 640, 640).asImageBitmap()
    }
    Column(
        Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        // Cameras need dark on white, whatever the theme.
        Box(Modifier.clip(RoundedCornerShape(20.dp)).background(Color.White).padding(8.dp)) {
            Image(image, "Pairing QR code", Modifier.size(220.dp))
        }
        Note("Or type address ${sheet.address} and code ${sheet.code}")
        Note("Keep this open until the other device says it is paired.")
    }
}

@Composable
private fun TypeSheet(model: AppViewModel) {
    var address by remember { mutableStateOf("") }
    var code by remember { mutableStateOf("") }
    Field(address, "Address, for example 192.168.1.20") { address = it }
    Field(code, "Pairing code") { code = it }
    Note("Scanning the QR code is safer: it also proves you reached the right device.")
    PillButton(
        "Pair",
        Modifier.fillMaxWidth(),
        enabled = address.isNotBlank() && code.isNotBlank(),
    ) {
        val host = address.substringBefore(':').trim()
        val port = address.substringAfter(':', "").trim().toIntOrNull() ?: SERVER_PORT
        model.pair(host, port, code, null)
    }
}

@Composable
private fun ApproveSheet(model: AppViewModel, outcome: Outcome) {
    val palette = LocalPalette.current
    val pending: List<PendingDeletion> = outcome.report?.pendingDeletions.orEmpty()
    var kept by remember { mutableStateOf(setOf<String>()) }
    Note("These were deleted on one device. Nothing is removed until you confirm. Keep puts a file back where it was deleted.")
    pending.take(200).forEach { item ->
        val keep = item.path in kept
        ItemRow(onClick = { kept = if (keep) kept - item.path else kept + item.path }) {
            Column(Modifier.weight(1f)) {
                Label(item.path)
                Note(
                    if (item.deletedOn == Side.THIS_DEVICE) {
                        "Deleted on this phone"
                    } else {
                        "Deleted on ${outcome.name}"
                    },
                )
            }
            Chip(if (keep) "Keep" else "Delete", if (keep) palette.ok else palette.bad)
        }
    }
    if (pending.size > 200) Note("The other ${pending.size - 200} are asked about after these.")
    PillButton("Confirm and finish sync", Modifier.fillMaxWidth()) {
        // Only what was shown is answered.
        val decisions = pending.take(200).associate {
            it.path to if (it.path in kept) Decision.KEEP else Decision.DELETE
        }
        model.confirmDeletions(outcome, decisions)
    }
    PillButton("Keep all for now", Modifier.fillMaxWidth(), primary = false) { model.close() }
}
