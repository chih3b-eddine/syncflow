package com.syncflow.app

import android.os.Environment
import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Icon
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Rect
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Runs an action once file access is granted. */
typealias Access = (() -> Unit) -> Unit

private val TABS = listOf(
    Triple(Screen.RULES, "Rules", Glyphs.rules),
    Triple(Screen.DEVICES, "Devices", Glyphs.devices),
    Triple(Screen.STATS, "Stats", Glyphs.stats),
    Triple(Screen.SETTINGS, "Settings", Glyphs.settings),
)

/** The header, the current screen, the floating dock and the sheets. */
@Composable
fun AppShell(model: AppViewModel, withAccess: Access) {
    val palette = LocalPalette.current
    BackHandler(enabled = model.screen != Screen.RULES) { model.show(Screen.RULES) }
    // Where each rule's card is, for opening one out of it.
    val cards = remember { mutableMapOf<String, Rect>() }
    CompositionLocalProvider(LocalBuzz provides model.vibrate) {
        Box(Modifier.fillMaxSize().background(palette.background)) {
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                Header(model, withAccess)
                AnimatedContent(
                    targetState = model.screen,
                    modifier = Modifier.weight(1f),
                    transitionSpec = {
                        (fadeIn(tween(220)) + slideInVertically(Motion.spring()) { it / 20 }) togetherWith
                            fadeOut(tween(120))
                    },
                    label = "screen",
                ) { screen ->
                    when (screen) {
                        Screen.RULES -> RulesScreen(model, withAccess, cards)
                        Screen.DEVICES -> DevicesScreen(model, withAccess)
                        Screen.STATS -> StatsScreen(model)
                        Screen.SETTINGS -> SettingsScreen(model, withAccess)
                    }
                }
            }
            // A bar from one edge of the screen to the other, over the lists.
            Column(
                Modifier.align(Alignment.BottomCenter).fillMaxWidth().background(palette.background)
                    .navigationBarsPadding(),
                horizontalAlignment = Alignment.CenterHorizontally,
            ) {
                RowLine()
                Dock(model)
                Label(
                    "SyncFlow · v${model.version}",
                    Modifier.padding(bottom = 3.dp),
                    size = 10.sp,
                    color = palette.mute,
                )
            }
            model.browsed?.let { rule ->
                key(rule.id) { BrowseScreen(model, rule, cards[rule.id], withAccess) }
            }
            Sheets(model)
        }
    }
}

@Composable
private fun Header(model: AppViewModel, withAccess: Access) {
    val devices = model.overview?.devices.orEmpty()
    val subtitle = when (model.screen) {
        Screen.DEVICES -> "${count(devices.size + 1, "device")} · ${model.connected.size} connected"
        Screen.RULES -> "${count(model.overview?.rules.orEmpty().size, "rule")} on this phone"
        Screen.STATS -> "What the rules’ folders hold on each device"
        Screen.SETTINGS -> "This phone"
    }
    Row(
        Modifier.fillMaxWidth().padding(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Label(model.screen.title, size = 22.sp, weight = FontWeight.Bold)
            Note(subtitle)
        }
        if (model.screen != Screen.SETTINGS) {
            Box(
                Modifier
                    .size(36.dp)
                    .bounce(!model.refreshing, 8.dp) { withAccess { model.refreshNow() } }
                    .glass(CardShape),
                Alignment.Center,
            ) {
                if (model.refreshing) {
                    InfinitySpinner(22.dp)
                } else {
                    Icon(Glyphs.refresh, "Refresh", Modifier.size(18.dp), tint = LocalPalette.current.text)
                }
            }
        }
        if (model.screen == Screen.DEVICES || model.screen == Screen.RULES) {
            val rules = model.screen == Screen.RULES
            Box(
                Modifier
                    .size(36.dp)
                    .bounce(corner = 8.dp) { withAccess { if (rules) model.newRule() else model.open(Sheet.Add) } }
                    .clip(CardShape)
                    .background(ButtonBrush),
                Alignment.Center,
            ) {
                Icon(Glyphs.plus, if (rules) "New rule" else "Add a device", Modifier.size(20.dp), tint = Color.White)
            }
        }
    }
}

/** The tabs, with a highlight that slides to the selected one. */
@Composable
private fun Dock(model: AppViewModel) {
    val palette = LocalPalette.current
    BoxWithConstraints(
        Modifier
            .padding(horizontal = 8.dp)
            .widthIn(max = 500.dp)
            .fillMaxWidth()
            .height(52.dp),
    ) {
        val slot = maxWidth / TABS.size
        // Rules that wait for an answer.
        val asking = model.overview?.rules.orEmpty().count { it.needsAnswer || it.id in model.approvals }
        val selected = TABS.indexOfFirst { it.first == model.screen }
        var dragged by remember { mutableStateOf<Float?>(null) }
        val pill = liquidPill(dragged ?: selected.toFloat(), dragged != null)
        Box(
            Modifier
                .offset(x = slot * pill.left + 2.dp, y = 5.dp)
                .size(slot * pill.width - 4.dp, 42.dp)
                .graphicsLayer {
                    scaleX = pill.lift
                    scaleY = pill.lift * pill.squash
                }
                .clip(RoundedCornerShape(6.dp))
                .background(BrightBrush, alpha = if (dragged != null) 0.55f else 0.34f),
        )
        Row(
            Modifier.fillMaxSize().dragToChoose(TABS.size, { dragged = it }) { model.show(TABS[it].first) },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TABS.forEach { (screen, name, icon) ->
                val ink = if (model.screen == screen) palette.text else palette.mute
                Column(
                    Modifier.weight(1f).height(42.dp).bounce(corner = 6.dp) { model.show(screen) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Box {
                        Symbol(icon, size = 18.dp, color = ink)
                        if (screen == Screen.RULES && asking > 0) {
                            Box(
                                Modifier
                                    .align(Alignment.TopEnd)
                                    .offset(x = 9.dp, y = (-4).dp)
                                    .size(14.dp)
                                    .background(Color(0xFFC41D5F), RoundedCornerShape(3.dp)),
                                Alignment.Center,
                            ) { Label("$asking", size = 9.sp, weight = FontWeight.Bold, color = Color.White) }
                        }
                    }
                    Label(name, size = 10.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
                }
            }
        }
    }
}

/** Shown where a screen needs files the app may not read yet. */
@Composable
fun NeedsAccess(withAccess: Access, model: AppViewModel) {
    if (Environment.isExternalStorageManager()) return
    GlassCard {
        Heading("Allow file access")
        Note("SyncFlow needs access to your files to sync the folders you choose.")
        PillButton("Allow", Modifier.fillMaxWidth()) { withAccess { model.onVisible() } }
    }
}
