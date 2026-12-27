package com.syncflow.app

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.runtime.*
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

enum class BackgroundStyle(val label: String, val help: String) {
    SIMPLE("Simple", "One plain colour, no shapes."),
    STATIC("Static", "Your colour with shapes that stay still."),
    DYNAMIC("Dynamic", "Your colour with shapes that drift."),
}

enum class ShapeKind(val label: String) { CIRCLES("Circles"), LIQUID("Liquid"), WAVES("Waves") }

/** The chosen background. Light and dark each remember their own colour. */
data class Look(
    val style: BackgroundStyle = BackgroundStyle.DYNAMIC,
    val shape: ShapeKind = ShapeKind.CIRCLES,
    val darkColor: Int = 0,
    val lightColor: Int = 0,
)

val DARK_COLORS = listOf(
    "Graphite" to Color(0xFF0A0A0C),
    "Midnight" to Color(0xFF0A1128),
    "Plum" to Color(0xFF1B0C24),
    "Forest" to Color(0xFF07170F),
    "Black" to Color(0xFF000000),
)

val LIGHT_COLORS = listOf(
    "Mist" to Color(0xFFEEEFF2),
    "Paper" to Color(0xFFF7F4EC),
    "Sky" to Color(0xFFE4F0FB),
    "Blush" to Color(0xFFF9E9F1),
    "Lilac" to Color(0xFFEFEAFB),
)

val LocalLook = staticCompositionLocalOf { Look() }

@Composable
fun isDark(choice: ThemeChoice) = when (choice) {
    ThemeChoice.LIGHT -> false
    ThemeChoice.DARK -> true
    ThemeChoice.SYSTEM -> isSystemInDarkTheme()
}

@Composable
fun SyncFlowTheme(choice: ThemeChoice, look: Look, motion: Motion, content: @Composable () -> Unit) {
    val dark = isDark(choice)
    val base = if (dark) DarkPalette else LightPalette
    val colors = if (dark) DARK_COLORS else LIGHT_COLORS
    val color = colors[(if (dark) look.darkColor else look.lightColor).coerceIn(colors.indices)].second
    // Fine lines behind the glass would fight with the text, so it gets denser.
    val lines = look.style != BackgroundStyle.SIMPLE && look.shape == ShapeKind.WAVES
    val glass = if (!lines) base.glass else if (dark) Color(0x8F121318) else Color(0xA8FFFFFF)
    CompositionLocalProvider(
        LocalPalette provides base.copy(background = color, glass = glass),
        LocalLook provides look,
        LocalMotion provides motion,
        content = content,
    )
}
