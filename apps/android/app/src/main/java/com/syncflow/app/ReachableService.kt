package com.syncflow.app

import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.IBinder
import androidx.core.app.NotificationCompat
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.isActive
import kotlinx.coroutines.launch

/**
 * Keeps [PhoneServer] answering while the app is hidden: for as long as the
 * user allows it, or just until the sync another device started has finished.
 */
class ReachableService : Service() {
    private val scope = CoroutineScope(Dispatchers.Main + Job())
    private lateinit var server: PhoneServer
    private var watching: Job? = null

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        running = true
        server = PhoneServer.of(this)
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val preferences = Preferences(this)
        val shown = runCatching {
            startForeground(
                NOTIFICATION_ID,
                notification(),
                ServiceInfo.FOREGROUND_SERVICE_TYPE_CONNECTED_DEVICE,
            )
        }.isSuccess
        if (!shown || intent?.action == STOP) {
            server.stop()
            stopSelf()
            return START_NOT_STICKY
        }
        // Android may have ended the whole app and only brought this back.
        if (!server.running) {
            prepareData(this)
            runCatching { server.start(preferences.folder, filesDir.path, preferences.deviceName) }
        }
        // Without an intent, Android restarted it.
        if (intent == null) wanted = true
        watching?.cancel()
        watching = scope.launch {
            while (isActive && wanted && (preferences.stayReachable || server.syncing)) delay(1_000)
            // When the app is visible again, it looks after the server itself.
            if (wanted) server.stop()
            stopSelf()
        }
        return if (preferences.stayReachable) START_STICKY else START_NOT_STICKY
    }

    override fun onDestroy() {
        running = false
        scope.cancel()
        super.onDestroy()
    }

    private fun notification(): Notification {
        getSystemService(NotificationManager::class.java).createNotificationChannel(
            NotificationChannel(CHANNEL, "Reachable", NotificationManager.IMPORTANCE_LOW),
        )
        val open = PendingIntent.getActivity(
            this,
            0,
            Intent(this, MainActivity::class.java),
            PendingIntent.FLAG_IMMUTABLE,
        )
        val stop = PendingIntent.getService(
            this,
            0,
            Intent(this, ReachableService::class.java).setAction(STOP),
            PendingIntent.FLAG_IMMUTABLE,
        )
        return NotificationCompat.Builder(this, CHANNEL)
            .setSmallIcon(android.R.drawable.stat_notify_sync)
            .setContentTitle("Paired devices can sync with this phone")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(android.R.drawable.ic_delete, "Stop", stop)
            .build()
    }

    companion object {
        private const val CHANNEL = "reachable"
        private const val NOTIFICATION_ID = 3
        private const val STOP = "com.syncflow.app.STOP_REACHABLE"

        /** Whether the service currently looks after the server. */
        @Volatile
        var running = false
            private set

        @Volatile
        private var wanted = false

        /** False if Android refuses to start it. */
        fun start(context: Context): Boolean {
            wanted = true
            return runCatching {
                context.startForegroundService(Intent(context, ReachableService::class.java))
            }.isSuccess
        }

        /**
         * The visible app takes over; the server itself keeps running. The service
         * ends itself: stopping it from here while it starts would crash the app.
         */
        fun release() {
            wanted = false
        }
    }
}
