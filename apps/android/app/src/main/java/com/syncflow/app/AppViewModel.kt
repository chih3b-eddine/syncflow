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
import kotlinx.coroutines.withTimeoutOrNull

enum class Screen(val title: String) {
    RULES("Sync rules"),
    DEVICES("Devices"),
    STATS("Dashboard"),
    SETTINGS("Settings"),
}

/** The parts of a rule's folder that its open card shows. */
enum class BrowseTab { FILES, DUPLICATES, DELETED }

/** What a notice offers besides OK. */
sealed interface Offer {
    /** Files of this rule wait for a choice between two versions. */
    data class Versions(val ruleId: String) : Offer

    /** A first rule with this device. */
    data class Rule(val device: String) : Offer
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

    /** Adds a rule, or with an [id] changes it. */
    data class Rule(val id: String?, val name: String, val choices: RuleChoices) : Sheet

    /** A rule the other device added. */
    data class Answer(val rule: RuleSummary) : Sheet

    /** A mirror the other device wants to turn a rule into. */
    data class Change(val rule: RuleSummary) : Sheet

    data class Approve(val outcome: Outcome) : Sheet

    /** Folders that rules used before, with what can still be restored from them. */
    data class Retired(val folders: List<RetiredFolder>) : Sheet

    data class RetiredFiles(val folder: String) : Sheet

    /** Files of a rule with two versions; read from the overview, so it follows each choice. */
    data class Conflicts(val ruleId: String) : Sheet

    data class Failed(val files: List<FailedFile>, val name: String) : Sheet

    data class Notice(val title: String, val text: String, val offer: Offer? = null) : Sheet

    data object Pairing : Sheet

    /** Asks before the settings go back to their defaults. */
    data object Reset : Sheet

    /** A file being previewed; from Duplicates it can also be marked for [removing]. */
    data class Preview(
        val path: String,
        val folder: String,
        val removing: Boolean = false,
        val toggle: (() -> Unit)? = null,
    ) : Sheet

    /** A deleted or [replaced] file of a folder; no rule uses that any more if [retired]. */
    data class DeletedPreview(val file: TrashedFile, val folder: String, val replaced: Boolean, val retired: Boolean) :
        Sheet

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

    var screen by mutableStateOf(Screen.RULES)
        private set

    /** The rule whose card is open. */
    var browsing by mutableStateOf<String?>(null)
    var browseTab by mutableStateOf(BrowseTab.FILES)

    /** Only the rules with this device are shown. */
    var deviceFilter by mutableStateOf<String?>(null)

    /** Deletions that wait for an answer, by rule. */
    var approvals by mutableStateOf(mapOf<String, Outcome>())
        private set

    /** Grows when old copies were restored or deleted, so that lists of them follow. */
    var copiesChanged by mutableStateOf(0)
        private set
    var fileView by mutableStateOf(FileView(sort = SortBy.NAME))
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

    /** What changed on other devices, by rule. */
    var changedThere by mutableStateOf(mapOf<String, OtherChanges>())
        private set

    /** The user asked for a fresh look, and some device has not answered yet. */
    var refreshing by mutableStateOf(false)
        private set

    /** A drive is plugged in, but Android lets this app in only after a restart. */
    var driveLocked by mutableStateOf(false)
        private set
    var running by mutableStateOf<RunState?>(null)
        private set
    var update by mutableStateOf<Update?>(null)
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
    var mirrorDeletes by mutableStateOf(preferences.mirrorDeletes)
        private set
    var paused by mutableStateOf(preferences.paused)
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
            var before: Triple<Boolean, Set<String>, ULong>? = null
            while (true) {
                val drives = withContext(Dispatchers.IO) {
                    runCatching { cable.check() }
                    volumes()
                }
                val locked = withContext(Dispatchers.IO) { drives.filterNot { it.readable() } }
                driveLocked = locked.isNotEmpty()
                val now = Triple(isUsbConnected(), (drives - locked.toSet()).map { it.path }.toSet(), server.news)
                if (now != before) refresh() else checkHeard()
                before = now
                delay(2_000)
            }
        }
    }

    private fun restartServer() {
        server.stop()
        if (!visible || !reachable) return
        runCatching { server.start(stateDir, deviceName) }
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

    /** The refresh button. */
    fun refreshNow() {
        if (refreshing) return
        refreshing = true
        viewModelScope.launch {
            // Long enough to be seen, and until every device has answered, but not for ever: what
            // a slow one says later is still shown.
            val look = refresh()
            withTimeoutOrNull(10_000) {
                do delay(600) while (look.isActive || probing.isNotEmpty() || asking.isNotEmpty())
            }
            refreshing = false
        }
    }

    fun refresh() = viewModelScope.launch {
        val seen = runCatching {
            withContext(Dispatchers.IO) { look() }
        }.onFailure { tellOnce("rules", "Cannot read the sync rules on this phone", explain(it)) }
            .getOrNull() ?: return@launch
        told -= "rules"
        overview = seen
        follow(seen)
        copies = withContext(Dispatchers.IO) { runCatching { oldCopies(stateDir) }.getOrNull() }
        checkConnections(seen.devices)
        syncWhatIsDue(seen)
    }

    private fun look() = rulesOverview(stateDir, preferences.ignored)

    /** Whether Android wakes the app for automatic rules; unknown at first. */
    private var scheduled: Boolean? = null

    /** Keeps up with rules that came or went. */
    private fun follow(seen: Overview) {
        val ids = seen.rules.map { it.id }.toSet()
        if (browsing !in ids) browsing = null
        if (seen.rules.none { it.device == deviceFilter }) deviceFilter = null
        approvals = approvals.filterKeys { it in ids }
        changedThere = changedThere.filterKeys { it in ids }
        // Versions before there were rules paused whole devices.
        val kept = seen.rules.filter { it.id in paused || it.device in paused }.map { it.id }.toSet()
        if (kept != paused) {
            paused = kept
            preferences.paused = kept
        }
        val automatic = seen.rules.any { it.automatic }
        if (automatic != scheduled) {
            scheduled = automatic
            SyncWorker.setAuto(getApplication(), automatic)
        }
    }

    private fun syncWhatIsDue(seen: Overview) {
        if (!visible || running != null || SyncRunner.autoQueued) return
        if (seen.rules.none { it.syncDue }) return
        SyncRunner.autoQueued = true
        viewModelScope.launch {
            var queued = false
            try {
                val rule = ruleDue(getApplication(), stateDir)
                // The user may have started a sync meanwhile.
                if (rule != null && running == null) {
                    SyncWorker.enqueue(getApplication(), rule.automaticRequest())
                    queued = true
                }
            } finally {
                // Otherwise the worker says when it is done.
                if (!queued) SyncRunner.autoQueued = false
            }
        }
    }

    fun show(next: Screen) {
        screen = next
    }

    /** Devices being asked whether they are there. */
    private val probing = mutableSetOf<String>()

    /** Devices being asked what changed there. */
    private val asking = mutableSetOf<String>()

    /** Those that got in touch while they seemed gone. */
    private val heard = mutableSetOf<String>()

    /** Asks every device at once: one that is asleep takes seconds to give up on. */
    private fun checkConnections(devices: List<DeviceSummary>, all: Boolean = true) {
        if (all) connected = connected.intersect(devices.map { it.id }.toSet())
        devices.filter { probing.add(it.id) }.forEach { device ->
            viewModelScope.launch {
                // Whether it is there, and whether it had news about the rules.
                val (online, changed) = withContext(Dispatchers.IO) {
                    if (device.kind == DeviceKind.DRIVE) {
                        (driveLocation(stateDir, device.id) != null) to false
                    } else {
                        val news = contactDevice(stateDir, device.id, connectionTo("", 0, deviceName))
                        (news != null) to (news == true)
                    }
                }
                probing -= device.id
                connected = if (online) connected + device.id else connected - device.id
                onUsb = if (online && isDeviceOnUsb(device.id)) onUsb + device.id else onUsb - device.id
                if (changed) refresh()
                if (online && device.kind == DeviceKind.DEVICE) askForChanges(device.id)
            }
        }
    }

    private suspend fun askForChanges(device: String) {
        val rules = overview?.rules.orEmpty().filter { it.device == device && it.state == RuleState.READY }
            .map { it.id }.toSet()
        if (rules.isEmpty() || running != null || !asking.add(device)) return
        try {
            val told = withContext(Dispatchers.IO) {
                otherChanges(stateDir, device, connectionTo("", 0, deviceName), preferences.ignored)
            }
            // A sync settles them, and could be running by now.
            if (running != null) return
            changedThere = changedThere - rules + told.filter { it.changeId.isNotEmpty() }.associateBy { it.rule }
        } finally {
            asking -= device
        }
    }

    /** Changes on both sides that a sync would settle. */
    fun waiting(rule: RuleSummary) = (rule.waiting + (changedThere[rule.id]?.count ?: 0uL)).toInt()

    /** Someone opened the app on another device, for example. */
    private fun checkHeard() {
        heard += server.heardFrom()
        heard -= connected
        val back = overview?.devices.orEmpty().filter { it.id in heard && it.id !in probing }
        heard -= back.map { it.id }.toSet()
        if (back.isNotEmpty()) checkConnections(back, all = false)
    }

    // Browsing

    val browsed get() = overview?.rules?.firstOrNull { it.id == browsing }

    fun browse(rule: RuleSummary, tab: BrowseTab = BrowseTab.FILES) {
        fileView = FileView(sort = fileView.sort)
        browseTab = tab
        browsing = rule.id
    }

    /** The rules that keep this folder in sync. */
    fun rulesAt(folder: String) =
        overview?.rules.orEmpty().filter { it.folder == folder && it.state == RuleState.READY }

    /** The rule that fills this folder from another device: copies removed here would come back. */
    fun cleanedElsewhere(rule: RuleSummary) =
        rulesAt(rule.folder).firstOrNull { it.mode != SyncMode.TWO_WAY && it.source == Side.OTHER_DEVICE }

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

    fun sync(rule: RuleSummary, decisions: Map<String, Decision> = emptyMap(), asked: Boolean = true) {
        val isDrive = rule.kind == DeviceKind.DRIVE
        if (!isDrive && wifiOnly && rule.device !in onUsb && !onWifi(getApplication())) {
            tell(
                "This phone is not on Wi-Fi",
                "Connect it to sync with ${rule.deviceName}, or turn off “Wi-Fi only” in Settings.",
            )
            return
        }
        setPaused(rule.id, false)
        SyncWorker.enqueue(
            getApplication(),
            SyncRequest(rule.id, rule.name, rule.deviceName, decisions, asked = asked),
        )
    }

    /** The rules that "Sync all" runs. */
    val ready get() = overview?.rules.orEmpty().filter {
        it.state == RuleState.READY && it.problem.isEmpty() && it.device in connected && it.id !in paused &&
            (waiting(it) > 0 || it.syncedAt.isEmpty())
    }

    fun syncAll() = ready.forEach { sync(it, asked = false) }

    /** Stops now; "Resume" goes on where it stopped, even after a restart. */
    fun pause(rule: RuleSummary) {
        setPaused(rule.id, true)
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
        val (name, there) = outcome.name to outcome.deviceName
        if (report != null) {
            if (!report.cancelled) changedThere = changedThere - outcome.ruleId
            approvals = if (pending.isEmpty()) {
                approvals - outcome.ruleId
            } else {
                approvals + (outcome.ruleId to outcome)
            }
        }
        when {
            // An automatic sync tries again by itself.
            report == null -> if (!outcome.auto) {
                showLater(Sheet.Notice("Could not sync “$name”", outcome.error.orEmpty()))
            }

            // Nothing opens over what the user is doing unless they asked for this sync.
            pending.isNotEmpty() -> if (outcome.auto) {
                tellOnce(
                    outcome.ruleId,
                    "$name: ${count(pending.size, "deletion")} to approve",
                    outcome.question() + "\nTo answer, press Review on “$name” under Rules.",
                )
            } else {
                showLater(Sheet.Approve(outcome))
            }

            failed.isNotEmpty() -> if (outcome.auto) {
                tellOnce(
                    outcome.ruleId,
                    "$name: ${count(failed.size, "file")} not synced",
                    "${failed.first().path}\n${failureText(failed.first(), "this phone", there)}",
                )
            } else {
                showLater(Sheet.Failed(failed, there))
            }

            // A paused rule says so on its card.
            report.cancelled -> if (outcome.ruleId !in paused) {
                showLater(Sheet.Notice("Sync of “$name” stopped", "To go on, press Sync on “$name” under Rules."))
            }

            else -> {
                told -= outcome.ruleId
                val text = syncSummary(report, "this phone", there)
                val offer = Offer.Versions(outcome.ruleId).takeIf { report.conflicts.isNotEmpty() }
                if (outcome.asked) showLater(Sheet.Notice("“$name” is in sync", text, offer))
            }
        }
        refresh()
    }

    fun confirmDeletions(outcome: Outcome, decisions: Map<String, Decision>) {
        close()
        overview?.rules?.firstOrNull { it.id == outcome.ruleId }?.let { sync(it, decisions) }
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
                    tellPaired(added.id, added.name)
                    refresh()
                }
            }
        }
    }

    private fun tellPaired(id: String, name: String) = open(
        Sheet.Notice(
            "Paired with $name",
            "Nothing is synced yet. Add a rule to choose what is.",
            Offer.Rule(id),
        ),
    )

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
        var id = ""
        work({
            id = pairDevice(
                connectionTo(address.trim(), port, deviceName),
                code.trim(),
                SERVER_PORT.toUShort(),
                stateDir,
                fingerprint,
            )
            runCatching { look() }.getOrNull()?.devices?.firstOrNull { it.id == id }?.let { name = it.name }
        }) {
            tellPaired(id, name)
            refresh()
        }
    }

    fun addDrive(name: String, path: String) {
        close()
        var id = ""
        work({ id = addSyncDrive(stateDir, name, path) }) {
            connected = connected + id
            tellPaired(id, name)
            refresh()
        }
    }

    // Rules

    fun newRule(with: String? = null) {
        val device = with ?: deviceFilter ?: overview?.devices?.firstOrNull()?.id
        if (device == null) {
            open(Sheet.Add)
            return
        }
        val choices = RuleChoices(device, "", "", SyncMode.TWO_WAY, Side.THIS_DEVICE, false)
        open(Sheet.Rule(null, "New rule", choices))
    }

    fun edit(rule: RuleSummary) {
        val choices = RuleChoices(rule.device, rule.folder, "", rule.mode, rule.source, rule.automatic)
        open(Sheet.Rule(rule.id, rule.name, choices))
    }

    /** What needs an answer opens a popup about it; anything else syncs. */
    fun act(rule: RuleSummary) {
        val approval = approvals[rule.id]
        when {
            rule.state == RuleState.ASKED -> open(Sheet.Answer(rule))
            rule.change?.askHere == true -> open(Sheet.Change(rule))
            approval != null -> open(Sheet.Approve(approval))
            else -> sync(rule)
        }
    }

    /** Why a rule cannot be like this; empty if it can. */
    suspend fun problem(id: String?, choices: RuleChoices): String = withContext(Dispatchers.IO) {
        runCatching { ruleProblem(stateDir, id, choices) }.getOrDefault("")
    }

    /** Folders of a drive that other devices sync with it. */
    suspend fun known(drive: String): List<DriveRule> = withContext(Dispatchers.IO) {
        runCatching { rulesOnDrive(stateDir, drive) }.getOrDefault(emptyList())
    }

    /** Where a drive is; null when it is not plugged in. */
    suspend fun location(drive: String): String? = withContext(Dispatchers.IO) { driveLocation(stateDir, drive) }

    fun save(id: String?, choices: RuleChoices) = work({
        if (id == null) addRule(stateDir, choices) else editRule(stateDir, id, choices)
    }) {
        close()
        show(Screen.RULES)
        refresh()
    }

    fun accept(rule: RuleSummary, folder: String) = work({ acceptRule(stateDir, rule.id, folder) }) {
        close()
        refresh()
    }

    fun answer(rule: RuleSummary, accept: Boolean) {
        close()
        work({ answerRuleChange(stateDir, rule.id, accept) }) { refresh() }
    }

    /** Removes or declines it, on the other device too. */
    fun remove(id: String) {
        close()
        if (running?.ruleId == id) SyncRunner.cancel()
        work({ removeRule(stateDir, id) }) { refresh() }
    }

    fun forget(device: DeviceSummary) {
        close()
        work({ forgetDevice(stateDir, device.id) }) {
            tell("Removed ${device.name}", "It no longer syncs with this phone. No files were deleted.")
            refresh()
        }
    }

    // Duplicates and old copies

    fun removeDuplicates(paths: List<String>, folder: String, alsoOn: List<RuleSummary>) {
        var removed = 0uL
        work({ removed = removeDuplicateFiles(folder, stateDir, paths, alsoOn.map { it.id }) }) {
            copiesChanged++
            val noun = if (removed == 1uL) "copy" else "copies"
            val later = if (alsoOn.isEmpty()) "" else " They leave the other devices at the next sync."
            tell(
                "Moved $removed $noun to SyncFlow’s trash on this phone",
                "Get them back in this folder, under Deleted.$later",
            )
            refresh()
        }
    }

    suspend fun oldFiles(folder: String, replaced: Boolean): List<TrashedFile> = withContext(Dispatchers.IO) {
        runCatching {
            if (replaced) replacedFiles(folder, stateDir) else recentlyDeleted(folder, stateDir)
        }.getOrDefault(emptyList())
    }

    suspend fun retired(): List<RetiredFolder> = withContext(Dispatchers.IO) {
        runCatching { retiredFolders(stateDir) }.getOrDefault(emptyList())
    }

    fun restore(file: TrashedFile, folder: String, replaced: Boolean) = work({
        if (replaced) restoreVersion(folder, stateDir, file.id) else restoreDeleted(folder, stateDir, file.id)
    }) {
        copiesChanged++
        refresh()
    }

    fun deleteForGood(file: TrashedFile, folder: String, replaced: Boolean) =
        work({ deleteOldCopy(folder, stateDir, file.id, replaced) }) {
            copiesChanged++
            refresh()
        }

    fun deleteCopies(deleted: Boolean, replaced: Boolean) {
        close()
        var freed = 0uL
        work({ freed = deleteOldCopies(stateDir, deleted, replaced) }) {
            copiesChanged++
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
        work({ frees = limitWouldFree(stateDir, limit) }) {
            if (frees > 0uL || (lower && hasDrives)) open(Sheet.LimitCopies(limit, frees)) else applyLimit(limit)
        }
    }

    fun applyLimit(limit: ULong?) {
        close()
        work({ limitOldCopies(stateDir, limit) }) {
            copiesChanged++
            refresh()
        }
    }

    /** Settles a file with two versions; the other devices follow at the next sync. */
    fun settle(versions: TwoVersions, rule: RuleSummary, keep: KeepVersion) {
        var seen: Overview? = null
        work({
            settleVersions(rule.folder, stateDir, versions.copy.path, keep)
            seen = look()
        }) {
            overview = seen
            copiesChanged++
            if (seen?.rules?.firstOrNull { it.id == rule.id }?.conflicts.isNullOrEmpty()) close()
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

    fun updateMirrorDeletes(value: Boolean) {
        mirrorDeletes = value
        preferences.mirrorDeletes = value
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

    /** The rules, the devices and all files stay as they are. */
    fun resetSettings() {
        close()
        preferences.reset()
        chooseTheme(preferences.theme)
        updateVibrate(preferences.vibrate)
        updateStayReachable(preferences.stayReachable)
        updateWifiOnly(preferences.wifiOnly)
        updateMirrorDeletes(preferences.mirrorDeletes)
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
