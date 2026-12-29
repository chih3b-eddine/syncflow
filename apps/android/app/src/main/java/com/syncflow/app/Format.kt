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

/** What went wrong, as a sentence. The generated errors put "detail=" in front. */
fun explain(error: Throwable): String {
    val text = error.message.orEmpty().removePrefix("detail=").trim()
    return if (text.isEmpty()) "Something went wrong." else text.replaceFirstChar { it.uppercase() }
}

/** [explain], for an error met while working with the device called [name]. */
fun explain(error: Throwable, name: String) = explain(error).replace("the other device", name, ignoreCase = true)

/** "A", "A and B" or "A, B and C". */
fun names(all: List<String>) =
    if (all.size < 2) all.joinToString() else "${all.dropLast(1).joinToString()} and ${all.last()}"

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

/** A file's modification day, from seconds since 1970. */
fun day(seconds: Double): String = DateTimeFormatter.ofPattern("d MMM yyyy")
    .format(Instant.ofEpochSecond(seconds.toLong()).atZone(ZoneId.systemDefault()))

/** The choices for the space old copies may take, in bytes; null for no limit. */
val copyLimits: List<ULong?> = listOf(null) + listOf(1uL, 5uL, 10uL, 50uL).map { it * 1_000_000_000uL }

fun limitName(limit: ULong?) = limit?.let { "${it / 1_000_000_000uL} GB" } ?: "No limit"
