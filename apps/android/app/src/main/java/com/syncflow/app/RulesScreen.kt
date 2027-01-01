package com.syncflow.app

import androidx.compose.animation.animateContentSize
import androidx.compose.animation.core.*
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.scale
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.layout.onGloballyPositioned
import androidx.compose.ui.layout.positionInRoot
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import androidx.compose.ui.unit.toSize
import com.syncflow.engine.DeviceKind
import com.syncflow.engine.RuleState
import com.syncflow.engine.RuleSummary
import com.syncflow.engine.Side
import com.syncflow.engine.SyncMode
import kotlin.math.min

/** The rules, each on a card; [cards] is told where they are. */
@Composable
fun RulesScreen(model: AppViewModel, withAccess: Access, cards: MutableMap<String, Rect>) = ScreenColumn {
    NeedsAccess(withAccess, model)
    val overview = model.overview ?: return@ScreenColumn
    if (overview.rules.isEmpty()) {
        FirstRule(model, withAccess, overview.devices.isEmpty())
        return@ScreenColumn
    }
    Tools(model, withAccess)
    // What waits for an answer comes first.
    val rules = overview.rules.filter { model.deviceFilter == null || it.device == model.deviceFilter }
        .sortedBy { !it.needsAnswer }
    CompactGrid {
        rules.forEachIndexed { index, rule ->
            key(rule.id) {
                Box(
                    Modifier.onGloballyPositioned {
                        cards[rule.id] = Rect(it.positionInRoot(), it.size.toSize())
                    },
                ) { RuleCard(model, rule, index, withAccess) }
            }
        }
    }
}

@Composable
private fun FirstRule(model: AppViewModel, withAccess: Access, noDevice: Boolean) = GlassCard {
    if (noDevice) {
        Heading("Add your first device")
        Note("Pair your Mac or another phone, or add an SSD. Then choose which folders are kept in sync.")
        PillButton("Add a device", Modifier.fillMaxWidth()) { withAccess { model.open(Sheet.Add) } }
    } else {
        Heading("Add your first rule")
        Note("Choose two folders to keep in sync.")
        PillButton("New rule", Modifier.fillMaxWidth()) { withAccess { model.newRule() } }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Tools(model: AppViewModel, withAccess: Access) {
    val overview = model.overview ?: return
    val devices = overview.devices.filter { device -> overview.rules.any { it.device == device.id } }
    FlowRow(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(6.dp),
        verticalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        ToolChip("All", selected = model.deviceFilter == null) { model.deviceFilter = null }
        devices.forEach { device ->
            ToolChip(device.name, selected = model.deviceFilter == device.id) { model.deviceFilter = device.id }
        }
        if (model.ready.size > 1 && model.running == null) {
            ToolChip("Sync all", icon = Glyphs.sync) { withAccess { model.syncAll() } }
        }
    }
}

/** What a rule is doing or waiting for, in words. */
fun ruleStatus(rule: RuleSummary, model: AppViewModel, palette: Palette): Pair<String, Color> {
    val running = model.running?.takeIf { it.ruleId == rule.id }
    val change = rule.change
    val approval = model.approvals[rule.id]
    return when {
        running != null ->
            (if (running.progress == null) "Comparing folders" else "Copying files") to palette.accentText

        rule.state == RuleState.ASKED -> "Wants your answer" to palette.warn

        rule.state == RuleState.WAITING -> "Waiting for you to accept on ${rule.deviceName}" to palette.warn

        rule.state == RuleState.DECLINED -> "Declined on ${rule.deviceName}" to palette.bad

        rule.problem.isNotEmpty() -> rule.problem.replaceFirstChar { it.uppercase() } to palette.bad

        change?.askHere == true -> "Wants to become a mirror" to palette.warn

        change != null -> "Becomes a mirror once you accept on ${rule.deviceName}" to palette.warn

        rule.id in model.paused -> "Paused" to palette.warn

        approval != null -> {
            val pending = approval.report?.pendingDeletions?.size ?: 0
            "${count(pending, "deletion")} to approve" to palette.warn
        }

        rule.syncedAt.isEmpty() -> "Never synced" to palette.warn

        model.waiting(rule) > 0 -> "${count(model.waiting(rule), "change")} to sync" to palette.warn

        else -> "Synced" to palette.ok
    }
}

/** Sync, Pause, Review, or why none is possible. */
@Composable
fun RuleAction(model: AppViewModel, rule: RuleSummary, withAccess: Access, modifier: Modifier = Modifier) {
    val free = model.running == null
    when {
        model.running?.ruleId == rule.id ->
            PillButton("Pause", modifier, primary = false, icon = Glyphs.sync, spinning = true) { model.pause(rule) }

        rule.state == RuleState.DECLINED ->
            PillButton("Remove", modifier, primary = false) { model.remove(rule.id) }

        rule.needsAnswer || rule.id in model.approvals ->
            PillButton("Review", modifier, enabled = free) { withAccess { model.act(rule) } }

        rule.state == RuleState.WAITING -> Unit

        rule.device !in model.connected ->
            Chip(if (rule.kind == DeviceKind.DRIVE) "Plug in to sync" else "Not reachable")

        else -> {
            val name = if (rule.id in model.paused) "Resume" else "Sync"
            PillButton(name, modifier, enabled = free && rule.problem.isEmpty(), icon = Glyphs.sync) {
                withAccess { model.act(rule) }
            }
        }
    }
}

@Composable
private fun RuleCard(model: AppViewModel, rule: RuleSummary, index: Int, withAccess: Access) {
    val palette = LocalPalette.current
    val running = model.running?.takeIf { it.ruleId == rule.id }
    val outline = if (rule.needsAnswer) {
        Modifier.border(1.dp, palette.warn, CardShape)
    } else {
        Modifier
    }
    val (status, statusColor) = ruleStatus(rule, model, palette)
    // A short status sits in the title row; a long one gets the line below.
    val short = status.length <= 20
    GlassCard(outline.animateContentSize(), index) {
        Row(
            Modifier.heightIn(min = 28.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Heading(rule.name, Modifier.weight(1f, fill = false))
            if (rule.automatic) Chip("Automatic")
            Spacer(Modifier.weight(1f))
            if (short) Chip(status, statusColor)
            if (running == null && (rule.state == RuleState.READY || rule.state == RuleState.WAITING)) {
                // Easy to hit, without making the card taller.
                Box(Modifier.size(28.dp).wrapContentSize(unbounded = true)) {
                    RoundButton(Glyphs.more, "Edit ${rule.name}", filled = false) { withAccess { model.edit(rule) } }
                }
            }
        }
        RouteView(route(rule, model), compact = true, moving = running != null)
        running?.progress?.let { Bar(it) }
        RowLine()
        Row(
            Modifier.heightIn(min = 36.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            Column(Modifier.weight(1f)) {
                if (!short) Note(status, color = statusColor)
                Label(
                    when (rule.state) {
                        RuleState.ASKED -> "Added on ${rule.deviceName}"
                        RuleState.READY -> "Last sync: ${ago(rule.syncedAt)}"
                        else -> "Nothing is copied yet."
                    },
                    size = 12.sp,
                    color = palette.mute,
                    lines = 1,
                )
            }
            if (rule.state == RuleState.READY && rule.problem.isEmpty()) {
                RoundButton(Glyphs.folder, "Browse ${rule.name}") { withAccess { model.browse(rule) } }
            }
            RuleAction(model, rule, withAccess)
        }
        if (rule.conflicts.isNotEmpty()) {
            ItemRow(onClick = { withAccess { model.open(Sheet.Conflicts(rule.id)) } }) {
                val number = rule.conflicts.size
                Label(
                    if (number == 1) "1 file has two versions" else "${count(number, "file")} have two versions",
                    Modifier.weight(1f),
                )
                Note("Choose", color = palette.accentText)
            }
        }
    }
}

/** The two ends of a rule, and how files go between them. */
data class Route(
    val mode: SyncMode,
    val source: Side,
    val here: String,
    val there: String,
    val name: String,
    val kind: DeviceKind,
    val platform: String,
)

fun route(rule: RuleSummary, model: AppViewModel, folder: String = rule.folder) = Route(
    rule.mode,
    rule.source,
    folder,
    rule.otherFolder,
    rule.deviceName,
    rule.kind,
    model.overview?.devices?.firstOrNull { it.id == rule.device }?.platform.orEmpty(),
)

/**
 * The source above the target; both ways, this phone comes first. If [compact], it is smaller, with
 * each folder on one line.
 */
@Composable
fun RouteView(route: Route, moving: Boolean = false, compact: Boolean = false, onSwap: (() -> Unit)? = null) {
    val palette = LocalPalette.current
    val fromHere = route.mode == SyncMode.TWO_WAY || route.source == Side.THIS_DEVICE
    Row(verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(3.dp)) {
            Place(route, here = fromHere, compact)
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                Box(Modifier.size(20.dp, 18.dp), Alignment.Center) { Wire(route.mode, moving, 0.42f) }
                val text = buildAnnotatedString {
                    withStyle(SpanStyle(palette.accentText, fontWeight = FontWeight.SemiBold)) {
                        append(route.mode.label)
                    }
                    append(" · ${route.mode.summary}")
                }
                Text(
                    text,
                    color = palette.mute,
                    fontSize = 12.sp,
                    lineHeight = 16.sp,
                    maxLines = if (compact) 1 else Int.MAX_VALUE,
                    overflow = TextOverflow.Ellipsis,
                )
            }
            Place(route, here = !fromHere, compact)
        }
        if (onSwap != null && route.mode != SyncMode.TWO_WAY) {
            RoundButton(Glyphs.sort, "Swap direction", onClick = onSwap)
        }
    }
}

@Composable
private fun Place(route: Route, here: Boolean, compact: Boolean) {
    val icon: ImageVector = when {
        here || route.platform == "android" -> Glyphs.phone
        route.kind == DeviceKind.DRIVE -> Glyphs.drive
        else -> Glyphs.computer
    }
    val path = if (here) route.here else route.there
    val none = if (here || route.kind == DeviceKind.DRIVE) "No folder chosen yet" else "Chosen when it accepts"
    val palette = LocalPalette.current
    Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        Box(Modifier.size(20.dp, 18.dp), Alignment.Center) { Symbol(icon, size = 15.dp, color = palette.mute) }
        Label(
            if (here) "This phone" else route.name,
            Modifier.width(78.dp),
            size = 13.sp,
            weight = FontWeight.SemiBold,
            lines = 1,
        )
        // Paths line up in a fixed-width font.
        Text(
            if (path.isEmpty()) none else shownPath(path).let { if (compact) middle(it) else it },
            Modifier.weight(1f),
            color = palette.mute,
            fontSize = 12.sp,
            lineHeight = 17.sp,
            fontFamily = FontFamily.Monospace,
            maxLines = if (compact) 1 else 3,
            overflow = TextOverflow.Ellipsis,
        )
    }
}

/** A long path with its middle left out, so that the folder's own name stays in view. */
private fun middle(path: String, room: Int = 30) =
    if (path.length <= room) path else path.take(8) + "…" + path.takeLast(room - 9)

/** The arrow between the two ends. Dots run along it while files are copied. */
@Composable
private fun Wire(mode: SyncMode, moving: Boolean, scale: Float) {
    val color = LocalPalette.current.accentText
    val run = if (moving) {
        rememberInfiniteTransition(label = "wire").animateFloat(
            0f,
            1f,
            infiniteRepeatable(tween(1100, easing = LinearEasing)),
            label = "dots",
        )
    } else {
        null
    }
    Canvas(Modifier.requiredSize(46.dp).scale(scale)) {
        val middle = size.width / 2
        val (top, bottom) = 5.dp.toPx() to 41.dp.toPx()
        val tip = 5.dp.toPx()

        fun line(from: Offset, to: Offset) = drawLine(color, from, to, 2.dp.toPx(), StrokeCap.Round)

        fun head(end: Float, back: Float) {
            line(Offset(middle - tip, end + back), Offset(middle, end))
            line(Offset(middle + tip, end + back), Offset(middle, end))
        }
        line(Offset(middle, top), Offset(middle, bottom))
        head(bottom, -tip)
        if (mode == SyncMode.TWO_WAY) head(top, tip)
        if (mode == SyncMode.BACKUP) {
            val under = bottom + 4.dp.toPx()
            line(Offset(middle - 6.dp.toPx(), under), Offset(middle + 6.dp.toPx(), under))
        }
        run?.value?.let { time ->
            listOf(time, (time + 0.5f) % 1f).forEachIndexed { index, at ->
                val along = if (mode == SyncMode.TWO_WAY && index == 1) 1f - at else at
                val place = Offset(middle, top + (bottom - top) * along)
                drawCircle(color, 3.5.dp.toPx(), place, alpha = (min(at, 1f - at) * 6).coerceAtMost(1f))
            }
        }
    }
}
