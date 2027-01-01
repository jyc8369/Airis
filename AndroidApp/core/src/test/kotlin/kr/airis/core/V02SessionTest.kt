package kr.airis.core

import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.Executors
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.asCoroutineDispatcher
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.first
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeout
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class V02SessionTest {
    private val relay = FakeRelay()
    private val dispatcher = Executors.newSingleThreadExecutor().asCoroutineDispatcher()
    private val scope = CoroutineScope(SupervisorJob() + dispatcher)
    private val session = RelaySession(scope) { _, _ -> }

    private val idle = """{"id":1,"title":"t","engine":"claude","state":"idle","updated":1}"""

    @After fun tearDown() {
        scope.cancel()
        dispatcher.close()
        relay.close()
    }

    private suspend fun main(block: () -> Unit) = withContext(dispatcher) { block() }
    private suspend fun await(check: (AppState) -> Boolean) = withTimeout(8000) { session.state.first(check) }
    private suspend fun until(check: () -> Boolean) = withTimeout(8000) { while (!check()) delay(10) }

    private suspend fun online() {
        relay.list = "[$idle]"
        relay.snapshots[1] = """{"info":$idle,"entries":[],"partial":"","status":null,"cursor":0}"""
        main {
            session.configure(ServerConfig(relay.url))
            session.setWanted(true, 60)
        }
        await { it.listLoaded && it.link == Link.ONLINE }
        main { session.open(1) }
        await { it.chat?.loaded == true }
    }

    @Test fun renameSendsTrimmedTitleAndArchiveMovesTheRow() = runBlocking {
        online()
        main { session.rename(1, "  새 이름  ") }
        await { it.conversations.firstOrNull()?.title == "새 이름" }
        assertTrue(relay.bodies.any { it.contains("\"title\":\"새 이름\"") })

        main { session.rename(1, "   ") }
        main { session.setArchived(1, true) }
        await { it.conversations.first().archived }
        assertTrue(session.state.value.chat?.info?.archived == true)
    }

    @Test fun compactRefusedByServerShowsNotice() = runBlocking {
        online()
        relay.compactStatus = 400
        main { session.compact(1) }
        await { it.notice != null }
        assertEquals("작업 중에는 압축할 수 없습니다.", session.state.value.notice)
    }

    @Test fun attachmentsAreUploadedThenNamed() = runBlocking {
        online()
        val done = CopyOnWriteArrayList<Boolean>()
        val files = listOf(OutgoingFile("회의록.pdf", "PDF!".toByteArray()), OutgoingFile("a.txt", byteArrayOf(1)))
        main { session.send(1, "봐 줘", files) { done += it } }
        until { done.isNotEmpty() }
        assertEquals(listOf(true), done.toList())
        assertEquals(listOf("회의록.pdf", "a.txt"), relay.uploadNames.toList())
        val message = relay.bodies.last()
        assertTrue(message.contains("\"attachments\":[\"${relay.uploads.keys.sorted()[0]}\""))
    }

    @Test fun tooManyFilesAreRefusedBeforeAnyRequest() = runBlocking {
        online()
        val before = relay.requests.size
        val done = CopyOnWriteArrayList<Boolean>()
        val files = List(11) { OutgoingFile("f$it.txt", byteArrayOf(1)) }
        main { session.send(1, "", files) { done += it } }
        await { it.notice != null }
        assertEquals("You can attach up to 10 files at once.", session.state.value.notice)
        assertEquals(listOf(false), done.toList())
        assertEquals(before, relay.requests.size)
        assertFalse(relay.requests.any { it.startsWith("POST /v1/attachments") })
    }

    @Test fun downloadReturnsTheUploadedBytes() = runBlocking {
        online()
        main { session.send(1, "", listOf(OutgoingFile("x.bin", byteArrayOf(7, 8)))) }
        until { relay.uploads.isNotEmpty() }
        val id = relay.uploads.keys.first()
        val bytes = withTimeout(8000) { session.attachmentBytes(id) }
        assertEquals(listOf<Byte>(7, 8), bytes.toList())
        assertNotNull(bytes)
    }

    @Test fun agentListSurvivesTheTurnAndBuildsATree() = runBlocking {
        relay.list = "[$idle]"
        relay.snapshotWithAgents(
            1,
            """[{"id":"a","title":"서버 기능","state":"failed","started":1,"ended":5,"status":"컴파일 오류","parent":null,"model":"opus"},
               {"id":"b","title":"시험","state":"done","started":2,"ended":4,"parent":"a","model":null},
               {"id":"c","title":"문서","state":"done","started":2,"ended":3,"parent":"ghost"}]""",
        )
        main {
            session.configure(ServerConfig(relay.url))
            session.setWanted(true, 60)
        }
        await { it.listLoaded && it.link == Link.ONLINE }
        main { session.open(1) }
        await { it.chat?.loaded == true }
        val agents = session.state.value.chat!!.info!!.agents
        assertEquals(listOf("a", "b", "c"), agents.map { it.id })
        val tree = AgentTree.build(agents)
        assertEquals(listOf("a", "b", "c"), tree.rows.map { it.id })
        assertEquals(listOf(1, 2, 1), tree.rows.map { it.level })
        assertEquals(1, tree.failed)
        assertEquals("opus", agents[0].model)
        assertNull(agents[1].model)
    }
}
