package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.FailedFile
import com.syncflow.engine.FileKind
import com.syncflow.engine.FolderSyncReport
import com.syncflow.engine.PendingDeletion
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
    val lines = listOfNotNull(
        report.sent.size.takeIf { it > 0 }?.let { "${count(it, "file")} copied to $there." },
        report.received.size.takeIf { it > 0 }?.let { "${count(it, "file")} copied to $here." },
        report.deletedThere.size.takeIf { it > 0 }?.let { "${count(it, "file")} deleted on $there." },
        report.deletedHere.size.takeIf { it > 0 }?.let { "${count(it, "file")} deleted on $here." },
        report.conflictCopies.takeIf { it.isNotEmpty() }?.let { conflictMessage(it, here, there) },
    )
    return if (lines.isEmpty()) "Both already had the same files." else lines.joinToString("\n")
}

/** Asks about files deleted on one side: where they are gone, and where they would go next. */
fun deletionQuestion(pending: List<PendingDeletion>, here: String, there: String): String {
    val onThis = pending.count { it.deletedOn == Side.THIS_DEVICE }

    fun ask(number: Int, gone: String, left: String): String {
        val (were, them) = if (number == 1) "was" to "it" else "were" to "them"
        return "${count(number, "file")} $were deleted on $gone. Delete $them on $left too?"
    }
    return when (onThis) {
        pending.size -> ask(onThis, here, there)

        0 -> ask(pending.size, there, here)

        else ->
            "Some files were deleted on $here, others on $there. Delete each one on the other device too?"
    }
}

/** Why a file was not synced, and on which device. */
fun failureText(file: FailedFile, here: String, there: String) = when (file.side) {
    Side.THIS_DEVICE -> "Not updated on $here: ${file.error}"
    Side.OTHER_DEVICE -> "Not updated on $there: ${file.error}"
    null -> file.error.replaceFirstChar { it.uppercase() }
}

/** Which version kept its name, and what the other one is called now. */
fun conflictMessage(conflicts: List<ConflictCopy>, here: String, there: String): String {
    val first = conflicts.first()
    val name = first.path.substringAfterLast('/')
    if (conflicts.size > 1) {
        return "${conflicts.size} files changed on $here and on $there, such as $name. Both versions were " +
            "kept; choose one under Devices."
    }
    val mine = first.keptFrom == Side.THIS_DEVICE
    val (kept, renamed) = if (mine) here to there else there to here
    return "$name changed on $here and on $there. It is now the version from $kept; the one from " +
        "$renamed is kept too; choose one under Devices."
}
