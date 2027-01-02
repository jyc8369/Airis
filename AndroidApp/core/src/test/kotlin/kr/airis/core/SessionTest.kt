package kr.airis.core

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.async
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.flow.take
import kotlinx.coroutines.flow.toList
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionTest {
    private val relay = FakeRelay()
    private val dispatcher = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val finished = CopyOnWriteArrayList<Pair<Long, Done?>>()
    private val session = RelaySession(scope) { c, d -> finished += c.id to d }

    private val idle = """{"id":1,"title":"t","engine":"claude","state":"idle","updated":1}"""
    private val running = idle.replace("idle", "running")

    @After fun tearDown() {
        scope.cancel()
        dispatcher.close()
        relay.close()
    }

    private suspend fun main(block: () -> Unit) = withContext(dispatcher) { block() }
    private suspend fun await(check: (AppState) -> Boolean) = withTimeout(8000) { session.state.first(check) }
    private suspend fun until(check: () -> Boolean) = withTimeout(8000) { while (!check()) delay(10) }

    private suspend fun connect() = main {
        session.configure(ServerConfig(relay.url))
        session.setWanted(true, 60)
    }

    @Test fun streamsReconnectsAndReportsMissedEnd() = runBlocking {
        relay.list = "[$idle]"
        relay.snapshots[1] = """{"info":$idle,"entries":[],"partial":"","status":null,"cursor":10}"""
        connect()
        await { it.listLoaded && it.link == Link.ONLINE }
        main { session.open(1) }
        await { it.chat?.loaded == true }
        relay.emit("""{"n":9,"id":1,"type":"text","text":"stale"}""")
        relay.emit("""{"n":11,"id":1,"type":"changed","info":$running}""")
        relay.emit("""{"n":12,"id":1,"type":"text","text":"hi"}""")
        await { it.chat?.partial == "hi" && it.anyRunning }

        // The turn ends while we are disconnected.
        relay.list = "[$idle]"
        relay.snapshots[1] =
            """{"info":$idle,"entries":[{"seq":1,"role":"assistant","engine":"claude","text":"hi there","time":1}],"partial":"","cursor":20}"""
        relay.drop()
        await { it.chat?.entries?.size == 1 && !it.anyRunning && it.chat?.partial == "" }
        until { finished.size == 1 }
        assertEquals(1L to null, finished.single())
        assertEquals(listOf(60, 60), relay.pings.toList())
    }

    @Test fun eventsDuringHistoryLoadAreKept() = runBlocking {
        relay.list = "[$running]"
        relay.snapshots[1] = """{"info":$running,"entries":[],"partial":"ab","cursor":5}"""
        connect()
        await { it.listLoaded }
        relay.onHistory = {
            relay.emit("""{"n":5,"id":1,"type":"text","text":"b"}""")
            relay.emit("""{"n":6,"id":1,"type":"text","text":"c"}""")
            Thread.sleep(300)
        }
        main { session.open(1) }
        await { it.chat?.loaded == true && it.chat?.partial == "abc" }
        relay.onHistory = {}
        relay.emit("""{"n":7,"id":1,"type":"done","done":{"ok":true,"text":"abc","context":5}}""")
        await { !it.anyRunning && it.chat?.context == 5L }
        assertEquals(1, finished.size)
    }

    @Test fun sendFailureRestoresStateAndShowsServerMessage() = runBlocking {
        relay.list = "[$idle]"
        relay.sendStatus = 429
        connect()
        await { it.listLoaded }
        val results = CopyOnWriteArrayList<Boolean>()
        main { session.send(1, "안녕 \"x\"", result = results::add) }
        await { it.notice == "밀린 말이 너무 많습니다." && !it.anyRunning }
        until { results.toList() == listOf(false) }
        assertTrue(relay.bodies.contains("""{"text":"안녕 \"x\""}"""))
    }

    @Test fun resetReloadsAndBackoffIsCapped() = runBlocking {
        relay.list = "[$idle]"
        connect()
        await { it.listLoaded }
        relay.list = "[$running]"
        relay.emit("""{"n":0,"id":0,"type":"reset"}""")
        await { it.anyRunning }
        assertEquals(2000L, nextBackoff(1000))
        assertEquals(300_000L, generateSequence(1000L, ::nextBackoff).elementAt(20))
    }

    @Test fun failedHistoryIsRetried() = runBlocking {
        relay.snapshots[1] = """{"info":$idle,"entries":[],"cursor":0}"""
        relay.historyFailures = 1
        connect()
        await { it.link == Link.ONLINE }
        main { session.open(1) }
        await { it.chat?.loaded == true }
        assertEquals(2, relay.requests.count { it == "GET /v1/conversations/1" })
    }

    @Test fun modelListIsOptionalAndLoaded() = runBlocking {
        connect()
        await { it.listLoaded }
        until { relay.requests.any { it == "GET /v1/models" } }
        delay(200)
        assertTrue(session.state.value.models.isEmpty())
        assertEquals(null, session.state.value.notice)
        relay.models = """{"claude":[{"id":"opus","label":"Opus","efforts":["low","high"]}],"codex":[],"other":[1]}"""
        main { session.loadModels() }
        await { it.models[Engine.CLAUDE] == listOf(ModelOption("opus", "Opus", listOf("low", "high"))) }
        assertEquals(emptyList<ModelOption>(), session.state.value.models[Engine.CODEX])
    }

    @Test fun refusedClientStopsRetrying() = runBlocking {
        relay.refuse = true
        connect()
        await { it.link == Link.AUTH_FAILED }
        delay(1500)
        assertEquals(1, relay.requests.count { it == "GET /v1/health" })
        assertEquals(0, relay.requests.count { it.contains("/v1/events") })
    }

    @Test fun apiMismatchBlocksAndLoadsNothing() = runBlocking {
        relay.api = "0.2"
        relay.list = "[$idle]"
        connect()
        await { it.api is ApiStatus.Blocked }
        val blocked = session.state.value.api as ApiStatus.Blocked
        assertEquals(ApiVerdict.Mismatch("0.2", ApiSide.APP_OLDER), blocked.verdict)
        delay(300)
        assertEquals(listOf("GET /v1/health"), relay.requests.filter { it.contains("/v1/") }.take(1))
        assertTrue(relay.requests.none { it.contains("/v1/conversations") || it.contains("/v1/events") || it.contains("/v1/models") || it.contains("/v1/usage") })
        assertTrue(session.state.value.conversations.isEmpty())

        val results = CopyOnWriteArrayList<Boolean>()
        main { session.send(1, "막힘", result = results::add) }
        until { results.toList() == listOf(false) }
        assertTrue(relay.bodies.isEmpty())
    }

    @Test fun missingApiFieldBlocks() = runBlocking {
        relay.api = null
        connect()
        await { it.api is ApiStatus.Blocked }
        assertEquals(ApiVerdict.Mismatch(null, ApiSide.UNKNOWN), (session.state.value.api as ApiStatus.Blocked).verdict)
    }

    @Test fun recheckAfterServerFixUnblocks() = runBlocking {
        relay.api = "0.2"
        relay.list = "[$idle]"
        connect()
        await { it.api is ApiStatus.Blocked }
        relay.api = API_VERSION
        main { session.reconnect() }
        await { it.api == ApiStatus.Ok && it.listLoaded }
        assertEquals(ApiStatus.Ok, session.state.value.api)
    }

    @Test fun networkErrorIsNotAMismatch() = runBlocking {
        main {
            session.configure(ServerConfig("http://127.0.0.1:1"))
            session.setWanted(true, 60)
        }
        await { it.link == Link.OFFLINE }
        assertEquals(ApiStatus.Unchecked, session.state.value.api)
    }

    @Test fun createDeleteAndEngineConflict() = runBlocking {
        relay.list = "[$running]"
        relay.snapshots[9] = """{"info":{"id":9,"engine":"codex","updated":9},"cursor":0}"""
        connect()
        await { it.listLoaded }
        main { session.create(Engine.CODEX, " ", "high") }
        await { it.chat?.id == 9L && it.chat?.loaded == true }
        assertTrue(relay.bodies.contains("""{"engine":"codex","effort":"high"}"""))
        main { session.switchEngine(1, Engine.CODEX, null, null) }
        await { it.notice == "작업 중입니다. 멈춘 뒤에 바꾸세요." }
        main { session.interrupt(1); session.delete(9) }
        await { s -> s.chat == null && s.conversations.none { it.id == 9L } }
        until { relay.requests.any { it.startsWith("POST /v1/conversations/1/interrupt") } }
    }

    @Test fun pingIsSentAndClampedAndKeepAliveLinesAreSkipped() = runBlocking {
        // A fake ping "second" lasts 2 ms here, so several comment lines arrive before the event.
        FakeRelay(pingUnitMs = 2).use { fast ->
            val client = RelayClient(ServerConfig(fast.url))
            for ((asked, sent) in listOf(5 to 20, 90 to 90, 9999 to 600)) {
                val items = withTimeout(8000) {
                    val job = async { client.events(asked).take(2).toList() }
                    until { fast.connected > 0 }
                    delay(150)
                    fast.emit("""{"n":1,"id":1,"type":"turn_started"}""")
                    job.await()
                }
                assertEquals(StreamItem.Open, items[0])
                assertTrue(items[1] is StreamItem.Event)
                assertEquals("GET /v1/events?ping=$sent", fast.requests.last())
                fast.drop()
                until { fast.connected == 0 }
            }
        }
    }
}
