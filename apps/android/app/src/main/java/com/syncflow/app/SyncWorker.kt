package com.syncflow.app

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ServiceInfo
import android.os.Environment
import android.os.SystemClock
import androidx.core.app.NotificationCompat
import androidx.work.*
import com.syncflow.engine.*
import java.io.File
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject

/** The sync running right now. [progress] is null while folders are compared. */
data class RunState(val deviceId: String, val progress: Float? = null)

/** A finished sync; deliberately not a data class, so repeats are new events. */
class Outcome(
    val deviceId: String,
    val name: String,
    val report: FolderSyncReport?,
    val error: String?,
    /** Started by itself, so it does not interrupt the user. */
    val auto: Boolean = false,
    /** Started by the user, who is told how it went. */
    val asked: Boolean = !auto,
) {
    /** Asks about the deletions waiting for an answer. */
    fun question() = deletionQuestion(
        report?.pendingDeletions.orEmpty(),
        "this phone",
        name,
        report?.mode ?: SyncMode.TWO_WAY,
    )
}

/** Process-wide view of the running sync, shared by the worker and the UI. */
object SyncRunner {
    val state = MutableStateFlow<RunState?>(null)
    val outcome = MutableStateFlow<Outcome?>(null)

    /** Only one sync runs at a time. */
    val lock = Mutex()

    @Volatile
    var handle: SyncCancelHandle? = null

    @Volatile
    private var autoSince = 0L

    /** An automatic sync is about to run. Work that Android drops is forgotten after ten minutes. */
    var autoQueued: Boolean
        get() = autoSince != 0L && SystemClock.elapsedRealtime() - autoSince < 10 * 60 * 1000
        set(value) {
            autoSince = if (value) SystemClock.elapsedRealtime() else 0
        }

    fun cancel() {
        handle?.cancel()
    }
}

/** One sync to run: with whom, and the answers about deleted files. */
data class SyncRequest(
    val deviceId: String,
    val name: String,
    val isDrive: Boolean,
    val decisions: Map<String, Decision> = emptyMap(),
    /** For an automatic sync: the changes that started it. */
    val changeId: String? = null,
    /** False for the daily drive sync. Not stored: that one never waits in the queue. */
    val asked: Boolean = changeId == null,
) {
    /** Stored in a file because work data is limited to 10 KB. */
    fun save(context: Context): File {
        val answers = JSONObject()
        decisions.forEach { (path, decision) -> answers.put(path, decision.name) }
        val json = JSONObject()
            .put("deviceId", deviceId)
            .put("name", name)
            .put("isDrive", isDrive)
            .put("decisions", answers)
            .putOpt("changeId", changeId)
        val directory = File(context.filesDir, "jobs").apply { mkdirs() }
        return File.createTempFile("sync", ".json", directory).apply { writeText(json.toString()) }
    }

    companion object {
        fun load(file: File): SyncRequest {
            val json = JSONObject(file.readText())
            val answers = json.getJSONObject("decisions")
            return SyncRequest(
                json.getString("deviceId"),
                json.getString("name"),
                json.getBoolean("isDrive"),
                answers.keys().asSequence().associateWith { Decision.valueOf(answers.getString(it)) },
                if (json.has("changeId")) json.getString("changeId") else null,
            )
        }
    }
}

/**
 * The device to sync by itself now, if any. It looks twice, ten seconds apart:
 * files that are still being written are left for the next time.
 */
suspend fun deviceDue(context: Context, stateDir: String): DeviceSummary? = withContext(Dispatchers.IO) {
    val preferences = Preferences(context)

    fun due() = runCatching {
        folderOverview(preferences.folder, stateDir, preferences.ignored)
    }.getOrNull()?.devices.orEmpty().filter { it.syncDue && it.id !in preferences.paused }

    val before = due().associate { it.id to it.changeId }
    if (before.isEmpty()) return@withContext null
    delay(10_000)
    due().filter { before[it.id] == it.changeId }.firstOrNull {
        when {
            it.kind == DeviceKind.DRIVE -> File(it.folder).isDirectory
            preferences.wifiOnly && !isUsbConnected() && !onWifi(context) -> false
            else -> isDeviceReachable(stateDir, it.id, connectionTo("", 0, preferences.deviceName))
        }
    }
}

fun connectionTo(host: String, port: Int, deviceName: String) =
    PeerConnectionConfig(host, port.toUShort(), deviceName, "android")

/** Runs syncs as a foreground service: one request, the daily drive sync, or whatever is due. */
class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    private val notifications = context.getSystemService(NotificationManager::class.java)
    private val preferences = Preferences(context)
    private val stateDir = context.filesDir.path

    override suspend fun doWork(): Result {
        withContext(Dispatchers.IO) { prepareData(applicationContext) }
        val path = inputData.getString(KEY_REQUEST)
        if (inputData.getBoolean(KEY_AUTO, false)) {
            if (Environment.isExternalStorageManager() && !SyncRunner.autoQueued) {
                // Each device at most once; what is left waits for the next time.
                val tried = mutableSetOf<String>()
                while (true) {
                    val device = deviceDue(applicationContext, stateDir)?.takeIf { tried.add(it.id) } ?: break
                    val isDrive = device.kind == DeviceKind.DRIVE
                    run(SyncRequest(device.id, device.name, isDrive, changeId = device.changeId))
                }
            }
        } else if (path == null) {
            // Unplugged drives are skipped quietly.
            val overview = runCatching { folderOverview(preferences.folder, stateDir, "") }.getOrNull()
                ?: return Result.success()
            overview.devices
                .filter { it.kind == DeviceKind.DRIVE && File(it.folder).isDirectory && it.id !in preferences.paused }
                .forEach { run(SyncRequest(it.id, it.name, true, asked = false)) }
        } else {
            val file = File(path)
            val request = runCatching { SyncRequest.load(file) }.getOrNull()
            try {
                request?.let { run(it) }
            } finally {
                if (request?.changeId != null) SyncRunner.autoQueued = false
            }
            file.delete()
        }
        // A failed sync must not cancel the ones queued behind it.
        return Result.success()
    }

    private suspend fun run(request: SyncRequest) = SyncRunner.lock.withLock {
        val auto = request.changeId != null
        SyncRunner.state.value = RunState(request.deviceId)
        // Android may refuse a foreground start from the background. The sync
        // still runs, and an interrupted copy resumes next time.
        runCatching { setForeground(foregroundInfo(request.name, null)) }
        val outcome = try {
            val report = withContext(Dispatchers.IO) { sync(request) }
            note(request, finished = !report.cancelled)
            Outcome(request.deviceId, request.name, report, null, auto, request.asked)
        } catch (error: CancellationException) {
            note(request, finished = false)
            throw error
        } catch (error: Exception) {
            note(request, finished = false)
            Outcome(request.deviceId, request.name, null, explain(error, request.name), auto, request.asked)
        } finally {
            SyncRunner.state.value = null
        }
        SyncRunner.outcome.value = outcome
        notifyFinished(outcome)
    }

    /** So that the same changes are not tried again at once. */
    private fun note(request: SyncRequest, finished: Boolean) {
        val changes = request.changeId ?: return
        runCatching { noteAutoSync(stateDir, request.deviceId, changes, finished) }
    }

    private suspend fun sync(request: SyncRequest): FolderSyncReport = coroutineScope {
        check(Environment.isExternalStorageManager()) {
            "SyncFlow is not allowed to use files on this phone. Open SyncFlow to allow it."
        }
        val handle = SyncCancelHandle()
        SyncRunner.handle = handle
        // Stopping the work must also stop the blocking engine call.
        val watcher = launch(Dispatchers.Default) {
            try {
                awaitCancellation()
            } finally {
                handle.cancel()
            }
        }
        try {
            val options = FolderOptions(request.decisions, preferences.ignored, preferences.mirrorDeletes, false)
            val listener = progressListener(request)
            if (request.isDrive) {
                syncFolderWithDrive(
                    preferences.folder,
                    stateDir,
                    request.deviceId,
                    options,
                    listener,
                    handle,
                )
            } else {
                syncFolderWithDevice(
                    preferences.folder,
                    stateDir,
                    request.deviceId,
                    connectionTo("", 0, preferences.deviceName),
                    options,
                    listener,
                    handle,
                )
            }
        } finally {
            watcher.cancelAndJoin()
            SyncRunner.handle = null
            handle.close()
        }
    }

    private fun progressListener(request: SyncRequest) = object : SyncProgressListener {
        private var shownPercent = -1

        override fun onProgress(progress: SyncProgress) {
            val total = progress.bytesTotal.toLong()
            if (total <= 0) return
            val done = progress.bytesDone.toLong().toFloat() / total
            SyncRunner.state.value = RunState(request.deviceId, done)
            val percent = (done * 100).toInt()
            if (percent != shownPercent) {
                shownPercent = percent
                notifications.notify(PROGRESS_ID, progressNotification(request.name, percent))
            }
        }
    }

    private fun progressNotification(name: String, percent: Int?) =
        NotificationCompat.Builder(applicationContext, channel())
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("Syncing with $name")
            .setProgress(100, percent ?: 0, percent == null)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(
                android.R.drawable.ic_delete,
                "Stop",
                WorkManager.getInstance(applicationContext).createCancelPendingIntent(id),
            )
            .build()

    private fun foregroundInfo(name: String, percent: Int?) = ForegroundInfo(
        PROGRESS_ID,
        progressNotification(name, percent),
        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
    )

    private fun notifyFinished(outcome: Outcome) {
        val pending = outcome.report?.pendingDeletions.orEmpty()
        // An automatic sync only speaks up when it needs an answer.
        if (outcome.auto && pending.isEmpty()) {
            notifications.cancel(PROGRESS_ID)
            return
        }
        val text = when {
            outcome.error != null -> outcome.error
            pending.isNotEmpty() -> "${outcome.question()} Open SyncFlow to answer."
            else -> "Finished"
        }
        val notification = NotificationCompat.Builder(applicationContext, channel())
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("Sync with ${outcome.name}")
            .setContentText(text)
            // Long names and questions stay readable.
            .setStyle(NotificationCompat.BigTextStyle().bigText(text))
            .setAutoCancel(true)
            .build()
        notifications.notify(FINISHED_ID, notification)
    }

    private fun channel(): String {
        notifications.createNotificationChannel(
            NotificationChannel(CHANNEL, "Sync", NotificationManager.IMPORTANCE_LOW),
        )
        return CHANNEL
    }

    companion object {
        private const val QUEUE = "folder-sync"
        private const val DAILY = "daily-drive-sync"
        private const val AUTO = "auto-sync"
        private const val KEY_REQUEST = "request"
        private const val KEY_AUTO = "auto"
        private const val CHANNEL = "sync"
        private const val PROGRESS_ID = 1
        private const val FINISHED_ID = 2

        fun enqueue(context: Context, request: SyncRequest) {
            val work = OneTimeWorkRequestBuilder<SyncWorker>()
                .setInputData(workDataOf(KEY_REQUEST to request.save(context).path))
                .build()
            WorkManager.getInstance(context)
                .enqueueUniqueWork(QUEUE, ExistingWorkPolicy.APPEND_OR_REPLACE, work)
        }

        /** Every 15 minutes, the most often Android allows while the app is hidden. */
        fun setAuto(context: Context, enabled: Boolean) {
            val manager = WorkManager.getInstance(context)
            if (!enabled) {
                manager.cancelUniqueWork(AUTO)
                return
            }
            val work = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES)
                .setInputData(workDataOf(KEY_AUTO to true))
                .setConstraints(Constraints.Builder().setRequiresBatteryNotLow(true).build())
                .build()
            manager.enqueueUniquePeriodicWork(AUTO, ExistingPeriodicWorkPolicy.UPDATE, work)
        }

        /** Daily while charging. Android decides the exact time. */
        fun setDaily(context: Context, enabled: Boolean) {
            val manager = WorkManager.getInstance(context)
            if (!enabled) {
                manager.cancelUniqueWork(DAILY)
                return
            }
            val work = PeriodicWorkRequestBuilder<SyncWorker>(1, TimeUnit.DAYS)
                .setConstraints(Constraints.Builder().setRequiresCharging(true).build())
                .build()
            manager.enqueueUniquePeriodicWork(DAILY, ExistingPeriodicWorkPolicy.UPDATE, work)
        }
    }
}
