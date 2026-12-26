package com.syncflow.app

import java.time.Duration
import java.time.Instant
import java.time.OffsetDateTime
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

fun formatBytes(bytes: Long): String {
    if (bytes < 1000) return "$bytes B"
    var value = bytes.toDouble()
    var unit = -1
    while (value >= 999.5 && unit < 3) {
        value /= 1000
        unit += 1
    }
    val pattern = if (value < 100) "%.1f %s" else "%.0f %s"
    return String.format(Locale.US, pattern, value, listOf("KB", "MB", "GB", "TB")[unit])
}

fun count(number: Int, noun: String) = "%,d %s%s".format(number, noun, if (number == 1) "" else "s")

/** "just now", "5 min ago", "today, 09:14" or a date, from an engine timestamp. */
fun ago(timestamp: String, now: Instant = Instant.now()): String {
    if (timestamp.isEmpty()) return "never"
    val moment = runCatching { OffsetDateTime.parse(timestamp).toInstant() }.getOrNull()
        ?: return timestamp
    val minutes = Duration.between(moment, now).toMinutes()
    if (minutes < 1) return "just now"
    if (minutes < 60) return "$minutes min ago"
    val local = moment.atZone(ZoneId.systemDefault())
    return if (local.toLocalDate() == now.atZone(ZoneId.systemDefault()).toLocalDate()) {
        "today, " + DateTimeFormatter.ofPattern("HH:mm").format(local)
    } else {
        DateTimeFormatter.ofPattern("d MMM, HH:mm").format(local)
    }
}

private val KINDS = listOf(
    "Videos" to setOf("mp4", "mov", "mkv", "avi", "webm", "m4v", "3gp"),
    "Photos" to setOf("jpg", "jpeg", "png", "heic", "heif", "gif", "webp", "raw", "dng"),
    "Documents" to setOf("pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "pages", "key", "numbers"),
)

val CATEGORIES = KINDS.map { it.first } + "Other"

fun category(path: String): String {
    val extension = path.substringAfterLast('.', "").lowercase()
    return KINDS.firstOrNull { extension in it.second }?.first ?: "Other"
}
