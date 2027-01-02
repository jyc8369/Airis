package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ContextTest {
    @Test fun percentAndLevelNeedAWindow() {
        val known = ContextUsage(used = 84_000, window = 200_000)
        assertEquals(42.0, contextPercent(known)!!, 0.001)
        assertEquals(ContextLevel.NORMAL, contextLevel(contextPercent(known)))
        assertEquals(ContextLevel.NORMAL, contextLevel(79.9))
        assertEquals(ContextLevel.WARN, contextLevel(80.0))
        assertEquals(ContextLevel.WARN, contextLevel(94.9))
        assertEquals(ContextLevel.DANGER, contextLevel(95.0))
        assertEquals(0f, contextFraction(null))
        assertEquals(0.5f, contextFraction(50.0))
        assertEquals(1f, contextFraction(140.0))
        assertNull(contextPercent(ContextUsage(used = 10)))
        assertNull(contextRemaining(ContextUsage(used = 10)))
        assertEquals(116_000L, contextRemaining(known))
        assertNull(contextPercent(null))
    }

    @Test fun compactOnlyForClaude() {
        assertTrue(canCompact(Engine.CLAUDE))
        assertFalse(canCompact(Engine.CODEX))
        assertFalse(canCompact(Engine.GROK))
    }

    @Test fun agentsLineShowsOnlyWhatTheServerSent() {
        assertNull(agentsLine(emptyList()))
        val running = Agent("a", "자료 조사", AgentState.RUNNING, started = 0)
        val done = Agent("b", "용어 정리", AgentState.DONE, started = 0, ended = 100_000)
        assertEquals("1 sub-agents running", agentsLine(listOf(running, done)))
        assertEquals("1 sub-agents", agentsLine(listOf(done)))
        assertEquals(288L, agentElapsedSeconds(running, 288_000))
        assertEquals("4m 48s", durationText(288))
        assertEquals("30s", durationText(30))
    }

    @Test fun archivedStayApart() {
        val list = listOf(
            Conversation(1, "a", Engine.CLAUDE, state = RunState.RUNNING, updated = 3),
            Conversation(2, "b", Engine.CODEX, updated = 2, archived = true),
            Conversation(3, "c", Engine.GROK, updated = 1),
        )
        val (active, recent, archived) = partitionConversations(list)
        assertEquals(listOf(1L), active.map { it.id })
        assertEquals(listOf(3L), recent.map { it.id })
        assertEquals(listOf(2L), archived.map { it.id })
    }
}
