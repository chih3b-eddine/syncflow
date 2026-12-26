package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.sp
import com.syncflow.engine.OverviewFile

/** Groups of identical files, largest saving first; the first of each is the suggested keeper. */
private fun duplicates(files: List<OverviewFile>): List<List<OverviewFile>> =
    files
        .filter { it.size > 0uL }
        .groupBy { it.hash }
        .values
        .filter { it.size > 1 }
        .map { group -> group.sortedWith(compareBy({ it.path.length }, { it.path })) }
        .sortedByDescending { it.first().size.toLong() * (it.size - 1) }

@Composable
fun CleanScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    val palette = LocalPalette.current
    NeedsAccess(withAccess, model)
    val files = model.overview?.files.orEmpty()
    val groups = remember(files) { duplicates(files) }
    // What the user changed from the suggestion.
    var choices by remember(files) { mutableStateOf(mapOf<String, Boolean>()) }
    var everywhere by remember { mutableStateOf(false) }

    val suggested = remember(groups) { groups.flatMap { it.drop(1) }.map { it.path }.toSet() }
    fun removing(path: String) = choices[path] ?: (path in suggested)

    val selected = groups.flatten().filter { removing(it.path) }
    GlassCard {
        Note("You can free up")
        Label(formatBytes(selected.sumOf { it.size.toLong() }), size = 34.sp, weight = FontWeight.Bold)
        Note(
            if (groups.isEmpty()) {
                "No duplicates found."
            } else {
                "${selected.size} extra ${if (selected.size == 1) "copy" else "copies"} selected. " +
                    "Tap a copy to keep or remove it."
            },
        )
    }

    // A phone screen cannot usefully show thousands of groups at once.
    groups.take(50).forEachIndexed { index, group ->
        GlassCard(index + 1) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Heading(group.first().path.substringAfterLast('/'), Modifier.weight(1f))
                Note("${formatBytes(group.first().size.toLong())} each")
            }
            group.forEach { file ->
                val remove = removing(file.path)
                ItemRow(
                    onClick = {
                        // One copy always stays.
                        val kept = group.count { !removing(it.path) }
                        if (remove || kept > 1) choices = choices + (file.path to !remove)
                    },
                ) {
                    Note(file.path, Modifier.weight(1f))
                    Chip(if (remove) "Remove" else "Keep", if (remove) palette.bad else palette.ok)
                }
            }
        }
    }

    if (groups.isNotEmpty()) {
        if (model.overview?.devices?.isNotEmpty() == true) {
            GlassCard {
                Toggle(
                    "Also remove on my other devices",
                    "Each one follows the next time you sync it.",
                    everywhere,
                ) { everywhere = it }
            }
        }
        PillButton(
            "Move ${selected.size} ${if (selected.size == 1) "copy" else "copies"} to trash",
            Modifier.fillMaxWidth(),
            enabled = selected.isNotEmpty() && model.running == null,
        ) { withAccess { model.removeDuplicates(selected.map { it.path }, everywhere) } }
    }
}
