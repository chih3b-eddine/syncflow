package com.syncflow.app

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.runtime.*
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp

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
)

val DarkPalette = Palette(
    dark = true,
    background = Color(0xFF000000),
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
)

val LocalPalette = staticCompositionLocalOf { DarkPalette }

/** How round things are: nearly square. Cards, buttons, fields and sheets. */
val CardShape = RoundedCornerShape(8.dp)

/** Chips, badges and other small things. */
val SmallShape = RoundedCornerShape(4.dp)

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
    CompositionLocalProvider(LocalPalette provides if (dark) DarkPalette else LightPalette, content = content)
}
