package com.syncflow.app

import android.content.Context
import android.os.Build
import android.os.Environment
import com.syncflow.engine.prepareStorage
import java.io.File

/**
 * Keeps SyncFlow's own files in `.syncflow` at the top of the phone's storage, not in the sync
 * folder. The keys stay in the app's private storage: every app with file access can read the rest.
 */
fun prepareData(context: Context) {
    if (!Environment.isExternalStorageManager()) return
    val data = File(Environment.getExternalStorageDirectory(), ".syncflow")
    // If it fails, everything stays where it was until the next time.
    runCatching { prepareStorage(Preferences(context).folder, context.filesDir.path, data.path, null) }
}

/** What the Settings screen and the folder picker store. */
class Preferences(context: Context) {
    private val prefs = context.getSharedPreferences("syncflow", Context.MODE_PRIVATE)

    var folder: String
        get() = prefs.getString("syncFolder", null)
            ?: File(Environment.getExternalStorageDirectory(), "SyncFlow").path
        set(value) = prefs.edit().putString("syncFolder", value).apply()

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

    /** Sync soon after files change, without being asked. */
    var autoSync: Boolean
        get() = prefs.getBoolean("autoSync", false)
        set(value) = prefs.edit().putBoolean("autoSync", value).apply()

    /** Mirrors delete files without asking, except the first time or when there are many. */
    var mirrorDeletes: Boolean
        get() = prefs.getBoolean("mirrorDeletes", false)
        set(value) = prefs.edit().putBoolean("mirrorDeletes", value).apply()

    /** Ids of devices whose sync was paused; they wait for "Resume". */
    var paused: Set<String>
        get() = prefs.getStringSet("paused", emptySet()).orEmpty().toSet()
        set(value) = prefs.edit().putStringSet("paused", value).apply()

    var dailyDriveSync: Boolean
        get() = prefs.getBoolean("dailyDriveSync", false)
        set(value) = prefs.edit().putBoolean("dailyDriveSync", value).apply()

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
        val kept = setOf("syncFolder", "paused", "lastUpdateCheck")
        prefs.edit().apply { (prefs.all.keys - kept).forEach { remove(it) } }.apply()
    }
}
