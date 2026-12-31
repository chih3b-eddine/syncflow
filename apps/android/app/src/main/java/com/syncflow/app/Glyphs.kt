package com.syncflow.app

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.addPathNodes
import androidx.compose.ui.unit.dp

/** The line icons of the design, drawn on a 24 x 24 grid. */
object Glyphs {
    val rules = line("M4 8h15M15 4l4 4-4 4M20 16H5M9 12l-4 4 4 4", 2f)
    val shrink = line("M20 4l-6 6M14 5v5h5M4 20l6-6M5 14h5v5", 2f)
    val devices =
        line(
            "M5 5h9a2 2 0 0 1 2 2v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z M2 19h12 M18 9h3a1 1 0 0 1 1 1v9a1 1 0 0 1-1 1h-3a1 1 0 0 1-1-1v-9a1 1 0 0 1 1-1z",
        )
    val folder = line("M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z")
    val copies =
        line("M11 8h6a3 3 0 0 1 3 3v6a3 3 0 0 1-3 3h-6a3 3 0 0 1-3-3v-6a3 3 0 0 1 3-3z M16 4H7a3 3 0 0 0-3 3v9")
    val stats = line("M5 20v-7M12 20V5M19 20v-10")
    val plus = line("M12 5v14M5 12h14", 2.4f)
    val settings =
        line(
            "M5 12a7 7 0 1 0 14 0a7 7 0 1 0-14 0 M9 12a3 3 0 1 0 6 0a3 3 0 1 0-6 0 M12 2v3M12 19v3M4.9 4.9L7 7M17 17l2.1 2.1M2 12h3M19 12h3M4.9 19.1L7 17M17 7l2.1-2.1",
        )
    val phone = line("M10 2h4a3 3 0 0 1 3 3v14a3 3 0 0 1-3 3h-4a3 3 0 0 1-3-3V5a3 3 0 0 1 3-3z M11 18h2")
    val computer = line("M6 5h12a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H6a2 2 0 0 1-2-2V7a2 2 0 0 1 2-2z M2 19h20")
    val drive = line("M6 7h12a3 3 0 0 1 3 3v4a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3v-4a3 3 0 0 1 3-3z M7 12h.01M11 12h6")
    val refresh = line("M20 12a8 8 0 1 1-2.3-5.7L20 8.5M20 4v4.5h-4.5", 2.2f)
    val sync = line("M20 11a8 8 0 0 0-14-4L4 9M4 4v5h5M4 13a8 8 0 0 0 14 4l2-2M20 20v-5h-5", 2.2f)
    val more = line("M5 12h.01M12 12h.01M19 12h.01", 3.4f)
    val close = line("M6 6l12 12M18 6L6 18")
    val file = line("M7 3h7l5 5v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2z M14 3v5h5")

    val image =
        line(
            "M6 4h12a3 3 0 0 1 3 3v10a3 3 0 0 1-3 3H6a3 3 0 0 1-3-3V7a3 3 0 0 1 3-3z M7.5 10a1.5 1.5 0 1 0 3 0a1.5 1.5 0 1 0-3 0 M4 18l5-5 4 4 3-3 4 4",
        )
    val music = line("M9 18V5l11-2v13 M3 18a3 3 0 1 0 6 0a3 3 0 1 0-6 0 M14 16a3 3 0 1 0 6 0a3 3 0 1 0-6 0")
    val play = line("M8 5l11 7-11 7z", 2.2f)
    val pause = line("M8 5v14M16 5v14", 3.4f)
    val filter = line("M4 5h16l-6 8v6l-4-2v-4z")
    val sort = line("M8 4v16M4 16l4 4 4-4M16 20V4M12 8l4-4 4 4")

    private fun line(path: String, width: Float = 1.8f): ImageVector = ImageVector.Builder(
        defaultWidth = 24.dp,
        defaultHeight = 24.dp,
        viewportWidth = 24f,
        viewportHeight = 24f,
    ).addPath(
        pathData = addPathNodes(path),
        // Icons are tinted where they are shown.
        stroke = SolidColor(Color.White),
        strokeLineWidth = width,
        strokeLineCap = StrokeCap.Round,
        strokeLineJoin = StrokeJoin.Round,
    ).build()
}
