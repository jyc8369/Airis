package kr.airis.core

import org.junit.Assert.*
import org.junit.Test

class ParityTest {
    @Test fun queueAndWorkEventsDecode() {
        val info = json.decodeFromString<Conversation>("""{"id":1,"engine":"codex","queued":[{"id":"q","text":"next"}],"queue_paused":true}""")
        assertTrue(info.queuePaused)
        assertEquals("next", info.queued.single().text)
        val event = parseEvent("""{"type":"work","n":1,"id":1,"index":0,"item":{"id":"w","kind":"command","title":"test"}}""")!!
        val state = ChatState(id = 1, loaded = true).apply(event, 1)
        assertEquals("test", state.work[0]?.title)
        val updated = parseEvent("""{"type":"work","n":2,"id":1,"index":0,"item":{"id":"w","kind":"command","title":"test","ok":true}}""")!!
        assertEquals(true, state.apply(updated, 2).work[0]?.ok)
    }

    @Test fun dashboardValuesDecode() {
        val block = json.decodeFromString<DashboardBlock>("""{"title":"Trend","kind":"line","x":0,"y":0,"w":6,"h":2,"value":[[10,3],[20,4.5]],"updated_at":100,"stale_after_ms":1000}""")
        assertEquals(listOf(10L to 3.0, 20L to 4.5), block.points)
        assertFalse(block.isStale(1099))
        assertTrue(block.isStale(1100))
    }
}
