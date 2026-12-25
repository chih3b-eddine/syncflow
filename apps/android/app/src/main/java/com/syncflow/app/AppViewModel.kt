package com.syncflow.app

import android.app.Application
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.os.storage.StorageManager
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import androidx.work.WorkInfo
import androidx.work.WorkManager
import com.syncflow.engine.*
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File

data class Drive(val name: String, val path: String, val library: String?)
data class Peer(val host: String, val port: Int, val name: String)

/** Which folder the Files tab is showing. */
enum class Side { PHONE, SSD }

/** A two-way or mirror job waiting for the user to confirm its preview. */
data class Preview(val job: SyncJob, val text: String)

class AppViewModel(app: Application) : AndroidViewModel(app) {
    private val prefs = app.getSharedPreferences("syncflow", 0)
    private val tokens = TokenStore(app)
    private val activityLog = ActivityLog(app)
    private val stateDir = app.filesDir.path
    val certificate = File(app.filesDir, SyncWorker.CERTIFICATE)

    var folder by mutableStateOf(
        prefs.getString("folder", null)
            ?: (Environment.getExternalStorageDirectory().path + "/DCIM"),
    )
        private set
    var ssd by mutableStateOf(prefs.getString("ssd", "") ?: "")
        private set
    /** Name of the SyncFlow library at [ssd], or null when there is none. */
    var library by mutableStateOf<String?>(null)
        private set
    var mode by mutableStateOf(SyncMode.BACKUP)
    /** Glob patterns, separated by commas or new lines. */
    var exclusions by mutableStateOf(prefs.getString("exclusions", "") ?: "")
        private set
    var host by mutableStateOf(prefs.getString("host", "") ?: "")
    var port by mutableStateOf(prefs.getString("port", "49320") ?: "49320")
    var code by mutableStateOf("")
    var useTls by mutableStateOf(certificate.isFile)
    var status by mutableStateOf("")
    var busy by mutableStateOf(false)
        private set
    var running by mutableStateOf<RunState?>(null)
        private set
    var queued by mutableStateOf(listOf<String>())
        private set
    var drives by mutableStateOf(listOf<Drive>())
        private set
    var pairs by mutableStateOf(listOf<Relationship>())
        private set
    var history by mutableStateOf(activityLog.latest())
        private set
    var conflicts by mutableStateOf(listOf<ConflictInfo>())
        private set
    var peers by mutableStateOf(readPeers())
        private set
    var preview by mutableStateOf<Preview?>(null)

    var side by mutableStateOf(Side.PHONE)
        private set
    /** Folder shown in the Files tab, relative to the side's root ("" is the root). */
    var browsing by mutableStateOf("")
        private set
    var query by mutableStateOf("")
    /** Null unless a search is showing. */
    var results by mutableStateOf<List<FileEntry>?>(null)
        private set
    var duplicates by mutableStateOf<List<DuplicateGroup>?>(null)
        private set
    var selected by mutableStateOf(setOf<String>())
        private set

    init {
        tokens.migrate(peers)
        refreshPairs()
        refreshLibrary()
        viewModelScope.launch { SyncRunner.state.collect { running = it } }
        viewModelScope.launch {
            SyncRunner.outcome.collect {
                if (it != null) {
                    status = it.message
                    history = activityLog.latest()
                }
            }
        }
        viewModelScope.launch {
            WorkManager.getInstance(app).getWorkInfosForUniqueWorkFlow(SyncWorker.QUEUE)
                .collect { infos ->
                    queued = infos
                        .filter {
                            it.state == WorkInfo.State.ENQUEUED || it.state == WorkInfo.State.BLOCKED
                        }
                        .map { info ->
                            info.tags.firstOrNull { it.startsWith(SyncWorker.LABEL_TAG) }
                                ?.removePrefix(SyncWorker.LABEL_TAG) ?: "Sync"
                        }
                }
        }
    }

    /** Runs a short engine call off the main thread and shows its message. */
    private fun work(label: String, block: () -> String) {
        if (busy) return
        busy = true
        status = "$label…"
        viewModelScope.launch {
            status = withContext(Dispatchers.IO) {
                runCatching(block).getOrElse { "$label failed: ${it.message}" }
            }
            busy = false
        }
    }

    // Folders, drives and libraries

    fun chooseFolder(path: String) {
        folder = path
        prefs.edit().putString("folder", path).apply()
        show(side)
    }

    fun chooseSsd(path: String) {
        ssd = path
        conflicts = emptyList()
        prefs.edit().putString("ssd", path).apply()
        refreshLibrary()
        show(side)
    }

    private fun libraryName(path: String): String? =
        runCatching { SyncEngine().use { it.recognizeLibrary(path)?.name } }.getOrNull()

    private fun refreshLibrary() {
        library = if (ssd.isNotBlank()) libraryName(ssd) else null
    }

    /** Mounted removable volumes (USB SSDs and SD cards). */
    fun refreshDrives() {
        val app = getApplication<Application>()
        val manager = app.getSystemService(StorageManager::class.java)
        drives = manager.storageVolumes
            .filter { it.isRemovable && it.state == Environment.MEDIA_MOUNTED }
            .mapNotNull { volume ->
                volume.directory?.let {
                    Drive(volume.getDescription(app), it.path, libraryName(it.path))
                }
            }
        refreshLibrary()
    }

    /** Adds SyncFlow's metadata folder; existing files are not touched. */
    fun createLibrary() = work("Creating library") {
        requireSsd()
        val created = SyncEngine().use { it.initLibrary(ssd, null) }
        library = created.name
        "Library ${created.name} is ready."
    }

    private fun requireSsd() {
        require(ssd.isNotBlank() && File(ssd).isDirectory) {
            "Choose an SSD folder, and check that the drive is connected."
        }
    }

    // Syncing

    fun updateExclusions(text: String) {
        exclusions = text
        prefs.edit().putString("exclusions", text).apply()
    }

    private fun exclusionList() =
        exclusions.split(',', '\n').map(String::trim).filter(String::isNotEmpty)

    private fun ssdJob() = SyncJob(
        label = "SSD ${mode.label()}",
        source = folder,
        destination = ssd,
        mode = mode,
        exclusions = exclusionList(),
    )

    private fun enqueue(job: SyncJob) {
        preview = null
        SyncWorker.enqueue(getApplication(), job)
        status = "${job.label} added to the queue."
    }

    /** Backup only adds and updates, so it starts at once; other modes preview. */
    private fun request(job: SyncJob) {
        if (job.mode == SyncMode.BACKUP) return enqueue(job)
        work("Preview") {
            require(File(job.source).isDirectory) { "The source folder is not available." }
            require(File(job.destination).isDirectory) { "The destination is not available." }
            val plan = SyncEngine().use {
                it.planDirectories(job.source, job.destination, job.mode, job.exclusions)
            }
            val counts = plan.counts.entries.joinToString("\n") { "${it.key}: ${it.value}" }
            preview = Preview(job, "${job.source}\n${job.destination}\n\n$counts")
            "Review the preview."
        }
    }

    fun syncSsd() = request(ssdJob())

    fun confirmPreview() {
        preview?.let { enqueue(it.job) }
    }

    fun scheduleDaily() {
        if (!File(ssd).isDirectory) {
            status = "Choose an SSD folder first."
            return
        }
        val job = ssdJob().copy(label = "Daily backup", mode = SyncMode.BACKUP)
        SyncWorker.scheduleDaily(getApplication(), job)
        status = "Daily backup scheduled (runs while charging)."
    }

    fun cancelDaily() {
        SyncWorker.cancelDaily(getApplication())
        status = "Daily backup off."
    }

    fun setPaused(paused: Boolean) = SyncRunner.setPaused(paused)

    fun cancelCurrent() = SyncRunner.cancel()

    fun cancelAll() = SyncWorker.cancelAll(getApplication())

    // Saved folder pairs

    private fun refreshPairs() {
        pairs = runCatching { SyncEngine().use { it.listRelationships(stateDir) } }
            .getOrDefault(emptyList())
    }

    fun savePair(name: String) = work("Saving pair") {
        require(name.isNotBlank()) { "Give the pair a name." }
        require(ssd.isNotBlank()) { "Choose an SSD folder first." }
        SyncEngine().use {
            it.createRelationship(
                stateDir, name.trim(), folder, ssd, mode, exclusionList(), null,
            )
        }
        refreshPairs()
        "Saved ${name.trim()}."
    }

    fun deletePair(pair: Relationship) = work("Removing pair") {
        SyncEngine().use { it.deleteRelationship(stateDir, pair.id) }
        refreshPairs()
        "Removed ${pair.name}. No files were changed."
    }

    fun usePair(pair: Relationship) {
        chooseFolder(pair.source)
        chooseSsd(pair.destination)
        mode = pair.mode
        updateExclusions(pair.exclusions.joinToString(", "))
        status = "Loaded ${pair.name}."
    }

    fun runPair(pair: Relationship) = request(
        SyncJob(pair.name, pair.source, pair.destination, pair.mode, pair.exclusions),
    )

    // Browsing, search, selection and duplicates

    val browseRoot: File
        get() = File(if (side == Side.PHONE) folder else ssd)

    fun show(newSide: Side) {
        side = newSide
        browsing = ""
        clearResults()
    }

    fun open(relative: String) {
        browsing = relative
        results = null
        duplicates = null
    }

    fun clearResults() {
        results = null
        duplicates = null
        selected = emptySet()
    }

    fun toggle(path: String) {
        selected = if (path in selected) selected - path else selected + path
    }

    private fun requireBrowseRoot(): String {
        require(browseRoot.path.isNotBlank() && browseRoot.isDirectory) {
            "That folder is not available."
        }
        return browseRoot.path
    }

    fun search() = work("Searching") {
        val root = requireBrowseRoot()
        val found = SyncEngine().use {
            it.searchDirectory(root, query.trim(), null, null, null)
        }
        duplicates = null
        results = found.sortedBy { it.path }
        "${found.size} file(s) found."
    }

    fun findDuplicates() = work("Looking for duplicates") {
        val root = requireBrowseRoot()
        val groups = SyncEngine().use { it.findExactDuplicates(it.scanDirectory(root)) }
        results = null
        duplicates = groups
        "${groups.size} group(s) of identical files."
    }

    /** Copies the selection to the other side. Nothing is removed. */
    fun copySelected() {
        val toSsd = side == Side.PHONE
        val source = if (toSsd) folder else ssd
        val destination = if (toSsd) ssd else folder
        if (!File(destination).isDirectory || selected.isEmpty()) {
            status = "Select files and check that the other folder is available."
            return
        }
        enqueue(
            SyncJob(
                label = "Copy ${selected.size} item(s) to ${if (toSsd) "SSD" else "phone"}",
                source = source,
                destination = destination,
                selection = selected.sorted(),
            ),
        )
        selected = emptySet()
    }

    // Conflicts

    fun loadConflicts() = work("Checking conflicts") {
        requireSsd()
        SyncEngine().use { conflicts = it.listConflicts(ssd) }
        "${conflicts.size} conflict(s) on the SSD."
    }

    /** resolution: keep-both, keep-source or keep-destination. */
    fun resolve(conflict: ConflictInfo, resolution: String) = work("Resolving") {
        SyncEngine().use {
            it.resolveConflict(ssd, conflict.conflictCopy, resolution)
            conflicts = it.listConflicts(ssd)
        }
        "Resolved ${conflict.originalPath}."
    }

    // Computers

    private fun portNumber(): Int =
        port.toUShortOrNull()?.toInt() ?: throw IllegalArgumentException("Invalid port.")

    fun pair() = work("Pairing") {
        val address = host.trim()
        val number = portNumber()
        val connection = PeerConnectionConfig(
            address, number.toUShort(), Build.MODEL, "android",
            if (useTls) PeerTlsFiles(null, null, certificate.path, false) else null,
        )
        val paired = pairWithPeer(connection, code.trim())
        val name = paired.serverName ?: address
        tokens.save(address, number, PeerToken(paired.deviceId, paired.token, name))
        prefs.edit().putString("host", address).putString("port", port).apply()
        remember(Peer(address, number, name))
        code = ""
        "Paired with $name."
    }

    fun peerSync() {
        val number = port.toUShortOrNull()?.toInt()
        if (number == null || host.isBlank()) {
            status = "Choose a paired computer first."
            return
        }
        enqueue(
            SyncJob(
                label = "Computer ${mode.label()}",
                source = folder,
                mode = mode,
                exclusions = exclusionList(),
                peer = PeerTarget(host.trim(), number, useTls),
            ),
        )
    }

    /** Accepts the syncflow://pair link shown by the computer. */
    fun applyPairingLink(link: String) {
        val uri = Uri.parse(link)
        if (uri.scheme != "syncflow" || uri.host != "pair") {
            status = "That is not a SyncFlow pairing code."
            return
        }
        host = uri.getQueryParameter("host").orEmpty()
        port = uri.getQueryParameter("port") ?: "49320"
        code = uri.getQueryParameter("code").orEmpty()
        status = "Code scanned. Tap Pair."
    }

    fun selectPeer(peer: Peer) {
        host = peer.host
        port = peer.port.toString()
        status = "Selected ${peer.name}."
    }

    /** Removes the computer from this phone. Revoke the phone there too. */
    fun forget(peer: Peer) {
        tokens.remove(peer.host, peer.port)
        peers = peers - peer
        writePeers()
        status = "Forgot ${peer.name}."
    }

    private fun remember(peer: Peer) {
        peers = peers.filterNot { it.host == peer.host && it.port == peer.port } + peer
        writePeers()
    }

    private fun writePeers() {
        val rows = peers.map { "${it.host}\t${it.port}\t${it.name}" }.toSet()
        prefs.edit().putStringSet("peers", rows).apply()
    }

    private fun readPeers(): List<Peer> =
        prefs.getStringSet("peers", emptySet()).orEmpty().mapNotNull {
            val parts = it.split('\t', limit = 3)
            val number = parts.getOrNull(1)?.toIntOrNull()
            if (parts.size == 3 && number != null) Peer(parts[0], number, parts[2]) else null
        }
}

fun SyncMode.label(): String = when (this) {
    SyncMode.BACKUP -> "backup"
    SyncMode.MIRROR -> "mirror"
    SyncMode.TWO_WAY -> "two-way sync"
}
