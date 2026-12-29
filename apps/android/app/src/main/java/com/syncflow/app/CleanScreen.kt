package com.syncflow.app

import androidx.compose.foundation.layout.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.syncflow.engine.DuplicateCopy
import com.syncflow.engine.KeepRule

/** A phone screen cannot usefully show thousands of groups at once. */
private const val SHOWN_GROUPS = 50

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun CleanScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    val palette = LocalPalette.current
    NeedsAccess(withAccess, model)
    val files = model.overview?.files
    var rule by remember { mutableStateOf<KeepRule>(KeepRule.Newest) }
    // What the user changed after applying the rule.
    var choices by remember(files, rule) { mutableStateOf(mapOf<String, Boolean>()) }
    var everywhere by remember { mutableStateOf(false) }

    val duplicates = remember(files, rule) { files?.duplicates(rule) }
    val groups = duplicates?.groups.orEmpty()

    fun removing(copy: DuplicateCopy) = choices[copy.path] ?: copy.remove

    val selected = groups.flatMap { group -> group.copies.filter(::removing) }
    val freed = groups.sumOf { group -> group.size.toLong() * group.copies.count(::removing) }
    val noun = if (selected.size == 1) "copy" else "copies"

    GlassCard {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Note("You can free up")
                Label(formatBytes(freed), size = 32.sp, weight = FontWeight.Bold)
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

    GlassCard(index = 1) {
        Heading("Choose for all groups")
        Note("Keep one copy of each:")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            val rules = listOf(
                KeepRule.Newest to "Newest",
                KeepRule.Shortest to "Shortest path",
                KeepRule.Oldest to "Oldest",
            ) + duplicates?.folders.orEmpty().map { KeepRule.Outside(it) to "Not in $it" } +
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
        GlassCard(index = index + 2) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Column(Modifier.weight(1f)) {
                    Heading(group.copies.first().path.substringAfterLast('/'))
                    Note("${formatBytes(group.size.toLong())} each")
                }
                ToolChip("Keep all") { choices = choices + group.copies.associate { it.path to false } }
            }
            group.copies.forEach { copy ->
                val remove = removing(copy)
                // One copy always stays.
                val mayChange = remove || group.copies.count { !removing(it) } > 1
                val toggle = { choices = choices + (copy.path to !remove) }
                ItemRow(
                    onClick = {
                        withAccess {
                            model.open(Sheet.Preview(copy.path, remove, toggle.takeIf { mayChange }))
                        }
                    },
                ) {
                    Column(Modifier.weight(1f)) {
                        Note(copy.path)
                        Note("Modified ${day(copy.mtime)}")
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

    val others = model.overview?.devices.orEmpty().map { it.name }
    if (others.isNotEmpty()) {
        GlassCard {
            Toggle(
                "Also remove on ${names(others)}",
                "At the next sync with this phone.",
                everywhere,
            ) { everywhere = it }
        }
    }
    PillButton(
        "Move ${selected.size} $noun to trash on this phone",
        Modifier.fillMaxWidth(),
        enabled = selected.isNotEmpty() && model.running == null,
    ) { withAccess { model.removeDuplicates(selected.map { it.path }, everywhere) } }
}
