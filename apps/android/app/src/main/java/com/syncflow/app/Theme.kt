package com.syncflow.app

import androidx.compose.animation.core.*
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color

enum class ThemeChoice { LIGHT, DARK, SYSTEM }

/** The colours of one theme; the Mac app uses the same values. */
data class Palette(
    val dark: Boolean,
    val background: Color,
    val text: Color,
    val mute: Color,
    val glass: Color,
    val sheet: Color,
    val line: Color,
    val shine: Color,
    val accent: Color,
    val accentText: Color,
    val ok: Color,
    val warn: Color,
    val bad: Color,
    /** The drifting shapes behind the glass. */
    val shapes: List<Color>,
)

val DarkPalette = Palette(
    dark = true,
    background = Color(0xFF0A0A0C),
    text = Color(0xFFF4F6FF),
    mute = Color(0xFFA9B2CC),
    glass = Color(0x13FFFFFF),
    sheet = Color(0xF01E1F24),
    line = Color(0x29FFFFFF),
    shine = Color(0x38FFFFFF),
    accent = Color(0xFF8A3FA6),
    accentText = Color(0xFFCFA9FF),
    ok = Color(0xFF4BE0A8),
    warn = Color(0xFFFFC266),
    bad = Color(0xFFFF8F8F),
    shapes = listOf(Color(0xFF5B606B), Color(0xFF444A55), Color(0xFF6E727B)),
)

val LightPalette = Palette(
    dark = false,
    background = Color(0xFFEEEFF2),
    text = Color(0xFF10142A),
    mute = Color(0xFF4C5573),
    glass = Color(0x8CFFFFFF),
    sheet = Color(0xF5FFFFFF),
    line = Color(0x1F141E46),
    shine = Color(0xF2FFFFFF),
    accent = Color(0xFF8A3FA6),
    accentText = Color(0xFF76298F),
    ok = Color(0xFF08734F),
    warn = Color(0xFF8A5200),
    bad = Color(0xFFB3242C),
    shapes = listOf(Color(0xFFC4C8D1), Color(0xFFD3D6DC), Color(0xFFB9BDC7)),
)

val LocalPalette = staticCompositionLocalOf { DarkPalette }

/** The icon's blue, purple and pink, deep enough for white text on top. */
val ButtonBrush = Brush.linearGradient(listOf(Color(0xFF1F6FA8), Color(0xFF8A3FA6), Color(0xFFC41D5F)))

/** The same colours at full strength, for bars and highlights. */
val BrightBrush = Brush.linearGradient(listOf(Color(0xFF4FA8E0), Color(0xFF9B50B5), Color(0xFFF0307A)))

@Composable
fun SyncFlowTheme(choice: ThemeChoice, content: @Composable () -> Unit) {
    val dark = when (choice) {
        ThemeChoice.LIGHT -> false
        ThemeChoice.DARK -> true
        ThemeChoice.SYSTEM -> isSystemInDarkTheme()
    }
    CompositionLocalProvider(
        LocalPalette provides if (dark) DarkPalette else LightPalette,
        content = content,
    )
}

/** Three soft shapes that drift slowly behind everything. */
@Composable
fun MovingBackground() {
    val palette = LocalPalette.current
    val transition = rememberInfiniteTransition(label = "background")
    val drift by transition.animateFloat(
        initialValue = 0f,
        targetValue = 1f,
        animationSpec = infiniteRepeatable(
            tween(14_000, easing = FastOutSlowInEasing),
            RepeatMode.Reverse,
        ),
        label = "drift",
    )
    Canvas(Modifier.fillMaxSize()) {
        val width = size.width
        val height = size.height
        val centers = listOf(
            Offset(width * (0.05f + 0.25f * drift), height * (0.20f - 0.07f * drift)),
            Offset(width * (1.00f - 0.30f * drift), height * (0.50f + 0.10f * drift)),
            Offset(width * (0.45f + 0.20f * drift), height * (1.00f - 0.12f * drift)),
        )
        val radii = listOf(0.62f, 0.55f, 0.66f)
        centers.forEachIndexed { index, center ->
            val radius = width * radii[index] * (1f + 0.15f * drift)
            val color = palette.shapes[index]
            drawCircle(
                Brush.radialGradient(
                    listOf(color.copy(alpha = 0.65f), color.copy(alpha = 0f)),
                    center,
                    radius,
                ),
                radius,
                center,
            )
        }
    }
}
