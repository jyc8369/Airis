package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Test

class TableWidthTest {
    @Test fun wideCharactersCountDouble() {
        assertEquals(56, naturalColumnWidth(listOf("a")))
        assertEquals(26 + 8 * 20, naturalColumnWidth(listOf("a".repeat(20))))
        assertEquals(260, naturalColumnWidth(listOf("가".repeat(100))))
    }

    @Test fun narrowTablesFillTheWidth() {
        assertEquals(listOf(200, 400), tableColumnWidths(listOf(100, 200), 600))
        assertEquals(listOf(100, 200), tableColumnWidths(listOf(100, 200), 150))
        val widths = tableColumnWidths(listOf(56, 56, 56), 400)
        assertEquals(400, widths.sum())
        assertEquals(listOf(133, 133, 134), widths)
    }

    @Test fun emptyInputsPassThrough() {
        assertEquals(emptyList<Int>(), tableColumnWidths(emptyList(), 300))
        assertEquals(listOf(0), tableColumnWidths(listOf(0), 300))
    }
}
