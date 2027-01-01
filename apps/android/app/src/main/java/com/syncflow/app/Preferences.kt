package com.syncflow.app

import android.content.Context
import android.os.Build
import android.os.Environment
import com.syncflow.engine.OldSetup
import com.syncflow.engine.prepareStorage
import java.io.File

/**
 * Keeps SyncFlow's own files in `.syncflow` at the top of the phone's storage, not in the sync
 * folders. The keys stay in the app's private storage: every app with file access can read the
 * rest. The one folder of older versions becomes a rule with each device.
 */
fun prepareData(context: Context) {
    if (!Environment.isExternalStorageManager()) return
    val data = File(Environment.getExternalStorageDirectory(), ".syncflow")
    // If it fails, everything stays where it was until the next time.
    runCatching { prepareStorage(context.filesDir.path, data.path, Preferences(context).oldSetup()) }
}

/** What the Settings screen stores. */
class Preferences(context: Context) {
    private val prefs = context.getSharedPreferences("syncflow", Context.MODE_PRIVATE)

    /** The one sync folder of versions before there were rules, and how it was synced. */
    fun oldSetup() = OldSetup(
        stateDir = null,
        folder = prefs.getString("syncFolder", null)
            ?: File(Environment.getExternalStorageDirectory(), "SyncFlow").path,
        automatic = prefs.getBoolean("autoSync", false),
        automaticDrives = prefs.getBoolean("dailyDriveSync", false),
    )

    var theme: ThemeChoice
        get() = ThemeChoice.entries[prefs.getInt("theme", ThemeChoice.SYSTEM.ordinal)]
        set(value) = prefs.edit().putInt("theme", value.ordinal).apply()

    var deviceName: String
        get() = prefs.getString("deviceName", null) ?: Build.MODEL
        set(value) = prefs.edit().putString("deviceName", value).apply()

    var reachable: Boolean
        get() = prefs.getBoolean("reachable", true)
        set(value) = prefs.edit().putBoolean("reachable", value).apply()

    /** Keep answering while the app is hidden, behind a notification. */
    var stayReachable: Boolean
        get() = prefs.getBoolean("stayReachable", false)
        set(value) = prefs.edit().putBoolean("stayReachable", value).apply()

    var wifiOnly: Boolean
        get() = prefs.getBoolean("wifiOnly", true)
        set(value) = prefs.edit().putBoolean("wifiOnly", value).apply()

    /** Mirrors delete files without asking, except the first time or when there are many. */
    var mirrorDeletes: Boolean
        get() = prefs.getBoolean("mirrorDeletes", false)
        set(value) = prefs.edit().putBoolean("mirrorDeletes", value).apply()

    /** Minutes between looks for changes that went unnoticed; 0 for never. */
    var safetyMinutes: Int
        get() = prefs.getInt("safetyMinutes", 60)
        set(value) = prefs.edit().putInt("safetyMinutes", value).apply()

    /** Ids of rules whose sync was paused; they wait for "Resume". */
    var paused: Set<String>
        get() = prefs.getStringSet("paused", emptySet()).orEmpty().toSet()
        set(value) = prefs.edit().putStringSet("paused", value).apply()

    var vibrate: Boolean
        get() = prefs.getBoolean("vibrate", true)
        set(value) = prefs.edit().putBoolean("vibrate", value).apply()

    var checkUpdates: Boolean
        get() = prefs.getBoolean("checkUpdates", true)
        set(value) = prefs.edit().putBoolean("checkUpdates", value).apply()

    var lastUpdateCheck: Long
        get() = prefs.getLong("lastUpdateCheck", 0)
        set(value) = prefs.edit().putLong("lastUpdateCheck", value).apply()

    /** Glob patterns separated by commas. */
    var ignored: String
        get() = prefs.getString("exclusions", "") ?: ""
        set(value) = prefs.edit().putString("exclusions", value).apply()

    /** Back to the defaults, except what is not a choice on the Settings screen. */
    fun reset() {
        val kept = setOf("syncFolder", "autoSync", "dailyDriveSync", "paused", "lastUpdateCheck")
        prefs.edit().apply { (prefs.all.keys - kept).forEach { remove(it) } }.apply()
    }
}
