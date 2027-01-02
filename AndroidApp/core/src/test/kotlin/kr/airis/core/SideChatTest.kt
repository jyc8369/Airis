package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class SideChatTest {
    @Test fun slashCommandsAreRecognised() {
        assertEquals(SlashCommand("btw", ""), parseSlash("/btw"))
        assertEquals(SlashCommand("btw", "캐시는 어디?"), parseSlash("/btw   캐시는 어디?  "))
        assertEquals(SlashCommand("fork", "새 이름"), parseSlash("/fork 새 이름"))
        assertEquals(SlashCommand("fork", "line one\nline two"), parseSlash("/fork line one\nline two"))
        assertNull(parseSlash("/unknown hi"))
        assertNull(parseSlash("hello /btw"))
        assertNull(parseSlash("/BTW"))
        assertNull(parseSlash("/btwx"))
    }

    @Test fun askSettleAndExchanges() {
        val s = ConvSide().newTab(1).ask(1, "첫 질문").settle(1, 0, "첫 답", null)
            .ask(1, "실패한 질문").settle(1, 1, null, "server refused")
            .ask(1, "대기 중")
        val tab = s.activeTab()!!
        assertEquals(listOf(Exchange("첫 질문", "첫 답")), tab.exchanges())
        assertEquals(true, tab.turns[2].pending)
        assertEquals("server refused", tab.turns[1].error)
    }

    @Test fun tabsSelectAndCloseLikeTheDesktop() {
        var s = ConvSide().newTab(1).newTab(2).newTab(3)
        assertEquals(3, s.active)
        s = s.select(1)
        s = s.closeTab(2)
        assertEquals(1, s.active)
        assertEquals(listOf(1, 3), s.tabs.map { it.id })
        // Closing the selected last tab selects the previous one.
        s = s.select(3).closeTab(3)
        assertEquals(1, s.active)
        s = s.closeTab(1)
        assertNull(s.active)
        assertTrue(s.tabs.isEmpty())
    }

    @Test fun titleIsTheFirstQuestionCut() {
        assertEquals("New side chat", sideTabTitle(SideTab(1)))
        val tab = SideTab(1, listOf(SideTurn("  짧은   질문  ")))
        assertEquals("짧은 질문", sideTabTitle(tab))
        val long = SideTab(1, listOf(SideTurn("a".repeat(20))))
        assertEquals("a".repeat(16) + "…", sideTabTitle(long))
    }
}
