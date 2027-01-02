package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class V02ParsingTest {
    @Test fun conversationReadsContextAgentsAndArchive() {
        val c = json.decodeFromString(Conversation.serializer(), """{"id":1,"title":"t","engine":"claude","state":"running","updated":3,
            "archived":true,"context":{"used":84000,"window":200000,"model":"opus","compactions":1,"updated":9},
            "agents":[{"id":"a","title":"자료 조사","state":"running","started":1000,"ended":null,"status":"문서 3개 읽는 중"},
            {"id":"b","title":"x","state":"weird","started":1,"ended":2,"status":null}]}""")
        assertEquals(true, c.archived)
        assertEquals(ContextUsage(84_000, 200_000, "opus", 1, 9), c.context)
        assertEquals(AgentState.RUNNING, c.agents[0].state)
        assertEquals("문서 3개 읽는 중", c.agents[0].status)
        assertEquals(AgentState.DONE, c.agents[1].state)
        assertEquals(1, c.runningAgents)
    }

    @Test fun oldServerConversationHasNoExtras() {
        val c = json.decodeFromString(Conversation.serializer(), """{"id":2,"engine":"codex"}""")
        assertEquals(false, c.archived)
        assertNull(c.context)
        assertEquals(emptyList<Agent>(), c.agents)
    }

    @Test fun entryReadsAttachments() {
        val event = parseEvent("""{"n":1,"id":7,"type":"message","entry":{"seq":3,"role":"user","engine":"claude","text":"봐 줘",
            "time":5,"attachments":[{"id":"0123","name":"회의록.pdf","size":587},{"name":"old.txt","size":3}]}}""")!!
        val entry = (event.body as ServerEvent.Body.Message).entry
        assertEquals(listOf(Attachment("0123", "회의록.pdf", 587), Attachment(null, "old.txt", 3)), entry.attachments)
    }

    @Test fun entryWithoutAttachmentsStillParses() {
        val entry = json.decodeFromString(Entry.serializer(), """{"seq":1,"role":"assistant","engine":"codex"}""")
        assertEquals(emptyList<Attachment>(), entry.attachments)
    }
}
