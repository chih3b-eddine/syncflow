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
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

enum class Screen(val title: String) {
    DEVICES("Devices"),
    FILES("Files"),
    CLEAN("Duplicates"),
    STATS("Dashboard"),
    SETTINGS("Settings"),
}

/** A mounted removable volume. */
data class Volume(val name: String, val path: String)

sealed interface Sheet {
    data object Add : Sheet
    data object AddComputer : Sheet
    data class ShowCode(val link: String, val address: String, val code: String) : Sheet
    data class TypeCode(val host: String = "", val code: String = "") : Sheet
    data object AddDrive : Sheet
    data class Remove(val device: DeviceSummary) : Sheet
    /** [start] is the folder shown first; [drive] names the volume being added. */
    data class Folder(val start: String, val drive: String? = null) : Sheet
    data class Approve(val outcome: Outcome) : Sheet
    data class Deleted(val files: List<TrashedFile>) : Sheet
    /** A file being previewed; from Duplicates it can also be marked for [removing]. */
    data class Preview(
        val file: OverviewFile,
        val removing: Boolean = false,
        val toggle: (() -> Unit)? = null,
    ) : Sheet
    /** A deleted file; [files] is the list to go back to. */
    data class DeletedPreview(val file: TrashedFile, val files: List<TrashedFile>) : Sheet
    data object Filter : Sheet
    data object Sort : Sheet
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
    var fileView by mutableStateOf(FileView())
    var scanning by mutableStateOf(false)
        private set
    /** When the folder was last read, for the Duplicates screen. */
    var scannedAt by mutableStateOf(0L)
        private set
    var checking by mutableStateOf(false)
        private set
    var sheet by mutableStateOf<Sheet?>(null)
        private set
    var message by mutableStateOf("")
    var overview by mutableStateOf<Overview?>(null)
        private set
    /** Ids of devices that answered, and drives that are plugged in. */
    var connected by mutableStateOf(setOf<String>())
    /** Those of [connected] that are reached through the cable. */
    var onUsb by mutableStateOf(setOf<String>())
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

    private var visible = false

    init {
        viewModelScope.launch { SyncRunner.state.collect { running = it } }
        viewModelScope.launch { SyncRunner.outcome.collect { it?.let(::finished) } }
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
            var before = false
            while (true) {
                withContext(Dispatchers.IO) { runCatching { cable.check() } }
                val now = isUsbConnected()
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
            .onFailure { message = "Other devices cannot reach this phone: ${it.message}" }
    }

    /** Runs a blocking engine call off the main thread. */
    private fun work(block: () -> Unit, then: () -> Unit = {}) {
        viewModelScope.launch {
            runCatching { withContext(Dispatchers.IO) { block() } }
                .onSuccess { then() }
                .onFailure { message = it.message ?: "Something went wrong." }
        }
    }

    fun refresh() {
        viewModelScope.launch {
            val seen = runCatching {
                withContext(Dispatchers.IO) { folderOverview(folder, stateDir) }
            }.onFailure { message = it.message.orEmpty() }.getOrNull() ?: return@launch
            overview = seen
            scannedAt = System.currentTimeMillis()
            checkConnections(seen.devices)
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
        // A message belongs to the screen it appeared on.
        if (next != screen) message = ""
        screen = next
    }

    private var probing = false

    private fun checkConnections(devices: List<DeviceSummary>) {
        if (probing) return
        probing = true
        viewModelScope.launch {
            val online = withContext(Dispatchers.IO) {
                devices.filter {
                    if (it.kind == DeviceKind.DRIVE) {
                        File(it.folder).isDirectory
                    } else {
                        isDeviceReachable(stateDir, it.id, connectionTo("", 0, deviceName))
                    }
                }.map { it.id }.toSet()
            }
            connected = online
            onUsb = online.filter { isDeviceOnUsb(it) }.toSet()
            probing = false
        }
    }

    // Sheets

    fun open(next: Sheet?) {
        if (sheet is Sheet.ShowCode && next !is Sheet.ShowCode) server.offerPairing(null)
        sheet = next
    }

    fun close() = open(null)

    // Syncing

    fun sync(device: DeviceSummary, decisions: Map<String, Decision> = emptyMap()) {
        val isDrive = device.kind == DeviceKind.DRIVE
        if (!isDrive && wifiOnly && device.id !in onUsb && !onWifi(getApplication())) {
            message = "Waiting for Wi-Fi. You can change this in Settings."
            return
        }
        message = ""
        SyncWorker.enqueue(getApplication(), SyncRequest(device.id, device.name, isDrive, decisions))
    }

    private fun finished(outcome: Outcome) {
        val report = outcome.report
        message = when {
            report == null -> outcome.error.orEmpty()
            report.failed.isNotEmpty() ->
                "${count(report.failed.size, "file")} could not be synced: ${report.failed.first().error}"
            report.conflicts.isNotEmpty() ->
                conflictMessage(report.conflictCopies, "this phone", outcome.name)
            report.cancelled -> "Sync stopped."
            else -> ""
        }
        if (report != null && report.pendingDeletions.isNotEmpty()) open(Sheet.Approve(outcome))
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
            message = "Turn on \"Reachable while open\" in Settings first."
            return
        }
        // With only a cable, the address is a placeholder: the cable is tried first.
        val address = localAddress() ?: "127.0.0.1".takeIf { isUsbConnected() }
        if (address == null) {
            message = "Connect to Wi-Fi first."
            return
        }
        val before = overview?.devices?.size ?: 0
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

    private fun waitForPairing(devicesBefore: Int) {
        viewModelScope.launch {
            while (sheet is Sheet.ShowCode) {
                delay(2_000)
                val seen = withContext(Dispatchers.IO) {
                    runCatching { folderOverview(folder, stateDir) }.getOrNull()
                } ?: continue
                if (seen.devices.size > devicesBefore) {
                    overview = seen
                    close()
                    message = "Paired."
                    refresh()
                }
            }
        }
    }

    /** Accepts the syncflow://pair link another device shows. */
    fun scanned(link: String) {
        val uri = Uri.parse(link)
        val host = uri.getQueryParameter("host")
        val code = uri.getQueryParameter("code")
        if (uri.scheme != "syncflow" || uri.host != "pair" || host == null || code == null) {
            message = "That is not a SyncFlow pairing code."
            return
        }
        val port = uri.getQueryParameter("port")?.toIntOrNull() ?: SERVER_PORT
        pair(host, port, code, uri.getQueryParameter("fp"))
    }

    fun pair(address: String, port: Int, code: String, fingerprint: String?) {
        close()
        message = "Pairing…"
        work({
            pairDevice(
                connectionTo(address.trim(), port, deviceName), code.trim(),
                SERVER_PORT.toUShort(), stateDir, fingerprint,
            )
        }) {
            message = "Paired."
            refresh()
        }
    }

    fun addDrive(name: String, path: String) {
        close()
        work({ addSyncDrive(stateDir, name, path) }) { refresh() }
    }

    fun forget(device: DeviceSummary) {
        close()
        work({ forgetDevice(stateDir, device.id) }) {
            message = "Removed ${device.name}. No files were deleted."
            refresh()
        }
    }

    // Files and duplicates

    fun chooseFolder(path: String) {
        close()
        folder = path
        preferences.folder = path
        fileView = FileView()
        overview = null
        restartServer()
        refresh()
    }

    fun removeDuplicates(paths: List<String>, everywhere: Boolean) {
        val others = if (everywhere) overview?.devices?.map { it.id }.orEmpty() else emptyList()
        var removed = 0uL
        work({ removed = removeDuplicateFiles(folder, stateDir, paths, others) }) {
            val noun = if (removed == 1uL) "copy" else "copies"
            message = "Moved $removed $noun to the trash."
            refresh()
        }
    }

    fun showDeleted() {
        var files = emptyList<TrashedFile>()
        work({ files = recentlyDeleted(folder, stateDir) }) { open(Sheet.Deleted(files)) }
    }

    fun restore(file: TrashedFile) {
        var path = ""
        work({ path = restoreDeleted(folder, stateDir, file.id) }) {
            message = "Restored $path."
            showDeleted()
            refresh()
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
