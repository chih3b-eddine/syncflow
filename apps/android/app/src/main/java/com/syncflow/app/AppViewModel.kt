package com.syncflow.app

import android.app.Application
import android.net.Uri
import android.os.Environment
import android.os.storage.StorageManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import com.syncflow.engine.*
import java.io.File
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext

enum class Screen(val title: String) {
    DEVICES("Devices"),
    FILES("Files"),
    CLEAN("Duplicates"),
    STATS("Dashboard"),
    SETTINGS("Settings"),
}

/** A mounted removable volume. */
data class Volume(val name: String, val path: String) {
    /**
     * Android gives access to USB drives when an app starts, so not yet to one that was just
     * allowed to use files.
     */
    fun readable() = File(path).listFiles() != null
}

sealed interface Sheet {
    data object Add : Sheet

    data object AddComputer : Sheet

    data class ShowCode(val link: String, val address: String, val code: String) : Sheet

    data class TypeCode(val host: String = "", val code: String = "") : Sheet

    data object AddDrive : Sheet

    data class Remove(val device: DeviceSummary) : Sheet

    data class Mode(val device: DeviceSummary) : Sheet

    /** [start] is the folder shown first; [drive] names the volume being added. */
    data class Folder(val start: String, val drive: String? = null) : Sheet

    data class Approve(val outcome: Outcome) : Sheet

    /** Deleted files, or with [replaced] earlier versions of files; [restored] was just put back. */
    data class Deleted(val files: List<TrashedFile>, val replaced: Boolean, val restored: String = "") : Sheet

    /** Files with two versions; read from the overview, so it follows each choice. */
    data object Conflicts : Sheet

    data class Failed(val files: List<FailedFile>, val name: String) : Sheet

    /** Something to tell; with [conflicts], files wait for a choice between two versions. */
    data class Notice(val title: String, val text: String, val conflicts: Boolean = false) : Sheet

    data object Pairing : Sheet

    /** Asks before the settings go back to their defaults. */
    data object Reset : Sheet

    /** A file being previewed; from Duplicates it can also be marked for [removing]. */
    data class Preview(val path: String, val removing: Boolean = false, val toggle: (() -> Unit)? = null) : Sheet

    /** A deleted or replaced file; [list] is the one to go back to. */
    data class DeletedPreview(val file: TrashedFile, val list: Deleted) : Sheet

    data object Filter : Sheet

    data object Sort : Sheet

    /** Asks before a [limit] deletes [frees] bytes of old copies. */
    data class LimitCopies(val limit: ULong?, val frees: ULong) : Sheet

    data object DeleteCopies : Sheet

    /** The answer to "check now": a newer [update], none, or a [failed] check. */
    data class Checked(val update: Update?, val failed: Boolean) : Sheet
}

class AppViewModel(app: Application) : AndroidViewModel(app) {
    private val preferences = Preferences(app)
    private val stateDir = app.filesDir.path
    private val server = PhoneServer.of(app)
    private val cable = Cable(app)
    private var watching: Job? = null

    var screen by mutableStateOf(Screen.DEVICES)
        private set
    var fileView by mutableStateOf(FileView(sort = SortBy.NAME))
    var scanning by mutableStateOf(false)
        private set

    var checking by mutableStateOf(false)
        private set
    var sheet by mutableStateOf<Sheet?>(null)
        private set
    var overview by mutableStateOf<Overview?>(null)
        private set

    /** Space taken by deleted and replaced files. */
    var copies by mutableStateOf<OldCopies?>(null)
        private set

    /** Ids of devices that answered, and drives that are plugged in. */
    var connected by mutableStateOf(setOf<String>())

    /** Those of [connected] that are reached through the cable. */
    var onUsb by mutableStateOf(setOf<String>())
        private set

    /** A drive is plugged in, but Android lets this app in only after a restart. */
    var driveLocked by mutableStateOf(false)
        private set
    var running by mutableStateOf<RunState?>(null)
        private set
    var update by mutableStateOf<Update?>(null)
        private set

    var folder by mutableStateOf(preferences.folder)
        private set
    var theme by mutableStateOf(preferences.theme)
        private set
    var deviceName by mutableStateOf(preferences.deviceName)
        private set
    var reachable by mutableStateOf(preferences.reachable)
        private set
    var stayReachable by mutableStateOf(preferences.stayReachable)
        private set
    var wifiOnly by mutableStateOf(preferences.wifiOnly)
        private set
    var autoSync by mutableStateOf(preferences.autoSync)
        private set
    var mirrorDeletes by mutableStateOf(preferences.mirrorDeletes)
        private set
    var paused by mutableStateOf(preferences.paused)
        private set
    var dailyDriveSync by mutableStateOf(preferences.dailyDriveSync)
        private set
    var checkUpdates by mutableStateOf(preferences.checkUpdates)
        private set
    var ignored by mutableStateOf(preferences.ignored)
        private set
    var vibrate by mutableStateOf(preferences.vibrate)
        private set

    val version: String =
        app.packageManager.getPackageInfo(app.packageName, 0).versionName.orEmpty()

    /** Popups that came while another was open. */
    private val waiting = ArrayDeque<Sheet>()

    /** The last notice for each problem that is found again and again, such as a missing folder. */
    private val told = mutableMapOf<String, Sheet>()

    private var visible = false

    init {
        viewModelScope.launch { SyncRunner.state.collect { running = it } }
        viewModelScope.launch {
            SyncRunner.outcome.collect {
                // Told once, not again by the next window.
                it?.let(::finished)
                SyncRunner.outcome.compareAndSet(it, null)
            }
        }
        // Keeps cards and tags current, including syncs started elsewhere.
        viewModelScope.launch {
            while (isActive) {
                delay(60_000)
                if (visible) refresh()
            }
        }
    }

    // Lifecycle

    fun onVisible() {
        visible = true
        if (!Environment.isExternalStorageManager()) return
        File(folder).mkdirs()
        prepareData(getApplication())
        ReachableService.release()
        // Restarting would cut off a device that is syncing right now.
        if (!server.running) restartServer()
        refresh()
        watchCable()
        val day = 24 * 60 * 60 * 1000L
        if (checkUpdates && System.currentTimeMillis() - preferences.lastUpdateCheck > day) {
            lookForUpdate(quiet = true)
        }
    }

    fun onHidden() {
        visible = false
        watching?.cancel()
        val stays = server.running && (stayReachable || server.syncing) &&
            ReachableService.start(getApplication())
        if (!stays) server.stop()
        // A song must not keep playing unseen.
        if (sheet is Sheet.Preview || sheet is Sheet.DeletedPreview) close()
    }

    override fun onCleared() {
        if (!ReachableService.running) server.stop()
        cable.stop()
    }

    private fun watchCable() {
        watching?.cancel()
        watching = viewModelScope.launch {
            var before: Pair<Boolean, Set<String>>? = null
            while (true) {
                val drives = withContext(Dispatchers.IO) {
                    runCatching { cable.check() }
                    volumes()
                }
                val locked = withContext(Dispatchers.IO) { drives.filterNot { it.readable() } }
                driveLocked = locked.isNotEmpty()
                val now = isUsbConnected() to (drives - locked.toSet()).map { it.path }.toSet()
                if (now != before) refresh()
                before = now
                delay(2_000)
            }
        }
    }

    private fun restartServer() {
        server.stop()
        if (!visible || !reachable) return
        runCatching { server.start(folder, stateDir, deviceName) }
            .onFailure {
                tellOnce("server", "Phone not reachable", "Other devices cannot reach this phone. ${explain(it)}")
            }
            .onSuccess { told -= "server" }
    }

    /** Runs a blocking engine call off the main thread. */
    private fun work(block: () -> Unit, then: () -> Unit = {}) {
        viewModelScope.launch {
            runCatching { withContext(Dispatchers.IO) { block() } }
                .onSuccess { then() }
                .onFailure { tell("Something went wrong", explain(it)) }
        }
    }

    fun refresh() {
        viewModelScope.launch {
            val seen = runCatching {
                withContext(Dispatchers.IO) { look() }
            }.onFailure { tellOnce("folder", "Cannot read the sync folder on this phone", explain(it)) }
                .getOrNull() ?: return@launch
            told -= "folder"
            overview = seen
            copies = withContext(Dispatchers.IO) {
                runCatching { oldCopies(folder, stateDir) }.getOrNull()
            }
            checkConnections(seen.devices)
            syncWhatIsDue(seen)
        }
    }

    private fun look() = folderOverview(folder, stateDir, preferences.ignored)

    private fun syncWhatIsDue(seen: Overview) {
        if (!autoSync || !visible || running != null || SyncRunner.autoQueued) return
        if (seen.devices.none { it.syncDue }) return
        SyncRunner.autoQueued = true
        viewModelScope.launch {
            var queued = false
            try {
                val device = deviceDue(getApplication(), stateDir)
                // The user may have started a sync, or turned this off, meanwhile.
                if (device != null && autoSync && running == null) {
                    val isDrive = device.kind == DeviceKind.DRIVE
                    SyncWorker.enqueue(
                        getApplication(),
                        SyncRequest(device.id, device.name, isDrive, changeId = device.changeId),
                    )
                    queued = true
                }
            } finally {
                // Otherwise the worker says when it is done.
                if (!queued) SyncRunner.autoQueued = false
            }
        }
    }

    /** "Scan again": re-reads the folder, showing that it did. */
    fun rescan() {
        if (scanning) return
        scanning = true
        viewModelScope.launch {
            refresh()
            delay(900)
            scanning = false
        }
    }

    fun show(next: Screen) {
        screen = next
    }

    private var probing = false

    private fun checkConnections(devices: List<DeviceSummary>) {
        val (drives, others) = devices.partition { it.kind == DeviceKind.DRIVE }
        val driveIds = drives.map { it.id }.toSet()
        viewModelScope.launch {
            // At once: devices that do not answer take seconds.
            val plugged = withContext(Dispatchers.IO) { drives.filter { File(it.folder).isDirectory } }
            connected = connected - driveIds + plugged.map { it.id }
            if (probing) return@launch
            probing = true
            val online = withContext(Dispatchers.IO) {
                others.filter { isDeviceReachable(stateDir, it.id, connectionTo("", 0, deviceName)) }
            }.map { it.id }.toSet()
            connected = connected.intersect(driveIds) + online
            onUsb = online.filter { isDeviceOnUsb(it) }.toSet()
            probing = false
        }
    }

    // Sheets

    fun open(next: Sheet?) {
        if (sheet is Sheet.ShowCode && next !is Sheet.ShowCode) server.offerPairing(null)
        sheet = next
    }

    /** Closes the popup, or shows the next one waiting. */
    fun close() = open(waiting.removeFirstOrNull())

    /** Answers something the user did, in place of the popup they did it in. */
    private fun tell(title: String, text: String) {
        val notice = Sheet.Notice(title, text)
        when (sheet) {
            is Sheet.Notice, is Sheet.Approve, is Sheet.Failed, is Sheet.ShowCode -> showLater(notice)
            else -> open(notice)
        }
    }

    /** Shows what nobody is waiting for, once no other popup is open. */
    private fun showLater(next: Sheet) {
        if (sheet == null) {
            open(next)
        } else if (next != sheet && next !in waiting) {
            waiting += next
        }
    }

    /** Says it again only when it changed, or went away in between. */
    private fun tellOnce(problem: String, title: String, text: String) {
        val notice = Sheet.Notice(title, text)
        if (told.put(problem, notice) != notice) showLater(notice)
    }

    // Syncing

    fun sync(device: DeviceSummary, decisions: Map<String, Decision> = emptyMap()) {
        val isDrive = device.kind == DeviceKind.DRIVE
        if (!isDrive && wifiOnly && device.id !in onUsb && !onWifi(getApplication())) {
            tell(
                "This phone is not on Wi-Fi",
                "Connect it to sync with ${device.name}, or turn off “Wi-Fi only” in Settings.",
            )
            return
        }
        setPaused(device.id, false)
        SyncWorker.enqueue(getApplication(), SyncRequest(device.id, device.name, isDrive, decisions))
    }

    /** Stops now; "Resume" goes on where it stopped, even after a restart. */
    fun pause(device: DeviceSummary) {
        setPaused(device.id, true)
        SyncRunner.cancel()
    }

    private fun setPaused(id: String, value: Boolean) {
        paused = if (value) paused + id else paused - id
        preferences.paused = paused
    }

    private fun finished(outcome: Outcome) {
        val report = outcome.report
        val pending = report?.pendingDeletions.orEmpty()
        val failed = report?.failed.orEmpty()
        when {
            // An automatic sync tries again by itself.
            report == null -> if (!outcome.auto) {
                showLater(Sheet.Notice("Could not sync with ${outcome.name}", outcome.error.orEmpty()))
            }

            // Nothing opens over what the user is doing unless they asked for this sync.
            pending.isNotEmpty() -> if (outcome.auto) {
                tellOnce(
                    outcome.deviceId,
                    "${count(pending.size, "deletion")} to approve",
                    outcome.question() +
                        "\nTo answer, press Sync next to ${outcome.name} under Devices.",
                )
            } else {
                open(Sheet.Approve(outcome))
            }

            failed.isNotEmpty() -> if (outcome.auto) {
                tellOnce(
                    outcome.deviceId,
                    "${count(failed.size, "file")} not synced with ${outcome.name}",
                    "${failed.first().path}\n${failureText(failed.first(), "this phone", outcome.name)}",
                )
            } else {
                open(Sheet.Failed(failed, outcome.name))
            }

            // A paused device says so on its card.
            report.cancelled -> if (outcome.deviceId !in paused) {
                showLater(
                    Sheet.Notice(
                        "Sync with ${outcome.name} stopped",
                        "To go on, press Sync next to ${outcome.name} under Devices.",
                    ),
                )
            }

            else -> {
                told -= outcome.deviceId
                val text = syncSummary(report, "this phone", outcome.name)
                val conflicts = report.conflicts.isNotEmpty()
                if (outcome.asked) showLater(Sheet.Notice("In sync with ${outcome.name}", text, conflicts))
            }
        }
        refresh()
    }

    fun confirmDeletions(outcome: Outcome, decisions: Map<String, Decision>) {
        close()
        overview?.devices?.firstOrNull { it.id == outcome.deviceId }?.let { sync(it, decisions) }
    }

    // Devices

    fun volumes(): List<Volume> {
        val app = getApplication<Application>()
        return app.getSystemService(StorageManager::class.java).storageVolumes
            .filter { it.isRemovable && it.state == Environment.MEDIA_MOUNTED }
            .mapNotNull { volume ->
                volume.directory?.let { Volume(volume.getDescription(app), it.path) }
            }
    }

    fun showCode() {
        if (!server.running) {
            tell("Cannot show this phone’s code", "Turn on “Reachable while open” in Settings first.")
            return
        }
        // With only a cable, the address is a placeholder: the cable is tried first.
        val address = localAddress() ?: "127.0.0.1".takeIf { isUsbConnected() }
        if (address == null) {
            tell("Cannot show this phone’s code", "Connect this phone to Wi-Fi first.")
            return
        }
        val before = overview?.devices.orEmpty().map { it.id }.toSet()
        work({}) {
            val code = generatePairingCode()
            server.offerPairing(code)
            val link = Uri.Builder().scheme("syncflow").authority("pair")
                .appendQueryParameter("host", address)
                .appendQueryParameter("port", SERVER_PORT.toString())
                .appendQueryParameter("code", code)
                .appendQueryParameter("fp", pairingFingerprint(stateDir))
                .build().toString()
            open(Sheet.ShowCode(link, "$address:$SERVER_PORT", code))
            waitForPairing(before)
        }
    }

    private fun waitForPairing(before: Set<String>) {
        viewModelScope.launch {
            while (sheet is Sheet.ShowCode) {
                delay(2_000)
                val seen = withContext(Dispatchers.IO) {
                    runCatching { look() }.getOrNull()
                } ?: continue
                val added = seen.devices.firstOrNull { it.id !in before }
                if (added != null) {
                    overview = seen
                    close()
                    tellPaired(added.name)
                    refresh()
                }
            }
        }
    }

    private fun tellPaired(name: String) =
        tell("Paired with $name", "To start, press Sync next to $name under Devices.")

    /** Accepts the syncflow://pair link another device shows. */
    fun scanned(link: String) {
        val uri = Uri.parse(link)
        val host = uri.getQueryParameter("host")
        val code = uri.getQueryParameter("code")
        if (uri.scheme != "syncflow" || uri.host != "pair" || host == null || code == null) {
            tell("Not a SyncFlow code", "Scan the code SyncFlow shows on the other device.")
            return
        }
        val port = uri.getQueryParameter("port")?.toIntOrNull() ?: SERVER_PORT
        pair(host, port, code, uri.getQueryParameter("fp"))
    }

    fun pair(address: String, port: Int, code: String, fingerprint: String?) {
        open(Sheet.Pairing)
        var name = "the other device"
        work({
            val id = pairDevice(
                connectionTo(address.trim(), port, deviceName),
                code.trim(),
                SERVER_PORT.toUShort(),
                stateDir,
                fingerprint,
            )
            runCatching { look() }.getOrNull()?.devices?.firstOrNull { it.id == id }?.let { name = it.name }
        }) {
            tellPaired(name)
            refresh()
        }
    }

    fun addDrive(name: String, path: String) {
        close()
        work({ addSyncDrive(stateDir, name, path) }) { refresh() }
    }

    /** Used from the next sync on, by the other device too. */
    fun setMode(device: DeviceSummary, mode: SyncMode, source: Side) {
        close()
        work({ setSyncMode(stateDir, device.id, mode, source) }) { refresh() }
    }

    fun forget(device: DeviceSummary) {
        close()
        setPaused(device.id, false)
        work({ forgetDevice(stateDir, device.id) }) {
            tell("Removed ${device.name}", "It no longer syncs with this phone. No files were deleted.")
            refresh()
        }
    }

    // Files and duplicates

    fun chooseFolder(path: String) {
        close()
        folder = path
        preferences.folder = path
        prepareData(getApplication())
        fileView = FileView(sort = fileView.sort)
        overview = null
        restartServer()
        refresh()
    }

    fun removeDuplicates(paths: List<String>, everywhere: Boolean) {
        val ids = if (everywhere) overview?.devices?.map { it.id }.orEmpty() else emptyList()
        var removed = 0uL
        work({ removed = removeDuplicateFiles(folder, stateDir, paths, ids) }) {
            val noun = if (removed == 1uL) "copy" else "copies"
            val later = if (everywhere) " They leave your other devices at their next sync." else ""
            tell(
                "Moved $removed $noun to SyncFlow’s trash on this phone",
                "Get them back in Settings, under Recently deleted.$later",
            )
            refresh()
        }
    }

    fun showDeleted(restored: String = "") {
        var files = emptyList<TrashedFile>()
        work({ files = recentlyDeleted(folder, stateDir) }) { open(Sheet.Deleted(files, false, restored)) }
    }

    fun showReplaced(restored: String = "") {
        var files = emptyList<TrashedFile>()
        work({ files = replacedFiles(folder, stateDir) }) { open(Sheet.Deleted(files, true, restored)) }
    }

    fun restore(file: TrashedFile, replaced: Boolean) {
        var path = ""
        work({
            path = if (replaced) {
                restoreVersion(folder, stateDir, file.id)
            } else {
                restoreDeleted(folder, stateDir, file.id)
            }
        }) {
            if (replaced) showReplaced(path) else showDeleted(path)
            refresh()
        }
    }

    fun deleteForGood(file: TrashedFile, replaced: Boolean) =
        work({ deleteOldCopy(folder, stateDir, file.id, replaced) }) {
            if (replaced) showReplaced() else showDeleted()
            refresh()
        }

    fun deleteCopies(deleted: Boolean, replaced: Boolean) {
        close()
        var freed = 0uL
        work({ freed = deleteOldCopies(folder, stateDir, deleted, replaced) }) {
            tell("Old copies deleted", "${formatBytes(freed.toLong())} freed on this phone.")
            refresh()
        }
    }

    val hasDrives get() = overview?.devices.orEmpty().any { it.kind == DeviceKind.DRIVE }

    /** Limits the space of old copies, asking first if that deletes some. */
    fun chooseLimit(limit: ULong?) {
        val current = copies?.limit
        if (limit == current) return
        val lower = limit != null && (current == null || limit < current)
        var frees = 0uL
        work({ frees = limitWouldFree(folder, stateDir, limit) }) {
            if (frees > 0uL || (lower && hasDrives)) open(Sheet.LimitCopies(limit, frees)) else applyLimit(limit)
        }
    }

    fun applyLimit(limit: ULong?) {
        close()
        work({ limitOldCopies(folder, stateDir, limit) }) { refresh() }
    }

    /** Settles a file with two versions; the other devices follow at the next sync. */
    fun settle(versions: TwoVersions, keep: KeepVersion) {
        var seen: Overview? = null
        work({
            settleVersions(folder, stateDir, versions.copy.path, keep)
            seen = look()
        }) {
            overview = seen
            if (seen?.conflicts.isNullOrEmpty()) close() else open(Sheet.Conflicts)
        }
    }

    // Settings

    fun chooseTheme(choice: ThemeChoice) {
        theme = choice
        preferences.theme = choice
    }

    private var renaming: Job? = null

    fun rename(name: String) {
        deviceName = name
        preferences.deviceName = name.ifBlank { android.os.Build.MODEL }
        // Other devices see the new name once typing has stopped.
        renaming?.cancel()
        renaming = viewModelScope.launch {
            delay(1_500)
            if (running == null && !server.syncing) restartServer()
        }
    }

    fun updateReachable(value: Boolean) {
        reachable = value
        preferences.reachable = value
        restartServer()
    }

    fun updateStayReachable(value: Boolean) {
        stayReachable = value
        preferences.stayReachable = value
    }

    fun updateWifiOnly(value: Boolean) {
        wifiOnly = value
        preferences.wifiOnly = value
    }

    fun updateAutoSync(value: Boolean) {
        autoSync = value
        preferences.autoSync = value
        SyncWorker.setAuto(getApplication(), value)
        if (value) refresh()
    }

    fun updateMirrorDeletes(value: Boolean) {
        mirrorDeletes = value
        preferences.mirrorDeletes = value
    }

    fun updateDaily(value: Boolean) {
        dailyDriveSync = value
        preferences.dailyDriveSync = value
        SyncWorker.setDaily(getApplication(), value)
    }

    fun updateCheckUpdates(value: Boolean) {
        checkUpdates = value
        preferences.checkUpdates = value
    }

    fun updateVibrate(value: Boolean) {
        vibrate = value
        preferences.vibrate = value
    }

    fun updateIgnored(text: String) {
        ignored = text
        preferences.ignored = text
    }

    /** The folder, the devices and all files stay as they are. */
    fun resetSettings() {
        close()
        preferences.reset()
        chooseTheme(preferences.theme)
        updateVibrate(preferences.vibrate)
        updateStayReachable(preferences.stayReachable)
        updateWifiOnly(preferences.wifiOnly)
        updateAutoSync(preferences.autoSync)
        updateMirrorDeletes(preferences.mirrorDeletes)
        updateDaily(preferences.dailyDriveSync)
        updateCheckUpdates(preferences.checkUpdates)
        updateIgnored(preferences.ignored)
        if (!reachable) updateReachable(preferences.reachable)
        rename(preferences.deviceName)
        if (copies?.limit != null) applyLimit(null)
    }

    /** The daily check says nothing; "check now" answers in a popup. */
    fun lookForUpdate(quiet: Boolean = false) {
        if (checking) return
        if (!quiet) checking = true
        viewModelScope.launch {
            // Long enough for the spinner to be seen.
            if (!quiet) delay(700)
            var found: Update? = null
            val failed = runCatching { found = withContext(Dispatchers.IO) { findUpdate(version) } }.isFailure
            if (!failed) {
                preferences.lastUpdateCheck = System.currentTimeMillis()
                update = found
            }
            if (!quiet) {
                checking = false
                if (sheet == null) open(Sheet.Checked(found, failed))
            }
        }
    }
}
