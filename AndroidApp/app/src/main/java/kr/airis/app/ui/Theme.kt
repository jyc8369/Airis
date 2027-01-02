package kr.airis.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kr.airis.core.Engine

val Bg = Color(0xFF191919)
val Surface1 = Color(0xFF222224)
val Surface2 = Color(0xFF2B2B2E)
val Line = Color(0xFF37373B)
val Dim = Color(0xFF8E8E93)
val Ink = Color(0xFFEDEDEF)
/** Body text in chat replies and docs: a step dimmer than Ink so bold and headings stand out, even with Korean fonts. */
val BodyInk = Color(0xFFC9C9CF)
/** Bold text and headings. */
val Emphasis = Color.White
val ErrorRed = Color(0xFFFF6B6B)

val Engine.color
    get() = when (this) {
        Engine.CLAUDE -> Color(0xFFE8894A)
        Engine.CODEX -> Color(0xFFFFFFFF)
    }

@Composable
fun EngineDot(engine: Engine, modifier: Modifier = Modifier) {
    Box(modifier.size(9.dp).clip(CircleShape).background(engine.color))
}

// Material's default letter spacing pulls Korean text apart, so every style uses none.
private fun style(size: Int, line: Int, weight: FontWeight = FontWeight.Normal) =
    TextStyle(fontSize = size.sp, lineHeight = line.sp, letterSpacing = 0.sp, fontWeight = weight)

private val type = Typography(
    headlineSmall = style(22, 30, FontWeight.SemiBold),
    titleLarge = style(20, 28, FontWeight.SemiBold),
    titleMedium = style(16, 23, FontWeight.Medium),
    titleSmall = style(14, 20, FontWeight.Medium),
    bodyLarge = style(16, 25),
    bodyMedium = style(14, 21),
    bodySmall = style(12, 17),
    labelLarge = style(14, 20, FontWeight.Medium),
    labelMedium = style(12, 16, FontWeight.Medium),
    labelSmall = style(11, 15),
)

@Composable
fun AirisTheme(content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = darkColorScheme(
            primary = Ink, onPrimary = Color.Black,
            primaryContainer = Surface2, onPrimaryContainer = Ink,
            secondaryContainer = Surface2, onSecondaryContainer = Ink,
            background = Bg, onBackground = Ink,
            surface = Bg, onSurface = Ink, onSurfaceVariant = Dim,
            surfaceVariant = Surface2,
            surfaceContainerLowest = Bg, surfaceContainerLow = Surface1,
            surfaceContainer = Surface1, surfaceContainerHigh = Surface1, surfaceContainerHighest = Surface2,
            outline = Line, outlineVariant = Line, error = ErrorRed,
        ),
        typography = type,
        shapes = Shapes(
            extraSmall = RoundedCornerShape(10.dp), small = RoundedCornerShape(12.dp),
            medium = RoundedCornerShape(16.dp), large = RoundedCornerShape(20.dp),
            extraLarge = RoundedCornerShape(28.dp),
        ),
        content = content,
    )
}
