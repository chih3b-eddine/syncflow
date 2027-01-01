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
import androidx.compose.foundation.interaction.PressInteraction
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
import androidx.compose.ui.layout.Layout
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.Constraints
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.TextUnit
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch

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
        val radius = CornerRadius(minOf(corner.toPx(), 8.dp.toPx(), size.minDimension / 2))
        drawRoundRect(BrightBrush, cornerRadius = radius, alpha = 0.22f * strength)
        drawRoundRect(BrightBrush, cornerRadius = radius, alpha = 0.9f * strength, style = Stroke(2.dp.toPx()))
    }
}

/** How long a lingering press shows before what was pressed goes away. */
private const val LINGER_MILLIS = 150L

/**
 * Clickable with press feedback; [linger] delays the action so a light tap is seen before the
 * screen changes.
 */
@Composable
fun Modifier.bounce(
    enabled: Boolean = true,
    corner: Dp = 22.dp,
    linger: Boolean = false,
    onClick: () -> Unit,
): Modifier {
    val scope = rememberCoroutineScope()
    // A second tap while waiting must not act twice.
    var waiting by remember { mutableStateOf(false) }
    val source = remember { MutableInteractionSource() }
    val press = remember { Press() }
    val view = LocalView.current
    val buzz = LocalBuzz.current
    // Watched one by one: in a scrolling list a quick tap arrives as press and
    // release together, which a "is pressed" state would never show.
    LaunchedEffect(source) {
        var fading: Job? = null
        // Every press is drawn before its release is looked at: none is skipped.
        source.interactions.collect { interaction ->
            when (interaction) {
                is PressInteraction.Press -> {
                    fading?.cancel()
                    press.down(Motion.PRESS_SCALE)
                }

                is PressInteraction.Release, is PressInteraction.Cancel -> fading = launch { press.up() }
            }
        }
    }
    return graphicsLayer {
        scaleX = press.scale.value
        scaleY = press.scale.value
    }.glow({ press.glow.value }, corner).clickable(source, indication = null, enabled = enabled) {
        if (buzz) view.performHapticFeedback(HapticFeedbackConstants.CONTEXT_CLICK)
        if (!linger) {
            onClick()
        } else if (!waiting) {
            waiting = true
            scope.launch {
                delay(LINGER_MILLIS)
                waiting = false
                onClick()
            }
        }
    }
}

/** The same feedback for surfaces that are touched but do nothing, such as cards. */
@Composable
fun Modifier.pressable(corner: Dp = 28.dp): Modifier {
    val press = remember { Press() }
    val scope = rememberCoroutineScope()
    val view = LocalView.current
    val buzz = LocalBuzz.current
    val fading = remember { mutableStateOf<Job?>(null) }
    return graphicsLayer {
        scaleX = press.scale.value
        scaleY = press.scale.value
    }.glow({ 0.7f * press.glow.value }, corner).pointerInput(buzz) {
        detectTapGestures(
            onPress = {
                fading.value?.cancel()
                scope.launch { press.down(Motion.CARD_SCALE) }
                tryAwaitRelease()
                fading.value = scope.launch { press.up() }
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
    Label(text, modifier, size = 12.sp, color = color)

@Composable
fun Heading(text: String, modifier: Modifier = Modifier) =
    Label(text, modifier, size = 15.sp, weight = FontWeight.SemiBold)

/** A card that rises into place, [index] staggering it after the ones above. */
@Composable
fun GlassCard(modifier: Modifier = Modifier, index: Int = 0, content: @Composable ColumnScope.() -> Unit) {
    val arrival = remember { Animatable(0f) }
    LaunchedEffect(Unit) {
        delay(70L * index.coerceAtMost(6))
        arrival.animateTo(1f, Motion.spring())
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
            .glass(CardShape)
            .padding(horizontal = 12.dp, vertical = 10.dp),
        verticalArrangement = Arrangement.spacedBy(8.dp),
        content = content,
    )
}

/**
 * Cards of one width, each in the highest place where it fits, so a tall one leaves no hole beside
 * it. A phone shows one column.
 */
@Composable
fun CompactGrid(modifier: Modifier = Modifier, content: @Composable () -> Unit) =
    Layout(content, modifier) { cards, room ->
        val gap = 8.dp.roundToPx()
        val columns = ((room.maxWidth + gap) / (340.dp.roundToPx() + gap)).coerceAtLeast(1)
        val width = (room.maxWidth - gap * (columns - 1)) / columns
        val ends = IntArray(columns)
        val placed = cards.map { it.measure(Constraints(minWidth = width, maxWidth = width)) }.map { card ->
            val column = ends.indices.minBy { ends[it] }
            val at = IntOffset(column * (width + gap), ends[column])
            ends[column] += card.height + gap
            card to at
        }
        layout(room.maxWidth, (ends.max() - gap).coerceAtLeast(0)) {
            placed.forEach { (card, at) -> card.placeRelative(at) }
        }
    }

@Composable
fun Symbol(
    icon: ImageVector,
    modifier: Modifier = Modifier,
    size: Dp = 22.dp,
    color: Color = LocalPalette.current.text,
) = Icon(icon, contentDescription = null, modifier = modifier.size(size), tint = color)

@Composable
fun IconTile(icon: ImageVector, size: Dp = 34.dp) {
    Box(Modifier.size(size).glass(CardShape), Alignment.Center) {
        Symbol(icon, size = size * 0.43f)
    }
}

@Composable
fun RoundButton(icon: ImageVector, description: String, filled: Boolean = true, onClick: () -> Unit) {
    val surface = if (filled) Modifier.glass(CardShape) else Modifier
    Box(
        Modifier.size(36.dp).bounce(onClick = onClick).then(surface),
        Alignment.Center,
    ) {
        val ink = if (filled) LocalPalette.current.text else LocalPalette.current.mute
        Icon(icon, description, Modifier.size(17.dp), tint = ink)
    }
}

@Composable
fun Chip(text: String, color: Color = LocalPalette.current.mute) {
    Box(
        Modifier
            .border(1.dp, LocalPalette.current.line, SmallShape)
            .padding(horizontal = 6.dp, vertical = 1.dp),
    ) { Label(text, size = 11.sp, weight = FontWeight.SemiBold, color = color, lines = 1) }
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
    val shape = CardShape
    val surface = if (primary) Modifier.clip(shape).background(ButtonBrush) else Modifier.glass(shape)
    val ink = color ?: if (primary) Color.White else palette.text
    Row(
        modifier
            .heightIn(min = 36.dp)
            .graphicsLayer { alpha = if (enabled) 1f else 0.5f }
            .bounce(enabled, 8.dp, onClick = onClick)
            .then(surface)
            .padding(horizontal = 12.dp),
        horizontalArrangement = Arrangement.Center,
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (spinning) {
            InfinitySpinner()
            Spacer(Modifier.width(8.dp))
        } else if (icon != null) {
            Symbol(icon, size = 15.dp, color = ink)
            Spacer(Modifier.width(6.dp))
        }
        Label(text, size = 13.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
    }
}

/** A tappable row inside a card or sheet. Folders are tinted with the accent. */
@Composable
fun ItemRow(
    onClick: (() -> Unit)? = null,
    folder: Boolean = false,
    linger: Boolean = false,
    content: @Composable RowScope.() -> Unit,
) {
    val touch = if (onClick != null) {
        Modifier.bounce(corner = 20.dp, linger = linger, onClick = onClick)
    } else {
        Modifier.pressable(20.dp)
    }
    val shape = CardShape
    val surface = if (folder) {
        Modifier
            .clip(shape)
            .background(LocalPalette.current.accent.copy(alpha = 0.16f))
            .border(1.dp, LocalPalette.current.line, shape)
    } else {
        Modifier.glass(shape)
    }
    Row(
        Modifier
            .fillMaxWidth()
            .heightIn(min = 44.dp)
            .then(touch)
            .then(surface)
            .padding(horizontal = 12.dp, vertical = 5.dp),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
        content = content,
    )
}

/** A small choice: a filter, a sort order or a rule. */
@Composable
fun ToolChip(
    text: String,
    modifier: Modifier = Modifier,
    selected: Boolean = false,
    icon: ImageVector? = null,
    spinning: Boolean = false,
    color: Color? = null,
    onClick: () -> Unit,
) {
    val palette = LocalPalette.current
    val shape = CardShape
    val surface = if (selected) Modifier.clip(shape).background(ButtonBrush) else Modifier.glass(shape)
    val ink = color ?: if (selected) Color.White else palette.text
    Row(
        modifier.heightIn(min = 34.dp).bounce(corner = 8.dp, onClick = onClick).then(surface)
            .padding(horizontal = 11.dp),
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp, Alignment.CenterHorizontally),
    ) {
        if (spinning) {
            InfinitySpinner()
        } else if (icon != null) {
            Symbol(icon, size = 16.dp, color = ink)
        }
        Label(text, size = 12.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
    }
}

@Composable
fun Bar(fraction: Float) {
    val palette = LocalPalette.current
    val shape = RoundedCornerShape(2.dp)
    Box(Modifier.fillMaxWidth().height(6.dp).clip(shape).background(palette.line)) {
        Box(Modifier.fillMaxWidth(fraction.coerceIn(0f, 1f)).fillMaxHeight().background(BrightBrush, shape))
    }
}

@Composable
fun Toggle(name: String, help: String, checked: Boolean, onChange: (Boolean) -> Unit) {
    val palette = LocalPalette.current
    val knob by animateDpAsState(
        if (checked) 21.dp else 3.dp,
        Motion.spring(),
        label = "knob",
    )
    RowLine()
    Row(
        Modifier.fillMaxWidth(),
        horizontalArrangement = Arrangement.spacedBy(10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Column(Modifier.weight(1f)) {
            Label(name)
            if (help.isNotEmpty()) Note(help)
        }
        Box(
            Modifier
                .size(42.dp, 24.dp)
                .clip(RoundedCornerShape(6.dp))
                .background(if (checked) ButtonBrush else SolidColor(palette.line))
                .bounce(corner = 6.dp) { onChange(!checked) },
        ) {
            Box(
                Modifier
                    .offset { IntOffset(knob.roundToPx(), 3.dp.roundToPx()) }
                    .size(18.dp)
                    .background(if (checked) Color.White else palette.mute, SmallShape),
            )
        }
    }
}

/** One choice of a few; tap one, or drag the highlight to it. */
@Composable
fun Segments(options: List<String>, selected: Int, onSelect: (Int) -> Unit) {
    val palette = LocalPalette.current
    var dragged by remember { mutableStateOf<Float?>(null) }
    val pill = liquidPill(dragged ?: selected.toFloat(), dragged != null)
    BoxWithConstraints(
        Modifier.fillMaxWidth().glass(CardShape).padding(2.dp)
            .dragToChoose(options.size, { dragged = it }, onSelect),
    ) {
        val slot = maxWidth / options.size
        Box(
            Modifier
                .offset(x = slot * pill.left)
                .size(slot * pill.width, 32.dp)
                .graphicsLayer {
                    scaleX = pill.lift
                    scaleY = pill.lift * pill.squash
                }
                .clip(RoundedCornerShape(6.dp))
                .background(BrightBrush, alpha = if (dragged != null) 0.5f else 0.34f),
        )
        Row(Modifier.fillMaxWidth()) {
            options.forEachIndexed { index, option ->
                Box(
                    Modifier.weight(1f).height(32.dp).bounce { onSelect(index) },
                    Alignment.Center,
                ) {
                    val ink = if (index == selected) palette.text else palette.mute
                    Label(option, size = 12.sp, weight = FontWeight.SemiBold, color = ink, lines = 1)
                }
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
                Modifier.fillMaxWidth().height(38.dp).glass(CardShape).padding(horizontal = 10.dp),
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
    val fade = tween<Float>(250)
    AnimatedVisibility(title != null, enter = fadeIn(fade), exit = fadeOut(fade)) {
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
            enter = slideInVertically(Motion.spring()) { it },
            exit = slideOutVertically(tween(250)) { it },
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
                    .glass(CardShape, palette.sheet)
                    .padding(14.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Heading(shownTitle, Modifier.weight(1f))
                    RoundButton(Glyphs.close, "Close", onClick = onClose)
                }
                // A new sheet starts at its top.
                val scroll = key(shownTitle) { rememberScrollState() }
                Column(
                    Modifier.weight(1f, fill = false).verticalScroll(scroll),
                    verticalArrangement = Arrangement.spacedBy(10.dp),
                    content = content,
                )
            }
        }
    }
}

/** A line between the rows of a card. */
@Composable
fun RowLine() = Box(Modifier.fillMaxWidth().height(1.dp).background(LocalPalette.current.line))

/** Rows that run from edge to edge on one surface, with a line under each. */
@Composable
fun FlatList(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) =
    Column(modifier.fillMaxWidth().glass(CardShape), content = content)

/** A row of a [FlatList]; tappable with [onClick]. Folders are tinted. */
@Composable
fun FlatRow(
    onClick: (() -> Unit)? = null,
    folder: Boolean = false,
    linger: Boolean = false,
    content: @Composable RowScope.() -> Unit,
) {
    val palette = LocalPalette.current
    val touch = if (onClick != null) Modifier.bounce(corner = 0.dp, linger = linger, onClick = onClick) else Modifier
    Column(touch.background(if (folder) palette.accent.copy(alpha = 0.16f) else Color.Transparent)) {
        Row(
            Modifier.fillMaxWidth().heightIn(min = 46.dp).padding(horizontal = 12.dp, vertical = 4.dp),
            horizontalArrangement = Arrangement.spacedBy(10.dp),
            verticalAlignment = Alignment.CenterVertically,
            content = content,
        )
        RowLine()
    }
}
