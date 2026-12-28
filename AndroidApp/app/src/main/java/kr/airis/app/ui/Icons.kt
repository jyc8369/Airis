package kr.airis.app.ui

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathParser
import androidx.compose.ui.unit.dp

private fun icon(path: String, filled: Boolean = false): ImageVector =
    ImageVector.Builder("airis", 24.dp, 24.dp, 24f, 24f).addPath(
        pathData = PathParser().parsePathString(path).toNodes(),
        fill = if (filled) SolidColor(Color.White) else null,
        stroke = if (filled) null else SolidColor(Color.White),
        strokeLineWidth = 2f,
        strokeLineCap = StrokeCap.Round,
        strokeLineJoin = StrokeJoin.Round,
    ).build()

object Icons {
    val Back = icon("M15,5 L8,12 L15,19")
    val Send = icon("M12,19 L12,5 M6,11 L12,5 L18,11")
    val Stop = icon("M8,7 H16 A1,1 0 0 1 17,8 V16 A1,1 0 0 1 16,17 H8 A1,1 0 0 1 7,16 V8 A1,1 0 0 1 8,7 Z", filled = true)
    val Plus = icon("M12,5 V19 M5,12 H19")
    val Settings = icon("M4,7 H14 M18,7 H20 M4,17 H6 M10,17 H20 M16,5 V9 M8,15 V19")
    val Down = icon("M6,10 L12,16 L18,10")
    val Gauge = icon("M4,16 A8,8 0 0 1 20,16 M12,16 L16,10")
    val Refresh = icon("M19,12 A7,7 0 1 1 16.5,6.5 M19,4 V8 H15")
    val Copy = icon("M9,9 H19 V20 H9 Z M5,15 V4 H15")
}
