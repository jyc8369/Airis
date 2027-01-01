package kr.airis.core

import java.io.IOException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UsageTest {
    private val now = 1_798_329_600_000L // 2026-12-27 09:00 KST

    @Test fun levelsAndPercentText() {
        assertEquals(UsageLevel.NORMAL, usageLevel(79.9))
        assertEquals(UsageLevel.WARN, usageLevel(80.0))
        assertEquals(UsageLevel.WARN, usageLevel(94.9))
        assertEquals(UsageLevel.DANGER, usageLevel(95.0))
        assertEquals("62% used", usagePercentText(61.8))
        assertEquals("100% used", usagePercentText(150.0))
        assertEquals("0% used", usagePercentText(Double.NaN))
    }

    @Test fun resetTextIsPlainEnglish() {
        assertEquals("Resets in 3h 12m", resetText(now, now + 3 * 3_600_000L + 12 * 60_000L))
        assertEquals("Resets in 3h", resetText(now, now + 3 * 3_600_000L))
        assertEquals("Resets in 45m", resetText(now, now + 45 * 60_000L))
        assertEquals("Resets soon", resetText(now, now + 10_000L))
        assertEquals("Resets 12/30 14:00", resetText(now, now + 3 * 86_400_000L + 5 * 3_600_000L))
        assertEquals("Resets 2027/1/3 09:00", resetText(now, now + 7 * 86_400_000L))
    }

    @Test fun cardsFromResponse() {
        val body = """{"time":1,"providers":[
            {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":1,
             "limits":[{"name":"5시간","used_percent":96.0,"resets_at":${now + 3_600_000L}},{"name":"주간","used_percent":23.4,"resets_at":null}]},
            {"engine":"codex","ok":false,"error":"Login required.","plan":null,"fetched":1,"limits":[]},
            {"engine":"grok","ok":true,"error":null,"plan":"Premium","fetched":1,"limits":[{"name":"주간 · Opus","used_percent":150,"resets_at":null}]}
        ]}"""
        val cards = usageCards(json.decodeFromString(UsageResponse.serializer(), body), now)
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX, Engine.GROK), cards.map { it.engine })
        assertEquals("Claude", cards[0].name)
        assertNull(cards[0].plan)
        assertEquals("96% used", cards[0].rows[0].percentText)
        assertEquals(UsageLevel.DANGER, cards[0].rows[0].level)
        assertEquals("Resets in 1h", cards[0].rows[0].reset)
        assertNull(cards[0].rows[1].reset)
        assertEquals("Login required.", cards[1].error)
        assertTrue(cards[1].rows.isEmpty())
        assertEquals("Premium", cards[2].plan)
        assertEquals(100.0, cards[2].rows[0].percent, 0.0)
    }

    @Test fun failuresBecomeStates() {
        assertEquals(UsageState.Old, usageFailure(ApiException(404, "없음")))
        assertEquals(UsageState.Offline, usageFailure(IOException("끊김")))
        assertEquals(UsageState.Failed("거부"), usageFailure(ApiException(401, "거부")))
    }

    @Test fun sessionLoadsUsageAndOldServer(): Unit = runBlocking {
        val relay = FakeRelay()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val session = RelaySession(scope)
            session.configure(ServerConfig(relay.url))
            session.loadUsage(false)
            val ready = withTimeout(8000) { session.state.first { it.usage is UsageState.Ready }.usage } as UsageState.Ready
            assertEquals(3, ready.cards.size)
            assertEquals("94% used", ready.cards[0].rows[0].percentText)
            assertTrue(relay.requests.last().endsWith("/v1/usage"))

            session.loadUsage(true)
            withTimeout(8000) { while (!relay.requests.last().contains("refresh=1")) delay(10) }

            relay.usage = null
            session.loadUsage(false)
            withTimeout(8000) { session.state.first { it.usage == UsageState.Old } }
        } finally {
            scope.cancel()
            relay.close()
        }
    }
}
