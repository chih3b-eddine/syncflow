package com.syncflow.app

import com.syncflow.engine.ConflictCopy
import com.syncflow.engine.OverviewFile
import com.syncflow.engine.Side

// What the Files, Duplicates and Dashboard screens show, derived from the overview.

fun extensionOf(path: String) = path.substringAfterLast('/').substringAfterLast('.', "").lowercase()

enum class Category(val label: String, val color: Long, private val extensions: Set<String>) {
    VIDEOS("Videos", 0xFFF0307A, setOf("mp4", "mov", "mkv", "avi", "webm", "m4v", "3gp")),
    PHOTOS("Photos", 0xFF9B50B5, setOf("jpg", "jpeg", "png", "heic", "heif", "gif", "webp", "raw", "dng")),
    MUSIC("Music", 0xFFFFC266, setOf("mp3", "m4a", "aac", "flac", "wav", "ogg", "opus")),
    DOCUMENTS(
        "Documents",
        0xFF4FA8E0,
        setOf("pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "pages", "key", "numbers"),
    ),
    OTHER("Other", 0xFF8B90A0, emptySet());

    companion object {
        fun of(path: String): Category {
            val extension = extensionOf(path)
            return entries.firstOrNull { extension in it.extensions } ?: OTHER
        }
    }
}

// Files

enum class SortBy(val label: String, val help: String) {
    NAME("Name", "Name"),
    TYPE("Type", "Type (extension)"),
    DATE("Date", "Date modified, newest first"),
}

sealed interface DeviceFilter {
    data class On(val id: String) : DeviceFilter
    data class NotOn(val id: String) : DeviceFilter
    data object OnlyHere : DeviceFilter
}

/** Where the Files screen is and how it is narrowed and ordered. */
data class FileView(
    val directory: String = "",
    val query: String = "",
    val extension: String = "",
    val device: DeviceFilter? = null,
    val sort: SortBy = SortBy.NAME,
) {
    val filtering get() = query.isNotBlank() || extension.isNotEmpty() || device != null
}

/** A file or folder as listed, with the files inside it. */
data class Entry(val name: String, val path: String, val folder: Boolean, val files: List<OverviewFile>)

private fun matches(file: OverviewFile, view: FileView): Boolean {
    val name = file.path.substringAfterLast('/')
    if (view.query.isNotBlank() && !name.contains(view.query.trim(), ignoreCase = true)) return false
    if (view.extension.isNotEmpty() && extensionOf(file.path) != view.extension) return false
    return when (val device = view.device) {
        null -> true
        is DeviceFilter.On -> device.id in file.syncedTo
        is DeviceFilter.NotOn -> device.id !in file.syncedTo
        DeviceFilter.OnlyHere -> file.syncedTo.isEmpty()
    }
}

/** The current folder's contents, or every matching file in and below it. */
fun entries(files: List<OverviewFile>, view: FileView): List<Entry> {
    val prefix = if (view.directory.isEmpty()) "" else "${view.directory}/"
    val inside = files.filter { it.path.startsWith(prefix) }
    val listed = if (view.filtering) {
        inside.filter { matches(it, view) }
            .map { Entry(it.path.substringAfterLast('/'), it.path, false, listOf(it)) }
    } else {
        inside.groupBy { it.path.removePrefix(prefix).substringBefore('/') }
            .map { (name, below) ->
                val path = prefix + name
                Entry(name, path, below.first().path != path, below)
            }
    }
    val byName = compareBy<Entry> { it.name.lowercase() }
    val order = when (view.sort) {
        SortBy.NAME -> byName
        SortBy.TYPE -> compareBy<Entry> { if (it.folder) "" else extensionOf(it.name) }.then(byName)
        SortBy.DATE -> compareByDescending<Entry> { entry -> entry.files.maxOf { it.mtime } }.then(byName)
    }
    return listed.sortedWith(compareBy<Entry> { !it.folder }.then(order))
}

/** The extensions present, most common first. */
fun extensions(files: List<OverviewFile>): List<String> =
    files.map { extensionOf(it.path) }
        .filter(String::isNotEmpty)
        .groupingBy { it }
        .eachCount()
        .entries
        .sortedWith(compareBy({ -it.value }, { it.key }))
        .map { it.key }

// Conflicts

/** Which version kept its name, and what the other one is called now. */
fun conflictMessage(conflicts: List<ConflictCopy>, here: String, there: String): String {
    val first = conflicts.first()
    val name = first.path.substringAfterLast('/')
    if (conflicts.size > 1) {
        return "${conflicts.size} files changed on both sides, such as $name. Both versions were " +
            "kept: the older one has \"syncflow-conflict\" in its name."
    }
    val mine = first.keptFrom == Side.THIS_DEVICE
    val (kept, renamed) = if (mine) here to there else there to here
    return "$name changed on both sides. It is now the version from $kept; the one from " +
        "$renamed is ${first.copy.substringAfterLast('/')}."
}

// Duplicates

/** Which copy of each file to keep when choosing for all groups at once. */
sealed interface KeepRule {
    data object Shortest : KeepRule
    data object Newest : KeepRule
    data object Oldest : KeepRule
    /** Prefer a copy outside [folder]. */
    data class Outside(val folder: String) : KeepRule
    data object Everything : KeepRule
}

private val shortestFirst = compareBy<OverviewFile>({ it.path.length }, { it.path })

/** Groups of identical files, largest saving first. */
fun duplicateGroups(files: List<OverviewFile>): List<List<OverviewFile>> =
    files
        .filter { it.size > 0uL }
        .groupBy { it.hash }
        .values
        .filter { it.size > 1 }
        .map { it.sortedWith(shortestFirst) }
        .sortedByDescending { it.first().size.toLong() * (it.size - 1) }

/** The paths [rule] would remove; one copy of every group always stays. */
fun removals(groups: List<List<OverviewFile>>, rule: KeepRule): Set<String> =
    groups.flatMap { group ->
        val kept = when (rule) {
            KeepRule.Everything -> return@flatMap emptyList()
            KeepRule.Shortest -> group.first()
            KeepRule.Newest -> group.maxBy { it.mtime }
            KeepRule.Oldest -> group.minBy { it.mtime }
            is KeepRule.Outside -> group.firstOrNull { !it.path.startsWith("${rule.folder}/") } ?: group.first()
        }
        group.filter { it.path != kept.path }.map { it.path }
    }.toSet()

/** The top folders holding the most duplicate copies, to offer as "Not in …". */
fun duplicateFolders(groups: List<List<OverviewFile>>): List<String> =
    groups.flatten()
        .filter { '/' in it.path }
        .groupingBy { it.path.substringBefore('/') }
        .eachCount()
        .entries
        .sortedWith(compareBy({ -it.value }, { it.key }))
        .take(3)
        .map { it.key }
