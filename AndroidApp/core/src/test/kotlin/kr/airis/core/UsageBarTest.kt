package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class UsageBarTest {
    @Test fun barsTakeTheHighestLimitAndDropFailures() {
        val cards = listOf(
            UsageCard(Engine.CLAUDE, "Claude", null, null, listOf(
                UsageRow("5-hour", 94.0, "94% used", UsageLevel.WARN, null),
                UsageRow("Weekly", 23.0, "23% used", UsageLevel.NORMAL, null),
            )),
            UsageCard(Engine.CODEX, "Codex", null, "Login required.", emptyList()),
        )
        val bars = usageBars(UsageState.Ready(cards))
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX, Engine.GROK), bars.map { it.engine })
        assertEquals(94.0, bars[0].percent!!, 0.001)
        assertNull(bars[1].percent)
        assertNull(bars[2].percent)
        assertNull(usageBars(UsageState.Loading)[0].percent)
    }
}
