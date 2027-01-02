package kr.airis.app

import androidx.activity.ComponentActivity
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.unit.dp
import kr.airis.app.ui.AirisTheme
import kr.airis.app.ui.Markdown
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import org.robolectric.annotation.GraphicsMode

/** A row of a table grows to its tallest wrapped cell: the next row starts below the wrapped text. */
@RunWith(RobolectricTestRunner::class)
@GraphicsMode(GraphicsMode.Mode.NATIVE)
@Config(sdk = [36], qualifiers = "ko-rKR-w400dp-h860dp-xhdpi", application = android.app.Application::class)
class TableLayoutTest {
    @get:Rule val rule = createAndroidComposeRule<ComponentActivity>()

    private val long = "이 문장은 두 번째 열에 들어가는 긴 한국어 설명입니다. 좁은 열에서 여러 줄로 줄바꿈되어야 하며 다음 행과 겹치면 안 됩니다."

    @Test fun wrappedCellPushesTheNextRowDown() {
        val markdown = "| 항목 | 설명 |\n| --- | --- |\n| 가 | $long |\n| 나 | 짧음 |"
        rule.setContent {
            AirisTheme {
                Surface(color = Color.Black) {
                    Markdown(markdown)
                }
            }
        }
        val wrapped = rule.onNodeWithText(long).fetchSemanticsNode().boundsInRoot
        val next = rule.onNodeWithText("짧음").fetchSemanticsNode().boundsInRoot
        val lineHeight = 20.dp.value * 2
        // The long text spans several lines, so it is taller than one line.
        assertTrue("wrapped cell should be multi-line: ${wrapped.height}", wrapped.height > lineHeight)
        // The next row's cell starts at or below the bottom of the wrapped cell (no overlap).
        assertTrue("row overlaps: next top ${next.top} < wrapped bottom ${wrapped.bottom}", next.top >= wrapped.bottom - 1f)
    }
}
