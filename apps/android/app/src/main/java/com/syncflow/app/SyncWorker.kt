package com.syncflow.app

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ServiceInfo
import android.os.Environment
import androidx.core.app.NotificationCompat
import androidx.work.*
import com.syncflow.engine.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import org.json.JSONObject
import java.io.File
import java.util.concurrent.TimeUnit

/** The sync running right now. [progress] is null while folders are compared. */
data class RunState(val deviceId: String, val progress: Float? = null)

/** A finished sync; deliberately not a data class, so repeats are new events. */
class Outcome(
    val deviceId: String,
    val name: String,
    val report: FolderSyncReport?,
    val error: String?,
)

/** Process-wide view of the running sync, shared by the worker and the UI. */
object SyncRunner {
    val state = MutableStateFlow<RunState?>(null)
    val outcome = MutableStateFlow<Outcome?>(null)

    /** Only one sync runs at a time. */
    val lock = Mutex()

    @Volatile
    var handle: SyncCancelHandle? = null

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
            )
        }
    }
}

fun connectionTo(host: String, port: Int, deviceName: String) =
    PeerConnectionConfig(host, port.toUShort(), deviceName, "android", null)

/**
 * Runs syncs as a foreground service, so Android does not stop a long copy
 * when the app is left. With no request it is the daily drive sync.
 */
class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    private val notifications = context.getSystemService(NotificationManager::class.java)
    private val preferences = Preferences(context)
    private val stateDir = context.filesDir.path

    override suspend fun doWork(): Result {
        val path = inputData.getString(KEY_REQUEST)
        if (path == null) {
            // Unplugged drives are skipped quietly.
            val overview = runCatching { folderOverview(preferences.folder, stateDir) }.getOrNull()
                ?: return Result.success()
            overview.devices
                .filter { it.kind == DeviceKind.DRIVE && File(it.folder).isDirectory }
                .forEach { run(SyncRequest(it.id, it.name, true)) }
        } else {
            val file = File(path)
            runCatching { SyncRequest.load(file) }.getOrNull()?.let { run(it) }
            file.delete()
        }
        // A failed sync must not cancel the ones queued behind it.
        return Result.success()
    }

    private suspend fun run(request: SyncRequest) = SyncRunner.lock.withLock {
        SyncRunner.state.value = RunState(request.deviceId)
        // Android may refuse a foreground start from the background. The sync
        // still runs, and an interrupted copy resumes next time.
        runCatching { setForeground(foregroundInfo(request.name, null)) }
        val outcome = try {
            val report = withContext(Dispatchers.IO) { sync(request) }
            Outcome(request.deviceId, request.name, report, null)
        } catch (error: CancellationException) {
            throw error
        } catch (error: Exception) {
            Outcome(request.deviceId, request.name, null, error.message ?: "Sync failed")
        } finally {
            SyncRunner.state.value = null
        }
        SyncRunner.outcome.value = outcome
        notifyFinished(outcome)
    }

    private suspend fun sync(request: SyncRequest): FolderSyncReport = coroutineScope {
        check(Environment.isExternalStorageManager()) { "SyncFlow needs file access." }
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
            val options = FolderOptions(request.decisions, preferences.exclusions(), false)
            val listener = progressListener(request)
            if (request.isDrive) {
                syncFolderWithDrive(
                    preferences.folder, stateDir, request.deviceId, options, listener, handle,
                )
            } else {
                syncFolderWithDevice(
                    preferences.folder, stateDir, request.deviceId,
                    connectionTo("", 0, preferences.deviceName), options, listener, handle,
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
        val pending = outcome.report?.pendingDeletions?.size ?: 0
        val text = when {
            outcome.error != null -> outcome.error
            pending > 0 -> "Open SyncFlow to review ${count(pending, "deletion")}."
            else -> "Finished"
        }
        val notification = NotificationCompat.Builder(applicationContext, channel())
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("Sync with ${outcome.name}")
            .setContentText(text)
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
        private const val KEY_REQUEST = "request"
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
