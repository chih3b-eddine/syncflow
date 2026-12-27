package com.syncflow.app

import android.content.Context
import android.os.Build
import android.os.Environment
import java.io.File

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

    var look: Look
        get() = Look(
            style = BackgroundStyle.entries.getOrElse(prefs.getInt("bgStyle", 2)) { BackgroundStyle.DYNAMIC },
            shape = ShapeKind.entries.getOrElse(prefs.getInt("bgShape", 0)) { ShapeKind.CIRCLES },
            darkColor = prefs.getInt("bgDark", 0),
            lightColor = prefs.getInt("bgLight", 0),
        )
        set(value) = prefs.edit()
            .putInt("bgStyle", value.style.ordinal)
            .putInt("bgShape", value.shape.ordinal)
            .putInt("bgDark", value.darkColor)
            .putInt("bgLight", value.lightColor)
            .apply()

    var motion: Motion
        get() = Motion(
            on = prefs.getBoolean("motionOn", true),
            speed = prefs.getInt("motionSpeed", 100).coerceIn(50, 200),
            shrink = prefs.getInt("motionShrink", 6).coerceIn(0, 12),
            easing = MotionEasing.entries.getOrElse(prefs.getInt("motionEasing", 0)) { MotionEasing.SPRING },
        )
        set(value) = prefs.edit()
            .putBoolean("motionOn", value.on)
            .putInt("motionSpeed", value.speed)
            .putInt("motionShrink", value.shrink)
            .putInt("motionEasing", value.easing.ordinal)
            .apply()

    var deviceName: String
        get() = prefs.getString("deviceName", null) ?: Build.MODEL
        set(value) = prefs.edit().putString("deviceName", value).apply()

    var reachable: Boolean
        get() = prefs.getBoolean("reachable", true)
        set(value) = prefs.edit().putBoolean("reachable", value).apply()

    var wifiOnly: Boolean
        get() = prefs.getBoolean("wifiOnly", true)
        set(value) = prefs.edit().putBoolean("wifiOnly", value).apply()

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

    fun exclusions(): List<String> =
        ignored.split(',', '\n').map(String::trim).filter(String::isNotEmpty)
}
