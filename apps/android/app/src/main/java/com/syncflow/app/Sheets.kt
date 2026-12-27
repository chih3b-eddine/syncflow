package com.syncflow.app

import android.content.Intent
import android.net.Uri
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
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.res.painterResource
import androidx.compose.ui.unit.dp
import com.google.zxing.BarcodeFormat
import com.journeyapps.barcodescanner.BarcodeEncoder
import com.journeyapps.barcodescanner.ScanContract
import com.journeyapps.barcodescanner.ScanOptions
import com.syncflow.engine.Decision
import com.syncflow.engine.DeviceKind
import com.syncflow.engine.PendingDeletion
import com.syncflow.engine.Side
import java.io.File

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
    is Sheet.Preview -> sheet.file.path.substringAfterLast('/')
    is Sheet.DeletedPreview -> sheet.file.path.substringAfterLast('/')
    Sheet.Demo -> "Pop-up preview"
    Sheet.Filter -> "Filter"
    Sheet.Sort -> "Sort by"
    is Sheet.Checked -> "Updates"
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
                    if (sheet.files.isNotEmpty()) Note("Tap a file to preview it.")
                    sheet.files.take(100).forEach { file ->
                        ItemRow(onClick = { model.open(Sheet.DeletedPreview(file, sheet.files)) }) {
                            Column(Modifier.weight(1f)) {
                                Label(file.path)
                                Note(formatBytes(file.size.toLong()))
                            }
                            PillButton("Restore", primary = false) { model.restore(file) }
                        }
                    }
                }
                is Sheet.Preview -> {
                    Preview(File(model.folder, sheet.file.path))
                    if (sheet.toggle != null || sheet.removing) {
                        Note(sheet.file.path)
                        PillButton(
                            if (sheet.removing) "Keep this copy" else "Remove this copy",
                            Modifier.fillMaxWidth(),
                            primary = false,
                            color = if (sheet.removing) LocalPalette.current.ok else LocalPalette.current.bad,
                        ) {
                            sheet.toggle?.invoke()
                            model.close()
                        }
                    }
                }
                is Sheet.DeletedPreview -> {
                    Preview(File(sheet.file.location))
                    PillButton("Restore", Modifier.fillMaxWidth()) { model.restore(sheet.file) }
                    PillButton("Back to Recently deleted", Modifier.fillMaxWidth(), primary = false) {
                        model.open(Sheet.Deleted(sheet.files))
                    }
                }
                Sheet.Demo -> {
                    ItemRow { Note("This is how pop-ups arrive, with your speed and easing.", Modifier.weight(1f)) }
                    PillButton("Close", Modifier.fillMaxWidth()) { model.close() }
                    PillButton("Play it again", Modifier.fillMaxWidth(), primary = false) { model.replayDemo() }
                }
                Sheet.Filter -> FilterSheet(model)
                Sheet.Sort -> SortBy.entries.forEach { sort ->
                    ItemRow(onClick = {
                        model.fileView = model.fileView.copy(sort = sort)
                        model.close()
                    }) {
                        Label(sort.help, Modifier.weight(1f))
                        if (model.fileView.sort == sort) Note("✓", color = LocalPalette.current.accentText)
                    }
                }
                is Sheet.Checked -> CheckedSheet(model, sheet)
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FilterSheet(model: AppViewModel) {
    val view = model.fileView
    val files = model.overview?.files.orEmpty()
    val devices = model.overview?.devices.orEmpty()
    fun choose(next: FileView) {
        model.fileView = next
    }
    Note("File type")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        remember(files) { extensions(files).take(30) }.forEach { extension ->
            val on = view.extension == extension
            ToolChip(".$extension", on) { choose(view.copy(extension = if (on) "" else extension)) }
        }
    }
    if (devices.isNotEmpty()) {
        Note("Synced devices")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val choices = devices.flatMap {
                listOf(DeviceFilter.On(it.id) to "On ${it.name}", DeviceFilter.NotOn(it.id) to "Not on ${it.name}")
            } + (DeviceFilter.OnlyHere to "Only here")
            choices.forEach { (filter, label) ->
                val on = view.device == filter
                ToolChip(label, on) { choose(view.copy(device = if (on) null else filter)) }
            }
        }
    }
    val matching = remember(files, view) { entries(files, view).size }
    PillButton("Show ${count(matching, "result")}", Modifier.fillMaxWidth()) { model.close() }
    PillButton("Clear filters", Modifier.fillMaxWidth(), primary = false) {
        choose(view.copy(query = "", extension = "", device = null))
    }
}

@Composable
private fun CheckedSheet(model: AppViewModel, sheet: Sheet.Checked) {
    val context = LocalContext.current
    Column(
        Modifier.fillMaxWidth(),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Image(
            painterResource(R.drawable.logo),
            contentDescription = null,
            modifier = Modifier.size(84.dp).clip(RoundedCornerShape(22.dp)),
        )
        when {
            sheet.failed -> {
                Heading("Could not check for updates")
                Note("Check your connection and try again.")
            }
            sheet.update != null -> Heading("Version ${sheet.update.version} is available")
            else -> {
                Heading("SyncFlow is up to date")
                Note("You have version ${model.version}.")
            }
        }
    }
    val update = sheet.update
    if (update != null) {
        PillButton("Get version ${update.version}", Modifier.fillMaxWidth()) {
            context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(update.page)))
        }
    }
    PillButton(if (update != null) "Later" else "OK", Modifier.fillMaxWidth(), primary = update == null) {
        model.close()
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
        InfinitySpinner(36.dp)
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
