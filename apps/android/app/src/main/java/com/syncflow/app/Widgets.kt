package com.syncflow.app

import android.view.HapticFeedbackConstants
import androidx.activity.compose.BackHandler
import androidx.compose.animation.*
import androidx.compose.animation.core.*
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.interaction.MutableInteractionSource
import androidx.compose.foundation.interaction.collectIsPressedAsState
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Icon
import androidx.compose.material3.Text
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.draw.drawWithContent
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Shape
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.graphicsLayer
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.delay

/** Translucent surface with a bright top edge. */
@Composable
fun Modifier.glass(shape: Shape, fill: Color = LocalPalette.current.glass): Modifier {
    val palette = LocalPalette.current
    return clip(shape)
        .background(fill)
        .border(1.dp, Brush.verticalGradient(listOf(palette.shine, palette.line)), shape)
}

/** Whether pressing things vibrates; a setting. */
val LocalBuzz = staticCompositionLocalOf { true }

/** The glow drawn over anything being pressed, [amount] from 0 to 1. */
private fun Modifier.glow(amount: () -> Float, corner: Dp) = drawWithContent {
    drawContent()
    val strength = amount()
    if (strength > 0f) {
        val radius = CornerRadius(minOf(corner.toPx(), size.minDimension / 2))
        drawRoundRect(BrightBrush, cornerRadius = radius, alpha = 0.22f * strength)
        drawRoundRect(BrightBrush, cornerRadius = radius, alpha = 0.9f * strength, style = Stroke(2.dp.toPx()))
    }
}

/** Clickable with the springy shrink, glow and buzz used by every control. */
@Composable
fun Modifier.bounce(enabled: Boolean = true, corner: Dp = 22.dp, onClick: () -> Unit): Modifier {
    val source = remember { MutableInteractionSource() }
    val pressed by source.collectIsPressedAsState()
    val view = LocalView.current
    val buzz = LocalBuzz.current
    val scale by animateFloatAsState(
        if (pressed) 0.95f else 1f,
        spring(dampingRatio = 0.45f, stiffness = Spring.StiffnessMedium),
        label = "bounce",
    )
    val glow by animateFloatAsState(if (pressed) 1f else 0f, tween(120), label = "glow")
    return graphicsLayer {
        scaleX = scale
        scaleY = scale
    }.glow({ glow }, corner).clickable(source, indication = null, enabled = enabled) {
        if (buzz) view.performHapticFeedback(HapticFeedbackConstants.CONTEXT_CLICK)
        onClick()
    }
}

/** The same feedback for surfaces that are touched but do nothing, such as cards. */
@Composable
fun Modifier.pressable(corner: Dp = 28.dp): Modifier {
    var pressed by remember { mutableStateOf(false) }
    val view = LocalView.current
    val buzz = LocalBuzz.current
    val scale by animateFloatAsState(if (pressed) 0.985f else 1f, spring(0.5f), label = "press")
    val glow by animateFloatAsState(if (pressed) 0.7f else 0f, tween(160), label = "glow")
    return graphicsLayer {
        scaleX = scale
        scaleY = scale
    }.glow({ glow }, corner).pointerInput(buzz) {
        detectTapGestures(
            onPress = {
                pressed = true
                tryAwaitRelease()
                pressed = false
            },
            onTap = { if (buzz) view.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK) },
        )
    }
}

@Composable
fun Label(
    text: String,
    modifier: Modifier = Modifier,
    size: TextUnit = 14.sp,
    weight: FontWeight = FontWeight.Normal,
    color: Color = LocalPalette.current.text,
    lines: Int = Int.MAX_VALUE,
) = Text(
    text,
    modifier,
    color = color,
    fontSize = size,
    fontWeight = weight,
    lineHeight = size * 1.35f,
    maxLines = lines,
    overflow = TextOverflow.Ellipsis,
)

@Composable
fun Note(text: String, modifier: Modifier = Modifier, color: Color = LocalPalette.current.mute) =
    Label(text, modifier, size = 13.sp, color = color)

@Composable
fun Heading(text: String, modifier: Modifier = Modifier) =
    Label(text, modifier, size = 17.sp, weight = FontWeight.SemiBold)

/** A card that rises into place, [index] staggering it after the ones above. */
@Composable
fun GlassCard(
    index: Int = 0,
    modifier: Modifier = Modifier,
    content: @Composable ColumnScope.() -> Unit,
) {
    val arrival = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        delay(70L * index.coerceAtMost(6))
        arrival.animateTo(1f, spring(dampingRatio = 0.65f, stiffness = 300f))
    }
    Column(
        modifier
            .fillMaxWidth()
            .graphicsLayer {
                alpha = arrival.value.coerceIn(0f, 1f)
                translationY = (1f - arrival.value) * 24.dp.toPx()
                val scale = 0.96f + 0.04f * arrival.value
                scaleX = scale
                scaleY = scale
            }
            .pressable()
            .glass(RoundedCornerShape(28.dp))
            .padding(18.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
        content = content,
    )
}

@Composable
fun Symbol(icon: ImageVector, modifier: Modifier = Modifier, size: Dp = 22.dp, color: Color = LocalPalette.current.text) =
    Icon(icon, contentDescription = null, modifier = modifier.size(size), tint = color)

@Composable
fun IconTile(icon: ImageVector) {
    Box(Modifier.size(46.dp).glass(RoundedCornerShape(16.dp)), Alignment.Center) { Symbol(icon) }
}

@Composable
fun RoundButton(icon: ImageVector, description: String, filled: Boolean = true, onClick: () -> Unit) {
    val surface = if (filled) Modifier.glass(CircleShape) else Modifier
    Box(
        Modifier.size(44.dp).bounce(onClick = onClick).then(surface),
        Alignment.Center,
    ) {
        Icon(icon, description, Modifier.size(20.dp), tint = LocalPalette.current.text)
    }
}

@Composable
fun Chip(text: String, color: Color = LocalPalette.current.mute) {
    Box(
        Modifier
            .border(1.dp, LocalPalette.current.line, RoundedCornerShape(20.dp))
            .padding(horizontal = 9.dp, vertical = 3.dp),
    ) { Label(text, size = 12.sp, weight = FontWeight.SemiBold, color = color, lines = 1) }
}

/** The main action, filled with the accent colour, or a quieter glass one. */
@Composable
fun PillButton(
    text: String,
    modifier: Modifier = Modifier,
    primary: Boolean = true,
    enabled: Boolean = true,
    color: Color? = null,
    icon: ImageVector? = null,
    spinning: Boolean = false,
    onClick: () -> Unit,
) {
    val palette = LocalPalette.current
    val shape = RoundedCornerShape(24.dp)
    val surface = if (primary) Modifier.clip(shape).background(ButtonBrush) else Modifier.glass(shape)
    val ink = color ?: if (primary) Color.White else palette.text
    Row(
        modifier
            .heightIn(min = 44.dp)
            .graphicsLayer { alpha = if (enabled) 1f else 0.5f }
            .bounce(enabled, 24.dp, onClick)
            .then(surface)
            .padding(horizontal = 18.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (icon != null) {
            Symbol(icon, if (spinning) Modifier.spin() else Modifier, 16.dp, ink)
            Spacer(Modifier.width(8.dp))
        }
        Label(text, weight = FontWeight.SemiBold, color = ink, lines = 1)
    }
}

@Composable
fun Modifier.spin(): Modifier {
    val transition = rememberInfiniteTransition(label = "spin")
    val angle by transition.animateFloat(
        0f,
        360f,
        infiniteRepeatable(tween(1000, easing = LinearEasing)),
        label = "angle",
    )
    return graphicsLayer { rotationZ = angle }
}

/** A tappable row inside a card or sheet. Folders are tinted with the accent. */
@Composable
fun ItemRow(onClick: (() -> Unit)? = null, folder: Boolean = false, content: @Composable RowScope.() -> Unit) {
    val touch = if (onClick != null) Modifier.bounce(corner = 20.dp, onClick = onClick) else Modifier
    val shape = RoundedCornerShape(20.dp)
    val surface = if (folder) {
        Modifier
            .clip(shape)
            .background(BrightBrush, alpha = 0.2f)
            .border(1.dp, LocalPalette.current.accent.copy(alpha = 0.6f), shape)
    } else {
        Modifier.glass(shape)
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .then(touch)
            .then(surface)
            .padding(horizontal = 14.dp, vertical = 8.dp),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/** A small choice: a filter, a sort order or a rule. */
@Composable
fun ToolChip(text: String, selected: Boolean = false, icon: ImageVector? = null, spinning: Boolean = false, onClick: () -> Unit) {
    val palette = LocalPalette.current
    val shape = RoundedCornerShape(20.dp)
    val surface = if (selected) Modifier.clip(shape).background(ButtonBrush) else Modifier.glass(shape)
    val ink = if (selected) Color.White else palette.text
    Row(
        Modifier.heightIn(min = 40.dp).bounce(corner = 20.dp, onClick = onClick).then(surface).padding(horizontal = 14.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        if (icon != null) Symbol(icon, if (spinning) Modifier.spin() else Modifier, 16.dp, ink)
        Label(text, size = 13.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
    }
}

@Composable
fun Bar(fraction: Float) {
    val palette = LocalPalette.current
    val shape = RoundedCornerShape(6.dp)
    Box(Modifier.fillMaxWidth().height(6.dp).clip(shape).background(palette.line)) {
        Box(Modifier.fillMaxWidth(fraction.coerceIn(0f, 1f)).fillMaxHeight().background(BrightBrush, shape))
    }
}

@Composable
fun Toggle(name: String, help: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    val palette = LocalPalette.current
    val knob by animateDpAsState(
        if (checked) 23.dp else 3.dp,
        spring(dampingRatio = 0.55f, stiffness = 500f),
        label = "knob",
    )
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(12.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Label(name)
            Note(help)
        }
        Box(
            Modifier
                .size(52.dp, 32.dp)
                .clip(RoundedCornerShape(16.dp))
                .background(if (checked) ButtonBrush else SolidColor(palette.line))
                .bounce(corner = 16.dp) { onChange(!checked) },
        ) {
            Box(Modifier.offset(x = knob, y = 3.dp).size(26.dp).background(Color.White, CircleShape))
        }
    }
}

@Composable
fun Segments(options: List<String>, selected: Int, onSelect: (Int) -> Unit) {
    val palette = LocalPalette.current
    Row(
        Modifier.fillMaxWidth().glass(RoundedCornerShape(26.dp)).padding(4.dp),
        horizontalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        options.forEachIndexed { index, option ->
            val on = index == selected
            val surface = if (on) Modifier.glass(RoundedCornerShape(22.dp)) else Modifier
            Box(
                Modifier.weight(1f).height(40.dp).bounce { onSelect(index) }.then(surface),
                Alignment.Center,
            ) {
                Label(option, size = 13.sp, weight = FontWeight.SemiBold, color = if (on) palette.text else palette.mute)
            }
        }
    }
}

@Composable
fun Field(value: String, placeholder: String, onChange: (String) -> Unit) {
    val palette = LocalPalette.current
    BasicTextField(
        value = value,
        onValueChange = onChange,
        singleLine = true,
        textStyle = TextStyle(color = palette.text, fontSize = 14.sp),
        cursorBrush = SolidColor(palette.accentText),
        decorationBox = { inner ->
            Box(
                Modifier.fillMaxWidth().height(46.dp).glass(RoundedCornerShape(23.dp)).padding(horizontal = 18.dp),
                Alignment.CenterStart,
            ) {
                if (value.isEmpty()) Note(placeholder)
                inner()
            }
        },
    )
}

/** A panel that slides up over a dimmed screen. Null [title] hides it. */
@Composable
fun BottomSheet(title: String?, onClose: () -> Unit, content: @Composable ColumnScope.() -> Unit) {
    val palette = LocalPalette.current
    // Keeps the words on screen while the sheet slides away.
    var shownTitle by remember { mutableStateOf("") }
    if (title != null) shownTitle = title
    if (title != null) BackHandler(onBack = onClose)
    AnimatedVisibility(title != null, enter = fadeIn(), exit = fadeOut()) {
        Box(
            Modifier
                .fillMaxSize()
                .background(Color(0x80030610))
                .clickable(remember { MutableInteractionSource() }, indication = null, onClick = onClose),
        )
    }
    Box(Modifier.fillMaxSize(), Alignment.BottomCenter) {
        AnimatedVisibility(
            title != null,
            enter = slideInVertically(spring(dampingRatio = 0.75f, stiffness = 350f)) { it },
            exit = slideOutVertically { it },
        ) {
            Column(
                Modifier
                    .navigationBarsPadding()
                    .imePadding()
                    .padding(8.dp)
                    .fillMaxWidth()
                    .heightIn(max = 640.dp)
                    // Taps on the sheet must not reach the dimmed screen.
                    .clickable(remember { MutableInteractionSource() }, indication = null) {}
                    .glass(RoundedCornerShape(34.dp), palette.sheet)
                    .padding(20.dp),
                verticalArrangement = Arrangement.spacedBy(12.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Heading(shownTitle, Modifier.weight(1f))
                    RoundButton(Glyphs.close, "Close", onClick = onClose)
                }
                // A new sheet starts at its top.
                val scroll = key(shownTitle) { rememberScrollState() }
                Column(
                    Modifier.weight(1f, fill = false).verticalScroll(scroll),
                    verticalArrangement = Arrangement.spacedBy(12.dp),
                    content = content,
                )
            }
        }
    }
}
