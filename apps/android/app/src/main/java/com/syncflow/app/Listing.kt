package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.FileKind
import com.syncflow.engine.FolderSyncReport
import com.syncflow.engine.Side
import com.syncflow.engine.SortBy

// Words and colours for what the engine lists.

val FileKind.label
    get() = when (this) {
        FileKind.VIDEOS -> "Videos"
        FileKind.PHOTOS -> "Photos"
        FileKind.MUSIC -> "Music"
        FileKind.DOCUMENTS -> "Documents"
        FileKind.OTHER -> "Other"
    }

/** Colour in the Dashboard's bars. */
val FileKind.color
    get() = when (this) {
        FileKind.VIDEOS -> 0xFFF0307A
        FileKind.PHOTOS -> 0xFF9B50B5
        FileKind.MUSIC -> 0xFFFFC266
        FileKind.DOCUMENTS -> 0xFF4FA8E0
        FileKind.OTHER -> 0xFF8B90A0
    }

val SortBy.label
    get() = when (this) {
        SortBy.NAME -> "Name"
        SortBy.TYPE -> "Type"
        SortBy.DATE -> "Date"
    }

val SortBy.help
    get() = when (this) {
        SortBy.NAME -> "Name"
        SortBy.TYPE -> "Type (extension)"
        SortBy.DATE -> "Date modified, newest first"
    }

/** What a finished sync with [there] did. */
fun syncSummary(report: FolderSyncReport, here: String, there: String): String {
    val deleted = report.deletedHere.size + report.deletedThere.size
    val lines = listOfNotNull(
        report.sent.size.takeIf { it > 0 }?.let { "${count(it, "file")} copied to $there." },
        report.received.size.takeIf { it > 0 }?.let { "${count(it, "file")} copied to $here." },
        deleted.takeIf { it > 0 }?.let { "${count(it, "file")} deleted." },
        report.conflictCopies.takeIf { it.isNotEmpty() }?.let { conflictMessage(it, here, there) },
    )
    return if (lines.isEmpty()) "Nothing had changed." else lines.joinToString("\n")
}

/** Which version kept its name, and what the other one is called now. */
fun conflictMessage(conflicts: List<ConflictCopy>, here: String, there: String): String {
    val first = conflicts.first()
    val name = first.path.substringAfterLast('/')
    if (conflicts.size > 1) {
        return "${conflicts.size} files changed on both sides, such as $name. Both versions were " +
            "kept; choose one under Devices."
    }
    val mine = first.keptFrom == Side.THIS_DEVICE
    val (kept, renamed) = if (mine) here to there else there to here
    return "$name changed on both sides. It is now the version from $kept; the one from " +
        "$renamed is kept too; choose one under Devices."
}
