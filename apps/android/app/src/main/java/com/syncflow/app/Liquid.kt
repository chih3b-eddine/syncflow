package com.syncflow.app

import kotlin.math.floor
import kotlin.math.max
import kotlin.math.min

/** One drop: where it rests, and the two places it wanders to. */
class Drop(
    val x: Float,
    val y: Float,
    val r: Float,
    val seconds: Float,
    val delay: Float,
    val ax: Float,
    val ay: Float,
    val asize: Float,
    val bx: Float,
    val by: Float,
    val bsize: Float,
) {
    /** Where it is at [time], written into [out] as x, y, radius. */
    fun place(time: Float, out: FloatArray, at: Int) {
        val turns = (time + delay) / seconds
        val phase = (turns - floor(turns)) * 3f
        val leg = phase.toInt().coerceIn(0, 2)
        val t = phase - leg
        val eased = t * t * (3f - 2f * t)
        fun between(a: Float, b: Float) = a + (b - a) * eased
        val dx = when (leg) { 0 -> between(0f, ax); 1 -> between(ax, bx); else -> between(bx, 0f) }
        val dy = when (leg) { 0 -> between(0f, ay); 1 -> between(ay, by); else -> between(by, 0f) }
        val size = when (leg) { 0 -> between(1f, asize); 1 -> between(asize, bsize); else -> between(bsize, 1f) }
        out[at] = x + dx
        out[at + 1] = y + dy
        out[at + 2] = r * size * SLIMMER
    }
}

/** Drawn for a tall screen 390 wide and 844 high. */
val DROPS = listOf(
    Drop(60f, 130f, 92f, 23f, 0f, 150f, 120f, 1.15f, 40f, 300f, 0.8f),
    Drop(300f, 210f, 70f, 31f, 0f, -170f, 90f, 0.9f, -60f, -150f, 1.25f),
    Drop(130f, 430f, 108f, 27f, 0f, 130f, -150f, 0.75f, -60f, 170f, 1.1f),
    Drop(330f, 520f, 86f, 21f, 0f, -200f, -80f, 1.2f, -40f, 190f, 0.7f),
    Drop(70f, 690f, 96f, 35f, 0f, 190f, -120f, 0.8f, 90f, -330f, 1.05f),
    Drop(280f, 760f, 118f, 29f, 0f, -150f, -190f, 0.85f, 70f, -90f, 0.65f),
    Drop(200f, 300f, 46f, 19f, 0f, -130f, 200f, 1.5f, 150f, 120f, 0.9f),
    Drop(220f, 620f, 54f, 25f, 0f, 100f, -250f, 1.3f, -170f, 30f, 0.8f),
    Drop(20f, 330f, 60f, 33f, 0f, 250f, 40f, 1.1f, 60f, 260f, 1.4f),
)

/** Keeps the drops apart often enough to be seen meeting and parting. */
private const val SLIMMER = 0.76f

/** Cells past each side, so that drops leave the screen round, not cut flat. */
private const val MARGIN = 10

/** A drop's pull reaches this many radii, which is how far two of them join. */
private const val REACH = 1.4f
private const val SURFACE = 0.2399f // the pull at exactly one radius

/**
 * The outlines of the merged [drops] (x, y, radius, repeated) over a sheet
 * [width] by [height], found with marching squares on cells of [cell]. Each
 * outline is a closed run of x, y pairs.
 */
fun outlines(drops: FloatArray, width: Float, height: Float, cell: Float): List<FloatArray> {
    val columns = (width / cell).toInt() + 2 * MARGIN + 2
    val rows = (height / cell).toInt() + 2 * MARGIN + 2
    val field = FloatArray(columns * rows)
    var i = 0
    while (i < drops.size) {
        val x = drops[i]
        val y = drops[i + 1]
        val reach = drops[i + 2] * REACH
        // The border stays empty, so every outline closes.
        val left = max(1, ((x - reach) / cell).toInt() + MARGIN)
        val right = min(columns - 2, ((x + reach) / cell).toInt() + MARGIN + 1)
        val top = max(1, ((y - reach) / cell).toInt() + MARGIN)
        val bottom = min(rows - 2, ((y + reach) / cell).toInt() + MARGIN + 1)
        for (row in top..bottom) {
            for (column in left..right) {
                val dx = (column - MARGIN) * cell - x
                val dy = (row - MARGIN) * cell - y
                val near = 1f - (dx * dx + dy * dy) / (reach * reach)
                if (near > 0f) field[row * columns + column] += near * near
            }
        }
        i += 3
    }

    // Edges are numbered twice their first corner: even across, odd down.
    val next = IntArray(columns * rows * 2) { -1 }
    fun link(from: Int, to: Int) {
        next[from] = to
    }
    for (row in 0 until rows - 1) {
        for (column in 0 until columns - 1) {
            val corner = row * columns + column
            var inside = 0
            if (field[corner] > SURFACE) inside += 1
            if (field[corner + 1] > SURFACE) inside += 2
            if (field[corner + columns + 1] > SURFACE) inside += 4
            if (field[corner + columns] > SURFACE) inside += 8
            val top = corner * 2
            val right = (corner + 1) * 2 + 1
            val bottom = (corner + columns) * 2
            val left = corner * 2 + 1
            when (inside) {
                1 -> link(left, top)
                2 -> link(top, right)
                3 -> link(left, right)
                4 -> link(right, bottom)
                5 -> { link(left, top); link(right, bottom) }
                6 -> link(top, bottom)
                7 -> link(left, bottom)
                8 -> link(bottom, left)
                9 -> link(bottom, top)
                10 -> { link(top, right); link(bottom, left) }
                11 -> link(bottom, right)
                12 -> link(right, left)
                13 -> link(right, top)
                14 -> link(top, left)
            }
        }
    }

    val loops = mutableListOf<FloatArray>()
    val points = ArrayList<Float>()
    for (start in next.indices) {
        var edge = start
        points.clear()
        while (next[edge] >= 0) {
            val corner = edge / 2
            val other = if (edge % 2 == 0) corner + 1 else corner + columns
            val along = ((SURFACE - field[corner]) / (field[other] - field[corner])).coerceIn(0f, 1f)
            val x = (corner % columns - MARGIN + if (edge % 2 == 0) along else 0f) * cell
            val y = (corner / columns - MARGIN + if (edge % 2 == 0) 0f else along) * cell
            points.add(x)
            points.add(y)
            val following = next[edge]
            next[edge] = -1
            edge = following
        }
        if (points.size >= 6) loops.add(points.toFloatArray())
    }
    return loops
}
