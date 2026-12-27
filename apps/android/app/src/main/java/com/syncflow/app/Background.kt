package com.syncflow.app

import android.os.Build
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.blur
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.drawscope.DrawScope
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.graphics.drawscope.clipPath
import androidx.compose.ui.unit.dp
import kotlin.math.PI
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin

/**
 * Seconds of movement so far, advancing at about 30 frames a second. Frames
 * stop by themselves while the app is off screen.
 */
@Composable
private fun rememberClock(moving: Boolean, rate: Float): State<Float> {
    val seconds = remember { mutableStateOf(0f) }
    LaunchedEffect(moving, rate) {
        if (!moving) return@LaunchedEffect
        var last = -1L
        while (true) {
            withFrameNanos { now ->
                if (last < 0) {
                    last = now
                } else if (now - last >= 30_000_000L) {
                    seconds.value += minOf((now - last) / 1e9f, 0.1f) * rate
                    last = now
                }
            }
        }
    }
    return seconds
}

/** The shapes behind the glass, as chosen in Settings. */
@Composable
fun MovingBackground() {
    val look = LocalLook.current
    if (look.style == BackgroundStyle.SIMPLE) return
    val palette = LocalPalette.current
    val motion = LocalMotion.current
    val clock = rememberClock(look.style == BackgroundStyle.DYNAMIC && motion.on, motion.rate)
    // A still picture is always the same one, not wherever the movement stopped.
    val time = { if (look.style == BackgroundStyle.STATIC) 0f else clock.value }
    when (look.shape) {
        ShapeKind.CIRCLES -> Canvas(Modifier.fillMaxSize()) { circles(palette, time()) }
        ShapeKind.LIQUID -> Canvas(Modifier.fillMaxSize()) { liquid(palette.dark, time()) }
        ShapeKind.WAVES -> {
            val buffers = remember { WaveBuffers() }
            // Older phones cannot blur; wider faint strokes soften them instead.
            val soft = Build.VERSION.SDK_INT < 31
            val still = look.style == BackgroundStyle.STATIC
            Canvas(Modifier.fillMaxSize().blur(2.6.dp)) { waves(buffers, palette.dark, time(), still, soft) }
        }
    }
}

private fun DrawScope.circles(palette: Palette, time: Float) {
    // There and back in 28 seconds, slowing at both ends.
    val drift = (1f - cos(time / 14f * PI.toFloat())) / 2f
    val width = size.width
    val height = size.height
    val centers = listOf(
        Offset(width * (0.05f + 0.25f * drift), height * (0.20f - 0.07f * drift)),
        Offset(width * (1.00f - 0.30f * drift), height * (0.50f + 0.10f * drift)),
        Offset(width * (0.45f + 0.20f * drift), height * (1.00f - 0.12f * drift)),
    )
    val radii = listOf(0.62f, 0.55f, 0.66f)
    centers.forEachIndexed { index, center ->
        val radius = minOf(width, height) * radii[index] * (1f + 0.15f * drift)
        val color = palette.shapes[index]
        drawCircle(
            Brush.radialGradient(listOf(color.copy(alpha = 0.65f), color.copy(alpha = 0f)), center, radius),
            radius,
            center,
        )
    }
}

/** A smooth closed curve through the middle of each step of an outline. */
private fun Path.addSmooth(points: FloatArray, scale: Float, left: Float) {
    val count = points.size / 2
    fun x(i: Int) = points[(i % count) * 2] * scale + left
    fun y(i: Int) = points[(i % count) * 2 + 1] * scale
    moveTo((x(0) + x(1)) / 2, (y(0) + y(1)) / 2)
    for (i in 1..count) {
        quadraticTo(x(i), y(i), (x(i) + x(i + 1)) / 2, (y(i) + y(i + 1)) / 2)
    }
    close()
}

private fun DrawScope.liquid(dark: Boolean, time: Float) {
    // Fill the screen with the 390 by 844 design, centred.
    val scale = max(size.width / 390f, size.height / 844f)
    val left = (size.width - 390f * scale) / 2f
    val drops = FloatArray(DROPS.size * 3)
    DROPS.forEachIndexed { index, drop -> drop.place(time, drops, index * 3) }
    val path = Path()
    outlines(drops, 390f, 844f, 9f).forEach { path.addSmooth(it, scale, left) }

    val body = if (dark) Color(0xFF6E727B) else Color(0xFF9AA1B4)
    drawPath(path, body, alpha = 0.29f)
    // Light from the upper left: a shine inside each drop and a bright rim.
    clipPath(path) {
        for (i in DROPS.indices) {
            val radius = drops[i * 3 + 2] * scale
            val center = Offset(
                drops[i * 3] * scale + left - radius * 0.34f,
                drops[i * 3 + 1] * scale - radius * 0.38f,
            )
            drawCircle(
                Brush.radialGradient(
                    listOf(Color.White.copy(alpha = if (dark) 0.22f else 0.55f), Color.Transparent),
                    center,
                    radius * 0.6f,
                ),
                radius * 0.6f,
                center,
            )
        }
    }
    val rim = Brush.linearGradient(
        listOf(Color.White.copy(alpha = if (dark) 0.34f else 0.9f), Color.White.copy(alpha = 0.04f)),
    )
    drawPath(path, rim, style = Stroke(2.dp.toPx()))
}

/** Reused between frames. */
private class WaveBuffers {
    val upper = FloatArray(Waves.x.size)
    val lower = FloatArray(Waves.x.size)
    val body = Path()
    val lines = Path()
    val px = FloatArray(Waves.x.size)
    val py = FloatArray(Waves.x.size)
}

/** The tumble of the whole sheet: tilt up, tilt across, turn and zoom. */
private val TUMBLE = arrayOf(
    floatArrayOf(0f, 0f, -12f, 1f),
    floatArrayOf(28f, -14f, 78f, 1.35f),
    floatArrayOf(-10f, 26f, 168f, 0.95f),
    floatArrayOf(-24f, -10f, 258f, 1.5f),
    floatArrayOf(0f, 0f, 348f, 1f),
)

private fun DrawScope.waves(buffers: WaveBuffers, dark: Boolean, time: Float, still: Boolean, soft: Boolean) {
    val turns = (time / 150f) % 1f * 4f
    val leg = turns.toInt().coerceIn(0, 3)
    val t = turns - leg
    val eased = t * t * (3f - 2f * t)
    fun pose(k: Int) = TUMBLE[leg][k] + (TUMBLE[leg + 1][k] - TUMBLE[leg][k]) * eased
    val turn = (if (still) -12f else pose(2)) * PI.toFloat() / 180f
    val zoom = if (still) 1.1f else pose(3)
    val tall = cos((if (still) 0f else pose(0)) * PI.toFloat() / 180f)
    val wide = cos((if (still) 0f else pose(1)) * PI.toFloat() / 180f)
    // The design is 1300 units of an 844 high screen for 1200 of drawing.
    val unit = max(size.width, size.height) * (1300f / 844f) / 1200f * zoom
    val c = cos(turn)
    val s = sin(turn)
    val ink = if (dark) Color.White else Color(0xFF2C3148)

    fun project(x: Float, y: Float, i: Int) {
        val dx = x - 600f
        val dy = y - 600f
        buffers.px[i] = size.width / 2f + (dx * c - dy * s) * wide * unit
        buffers.py[i] = size.height / 2f + (dx * s + dy * c) * tall * unit
    }
    fun Path.run(y: FloatArray, backwards: Boolean, move: Boolean) {
        for (k in Waves.x.indices) {
            val i = if (backwards) Waves.x.size - 1 - k else k
            project(Waves.x[i], y[i], i)
            if (k == 0 && move) moveTo(buffers.px[i], buffers.py[i]) else lineTo(buffers.px[i], buffers.py[i])
        }
    }

    val shade = Brush.linearGradient(
        0f to ink.copy(alpha = 0.02f),
        0.3f to ink.copy(alpha = 0.34f),
        0.55f to ink.copy(alpha = 0.05f),
        0.8f to ink.copy(alpha = 0.26f),
        1f to ink.copy(alpha = 0.02f),
    )
    for (r in 0 until Waves.RIBBONS) {
        Waves.edges(r, Waves.bodyPhase(r, time), buffers.upper, buffers.lower)
        buffers.body.reset()
        buffers.body.run(buffers.upper, backwards = false, move = true)
        buffers.body.run(buffers.lower, backwards = true, move = false)
        buffers.body.close()
        drawPath(buffers.body, shade, alpha = 0.82f)
        for (n in 0 until Waves.GROUPS) {
            buffers.lines.reset()
            for (m in 0 until 3) {
                Waves.line(r, Waves.across(n, m), Waves.groupPhase(r, n, time), Waves.lag(r, n), buffers.upper)
                buffers.lines.run(buffers.upper, backwards = false, move = true)
            }
            val alpha = Waves.alpha(r, n) * 0.82f
            val width = Waves.width(n) * unit
            if (soft) drawPath(buffers.lines, ink, alpha * 0.3f, Stroke(width * 3f, cap = StrokeCap.Round))
            drawPath(buffers.lines, ink, alpha, Stroke(width, cap = StrokeCap.Round))
        }
    }
}
