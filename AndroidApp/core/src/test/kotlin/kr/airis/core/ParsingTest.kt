package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class ParsingTest {
    @Test fun parsesEveryEventType() {
        fun body(extra: String) = parseEvent("""{"n":5,"id":7,$extra}""")!!.body
        assertEquals(ServerEvent.Body.TurnStarted, body(""""type":"turn_started""""))
        assertEquals(ServerEvent.Body.Text("안녕"), body(""""type":"text","text":"안녕""""))
        assertEquals(ServerEvent.Body.Status("생각 중"), body(""""type":"status","text":"생각 중""""))
        val done = body(""""type":"done","done":{"ok":false,"text":"","stopped":true,"error":null,"model":null,"effort":"high","thinking":null,"context":12345,"new":1}""")
        assertEquals(Done(ok = false, stopped = true, effort = "high", context = 12345), (done as ServerEvent.Body.Finished).done)
        val changed = body(""""type":"changed","info":{"id":7,"title":"t","engine":"codex","model":null,"effort":null,"state":"queued","updated":3}""")
        assertEquals(RunState.QUEUED, (changed as ServerEvent.Body.Changed).info.state)
        val message = body(""""type":"message","entry":{"seq":2,"role":"assistant","engine":"codex","text":"a","ok":true,"stopped":false,"error":null,"time":1}""")
        assertEquals(Engine.CODEX, (message as ServerEvent.Body.Message).entry.engine)
        assertNull(parseEvent("""{"n":6,"id":7,"type":"message","entry":{"seq":3,"role":"assistant","engine":"legacy","text":"b"}}"""))
        assertEquals(ServerEvent.Body.Deleted, body(""""type":"deleted""""))
        assertEquals(ServerEvent.Body.Reset, body(""""type":"reset""""))
    }

    @Test fun ignoresUnknownAndBroken() {
        assertNull(parseEvent("""{"n":1,"id":1,"type":"session"}"""))
        assertNull(parseEvent("""{"n":1,"id":1,"type":"done"}"""))
        assertNull(parseEvent("not json"))
    }

    @Test fun sseDecoder() {
        val d = SseDecoder()
        assertNull(d.feed(": ping"))
        assertNull(d.feed(""))
        assertNull(d.feed("data: {\"a\":"))
        assertNull(d.feed("data:1}"))
        assertEquals("{\"a\":\n1}", d.feed(""))
    }

    @Test fun addressPolicy() {
        fun ok(s: String) = (ServerAddress.parse(s) as? ServerAddress.Result.Ok)?.url
        assertEquals("", ServerAddress.DEFAULT)
        assertNull(ok(ServerAddress.DEFAULT))
        assertEquals(ServerAddress.EXAMPLE, ok(ServerAddress.EXAMPLE))
        assertEquals("http://100.64.0.1:8788", ok(" 100.64.0.1:8788/ "))
        assertEquals("https://relay.example.com", ok("https://relay.example.com"))
        for (bad in listOf(
            "http://192.168.0.2:8788", "http://100.63.0.1", "http://100.128.0.1", "http://100.64.1.1.evil.com",
            "http://relay.ts.net", "http://user@100.64.0.1", "http://100.64.0.1@evil.com",
            "http://100.64.0.1/path", "ftp://100.64.0.1", "",
        )) assertNull(bad, ok(bad))
    }

    @Test fun markdownBlocks() {
        val blocks = parseMarkdown(
            "# 제목\n본문 **굵게**\n둘째 줄\n\n- 하나\n  1. 둘\n\n```kotlin\nval a = 1\n\n| not | table |\n```\n| 이름 | 값 |\n|---|:-:|\n| a \\| b | 2 |\n| c |\n\n> 인용\n> 계속\n\n---",
        )
        assertEquals(
            listOf(
                Block.Heading(1, "제목"),
                Block.Paragraph("본문 **굵게**\n둘째 줄"),
                Block.Item("•", 0, "하나"),
                Block.Item("1.", 1, "둘"),
                Block.Code("kotlin", "val a = 1\n\n| not | table |"),
                Block.Table(listOf("이름", "값"), listOf(listOf("a | b", "2"), listOf("c", ""))),
                Block.Quote("인용\n계속"),
                Block.Rule,
            ),
            blocks,
        )
        assertEquals(listOf(Block.Code("", "streaming")), parseMarkdown("```\nstreaming"))
    }

    @Test fun markdownInline() {
        val spans = parseInline("a **b `c`** *d* my_var_name [e](https://x.y) [f](javascript:1) https://z.io/p.")
        assertEquals("a b c d my_var_name e f https://z.io/p.", spans.joinToString("") { it.text })
        assertTrue(spans.any { it.text == "c" && it.code && it.bold })
        assertTrue(spans.any { it.text == "d" && it.italic })
        assertEquals("https://x.y", spans.first { it.text == "e" }.link)
        assertNull(spans.first { it.text == "f" }.link)
        assertEquals("https://z.io/p", spans.first { it.text.startsWith("https") }.link)
        assertEquals("2 * 3 * 4", parseInline("2 * 3 * 4").joinToString("") { it.text })
    }

    @Test fun cjkEmphasisNextToHangul() {
        // CommonMark needs a space or punctuation beside the delimiter; Korean text usually has neither.
        assertEquals(
            listOf(Span("고쳤습니다.", bold = true), Span("라고")),
            parseInline("**고쳤습니다.**라고"),
        )
        assertEquals(listOf(Span("\"인용\"", bold = true), Span("는")), parseInline("**\"인용\"**는"))
        assertEquals(listOf(Span("값(3)", bold = true), Span("을")), parseInline("**값(3)**을"))
        assertEquals(listOf(Span("강조", italic = true), Span("이다")), parseInline("*강조*이다"))
        assertEquals(listOf(Span("가"), Span("나", italic = true), Span("다")), parseInline("가*나*다"))
        assertEquals(listOf(Span("취소", strike = true), Span("됨")), parseInline("~~취소~~됨"))
    }

    @Test fun cjkUnderscoreBold() {
        assertEquals(listOf(Span("고쳤습니다.", bold = true), Span("라고")), parseInline("__고쳤습니다.__라고"))
        assertEquals(listOf(Span("가"), Span("나", bold = true), Span("다")), parseInline("가__나__다"))
        assertEquals(listOf(Span("이것은 "), Span("굵게", bold = true), Span(" 입니다.")), parseInline("이것은 __굵게__ 입니다."))
    }

    @Test fun nonCjkTextKeepsUnderscoresAndAsterisks() {
        // Identifiers and arithmetic stay literal: no bold without CJK inside the pair, no emphasis inside words.
        for (plain in listOf("__init__", "a__b__c", "__init__ 한글", "a_b_c", "2*3*4", "x*y", "snake_case_한글")) {
            assertEquals(plain, parseInline(plain).joinToString("") { it.text })
            assertTrue(plain, parseInline(plain).none { it.bold || it.italic })
        }
        assertEquals(listOf(Span("a"), Span("b", bold = true)), parseInline("a**b**"))
    }

    @Test fun conversationListSkipsUnknownEngines() {
        val list = parseConversationList("""[{"id":1,"engine":"claude"},{"id":2,"engine":"legacy"},{"id":3,"engine":"codex"}]""")
        assertEquals(listOf(1L, 3L), list.map { it.id })
    }
}
