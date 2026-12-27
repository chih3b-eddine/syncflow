package com.syncflow.app

import kotlin.math.pow
import kotlin.math.sin

/**
 * Four ribbons of silk, each a sheaf of fine lines between two curves that
 * fold into each other. Every group of lines has its own shape and pace, so it
 * never moves as one block. Drawn in a square 1200 across.
 */
object Waves {
    const val RIBBONS = 4
    const val GROUPS = 12
    private const val POINTS = 49
    private const val TURN = (2 * Math.PI).toFloat()

    val x = FloatArray(POINTS) { -40f + it * 26.7f }

    private fun curve(x: Float, r: Int, edge: Int, t: Float, lag: Float): Float {
        val base = 120f + r * 215f + edge * (215f - r * 12f)
        val amp = (80f + 28f * edge) * (1f + 0.45f * sin(t + r * 1.7f + edge + lag))
        val phase = r * 1.9f + edge * 1.35f + 0.95f * sin(t + r * 2.3f + edge * 1.1f + lag * 1.4f)
        return base + amp * sin(x / (175f + r * 18f) + phase) + 34f * sin(x / 82f + phase * 2f + lag)
    }

    /** The heights of one line, [u] of the way across the ribbon. */
    fun line(r: Int, u: Float, t: Float, lag: Float, y: FloatArray) {
        val e = u * u * (3f - 2f * u)
        for (i in 0 until POINTS) {
            val at = x[i]
            y[i] = curve(at, r, 0, t, lag) * (1f - e) + curve(at, r, 1, t, lag) * e +
                14f * sin(at / 140f + t + lag * 3f + u * 5f)
        }
    }

    /** The two edges of a ribbon's faint body. */
    fun edges(r: Int, t: Float, upper: FloatArray, lower: FloatArray) {
        line(r, 0f, t, 0f, upper)
        for (i in 0 until POINTS) lower[i] = curve(x[i], r, 1, t, 0.5f)
    }

    fun bodyPhase(r: Int, time: Float) = time / (34f + r * 6f) * TURN

    fun groupPhase(r: Int, n: Int, time: Float) = time / (22f + (n * 7 + r * 5) % 17) * TURN

    fun lag(r: Int, n: Int) = n * 0.27f + r

    fun across(n: Int, m: Int) = (n + m / 3f + 0.1f * sin(n * 3f + m)) / GROUPS

    fun alpha(r: Int, n: Int) = 0.12f + 0.5f * sin(n / 11f * Math.PI.toFloat() * 2.5f + r).pow(2)

    fun width(n: Int) = when (n % 3) { 0 -> 1.6f; 1 -> 1.2f; else -> 2.4f }
}
