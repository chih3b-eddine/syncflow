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
import com.syncflow.engine.DeviceFilter
import com.syncflow.engine.DeviceKind
import com.syncflow.engine.DeviceSummary
import com.syncflow.engine.FileView
import com.syncflow.engine.KeepVersion
import com.syncflow.engine.PendingDeletion
import com.syncflow.engine.Side
import com.syncflow.engine.SortBy
import com.syncflow.engine.SyncMode
import com.syncflow.engine.TwoVersions
import com.syncflow.engine.VersionFile
import java.io.File
import kotlinx.coroutines.delay

private fun title(sheet: Sheet): String = when (sheet) {
    Sheet.Add -> "Add a device"

    Sheet.AddComputer -> "Computer or phone"

    is Sheet.ShowCode -> "Scan this code"

    is Sheet.TypeCode -> "Type a code"

    Sheet.AddDrive -> "SSD or USB drive"

    is Sheet.Remove -> "Remove ${sheet.device.name}?"

    is Sheet.Mode -> "Sync mode for ${sheet.device.name}"

    is Sheet.Folder -> "Sync folder"

    is Sheet.Approve -> {
        val pending = sheet.outcome.report?.pendingDeletions?.size ?: 0
        "${count(pending, "deletion")} to approve"
    }

    is Sheet.Deleted -> if (sheet.replaced) "Earlier versions on this phone" else "Recently deleted on this phone"

    Sheet.Conflicts -> "Choose a version"

    is Sheet.Failed -> "${count(sheet.files.size, "file")} not synced with ${sheet.name}"

    is Sheet.Notice -> sheet.title

    Sheet.Pairing -> "Pairing…"

    Sheet.Reset -> "Reset settings?"

    is Sheet.Preview -> sheet.path.substringAfterLast('/')

    is Sheet.DeletedPreview -> sheet.file.path.substringAfterLast('/')

    Sheet.Filter -> "Filter"

    Sheet.Sort -> "Sort by"

    Sheet.DeleteCopies -> "Delete old copies on this phone?"

    is Sheet.LimitCopies -> "Limit old copies to ${limitName(sheet.limit)}?"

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
                                .setBeepEnabled(false)
                                // Follow the manifest, which says portrait.
                                .setOrientationLocked(false),
                        )
                    }
                    Choice("Show my QR code", "Let the other device scan this phone", model::showCode)
                    Choice("Type a code", "If there is no camera to scan with") {
                        model.open(Sheet.TypeCode())
                    }
                }

                is Sheet.ShowCode -> CodeSheet(sheet)

                is Sheet.TypeCode -> TypeSheet(model)

                Sheet.AddDrive -> DriveSheet(model)

                is Sheet.Remove -> {
                    val drive = sheet.device.kind == DeviceKind.DRIVE
                    Note(
                        "${sheet.device.name} and this phone stop syncing. No files are deleted on either of them.",
                    )
                    PillButton(
                        "Remove ${if (drive) "drive" else "device"}",
                        Modifier.fillMaxWidth(),
                        primary = false,
                        color = LocalPalette.current.bad,
                    ) { model.forget(sheet.device) }
                }

                is Sheet.Mode -> ModeSheet(model, sheet.device)

                is Sheet.Folder -> {
                    val drive = sheet.drive
                    val root = if (drive != null) sheet.start else Environment.getExternalStorageDirectory().path
                    FolderPicker(sheet.start, root) { path ->
                        if (drive != null) model.addDrive(drive, path) else model.chooseFolder(path)
                    }
                }

                is Sheet.Approve -> ApproveSheet(model, sheet.outcome)

                is Sheet.Deleted -> {
                    val nothing = if (sheet.replaced) "replaced" else "deleted"
                    if (sheet.restored.isNotEmpty()) {
                        Note(
                            "✓ Restored ${sheet.restored}",
                            color = LocalPalette.current.ok,
                        )
                    }
                    if (sheet.files.isEmpty()) Note("SyncFlow $nothing no files on this phone in the last 30 days.")
                    if (sheet.files.isNotEmpty()) {
                        Note(
                            "Files a sync or you $nothing on this phone. Tap one to preview it.",
                        )
                    }
                    sheet.files.take(100).forEach { file ->
                        ItemRow(onClick = { model.open(Sheet.DeletedPreview(file, sheet)) }) {
                            Column(Modifier.weight(1f)) {
                                Label(file.path)
                                Note("${formatBytes(file.size.toLong())} · $nothing ${day(file.since)}")
                            }
                            PillButton("Restore", primary = false) { model.restore(file, sheet.replaced) }
                        }
                    }
                }

                is Sheet.Preview -> {
                    Preview(File(model.folder, sheet.path))
                    if (sheet.toggle != null || sheet.removing) {
                        Note(sheet.path)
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
                    PillButton("Restore", Modifier.fillMaxWidth()) { model.restore(sheet.file, sheet.list.replaced) }
                    DeleteForGood(model, sheet)
                    PillButton("Back to the list", Modifier.fillMaxWidth(), primary = false) {
                        model.open(sheet.list)
                    }
                }

                Sheet.Conflicts -> ConflictSheet(model)

                is Sheet.Failed -> {
                    Note("The other files were synced. These are tried again at the next sync with ${sheet.name}.")
                    sheet.files.take(100).forEach { file ->
                        ItemRow {
                            Column(Modifier.weight(1f)) {
                                Label(file.path)
                                Note(failureText(file, "this phone", sheet.name))
                            }
                        }
                    }
                }

                Sheet.Pairing -> Box(Modifier.fillMaxWidth().padding(20.dp), Alignment.Center) {
                    InfinitySpinner(56.dp)
                }

                is Sheet.Notice -> {
                    Note(sheet.text)
                    if (sheet.conflicts) {
                        PillButton("Choose a version", Modifier.fillMaxWidth(), primary = false) {
                            model.open(Sheet.Conflicts)
                        }
                    }
                    PillButton("OK", Modifier.fillMaxWidth()) { model.close() }
                }

                Sheet.Reset -> {
                    Note(
                        "Only on this phone. Your files, sync folder and paired devices stay. The name of this phone is reset too.",
                    )
                    PillButton(
                        "Reset settings",
                        Modifier.fillMaxWidth(),
                        primary = false,
                        color = LocalPalette.current.bad,
                    ) { model.resetSettings() }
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

                is Sheet.LimitCopies -> {
                    if (sheet.frees > 0uL) {
                        Note(
                            "This deletes ${formatBytes(sheet.frees.toLong())} of deleted and replaced files for " +
                                "good, on this phone and on drives plugged into it, the oldest first. " +
                                "Your current files stay.",
                        )
                    }
                    if (model.hasDrives) {
                        Note("Drives that are not plugged in follow at their next sync with this phone.")
                    }
                    PillButton(
                        if (sheet.frees > 0uL) "Delete old copies" else "Set the limit",
                        Modifier.fillMaxWidth(),
                        primary = false,
                        color = LocalPalette.current.bad,
                    ) { model.applyLimit(sheet.limit) }
                }

                Sheet.DeleteCopies -> DeleteCopiesSheet(model)

                is Sheet.Checked -> CheckedSheet(model, sheet)
            }
        }
    }
}

/** Deletes the file in the preview for good, at the second tap. */
@Composable
private fun DeleteForGood(model: AppViewModel, sheet: Sheet.DeletedPreview) {
    var sure by remember(sheet) { mutableStateOf(false) }
    if (sure) Note("This deletes the copy on this phone. You can’t undo this.")
    PillButton(
        if (sure) "Yes, delete it for good" else "Delete for good",
        Modifier.fillMaxWidth(),
        primary = false,
        color = LocalPalette.current.bad,
    ) { if (sure) model.deleteForGood(sheet.file, sheet.list.replaced) else sure = true }
}

@Composable
private fun DeleteCopiesSheet(model: AppViewModel) {
    val copies = model.copies ?: return
    var deleted by remember { mutableStateOf(true) }
    var replaced by remember { mutableStateOf(true) }
    val frees = (if (deleted) copies.deleted else 0uL) + (if (replaced) copies.replaced else 0uL)
    Note(
        "They can’t be restored after this. Your current files stay." +
            if (model.hasDrives) " Copies on your drives stay too." else "",
    )
    if (copies.deleted > 0uL) {
        Toggle("Deleted files", formatBytes(copies.deleted.toLong()), deleted) { deleted = it }
    }
    if (copies.replaced > 0uL) {
        Toggle("Earlier versions", formatBytes(copies.replaced.toLong()), replaced) { replaced = it }
    }
    PillButton(
        "Delete ${formatBytes(frees.toLong())} for good",
        Modifier.fillMaxWidth(),
        enabled = frees > 0uL,
        primary = false,
        color = LocalPalette.current.bad,
    ) { model.deleteCopies(deleted, replaced) }
}

/** The drives plugged in, looked for again every second. */
@Composable
private fun DriveSheet(model: AppViewModel) {
    var volumes by remember { mutableStateOf(model.volumes()) }
    LaunchedEffect(Unit) {
        while (true) {
            delay(1_000)
            volumes = model.volumes()
        }
    }
    if (volumes.isEmpty()) {
        Note("Plug in a drive. It appears here within a few seconds.")
        Note(
            "If it does not, the phone cannot read its format. Most phones read exFAT, but not the Mac formats " +
                "APFS and Mac OS Extended. Changing the format erases the drive, so copy its files first.",
        )
    }
    volumes.forEach { volume ->
        if (remember(volume) { volume.readable() }) {
            Choice(volume.name, "Choose a folder on it") { model.open(Sheet.Folder(volume.path, volume.name)) }
        } else {
            Heading(volume.name)
            RestartForDrive()
        }
    }
}

@Composable
private fun ConflictSheet(model: AppViewModel) {
    val conflicts = model.overview?.conflicts.orEmpty()
    if (conflicts.isEmpty()) Note("Every file has one version.")
    conflicts.take(20).forEach { versions -> key(versions.copy.path) { ConflictRow(model, versions) } }
    if (conflicts.size > 20) Note("The other ${conflicts.size - 20} are shown after these.")
}

/** Both versions of one file. The one not kept stays 30 days. */
@Composable
private fun ConflictRow(model: AppViewModel, versions: TwoVersions) {
    // Shown under the file until one is chosen.
    var shown by remember { mutableStateOf<VersionFile?>(null) }
    val newerIsFile = versions.file.mtime >= versions.copy.mtime
    Label(versions.file.path)
    listOf(
        Triple(versions.file, newerIsFile, KeepVersion.FILE),
        Triple(versions.copy, !newerIsFile, KeepVersion.COPY),
    ).forEach { (version, newer, keep) ->
        ItemRow(onClick = { shown = if (shown == version) null else version }) {
            Column(Modifier.weight(1f)) {
                Label(if (newer) "Newer version" else "Older version")
                Note("${day(version.mtime)} · ${formatBytes(version.size.toLong())} · tap to preview")
            }
            PillButton("Keep", primary = false) { model.settle(versions, keep) }
        }
        if (shown == version) Preview(File(model.folder, version.path))
    }
    PillButton("Keep both", Modifier.fillMaxWidth(), primary = false) { model.settle(versions, KeepVersion.BOTH) }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun FilterSheet(model: AppViewModel) {
    val view = model.fileView
    val files = model.overview?.files
    val devices = model.overview?.devices.orEmpty()

    fun choose(next: FileView) {
        model.fileView = next
    }
    Note("File type")
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        remember(files) { files?.extensions().orEmpty().take(30) }.forEach { extension ->
            val on = view.extension == extension
            ToolChip(".$extension", selected = on) { choose(view.copy(extension = if (on) "" else extension)) }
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
                ToolChip(label, selected = on) { choose(view.copy(device = if (on) null else filter)) }
            }
        }
    }
    val matching = remember(files, view) { files?.list(view)?.entries?.size ?: 0 }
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
private fun ModeSheet(model: AppViewModel, device: DeviceSummary) {
    var mode by remember { mutableStateOf(device.mode) }
    var source by remember { mutableStateOf(device.source) }
    Segments(listOf("Both ways", "Mirror", "Backup"), mode.ordinal) { mode = SyncMode.entries[it] }
    if (mode != SyncMode.TWO_WAY) {
        Note("Files come from")
        Segments(listOf("This phone", device.name), source.ordinal) { source = Side.entries[it] }
    }
    Note(modeHelp(mode, source, "this phone", device.name))
    Note(
        "Deleted and replaced files can be restored for 30 days, within the space for old copies. " +
            "The mode applies from the next sync, on both devices.",
    )
    PillButton("Use this mode", Modifier.fillMaxWidth()) { model.setMode(device, mode, source) }
}

@Composable
private fun ApproveSheet(model: AppViewModel, outcome: Outcome) {
    val palette = LocalPalette.current
    val pending: List<PendingDeletion> = outcome.report?.pendingDeletions.orEmpty()
    var kept by remember { mutableStateOf(setOf<String>()) }
    val mirror = outcome.report?.mode == SyncMode.MIRROR
    val keeping = if (mirror) {
        "Choose Keep to leave a file there; the next sync asks again."
    } else {
        "Choose Keep to put a file back where it was deleted."
    }
    Note("${outcome.question()} $keeping Nothing is deleted until you confirm.")
    pending.take(200).forEach { item ->
        val keep = item.path in kept
        ItemRow(onClick = { kept = if (keep) kept - item.path else kept + item.path }) {
            Column(Modifier.weight(1f)) {
                Label(item.path)
                val (gone, left) = if (item.deletedOn == Side.THIS_DEVICE) {
                    "this phone" to outcome.name
                } else {
                    outcome.name to "this phone"
                }
                Note(if (mirror) "Only on $left" else "Deleted on $gone, still on $left")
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
    PillButton("Decide later", Modifier.fillMaxWidth(), primary = false) { model.close() }
}
