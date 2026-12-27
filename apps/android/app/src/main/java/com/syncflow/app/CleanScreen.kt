package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** A phone screen cannot usefully show thousands of groups at once. */
private const val SHOWN_GROUPS = 50

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CleanScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    val palette = LocalPalette.current
    NeedsAccess(withAccess, model)
    val files = model.overview?.files.orEmpty()
    val groups = remember(files) { duplicateGroups(files) }
    var rule by remember { mutableStateOf<KeepRule>(KeepRule.Shortest) }
    // What the user changed after applying the rule.
    var choices by remember(files, rule) { mutableStateOf(mapOf<String, Boolean>()) }
    var everywhere by remember { mutableStateOf(false) }

    val suggested = remember(groups, rule) { removals(groups, rule) }
    fun removing(path: String) = choices[path] ?: (path in suggested)

    val selected = groups.flatten().filter { removing(it.path) }
    val noun = if (selected.size == 1) "copy" else "copies"

    GlassCard {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Note("You can free up")
                Label(formatBytes(selected.sumOf { it.size.toLong() }), size = 32.sp, weight = FontWeight.Bold)
            }
            ToolChip(
                if (model.scanning) "Scanning" else "Scan again",
                icon = Glyphs.sync,
                spinning = model.scanning,
            ) { withAccess { model.rescan() } }
        }
        if (groups.isNotEmpty()) Note("Tap a file to preview it, its button to keep or remove.")
        Note(
            if (groups.isEmpty()) {
                "No duplicates found."
            } else {
                "${selected.size} extra $noun selected in ${count(groups.size, "group")}."
            },
        )
    }
    if (groups.isEmpty()) return@ScreenColumn

    GlassCard(1) {
        Heading("Choose for all groups")
        Note("Keep one copy of each:")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val rules = listOf(
                KeepRule.Shortest to "Shortest path",
                KeepRule.Newest to "Newest",
                KeepRule.Oldest to "Oldest",
            ) + duplicateFolders(groups).map { KeepRule.Outside(it) to "Not in $it" } +
                (KeepRule.Everything to "Keep everything")
            rules.forEach { (choice, label) ->
                ToolChip(label, selected = rule == choice) {
                    rule = choice
                    choices = emptyMap()
                }
            }
        }
        if (groups.size > SHOWN_GROUPS) {
            Note("The $SHOWN_GROUPS largest groups are listed below; your choice applies to all of them.")
        }
    }

    groups.take(SHOWN_GROUPS).forEachIndexed { index, group ->
        GlassCard(index + 2) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Heading(group.first().path.substringAfterLast('/'))
                    Note("${formatBytes(group.first().size.toLong())} each")
                }
                ToolChip("Keep all") { choices = choices + group.associate { it.path to false } }
            }
            group.forEach { file ->
                val remove = removing(file.path)
                // One copy always stays.
                val mayChange = remove || group.count { !removing(it.path) } > 1
                val toggle = { choices = choices + (file.path to !remove) }
                ItemRow(
                    onClick = {
                        withAccess {
                            model.open(Sheet.Preview(file, remove, toggle.takeIf { mayChange }))
                        }
                    },
                ) {
                    Column(Modifier.weight(1f)) {
                        Note(file.path)
                        Note("Modified ${day(file.mtime)}")
                    }
                    ToolChip(
                        if (remove) "Remove" else "Keep",
                        color = if (remove) palette.bad else palette.ok,
                        modifier = Modifier.widthIn(min = 86.dp),
                    ) { if (mayChange) toggle() }
                }
            }
        }
    }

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
        "Move ${selected.size} $noun to trash",
        Modifier.fillMaxWidth(),
        enabled = selected.isNotEmpty() && model.running == null,
    ) { withAccess { model.removeDuplicates(selected.map { it.path }, everywhere) } }
}
