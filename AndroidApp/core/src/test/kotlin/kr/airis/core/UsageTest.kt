package kr.airis.core

import java.io.IOException
import java.time.ZoneId
import java.time.ZonedDateTime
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

    private val seoul = ZoneId.of("Asia/Seoul")

    private fun at(y: Int, mo: Int, d: Int, h: Int, mi: Int, zone: ZoneId = seoul): Long =
        ZonedDateTime.of(y, mo, d, h, mi, 0, 0, zone).toInstant().toEpochMilli()

    @Test fun resetLabelShowsClockAndRemainingTime() {
        val now = at(2027, 1, 1, 20, 31)
        assertEquals("Resets 22:00 · in 1h 29m", resetLabel(now, at(2027, 1, 1, 22, 0), seoul))
        assertEquals("Resets 20:31 · in <1m", resetLabel(now, now + 30_000L, seoul))
        assertEquals("Resets 20:31 · in <1m", resetLabel(now, now + 59_999L, seoul))
        assertEquals("Resets 20:32 · in 1m", resetLabel(now, now + 60_000L, seoul))
        assertEquals("Resets 23:31 · in 3h", resetLabel(now, now + 3 * 3_600_000L, seoul))
        assertEquals("Resets 21:16 · in 45m", resetLabel(now, now + 45 * 60_000L, seoul))
    }

    @Test fun resetLabelAddsDateWhenNotToday() {
        val now = at(2027, 1, 1, 22, 14)
        assertEquals("Resets Jan 8 at 10:14 · in 6d 12h", resetLabel(now, at(2027, 1, 8, 10, 14), seoul))
        assertEquals("Resets Jan 2 at 20:31 · in 22h 17m", resetLabel(now, at(2027, 1, 2, 20, 31), seoul))
        assertEquals("Resets Jan 2 at 20:31 · in 1d", resetLabel(at(2027, 1, 1, 20, 31), at(2027, 1, 2, 20, 31), seoul))
        assertEquals("Resets Jan 2, 2027 at 09:00 · in 2d 23h", resetLabel(at(2026, 12, 30, 10, 0), at(2027, 1, 2, 9, 0), seoul))
        assertEquals("Resets Jan 1, 2028 at 09:00 · in 1d", resetLabel(at(2027, 12, 31, 9, 0), at(2028, 1, 1, 9, 0), seoul))
    }

    @Test fun resetLabelPastTimeSaysResetting() {
        val now = at(2027, 1, 1, 20, 31)
        assertEquals("Resets 20:30 · Resetting…", resetLabel(now, now - 60_000L, seoul))
        assertEquals("Resets 20:31 · Resetting…", resetLabel(now, now, seoul))
    }

    @Test fun resetLabelUsesTheGivenZone() {
        // 22:00 in Seoul is 13:00 UTC on the same day.
        val now = at(2027, 1, 1, 20, 31)
        assertEquals("Resets 13:00 · in 1h 29m", resetLabel(now, at(2027, 1, 1, 22, 0), ZoneId.of("UTC")))
    }

    @Test fun cardsFromResponse() {
        val body = """{"time":1,"providers":[
            {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":1,
             "limits":[{"name":"5시간","used_percent":96.0,"resets_at":${now + 3_600_000L}},{"name":"주간","used_percent":23.4,"resets_at":null}]},
            {"engine":"codex","ok":false,"error":"Login required.","plan":null,"fetched":1,"limits":[]},
            {"engine":"other","ok":true,"error":null,"plan":"Premium","fetched":1,"limits":[{"name":"주간 · Opus","used_percent":150,"resets_at":null}]}
        ]}"""
        val cards = usageCards(json.decodeFromString(UsageResponse.serializer(), body))
        // An engine this app does not know keeps its wire name and gets no engine colour or bar.
        assertEquals(listOf(Engine.CLAUDE, Engine.CODEX, null), cards.map { it.engine })
        assertEquals("other", cards[2].name)
        assertEquals("Claude", cards[0].name)
        assertNull(cards[0].plan)
        assertEquals("5-hour", cards[0].rows[0].name)
        assertEquals("Weekly", cards[0].rows[1].name)
        assertEquals("Weekly · Opus", cards[2].rows[0].name)
        assertEquals("96% used", cards[0].rows[0].percentText)
        assertEquals(UsageLevel.DANGER, cards[0].rows[0].level)
        assertEquals(now + 3_600_000L, cards[0].rows[0].resetsAt)
        assertNull(cards[0].rows[1].resetsAt)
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
            assertEquals(2, ready.cards.size)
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
