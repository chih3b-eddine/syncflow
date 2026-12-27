package com.syncflow.app

import android.content.Intent
import android.net.Uri
import androidx.compose.animation.core.Animatable
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Slider
import androidx.compose.material3.SliderDefaults
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.util.Locale
import kotlin.math.roundToInt

@Composable
fun SettingsScreen(model: AppViewModel, withAccess: Access) = ScreenColumn {
    val palette = LocalPalette.current
    val context = LocalContext.current

    GlassCard {
        Heading("Appearance")
        Segments(listOf("Light", "Dark", "System"), model.theme.ordinal) {
            model.chooseTheme(ThemeChoice.entries[it])
        }
        Note("Tap, or drag the highlight.")
        Note("Device name")
        Field(model.deviceName, "Name other devices see", model::rename)
    }

    BackgroundCard(model)
    AnimationCard(model)

    GlassCard(3) {
        Heading("Syncing")
        Toggle("Reachable while open", "Other devices can start a sync", model.reachable, model::updateReachable)
        Toggle("Wi-Fi only", "Never use mobile data", model.wifiOnly, model::updateWifiOnly)
        Toggle("Daily SSD sync", "While charging, if plugged in", model.dailyDriveSync, model::updateDaily)
        Toggle("Check for updates", "Once a day", model.checkUpdates, model::updateCheckUpdates)
        Toggle("Vibrate on tap", "A short buzz when you press something", model.vibrate, model::updateVibrate)
        Fact("Encryption", "Set up by the pairing code", "Always on")
        Fact("Deletions", "You approve them at each sync", "Always ask")
    }

    GlassCard(4) {
        Heading("Storage and app")
        Note("Ignored files, for example *.tmp, *.part")
        Field(model.ignored, "Nothing is ignored", model::updateIgnored)
        ItemRow(onClick = { withAccess { model.showDeleted() } }) {
            Label("Recently deleted", Modifier.weight(1f))
            Note("Kept 30 days", color = palette.accentText)
        }
        ItemRow(onClick = { model.lookForUpdate() }) {
            Label("Check for updates now", Modifier.weight(1f))
            if (model.checking) InfinitySpinner(36.dp)
            Note("v${model.version}")
        }
        model.update?.let { update ->
            PillButton("Get version ${update.version}", Modifier.fillMaxWidth()) {
                context.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(update.page)))
            }
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
private fun Choices(content: @Composable () -> Unit) {
    FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        content()
    }
}

@Composable
private fun BackgroundCard(model: AppViewModel) = GlassCard(1) {
    val look = model.look
    val dark = LocalPalette.current.dark
    val colors = if (dark) DARK_COLORS else LIGHT_COLORS
    val chosen = (if (dark) look.darkColor else look.lightColor).coerceIn(colors.indices)
    Heading("Background")
    Choices {
        BackgroundStyle.entries.forEach { style ->
            ToolChip(style.label, selected = look.style == style) { model.updateLook(look.copy(style = style)) }
        }
    }
    Note(look.style.help)
    Note("Colour: ${colors[chosen].first} (saved separately for light and dark)")
    Choices {
        colors.forEachIndexed { index, (name, color) ->
            val ring = if (index == chosen) {
                Modifier.border(2.dp, LocalPalette.current.accentText, CircleShape)
            } else {
                Modifier.border(1.dp, LocalPalette.current.line, CircleShape)
            }
            Box(
                Modifier
                    .size(44.dp)
                    .bounce(corner = 22.dp) {
                        model.updateLook(
                            if (dark) look.copy(darkColor = index) else look.copy(lightColor = index),
                        )
                    }
                    .then(ring)
                    .padding(4.dp)
                    .background(color, CircleShape)
                    .semantics { contentDescription = name },
            )
        }
    }
    if (look.style != BackgroundStyle.SIMPLE) {
        Note("Shapes")
        Choices {
            ShapeKind.entries.forEach { shape ->
                ToolChip(shape.label, selected = look.shape == shape) { model.updateLook(look.copy(shape = shape)) }
            }
        }
    }
}

@Composable
private fun AnimationCard(model: AppViewModel) = GlassCard(2) {
    val motion = model.motion
    Heading("Animation")
    Toggle("Animations", "Off also stops the background", motion.on) { model.updateMotion(motion.copy(on = it)) }
    Note("Speed: ${"%.2f".format(Locale.US, motion.rate).trimEnd('0').trimEnd('.')}×")
    SettingSlider("Animation speed", motion.speed, 50..200, 25) { model.updateMotion(model.motion.copy(speed = it)) }
    Note("Press scaling: ${if (motion.shrink == 0) "Off" else "${motion.shrink}% smaller"}")
    SettingSlider("Press scaling", motion.shrink, 0..12, 2) { model.updateMotion(model.motion.copy(shrink = it)) }
    Note("Easing")
    Choices {
        MotionEasing.entries.forEach { easing ->
            ToolChip(easing.label, selected = motion.easing == easing) {
                model.updateMotion(motion.copy(easing = easing))
            }
        }
    }
    MotionPreview(model)
}

@Composable
private fun SettingSlider(name: String, value: Int, range: IntRange, step: Int, onChange: (Int) -> Unit) {
    val palette = LocalPalette.current
    Slider(
        value = value.toFloat(),
        onValueChange = {
            val next = (it / step).roundToInt() * step
            if (next != value) onChange(next)
        },
        modifier = Modifier.semantics { contentDescription = name },
        valueRange = range.first.toFloat()..range.last.toFloat(),
        steps = (range.last - range.first) / step - 1,
        colors = SliderDefaults.colors(thumbColor = palette.accent, activeTrackColor = palette.accent),
    )
}

/** Cards flying in, a pop-up and a bounce, so the settings can be felt. */
@Composable
private fun MotionPreview(model: AppViewModel) {
    val motion = LocalMotion.current
    val scope = rememberCoroutineScope()
    var runs by remember { mutableStateOf(0) }
    val bounce = remember { Press() }
    fun play() {
        scope.launch {
            bounce.down(motion.pressScale)
            delay(motion.ms(160).toLong())
            bounce.up(motion)
        }
    }
    Note("Preview with your settings")
    repeat(3) { index -> key(runs) { MiniCard(index) } }
    Choices {
        ToolChip("Card flow") { runs += 1 }
        ToolChip("Pop-up") { model.open(Sheet.Demo) }
        ToolChip("Bounce") { play() }
    }
    PillButton(
        "Press me",
        Modifier.fillMaxWidth().graphicsLayer {
            scaleX = bounce.scale.value
            scaleY = bounce.scale.value
            shadowElevation = 24.dp.toPx() * bounce.glow.value
            shape = RoundedCornerShape(24.dp)
            spotShadowColor = Color(0xFFF0307A)
            ambientShadowColor = Color(0xFF9B50B5)
        },
    ) { play() }
    PillButton("Reset to default", Modifier.fillMaxWidth(), primary = false) { model.updateMotion(Motion()) }
}

@Composable
private fun MiniCard(index: Int) {
    val palette = LocalPalette.current
    val motion = LocalMotion.current
    val arrival = remember { Animatable(if (motion.on) 0f else 1f) }
    LaunchedEffect(Unit) {
        delay(motion.ms(90 * index).toLong())
        arrival.animateTo(1f, motion.spec(550))
    }
    Row(
        Modifier
            .fillMaxWidth()
            .graphicsLayer {
                alpha = arrival.value.coerceIn(0f, 1f)
                translationY = (1f - arrival.value) * 34.dp.toPx()
                val scale = 0.9f + 0.1f * arrival.value
                scaleX = scale
                scaleY = scale
            }
            .glass(RoundedCornerShape(18.dp))
            .padding(horizontal = 10.dp, vertical = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Box(Modifier.size(30.dp).clip(RoundedCornerShape(10.dp)).background(ButtonBrush))
        Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Box(Modifier.fillMaxWidth(0.7f).height(7.dp).background(palette.line, RoundedCornerShape(4.dp)))
            Box(Modifier.fillMaxWidth(0.4f).height(7.dp).background(palette.line, RoundedCornerShape(4.dp)))
        }
    }
}

@Composable
private fun Fact(name: String, help: String, value: String) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Column(Modifier.weight(1f)) {
            Label(name)
            Note(help)
        }
        Chip(value)
    }
}
