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
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX), bars.map { it.engine })
        assertEquals(94.0, bars[0].percent!!, 0.001)
        assertNull(bars[1].percent)
    }

    @Test fun grokHasABarOnlyWhenTheServerReportsIt() {
        val claude = UsageCard(Engine.CLAUDE, "Claude", null, null, listOf(UsageRow("Weekly", 10.0, "10% used", UsageLevel.NORMAL, null)))
        val grok = UsageCard(Engine.GROK, "Grok", null, null, listOf(UsageRow("Weekly", 61.0, "61% used", UsageLevel.NORMAL, null)))
        assertEquals(listOf(Engine.CLAUDE, Engine.GROK), usageBars(UsageState.Ready(listOf(claude, grok))).map { it.engine })
        assertEquals(listOf(Engine.CLAUDE), usageBars(UsageState.Ready(listOf(claude))).map { it.engine })
    }

    @Test fun beforeTheUsageLoadsClaudeAndCodexShowDashes() {
        val bars = usageBars(UsageState.Loading)
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX), bars.map { it.engine })
        assertNull(bars[0].percent)
        assertNull(usageBars(UsageState.Failed("x"))[0].percent)
    }
}
