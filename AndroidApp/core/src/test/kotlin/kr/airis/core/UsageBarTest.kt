package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class UsageBarTest {
    @Test fun barsTakeTheHighestLimitAndDropFailures() {
        val cards = listOf(
            UsageCard(Engine.CLAUDE, "Claude", null, null, listOf(
                UsageRow("5시간", 94.0, "94% 사용", UsageLevel.WARN, null),
                UsageRow("주간", 23.0, "23% 사용", UsageLevel.NORMAL, null),
            )),
            UsageCard(Engine.CODEX, "Codex", null, "로그인이 필요합니다.", emptyList()),
        )
        val bars = usageBars(UsageState.Ready(cards))
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX, Engine.GROK), bars.map { it.engine })
        assertEquals(94.0, bars[0].percent!!, 0.001)
        assertNull(bars[1].percent)
        assertNull(bars[2].percent)
        assertNull(usageBars(UsageState.Loading)[0].percent)
    }
}
