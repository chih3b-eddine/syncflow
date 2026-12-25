package com.syncflow.app

import android.app.NotificationChannel
import android.app.NotificationManager
import android.content.Context
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.Environment
import androidx.core.app.NotificationCompat
import androidx.work.*
import com.syncflow.engine.*
import kotlinx.coroutines.*
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import java.io.File
import java.util.concurrent.TimeUnit

/** The job running right now. [progress] is null while it is unknown. */
data class RunState(
    val label: String,
    val progress: Float? = null,
    val paused: Boolean = false,
    /** Network syncs cannot be paused or cancelled once started. */
    val controllable: Boolean = true,
)

/** Deliberately not a data class: two equal messages are still two events. */
class Outcome(val message: String)

/** Process-wide view of the running job, shared by the worker and the UI. */
object SyncRunner {
    val state = MutableStateFlow<RunState?>(null)

    /** The most recently finished job; a new object each time, so repeats show. */
    val outcome = MutableStateFlow<Outcome?>(null)

    fun finished(context: Context, label: String, result: String) {
        val message = "$label: $result"
        ActivityLog(context).add(message)
        outcome.value = Outcome(message)
    }

    /** Only one sync runs at a time, including the daily backup. */
    val lock = Mutex()

    @Volatile
    var handle: SyncCancelHandle? = null

    fun setPaused(paused: Boolean) {
        val current = handle ?: return
        if (paused) current.pause() else current.resume()
        state.value = state.value?.copy(paused = paused)
    }

    fun cancel() {
        handle?.cancel()
    }
}

/**
 * Runs one [SyncJob] as a foreground service, so Android does not stop a long
 * backup when the app is closed. Jobs queue one behind another.
 */
class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    private val notifications =
        context.getSystemService(NotificationManager::class.java)

    override suspend fun doWork(): Result {
        val path = inputData.getString(KEY_JOB) ?: return Result.success()
        val daily = inputData.getBoolean(KEY_DAILY, false)
        val job = runCatching { SyncJob.load(File(path)) }.getOrNull() ?: return Result.success()
        // The daily backup skips quietly when the drive is not there.
        if (daily && !File(job.destination).isDirectory) return Result.success()

        SyncRunner.lock.withLock {
            SyncRunner.state.value = RunState(job.label, controllable = job.peer == null)
            // Android may refuse a foreground start from the background. The
            // job still runs, and an interrupted copy resumes next time.
            runCatching { setForeground(foregroundInfo(job.label, null)) }
            val outcome = try {
                withContext(Dispatchers.IO) { run(job) }
            } catch (error: CancellationException) {
                SyncRunner.finished(applicationContext, job.label, "Stopped")
                throw error
            } catch (error: Exception) {
                "Failed: ${error.message}"
            } finally {
                SyncRunner.state.value = null
            }
            SyncRunner.finished(applicationContext, job.label, outcome)
            notifyFinished(job.label, outcome)
        }
        if (!daily) File(path).delete()
        // Always succeed: a failed job must not cancel the jobs queued behind it.
        return Result.success()
    }

    private suspend fun run(job: SyncJob): String {
        check(Environment.isExternalStorageManager()) { "SyncFlow needs file access." }
        require(File(job.source).isDirectory) { "${job.source} is not available." }
        job.peer?.let { return runPeer(job, it) }
        // Never create the destination: an unplugged drive must not fill the phone.
        require(File(job.destination).isDirectory) { "${job.destination} is not available." }
        return runLocal(job)
    }

    private suspend fun runLocal(job: SyncJob): String = coroutineScope {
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
            SyncEngine().use { engine ->
                val result = engine.syncSelection(
                    job.source, job.destination, job.mode, job.exclusions, job.selection,
                    progressListener(job.label), handle,
                )
                val status = when {
                    result.cancelled -> "Cancelled"
                    result.success -> "Finished"
                    else -> "Finished with errors"
                }
                "$status. ${summary(result.counts)}"
            }
        } finally {
            watcher.cancelAndJoin()
            SyncRunner.handle = null
            handle.close()
        }
    }

    private fun runPeer(job: SyncJob, peer: PeerTarget): String {
        val saved = TokenStore(applicationContext).load(peer.host, peer.port)
            ?: error("Pair with this computer first.")
        val certificate = File(applicationContext.filesDir, CERTIFICATE)
        val connection = PeerConnectionConfig(
            peer.host, peer.port.toUShort(), Build.MODEL, "android",
            if (peer.useTls) PeerTlsFiles(null, null, certificate.path, false) else null,
        )
        val report = syncWithPeer(
            connection, job.source, job.mode, saved.deviceId, saved.token, job.exclusions,
        )
        val status = if (report.success) "Finished" else "Finished with errors"
        return "$status. ${summary(report.counts)}"
    }

    private fun summary(counts: Map<String, ULong>): String =
        counts.filterValues { it > 0u }.entries
            .joinToString(", ") { "${it.value} ${it.key}" }
            .ifEmpty { "Nothing to change." }

    private fun progressListener(label: String) = object : SyncProgressListener {
        private var shownPercent = -1

        override fun onProgress(progress: SyncProgress) {
            val total = progress.bytesTotal.toLong()
            val done = if (total > 0) progress.bytesDone.toLong().toFloat() / total else null
            SyncRunner.state.value = SyncRunner.state.value?.copy(progress = done)
            val percent = done?.let { (it * 100).toInt() } ?: return
            if (percent != shownPercent) {
                shownPercent = percent
                notifications.notify(PROGRESS_ID, progressNotification(label, percent))
            }
        }
    }

    private fun progressNotification(label: String, percent: Int?) =
        NotificationCompat.Builder(applicationContext, channel())
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(label)
            .setProgress(100, percent ?: 0, percent == null)
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .addAction(
                android.R.drawable.ic_delete,
                "Stop queue",
                WorkManager.getInstance(applicationContext).createCancelPendingIntent(id),
            )
            .build()

    private fun foregroundInfo(label: String, percent: Int?) = ForegroundInfo(
        PROGRESS_ID,
        progressNotification(label, percent),
        ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC,
    )

    private fun notifyFinished(label: String, outcome: String) {
        val notification = NotificationCompat.Builder(applicationContext, channel())
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle(label)
            .setContentText(outcome)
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
        const val CERTIFICATE = "peer-cert.pem"
        const val QUEUE = "sync-queue"
        const val LABEL_TAG = "label:"
        private const val DAILY = "ssd-backup"
        private const val KEY_JOB = "job"
        private const val KEY_DAILY = "daily"
        private const val CHANNEL = "sync"
        private const val PROGRESS_ID = 1
        private const val FINISHED_ID = 2

        fun enqueue(context: Context, job: SyncJob) {
            val request = OneTimeWorkRequestBuilder<SyncWorker>()
                .setInputData(workDataOf(KEY_JOB to job.save(context).path))
                .addTag(LABEL_TAG + job.label)
                .build()
            WorkManager.getInstance(context)
                .enqueueUniqueWork(QUEUE, ExistingWorkPolicy.APPEND_OR_REPLACE, request)
        }

        fun cancelAll(context: Context) {
            SyncRunner.cancel()
            WorkManager.getInstance(context).cancelUniqueWork(QUEUE)
            // Cancelled jobs never run, so their stored descriptions are dropped.
            File(context.filesDir, "jobs").listFiles()
                ?.filter { it.name != "$DAILY.json" }
                ?.forEach { it.delete() }
        }

        /** Daily while charging. Android decides the exact time. */
        fun scheduleDaily(context: Context, job: SyncJob) {
            val request = PeriodicWorkRequestBuilder<SyncWorker>(1, TimeUnit.DAYS)
                .setInputData(
                    workDataOf(KEY_JOB to job.save(context, DAILY).path, KEY_DAILY to true),
                )
                .setConstraints(Constraints.Builder().setRequiresCharging(true).build())
                .build()
            WorkManager.getInstance(context)
                .enqueueUniquePeriodicWork(DAILY, ExistingPeriodicWorkPolicy.UPDATE, request)
        }

        fun cancelDaily(context: Context) {
            WorkManager.getInstance(context).cancelUniqueWork(DAILY)
        }
    }
}
