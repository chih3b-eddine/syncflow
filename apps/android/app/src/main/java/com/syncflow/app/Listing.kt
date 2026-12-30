package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.FailedFile
import com.syncflow.engine.FileKind
import com.syncflow.engine.FolderSyncReport
import com.syncflow.engine.PendingDeletion
import com.syncflow.engine.Side
import com.syncflow.engine.SortBy
import com.syncflow.engine.SyncMode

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

/** "Both ways", or which way files go. */
fun modeName(mode: SyncMode, source: Side, here: String, there: String): String {
    val way = if (source == Side.THIS_DEVICE) "$here → $there" else "$there → $here"
    return when (mode) {
        SyncMode.TWO_WAY -> "Both ways"
        SyncMode.MIRROR -> "Mirror: $way"
        SyncMode.BACKUP -> "Backup: $way"
    }
}

fun modeHelp(mode: SyncMode, source: Side, here: String, there: String): String {
    val (from, target) = if (source == Side.THIS_DEVICE) here to there else there to here
    return when (mode) {
        SyncMode.TWO_WAY ->
            "What you add, edit or delete on either one is done on the other too. " +
                "Files that only one of them has are copied to the other."

        SyncMode.MIRROR ->
            "$target becomes an exact copy of $from. Files edited on $target are replaced, " +
                "and files that only $target has are deleted."

        SyncMode.BACKUP ->
            "$target gets what you add or edit on $from, and keeps what you delete there. " +
                "Backed-up files edited on $target are replaced."
    }.replaceFirstChar { it.uppercase() }
}

/**
 * Asks about files gone from one side: where, and where they would go next. A mirror's target
 * can also have files that its source never had.
 */
fun deletionQuestion(
    pending: List<PendingDeletion>,
    here: String,
    there: String,
    mode: SyncMode = SyncMode.TWO_WAY,
): String {
    if (mode == SyncMode.MIRROR && pending.isNotEmpty()) {
        val (from, target) = if (pending.first().deletedOn == Side.THIS_DEVICE) here to there else there to here
        val (are, them) = if (pending.size == 1) "is" to "it" else "are" to "them"
        return "${count(pending.size, "file")} on $target $are not on $from. Delete $them on $target?"
    }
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
