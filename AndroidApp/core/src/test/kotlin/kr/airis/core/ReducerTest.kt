package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class ReducerTest {
    private val info = Conversation(1, engine = Engine.CLAUDE, state = RunState.RUNNING, updated = 1)
    private fun event(n: Long, body: ServerEvent.Body, id: Long = 1) = ServerEvent(n, id, body)
    private fun entry(seq: Long, role: Role, text: String) = Entry(seq, role, Engine.CLAUDE, text, time = 50)

    @Test fun bufferedEventsAfterCursorAreAppliedOnce() {
        val loading = ChatState(1)
            .apply(event(4, ServerEvent.Body.Text("old")), 100)
            .apply(event(6, ServerEvent.Body.Text(" new")), 100)
            .apply(event(7, ServerEvent.Body.Text("other"), id = 2), 100)
        val state = loading.load(Snapshot(info, listOf(entry(1, Role.USER, "q")), "old", "생각 중", 5), 100)
        assertEquals("old new", state.partial)
        assertEquals(listOf("생각 중"), state.statuses)
        assertEquals(50L, state.runningSince)
        assertEquals(state, state.apply(event(6, ServerEvent.Body.Text("dup")).copy(n = 5), 100))
    }

    @Test fun turnLifecycle() {
        var s = ChatState(1).load(Snapshot(info.copy(state = RunState.IDLE), cursor = 0), 10)
        assertNull(s.runningSince)
        val events = listOf(
            ServerEvent.Body.Message(entry(1, Role.USER, "q")),
            ServerEvent.Body.TurnStarted,
            ServerEvent.Body.Changed(info),
            ServerEvent.Body.Status("읽는 중"),
            ServerEvent.Body.Status("읽는 중"),
            ServerEvent.Body.Text("a"),
            ServerEvent.Body.Text("b"),
        )
        events.forEachIndexed { i, b -> s = s.apply(event(i + 1L, b), 20) }
        assertEquals("ab", s.partial)
        assertEquals(listOf("읽는 중"), s.statuses)
        assertEquals(20L, s.runningSince)
        s = s.apply(event(8, ServerEvent.Body.Message(entry(2, Role.ASSISTANT, "ab"))), 30)
        s = s.apply(event(9, ServerEvent.Body.Finished(Done(model = "m", context = 900))), 30)
        s = s.apply(event(10, ServerEvent.Body.Changed(info.copy(state = RunState.IDLE))), 30)
        assertEquals("", s.partial)
        assertEquals(listOf(1L, 2L), s.entries.map { it.seq })
        assertEquals("m", s.model)
        assertEquals(900L, s.context)
        assertNull(s.runningSince)
        s = s.apply(event(11, ServerEvent.Body.Changed(info.copy(engine = Engine.CODEX, state = RunState.IDLE))), 40)
        assertNull(s.model)
        assertNull(s.context)
    }

    @Test fun listAndFinishDetection() {
        val a = info
        val b = Conversation(2, engine = Engine.CODEX, updated = 5)
        var list = emptyList<Conversation>().upsert(a).upsert(b)
        assertEquals(listOf(2L, 1L), list.map { it.id })
        list = list.apply(event(1, ServerEvent.Body.Changed(a.copy(updated = 9))))
        assertEquals(listOf(1L, 2L), list.map { it.id })
        val done = list.apply(event(2, ServerEvent.Body.Finished(Done())))
        assertEquals(listOf(1L), finishedBetween(list, done).map { it.id })
        assertEquals(emptyList<Conversation>(), finishedBetween(done, done))
        assertEquals(listOf(2L), list.apply(event(3, ServerEvent.Body.Deleted)).map { it.id })
    }
}
