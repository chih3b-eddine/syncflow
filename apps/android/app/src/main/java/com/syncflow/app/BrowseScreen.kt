package com.syncflow.app

import androidx.activity.compose.BackHandler
import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.tween
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.geometry.RoundRect
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.geometry.lerp
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Outline
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.Density
import androidx.compose.ui.unit.LayoutDirection
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.syncflow.engine.DuplicateCopy
import com.syncflow.engine.DuplicateGroup
import com.syncflow.engine.Entry
import com.syncflow.engine.FileKind
import com.syncflow.engine.KeepRule
import com.syncflow.engine.RuleSummary
import com.syncflow.engine.Side
import com.syncflow.engine.SyncMode
import com.syncflow.engine.TrashedFile
import kotlinx.coroutines.launch

/** Between a card, at 0, and the whole screen, at 1. */
private class Growing(val card: Rect?, val open: Float) : Shape {
    override fun createOutline(size: Size, layoutDirection: LayoutDirection, density: Density): Outline {
        val screen = Rect(0f, 0f, size.width, size.height)
        val start = card ?: screen.deflate(size.width / 4)
        val corner = with(density) { 28.dp.toPx() } * (1f - open)
        return Outline.Rounded(RoundRect(lerp(start, screen, open), CornerRadius(corner)))
    }
}

private val GROW = CubicBezierEasing(0.2f, 0.85f, 0.25f, 1f)

/** A rule's [card] grown to the whole screen: its files, duplicates and deleted files. */
@Composable
fun BrowseScreen(model: AppViewModel, rule: RuleSummary, card: Rect?, withAccess: Access) {
    val palette = LocalPalette.current
    val scope = rememberCoroutineScope()
    val open = remember { Animatable(0f) }
    LaunchedEffect(Unit) { open.animateTo(1f, tween(400, easing = GROW)) }

    fun close() {
        scope.launch {
            open.animateTo(0f, tween(260, easing = GROW))
            if (model.browsing == rule.id) model.browsing = null
        }
    }
    BackHandler { close() }
    Column(
        Modifier
            .fillMaxSize()
            .graphicsLayer {
                clip = true
                shape = Growing(card, open.value)
            }
            .background(palette.background)
            .background(palette.glass)
            // Taps must not reach the cards below.
            .clickable(remember { MutableInteractionSource() }, indication = null) {}
            .graphicsLayer { alpha = open.value }
            .statusBarsPadding(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        BrowseHeader(model, rule, withAccess, ::close)
        when (model.browseTab) {
            BrowseTab.FILES -> FilesTab(model, rule, withAccess)

            BrowseTab.DUPLICATES -> DuplicatesTab(model, rule, withAccess)

            BrowseTab.DELETED -> Column(Modifier.weight(1f).padding(horizontal = 16.dp)) {
                DeletedList(model, rule.folder)
            }
        }
    }
}

@Composable
private fun BrowseHeader(model: AppViewModel, rule: RuleSummary, withAccess: Access, onClose: () -> Unit) {
    val palette = LocalPalette.current
    val running = model.running?.takeIf { it.ruleId == rule.id }
    Column(
        Modifier.padding(start = 16.dp, end = 16.dp, top = 14.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            Column(Modifier.weight(1f)) {
                Label(rule.name, size = 24.sp, weight = FontWeight.Bold, lines = 1)
                val (status, color) = ruleStatus(rule, model, palette)
                val way = when {
                    rule.mode == SyncMode.TWO_WAY -> "Both ways with"
                    rule.source == Side.THIS_DEVICE -> "${rule.mode.label} to"
                    else -> "${rule.mode.label} of"
                }
                val text = buildAnnotatedString {
                    append("$way ${rule.deviceName} · ")
                    withStyle(SpanStyle(color)) { append(status) }
                }
                Text(text, color = palette.mute, fontSize = 13.sp, lineHeight = 17.sp)
            }
            if (running == null) {
                RoundButton(Glyphs.more, "Edit ${rule.name}", filled = false) { withAccess { model.edit(rule) } }
            }
            RoundButton(Glyphs.shrink, "Close", onClick = onClose)
        }
        RuleAction(model, rule, withAccess, Modifier.fillMaxWidth())
        running?.progress?.let { Bar(it) }
        val groups = remember(rule.files) { rule.files.duplicates(KeepRule.Newest).groups.size }
        val shown = if (model.cleanedElsewhere(rule) == null) groups else 0
        Segments(
            listOf("Files", if (shown > 0) "Duplicates ($shown)" else "Duplicates", "Deleted"),
            model.browseTab.ordinal,
        ) { model.browseTab = BrowseTab.entries[it] }
    }
}

// Files

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun ColumnScope.FilesTab(model: AppViewModel, rule: RuleSummary, withAccess: Access) {
    val view = model.fileView

    fun goTo(directory: String) {
        model.fileView = view.copy(directory = directory, query = "", extension = "", device = null)
    }
    BackHandler(enabled = view.directory.isNotEmpty()) { goTo(view.directory.substringBeforeLast('/', "")) }

    val listing = remember(rule.files, view) { rule.files.list(view) }
    val filters = listOf(view.extension.isNotEmpty(), view.device != null).count { it }
    // One rule for each device that has this folder too.
    val sharing = model.rulesAt(rule.folder).distinctBy { it.device }
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
        Field(view.query, "Search by name") { model.fileView = view.copy(query = it) }
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            ToolChip(
                if (filters == 0) "Filter" else "Filtered ($filters)",
                selected = filters > 0,
                icon = Glyphs.filter,
            ) { model.open(Sheet.Filter) }
            ToolChip("Sort: ${view.sort.label}", icon = Glyphs.sort) { model.open(Sheet.Sort) }
        }
        PathBar(shownPath(rule.folder), view.directory, ::goTo)
    }
    LazyColumn(
        Modifier.weight(1f).fillMaxWidth(),
        contentPadding = WindowInsets.navigationBars.add(WindowInsets(16.dp, 0.dp, 16.dp, 20.dp)).asPaddingValues(),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        if (listing.entries.isEmpty()) {
            item { Note(if (listing.filtered) "Nothing matches." else "This folder is empty.") }
        }
        items(listing.entries, key = { it.path }) { entry ->
            EntryRow(entry, sharing) {
                if (entry.isFolder) {
                    goTo(entry.path)
                } else {
                    withAccess { model.open(Sheet.Preview(entry.path, rule.folder)) }
                }
            }
        }
    }
}

/** Where you are; every step can be tapped. No background, to set it apart. */
@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun PathBar(root: String, directory: String, goTo: (String) -> Unit) {
    val palette = LocalPalette.current
    val parts = directory.split('/').filter(String::isNotEmpty)
    FlowRow(Modifier.fillMaxWidth()) {
        (listOf(root) + parts).forEachIndexed { index, name ->
            val current = index == parts.size
            if (index > 0) Note("›", Modifier.align(Alignment.CenterVertically))
            Box(
                Modifier
                    .heightIn(min = 36.dp)
                    .bounce(corner = 10.dp, linger = true) { goTo(parts.take(index).joinToString("/")) }
                    .padding(horizontal = 6.dp),
                Alignment.Center,
            ) {
                Label(
                    name,
                    size = 13.sp,
                    weight = FontWeight.SemiBold,
                    color = if (current) palette.text else palette.accentText,
                    lines = 1,
                )
            }
        }
    }
}

private fun icon(entry: Entry) = when (entry.kind) {
    FileKind.PHOTOS -> Glyphs.image
    FileKind.MUSIC -> Glyphs.music
    else -> Glyphs.file
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun EntryRow(entry: Entry, sharing: List<RuleSummary>, onOpen: () -> Unit) {
    val palette = LocalPalette.current
    ItemRow(onOpen, folder = entry.isFolder, linger = entry.isFolder) {
        if (entry.isFolder) {
            Box(Modifier.size(46.dp).clip(RoundedCornerShape(16.dp)).background(ButtonBrush), Alignment.Center) {
                Symbol(Glyphs.folder, color = Color.White)
            }
        } else {
            IconTile(icon(entry))
        }
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Label(entry.name)
            val size = formatBytes(entry.size.toLong())
            val date = day(entry.mtime)
            Note(if (entry.isFolder) "${count(entry.files.toInt(), "file")} · $size · $date" else "$size · $date")
            FlowRow(
                Modifier.padding(top = 2.dp),
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalArrangement = Arrangement.spacedBy(6.dp),
            ) {
                sharing.forEach { rule ->
                    val have = entry.synced[rule.device] ?: 0uL
                    when {
                        have == entry.files -> Chip("✓ ${rule.deviceName}", palette.ok)
                        have > 0uL -> Chip("$have of ${entry.files} on ${rule.deviceName}", palette.warn)
                        else -> Chip("Not on ${rule.deviceName}", palette.warn)
                    }
                }
            }
        }
        if (entry.isFolder) Label("›", color = palette.accentText, size = 18.sp)
    }
}

/** A plain message where a list would be. */
@Composable
private fun Nothing(title: String, text: String, modifier: Modifier = Modifier) {
    Column(modifier.padding(top = 14.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Heading(title)
        Note(text)
    }
}

// Duplicates

/** A phone screen cannot usefully show thousands of groups at once. */
private const val SHOWN_GROUPS = 50

/** Only the groups scroll; the choices above and the button below stay in place. */
@Composable
private fun ColumnScope.DuplicatesTab(model: AppViewModel, rule: RuleSummary, withAccess: Access) {
    var keep by remember { mutableStateOf<KeepRule>(KeepRule.Newest) }
    // What the user changed after that choice.
    var choices by remember(rule.files, keep) { mutableStateOf(mapOf<String, Boolean>()) }
    val groups = remember(rule.files, keep) { rule.files.duplicates(keep).groups }
    val source = model.cleanedElsewhere(rule)
    if (source != null) {
        Nothing(
            "Clean duplicates on ${source.deviceName}",
            "This folder is a ${source.mode.label.lowercase()} of ${source.deviceName}. " +
                "Copies removed only here would come back at the next sync.",
            Modifier.padding(horizontal = 16.dp),
        )
        return
    }
    if (groups.isEmpty()) {
        Nothing("No duplicates", "No two files in this folder are identical.", Modifier.padding(horizontal = 16.dp))
        return
    }

    fun removing(copy: DuplicateCopy) = choices[copy.path] ?: copy.remove

    DuplicatesTop(groups, groups.sumOf { it.size.toLong() * it.copies.count(::removing) }, keep) {
        keep = it
        choices = emptyMap()
    }
    Column(
        Modifier.weight(1f).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp).padding(bottom = 14.dp),
    ) {
        CompactGrid {
            groups.take(SHOWN_GROUPS).forEachIndexed { index, group ->
                val change = { copy: DuplicateCopy, remove: Boolean -> choices = choices + (copy.path to remove) }
                GroupCard(group, index, ::removing, change, rule.folder) { withAccess { model.open(it) } }
            }
        }
    }
    val selected = groups.flatMap { group -> group.copies.filter(::removing) }.map { it.path }
    DuplicatesBottom(model, rule, selected.size) { alsoOn ->
        withAccess { model.removeDuplicates(selected, rule.folder, alsoOn) }
    }
}

@Composable
private fun DuplicatesTop(groups: List<DuplicateGroup>, freed: Long, keep: KeepRule, onKeep: (KeepRule) -> Unit) {
    Column(Modifier.padding(horizontal = 16.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Column {
            Note("You can free up")
            Label(formatBytes(freed), size = 28.sp, weight = FontWeight.Bold)
        }
        Note("In all groups, keep")
        Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            listOf(
                KeepRule.Newest to "Newest",
                KeepRule.Oldest to "Oldest",
                KeepRule.Everything to "Everything",
            ).forEach { (choice, name) -> ToolChip(name, selected = keep == choice) { onKeep(choice) } }
        }
        if (groups.size > SHOWN_GROUPS) {
            Note("The $SHOWN_GROUPS largest of ${groups.size} groups are listed; your choice applies to all of them.")
        }
    }
}

@Composable
private fun DuplicatesBottom(
    model: AppViewModel,
    rule: RuleSummary,
    selected: Int,
    onRemove: (List<RuleSummary>) -> Unit,
) {
    var everywhere by remember { mutableStateOf(false) }
    val sharing = model.rulesAt(rule.folder)
    // A backup keeps what its source deletes.
    val others = sharing.filter { it.mode != SyncMode.BACKUP }
    val alsoUsed = sharing.filter { it.id != rule.id }.map { it.name }
    Box(Modifier.fillMaxWidth().height(1.dp).background(LocalPalette.current.line))
    Column(
        Modifier.padding(horizontal = 16.dp).padding(bottom = 14.dp).navigationBarsPadding(),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        if (others.isNotEmpty()) {
            Toggle(
                "Also remove on ${names(others.map { it.deviceName }.distinct())}",
                "At the next sync, without asking again" +
                    if (alsoUsed.isEmpty()) "" else ". Also used by ${names(alsoUsed)}",
                everywhere,
            ) { everywhere = it }
        }
        PillButton(
            "Move $selected ${if (selected == 1) "copy" else "copies"} to trash",
            Modifier.fillMaxWidth(),
            enabled = selected > 0 && model.running == null,
        ) { onRemove(if (everywhere) others else emptyList()) }
    }
}

@Composable
private fun GroupCard(
    group: DuplicateGroup,
    index: Int,
    removing: (DuplicateCopy) -> Boolean,
    onChange: (DuplicateCopy, Boolean) -> Unit,
    folder: String,
    onOpen: (Sheet) -> Unit,
) {
    val palette = LocalPalette.current
    GlassCard(index = index) {
        Column {
            Heading(group.copies.first().path.substringAfterLast('/'))
            Note("${formatBytes(group.size.toLong())} each")
        }
        group.copies.forEach { copy ->
            val remove = removing(copy)
            // One copy always stays.
            val mayChange = remove || group.copies.count { !removing(it) } > 1
            val toggle = { onChange(copy, !remove) }
            ItemRow(onClick = { onOpen(Sheet.Preview(copy.path, folder, remove, toggle.takeIf { mayChange })) }) {
                Column(Modifier.weight(1f)) {
                    Label(copy.path)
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

// Deleted files

/**
 * Deleted files and earlier versions of one folder. When no rule uses that any more it is
 * [retired], and listed in a sheet, which scrolls by itself.
 */
@OptIn(ExperimentalLayoutApi::class)
@Composable
fun ColumnScope.DeletedList(model: AppViewModel, folder: String, retired: Boolean = false) {
    var deleted by remember { mutableStateOf<List<TrashedFile>?>(null) }
    var replaced by remember { mutableStateOf<List<TrashedFile>?>(null) }
    var showsReplaced by remember { mutableStateOf(false) }
    // After a sync there may be more.
    LaunchedEffect(folder, model.copiesChanged, model.copies) {
        deleted = model.oldFiles(folder, false)
        replaced = model.oldFiles(folder, true)
    }
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        ToolChip("Deleted (${deleted?.size ?: 0})", selected = !showsReplaced) { showsReplaced = false }
        ToolChip("Earlier versions (${replaced?.size ?: 0})", selected = showsReplaced) { showsReplaced = true }
    }
    Note("Kept on this phone for up to 30 days", Modifier.padding(vertical = 8.dp))
    val files = (if (showsReplaced) replaced else deleted) ?: return
    val done = if (showsReplaced) "replaced" else "deleted"
    if (files.isEmpty()) {
        Nothing(
            if (showsReplaced) "No earlier versions" else "No deleted files",
            "Files a sync ${if (showsReplaced) "replaces" else "deletes"} here can be restored from this page.",
        )
        return
    }
    val row: @Composable (TrashedFile) -> Unit = { file ->
        ItemRow(onClick = { model.open(Sheet.DeletedPreview(file, folder, showsReplaced, retired)) }) {
            Column(Modifier.weight(1f)) {
                Label(file.path)
                Note("${formatBytes(file.size.toLong())} · $done ${day(file.since)}")
            }
            ToolChip("Restore") { model.restore(file, folder, showsReplaced) }
        }
    }
    if (retired) {
        files.take(100).forEach { row(it) }
    } else {
        LazyColumn(
            Modifier.weight(1f),
            contentPadding = WindowInsets.navigationBars.add(WindowInsets(bottom = 20.dp)).asPaddingValues(),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) { items(files, key = { it.id }) { row(it) } }
    }
}
