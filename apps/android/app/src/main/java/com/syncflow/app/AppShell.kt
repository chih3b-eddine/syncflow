package com.syncflow.app

import android.os.Environment
import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.animation.core.tween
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

/** Runs an action once file access is granted. */
typealias Access = (() -> Unit) -> Unit

/** The header, the current screen, the floating dock and the sheets. */
@Composable
fun AppShell(model: AppViewModel, withAccess: Access) {
    val palette = LocalPalette.current
    BackHandler(enabled = model.screen != Screen.HOME) { model.screen = Screen.HOME }
    Box(Modifier.fillMaxSize().background(palette.background)) {
        MovingBackground()
        Column(Modifier.fillMaxSize().statusBarsPadding()) {
            Header(model)
            if (model.message.isNotEmpty()) {
                Box(Modifier.padding(horizontal = 16.dp, vertical = 4.dp)) {
                    ItemRow(onClick = { model.message = "" }) { Note(model.message, color = palette.text) }
                }
            }
            AnimatedContent(
                targetState = model.screen,
                modifier = Modifier.weight(1f),
                transitionSpec = {
                    (fadeIn(tween(220)) + slideInVertically(tween(220)) { it / 20 }) togetherWith
                        fadeOut(tween(120))
                },
                label = "screen",
            ) { screen ->
                when (screen) {
                    Screen.HOME -> HomeScreen(model, withAccess)
                    Screen.FILES -> FilesScreen(model, withAccess)
                    Screen.CLEAN -> CleanScreen(model, withAccess)
                    Screen.STATS -> StatsScreen(model)
                    Screen.SETTINGS -> SettingsScreen(model, withAccess)
                }
            }
        }
        Dock(model, withAccess, Modifier.align(Alignment.BottomCenter))
        Sheets(model)
    }
}

@Composable
private fun Header(model: AppViewModel) {
    val devices = model.overview?.devices.orEmpty()
    val subtitle = when (model.screen) {
        Screen.HOME -> "${count(devices.size + 1, "device")} · ${model.connected.size} connected"
        Screen.FILES -> "On this phone, with where each item is synced"
        Screen.CLEAN -> "Identical files in your sync folder"
        Screen.STATS -> "Your sync folder"
        Screen.SETTINGS -> "This phone"
    }
    Row(
        Modifier.fillMaxWidth().padding(start = 20.dp, end = 20.dp, top = 18.dp, bottom = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Label(model.screen.title, size = 30.sp, weight = FontWeight.Bold)
            Note(subtitle)
        }
        RoundButton(Glyphs.settings, "Settings") { model.screen = Screen.SETTINGS }
    }
}

@Composable
private fun Dock(model: AppViewModel, withAccess: Access, modifier: Modifier) {
    val palette = LocalPalette.current
    Row(
        modifier
            .navigationBarsPadding()
            .padding(start = 14.dp, end = 14.dp, bottom = 12.dp)
            .widthIn(max = 500.dp)
            .fillMaxWidth()
            .height(72.dp)
            .glass(RoundedCornerShape(36.dp), palette.sheet),
        horizontalArrangement = Arrangement.SpaceEvenly,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        DockTab(model, Screen.HOME, "Home", Glyphs.home)
        DockTab(model, Screen.FILES, "Files", Glyphs.folder)
        Box(
            Modifier
                .size(58.dp)
                .bounce { withAccess { model.open(Sheet.Add) } }
                .clip(CircleShape)
                .background(palette.accent),
            Alignment.Center,
        ) {
            Icon(Glyphs.plus, "Add a device", Modifier.size(26.dp), tint = Color.White)
        }
        DockTab(model, Screen.CLEAN, "Clean", Glyphs.copies)
        DockTab(model, Screen.STATS, "Stats", Glyphs.stats)
    }
}

@Composable
private fun DockTab(model: AppViewModel, screen: Screen, name: String, icon: ImageVector) {
    val palette = LocalPalette.current
    val on = model.screen == screen
    val ink = if (on) palette.text else palette.mute
    val surface = if (on) Modifier.glass(RoundedCornerShape(26.dp)) else Modifier
    Column(
        Modifier.size(62.dp, 54.dp).bounce { model.screen = screen }.then(surface),
        horizontalAlignment = Alignment.CenterHorizontally,
        verticalArrangement = Arrangement.Center,
    ) {
        Symbol(icon, color = ink)
        Label(name, size = 11.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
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
