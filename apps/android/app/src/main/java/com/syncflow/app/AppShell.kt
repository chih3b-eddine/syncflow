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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

/** Runs an action once file access is granted. */
typealias Access = (() -> Unit) -> Unit

private val TABS = listOf(
    Triple(Screen.DEVICES, "Devices", Glyphs.devices),
    Triple(Screen.FILES, "Files", Glyphs.folder),
    Triple(Screen.CLEAN, "Duplicates", Glyphs.copies),
    Triple(Screen.STATS, "Stats", Glyphs.stats),
    Triple(Screen.SETTINGS, "Settings", Glyphs.settings),
)

/** The header, the current screen, the floating dock and the sheets. */
@Composable
fun AppShell(model: AppViewModel, withAccess: Access) {
    val palette = LocalPalette.current
    BackHandler(enabled = model.screen != Screen.DEVICES) { model.show(Screen.DEVICES) }
    // Messages do not linger.
    LaunchedEffect(model.message) {
        if (model.message.isNotEmpty()) {
            delay(6_000)
            model.message = ""
        }
    }
    CompositionLocalProvider(LocalBuzz provides model.vibrate) {
        Box(Modifier.fillMaxSize().background(palette.background)) {
            MovingBackground()
            Column(Modifier.fillMaxSize().statusBarsPadding()) {
                Header(model, withAccess)
                if (model.message.isNotEmpty()) {
                    Box(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                        ItemRow(onClick = { model.message = "" }) { Note(model.message, color = palette.text) }
                    }
                }
                val motion = LocalMotion.current
                AnimatedContent(
                    targetState = model.screen,
                    modifier = Modifier.weight(1f),
                    transitionSpec = {
                        (fadeIn(tween(motion.ms(220))) + slideInVertically(motion.spec(300)) { it / 20 }) togetherWith
                            fadeOut(tween(motion.ms(120)))
                    },
                    label = "screen",
                ) { screen ->
                    when (screen) {
                        Screen.DEVICES -> DevicesScreen(model, withAccess)
                        Screen.FILES -> FilesScreen(model, withAccess)
                        Screen.CLEAN -> CleanScreen(model, withAccess)
                        Screen.STATS -> StatsScreen(model)
                        Screen.SETTINGS -> SettingsScreen(model, withAccess)
                    }
                }
            }
            Column(
                Modifier.align(Alignment.BottomCenter).navigationBarsPadding().padding(bottom = 4.dp),
                horizontalAlignment = Alignment.CenterHorizontally,
                verticalArrangement = Arrangement.spacedBy(3.dp),
            ) {
                Dock(model)
                Label("SyncFlow · v${model.version}", size = 11.sp, color = palette.mute)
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
        Screen.FILES -> "On this phone, with where each item is synced"
        Screen.CLEAN -> "Identical files in your sync folder"
        Screen.STATS -> "What each device holds"
        Screen.SETTINGS -> "This phone"
    }
    Row(
        Modifier.fillMaxWidth().padding(start = 16.dp, end = 16.dp, top = 18.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        Column(Modifier.weight(1f)) {
            Label(model.screen.title, size = 28.sp, weight = FontWeight.Bold)
            Note(subtitle)
        }
        if (model.screen == Screen.DEVICES) {
            Box(
                Modifier
                    .size(46.dp)
                    .bounce { withAccess { model.open(Sheet.Add) } }
                    .clip(CircleShape)
                    .background(ButtonBrush),
                Alignment.Center,
            ) {
                Icon(Glyphs.plus, "Add a device", Modifier.size(24.dp), tint = Color.White)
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
            .padding(horizontal = 14.dp)
            .widthIn(max = 500.dp)
            .fillMaxWidth()
            .height(72.dp)
            .glass(RoundedCornerShape(36.dp), palette.sheet),
    ) {
        val slot = maxWidth / TABS.size
        val selected = TABS.indexOfFirst { it.first == model.screen }
        val motion = LocalMotion.current
        var dragged by remember { mutableStateOf<Float?>(null) }
        val at by animateFloatAsState(
            dragged ?: selected.toFloat(),
            if (dragged != null) snap() else motion.spec(420),
            label = "tab",
        )
        Box(
            Modifier
                .offset(x = slot * at + (slot - 62.dp) / 2, y = 9.dp)
                .size(62.dp, 54.dp)
                .graphicsLayer {
                    val lift = if (dragged != null) 1.08f else 1f
                    scaleX = lift
                    scaleY = lift
                }
                .clip(RoundedCornerShape(26.dp))
                .background(BrightBrush, alpha = if (dragged != null) 0.55f else 0.34f),
        )
        Row(
            Modifier.fillMaxSize().dragToChoose(TABS.size, { dragged = it }) { model.show(TABS[it].first) },
            verticalAlignment = Alignment.CenterVertically,
        ) {
            TABS.forEach { (screen, name, icon) ->
                val ink = if (model.screen == screen) palette.text else palette.mute
                Column(
                    Modifier.weight(1f).height(54.dp).bounce(corner = 26.dp) { model.show(screen) },
                    horizontalAlignment = Alignment.CenterHorizontally,
                    verticalArrangement = Arrangement.Center,
                ) {
                    Symbol(icon, color = ink)
                    Label(name, size = 11.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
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
        Note("SyncFlow needs access to your files to sync the folder you choose.")
        PillButton("Allow", Modifier.fillMaxWidth()) { withAccess { model.onVisible() } }
    }
}
