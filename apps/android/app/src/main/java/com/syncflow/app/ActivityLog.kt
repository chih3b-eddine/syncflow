package com.syncflow.app

import android.content.Context
import java.io.File
import java.time.LocalDateTime
import java.time.format.DateTimeFormatter

/** A plain text history of sync runs, newest last on disk. */
class ActivityLog(context: Context) {
    private val file = File(context.filesDir, "activity.log")

    fun add(message: String) {
        val time = LocalDateTime.now().format(DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm"))
        file.appendText("$time  $message\n")
    }

    /** The latest entries, newest first. */
    fun latest(limit: Int = 100): List<String> =
        if (file.isFile) file.readLines().takeLast(limit).asReversed() else emptyList()
}
