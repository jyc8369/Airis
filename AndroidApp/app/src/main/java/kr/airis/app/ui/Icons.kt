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
    val Pencil = icon("M4,20 L8,19 L19,8 L16,5 L5,16 Z")
    val Archive = icon("M4,6 H20 V9 H4 Z M5,9 V19 H19 V9 M10,13 H14")
    val Trash = icon("M5,7 H19 M9,7 V5 H15 V7 M7,7 L8,20 H16 L17,7 M10,11 V16 M14,11 V16")
    val More = icon("M5,12 A1.5,1.5 0 1 0 5.01,12 Z M12,12 A1.5,1.5 0 1 0 12.01,12 Z M19,12 A1.5,1.5 0 1 0 19.01,12 Z", filled = true)
    val Users = icon("M9,11 A3,3 0 1 0 9.01,11 Z M3,19 V18 A4,4 0 0 1 11,18 V19 M15,8 A2.5,2.5 0 0 1 15,13 M17,19 V18 A4,4 0 0 0 15,14.5")
    val Chevron = icon("M9,6 L15,12 L9,18")
    val Close = icon("M6,6 L18,18 M18,6 L6,18")
    val Attach = icon("M8,12 L14,6 A3,3 0 0 1 18,10 L11,17 A2,2 0 0 1 8,14 L14,8")
    val Compact = icon("M4,9 H9 V4 M20,9 H15 V4 M4,15 H9 V20 M20,15 H15 V20")
    val Fork = icon("M7,4 A1.5,1.5 0 1 0 7.01,4 Z M17,4 A1.5,1.5 0 1 0 17.01,4 Z M12,20 A1.5,1.5 0 1 0 12.01,20 Z M7,5.5 V9 A3,3 0 0 0 10,12 H14 A3,3 0 0 1 17,15 V5.5 M12,12 V18.5")
    val File = icon("M7,3 H14 L19,8 V21 H7 Z M14,3 V8 H19")
}
