package com.syncflow.app

import android.os.Environment
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import com.syncflow.engine.DeviceKind
import com.syncflow.engine.DriveRule
import com.syncflow.engine.RuleChoices
import com.syncflow.engine.RuleState
import com.syncflow.engine.RuleSummary
import com.syncflow.engine.Side
import com.syncflow.engine.SyncMode

/** A row that shows a chosen folder and changes it. */
@Composable
private fun FolderRow(path: String, place: String, onPick: (() -> Unit)?) = ItemRow(onPick) {
    Symbol(Glyphs.folder, size = 18.dp)
    Column(Modifier.weight(1f)) {
        Label(if (path.isEmpty()) "Choose a folder" else shownPath(path))
        Note(place)
    }
    if (onPick != null) {
        Note(if (path.isEmpty()) "Choose" else "Change", color = LocalPalette.current.accentText)
    }
}

/** Why something is not possible. */
@Composable
private fun Problem(text: String) {
    if (text.isEmpty()) return
    val color = LocalPalette.current.bad
    Box(Modifier.fillMaxWidth().border(1.dp, color, RoundedCornerShape(18.dp)).padding(12.dp)) {
        Note(text.replaceFirstChar { it.uppercase() }, color = color)
    }
}

@Composable
private fun RouteCard(route: Route, onSwap: (() -> Unit)? = null) {
    Box(Modifier.fillMaxWidth().glass(RoundedCornerShape(22.dp)).padding(14.dp)) {
        RouteView(route, onSwap = onSwap)
    }
}

private val phoneStorage get() = Environment.getExternalStorageDirectory().path

/** Adds a rule, or changes one. Folders are picked inside the same sheet. */
@Composable
fun RuleEditor(model: AppViewModel, sheet: Sheet.Rule) {
    var choices by remember { mutableStateOf(sheet.choices) }
    // Which folder is being picked, if any.
    var picking by remember { mutableStateOf<Side?>(null) }
    var top by remember { mutableStateOf<String?>(null) }
    LaunchedEffect(choices.device) { top = model.location(choices.device) }

    val side = picking
    if (side == null) {
        RuleFields(model, sheet.id, choices, top, { choices = it }) { picking = it }
        return
    }
    BackHandler { picking = null }
    PillButton("Back to the rule", Modifier.fillMaxWidth(), primary = false) { picking = null }
    val root = if (side == Side.THIS_DEVICE) phoneStorage else top ?: return
    val start = if (side == Side.THIS_DEVICE) choices.folder else choices.otherFolder
    FolderPicker(start.ifEmpty { root }, root) {
        choices = if (side == Side.THIS_DEVICE) choices.copy(folder = it) else choices.copy(otherFolder = it)
        picking = null
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun RuleFields(
    model: AppViewModel,
    id: String?,
    choices: RuleChoices,
    top: String?,
    onChange: (RuleChoices) -> Unit,
    onPick: (Side) -> Unit,
) {
    val devices = model.overview?.devices.orEmpty()
    val device = devices.firstOrNull { it.id == choices.device } ?: return
    val rule = model.overview?.rules?.firstOrNull { it.id == id }
    val isDrive = device.kind == DeviceKind.DRIVE
    // As it is shown: on a drive counted from its top.
    val otherFolder = if (choices.otherFolder.isEmpty()) {
        rule?.otherFolder.orEmpty()
    } else {
        choices.otherFolder.removePrefix("$top/")
    }
    val complete = choices.folder.isNotEmpty() && !(isDrive && otherFolder.isEmpty())
    var problem by remember { mutableStateOf("") }
    LaunchedEffect(choices) { problem = if (complete) model.problem(id, choices) else "" }

    if (id == null) {
        Note("Sync with")
        FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            devices.forEach { other ->
                ToolChip(other.name, selected = other.id == choices.device) {
                    onChange(choices.copy(device = other.id, otherFolder = ""))
                }
            }
        }
    }
    Note("Folders")
    FolderRow(choices.folder, "This phone") { onPick(Side.THIS_DEVICE) }
    if (isDrive) {
        val place = if (top == null) "${device.name}, not plugged in" else device.name
        FolderRow(otherFolder, place, if (top == null) null else ({ onPick(Side.OTHER_DEVICE) }))
        if (id == null && top != null) {
            Suggestions(model, device.id) {
                onChange(choices.copy(otherFolder = "$top/${it.folder}", mode = it.mode, source = it.source))
            }
        }
    } else if (otherFolder.isEmpty()) {
        FolderRow("On ${device.name}", "You choose the folder there, when you accept the rule.", null)
    } else {
        FolderRow(otherFolder, "Changed on ${device.name}", null)
    }
    Problem(problem)

    Note("Mode")
    Segments(SyncMode.entries.map { it.label }, choices.mode.ordinal) {
        onChange(choices.copy(mode = SyncMode.entries[it]))
    }
    val swapped = if (choices.source == Side.THIS_DEVICE) Side.OTHER_DEVICE else Side.THIS_DEVICE
    RouteCard(
        Route(
            choices.mode,
            choices.source,
            choices.folder,
            otherFolder,
            device.name,
            device.kind,
            device.platform,
        ),
    ) { onChange(choices.copy(source = swapped)) }
    Note(modeHelp(choices.mode, choices.source, "this phone", device.name))
    Toggle(
        "Sync automatically",
        (if (isDrive) "Once a day, if plugged in" else "Soon after a file changes") +
            if (choices.mode == SyncMode.BACKUP) "" else "; deletions still ask",
        choices.automatic,
    ) { onChange(choices.copy(automatic = it)) }
    // A new mirror can delete files on the other device, so it has to accept.
    if (rule != null && !isDrive && rule.state == RuleState.READY && choices.mode == SyncMode.MIRROR &&
        (rule.mode != SyncMode.MIRROR || rule.source != choices.source)
    ) {
        Note(
            "A mirror can delete files, so it starts once you accept it on ${device.name}. " +
                "Until then, the rule goes on as before.",
        )
    }
    val save = when {
        id != null -> "Save changes"
        isDrive -> "Add rule"
        else -> "Add, then accept on ${device.name}"
    }
    PillButton(save, Modifier.fillMaxWidth(), enabled = complete && problem.isEmpty()) { model.save(id, choices) }
    if (id != null) RemoveRule(model, id)
}

/** Folders of a drive that other devices sync with it. */
@Composable
private fun Suggestions(model: AppViewModel, drive: String, onUse: (DriveRule) -> Unit) {
    var known by remember { mutableStateOf(emptyList<DriveRule>()) }
    LaunchedEffect(drive) { known = model.known(drive) }
    known.forEach { suggestion ->
        ItemRow(onClick = { onUse(suggestion) }) {
            Column(Modifier.weight(1f)) {
                Label(suggestion.folder)
                Note("Synced with ${suggestion.deviceName}")
            }
            Note("Use", color = LocalPalette.current.accentText)
        }
    }
}

@Composable
private fun RemoveRule(model: AppViewModel, id: String) {
    var sure by remember { mutableStateOf(false) }
    if (sure) Note("The two folders stop syncing, on both devices. No files are deleted.")
    PillButton(
        if (sure) "Yes, remove this rule" else "Remove rule",
        Modifier.fillMaxWidth(),
        primary = false,
        color = LocalPalette.current.bad,
    ) { if (sure) model.remove(id) else sure = true }
}

/** Accepts a rule the other device added, with a folder here, or declines it. */
@Composable
fun AnswerSheet(model: AppViewModel, rule: RuleSummary) {
    var folder by remember { mutableStateOf("") }
    var picking by remember { mutableStateOf(false) }
    var problem by remember { mutableStateOf("") }
    LaunchedEffect(folder) {
        if (folder.isEmpty()) return@LaunchedEffect
        val choices = RuleChoices(rule.device, folder, "", rule.mode, rule.source, rule.automatic)
        problem = model.problem(rule.id, choices)
    }
    if (picking) {
        BackHandler { picking = false }
        PillButton("Back to the rule", Modifier.fillMaxWidth(), primary = false) { picking = false }
        FolderPicker(folder.ifEmpty { phoneStorage }, phoneStorage) {
            folder = it
            picking = false
        }
        return
    }
    val name = rule.deviceName
    Note(
        "“${rule.name}” was added on $name. Choose the folder on this phone. $name can use this folder only.",
    )
    FolderRow(folder, "This phone") { picking = true }
    RouteCard(route(rule, model, folder))
    Note(modeHelp(rule.mode, rule.source, "this phone", name))
    Note(
        if (rule.automatic) "Syncs automatically, soon after a file changes." else "Syncs when you press Sync.",
    )
    Problem(problem)
    PillButton("Accept", Modifier.fillMaxWidth(), enabled = folder.isNotEmpty() && problem.isEmpty()) {
        model.accept(rule, folder)
    }
    PillButton("Decline", Modifier.fillMaxWidth(), primary = false, color = LocalPalette.current.bad) {
        model.remove(rule.id)
    }
}

/** Says yes or no to a mirror the other device asks for. */
@Composable
fun ChangeSheet(model: AppViewModel, rule: RuleSummary) {
    val change = rule.change ?: return
    Note(
        "“${rule.name}” was changed to a mirror on ${rule.deviceName}. Until you accept, it goes on as before.",
    )
    RouteCard(route(rule, model).copy(mode = change.mode, source = change.source))
    Note(modeHelp(change.mode, change.source, "this phone", rule.deviceName))
    PillButton("Accept", Modifier.fillMaxWidth()) { model.answer(rule, true) }
    PillButton("Decline", Modifier.fillMaxWidth(), primary = false, color = LocalPalette.current.bad) {
        model.answer(rule, false)
    }
}
