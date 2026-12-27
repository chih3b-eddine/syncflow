package com.syncflow.app

import androidx.compose.animation.core.Animatable
import androidx.compose.animation.core.CubicBezierEasing
import androidx.compose.animation.core.Easing
import androidx.compose.animation.core.FiniteAnimationSpec
import androidx.compose.animation.core.LinearEasing
import androidx.compose.animation.core.RepeatMode
import androidx.compose.animation.core.animateFloat
import androidx.compose.animation.core.infiniteRepeatable
import androidx.compose.animation.core.rememberInfiniteTransition
import androidx.compose.animation.core.snap
import androidx.compose.animation.core.spring
import androidx.compose.animation.core.tween
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.layout.size
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.PathEffect
import androidx.compose.ui.graphics.PathMeasure
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.scale
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.coroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import kotlin.math.roundToInt

/** How things move; the Mac app uses the same curves. */
enum class MotionEasing(val label: String, val curve: Easing) {
    SPRING("Spring", CubicBezierEasing(0.3f, 1.5f, 0.4f, 1f)),
    IN_OUT("Ease in-out", CubicBezierEasing(0.45f, 0f, 0.55f, 1f)),
    OUT("Ease out", CubicBezierEasing(0.2f, 0.8f, 0.2f, 1f)),
    IN("Ease in", CubicBezierEasing(0.55f, 0f, 0.9f, 0.6f)),
    LINEAR("Linear", LinearEasing),
}

/** The animation settings: [speed] in percent, [shrink] in percent when pressed. */
data class Motion(
    val on: Boolean = true,
    val speed: Int = 100,
    val shrink: Int = 6,
    val easing: MotionEasing = MotionEasing.SPRING,
) {
    val rate get() = speed / 100f

    /** [base] milliseconds at this speed; nothing when animations are off. */
    fun ms(base: Int) = if (on) (base / rate).roundToInt() else 0

    val pressScale get() = if (on) 1f - shrink / 100f else 1f

    /** Cards are large, so they give much less than buttons. */
    val cardScale get() = if (on) 1f - shrink / 400f else 1f

    fun <T> spec(base: Int = 450): FiniteAnimationSpec<T> = when {
        !on -> snap()
        easing == MotionEasing.SPRING -> spring(dampingRatio = 0.6f, stiffness = 380f * rate * rate)
        else -> tween(ms(base), easing = easing.curve)
    }
}

val LocalMotion = staticCompositionLocalOf { Motion() }

/**
 * The glow and shrink of something being touched. It appears at once and fades
 * slowly, so that even the quickest tap is seen.
 */
class Press {
    val glow = Animatable(0f)
    val scale = Animatable(1f)

    suspend fun down(to: Float) {
        glow.snapTo(1f)
        scale.snapTo(to)
    }

    suspend fun up(motion: Motion) {
        if (!motion.on) {
            delay(180)
            glow.snapTo(0f)
            scale.snapTo(1f)
            return
        }
        coroutineScope {
            launch { glow.animateTo(0f, tween(motion.ms(550))) }
            launch { scale.animateTo(1f, motion.spec(300)) }
        }
    }
}

/**
 * Lets a highlight be dragged along a row of [count] equal choices. [onDrag]
 * gets where it is, in choices, and null once the finger is lifted.
 */
@Composable
fun Modifier.dragToChoose(count: Int, onDrag: (Float?) -> Unit, onPick: (Int) -> Unit): Modifier {
    val drag by rememberUpdatedState(onDrag)
    val pick by rememberUpdatedState(onPick)
    return pointerInput(count) {
        var at = 0f
        fun place(x: Float) {
            at = (x / size.width * count - 0.5f).coerceIn(0f, count - 1f)
            drag(at)
        }
        detectHorizontalDragGestures(
            onDragStart = { place(it.x) },
            onDragEnd = {
                pick(at.roundToInt())
                drag(null)
            },
            onDragCancel = { drag(null) },
            onHorizontalDrag = { change, _ ->
                change.consume()
                place(change.position.x)
            },
        )
    }
}

/** The logo's colours, left to right. */
private val SPINNER_COLORS = listOf(Color(0xFF4FA8E0), Color(0xFF9B50B5), Color(0xFFF0307A))

/** A figure of eight lying on its side, in a box 24 wide and 12 high. */
private fun infinity() = Path().apply {
    moveTo(12f, 6f)
    cubicTo(10f, 3.3f, 8f, 2f, 6f, 2f)
    cubicTo(3.8f, 2f, 2f, 3.8f, 2f, 6f)
    cubicTo(2f, 8.2f, 3.8f, 10f, 6f, 10f)
    cubicTo(8f, 10f, 10f, 8.7f, 12f, 6f)
    cubicTo(14f, 3.3f, 16f, 2f, 18f, 2f)
    cubicTo(20.2f, 2f, 22f, 3.8f, 22f, 6f)
    cubicTo(22f, 8.2f, 20.2f, 10f, 18f, 10f)
    cubicTo(16f, 10f, 14f, 8.7f, 12f, 6f)
    close()
}

/** The loading sign used everywhere: a stroke running round an infinity loop. */
@Composable
fun InfinitySpinner(width: Dp = 30.dp) {
    val motion = LocalMotion.current
    // It keeps turning with animations off: it says that work is going on.
    val turn = if (motion.on) motion.ms(1300) else 1300
    val path = remember { infinity() }
    val length = remember(path) { PathMeasure().apply { setPath(path, false) }.length }
    val transition = rememberInfiniteTransition(label = "loading")
    val progress by transition.animateFloat(
        0f,
        1f,
        infiniteRepeatable(tween(turn, easing = LinearEasing), RepeatMode.Restart),
        label = "run",
    )
    Canvas(Modifier.size(width, width / 2)) {
        val unit = size.width / 24f
        val brush = Brush.horizontalGradient(SPINNER_COLORS, startX = 0f, endX = 24f)
        scale(unit, unit, pivot = Offset.Zero) {
            drawPath(path, brush, alpha = 0.22f, style = Stroke(2.4f))
            val dash = PathEffect.dashPathEffect(
                floatArrayOf(length * 0.38f, length * 0.62f),
                length * (1f - progress),
            )
            drawPath(path, brush, style = Stroke(2.4f, cap = StrokeCap.Round, pathEffect = dash))
        }
    }
}
