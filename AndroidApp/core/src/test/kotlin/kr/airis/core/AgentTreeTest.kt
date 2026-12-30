package kr.airis.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AgentTreeTest {
    private fun agent(id: String, parent: String? = null, state: AgentState = AgentState.DONE, title: String = id) =
        Agent(id = id, title = title, state = state, started = 0, ended = 1_000, parent = parent)

    @Test fun nestedListKeepsOrderLevelsAndGuides() {
        val tree = AgentTree.build(
            listOf(
                agent("a", state = AgentState.RUNNING),
                agent("b", parent = "a", state = AgentState.RUNNING),
                agent("c", parent = "b", state = AgentState.FAILED),
                agent("d", parent = "a"),
                agent("e"),
            ),
        )
        assertEquals(listOf("a", "b", "c", "d", "e"), tree.rows.map { it.id })
        assertEquals(listOf(1, 2, 3, 2, 1), tree.rows.map { it.level })
        assertEquals(listOf(false, false, true, true, true), tree.rows.map { it.isLast })
        assertEquals(emptyList<AgentGuide>(), tree.rows[0].guides)
        // "a" has "e" below it, so the root trunk runs past a's subtree.
        assertEquals(listOf(AgentGuide(0, running = true)), tree.rows[1].guides)
        // "b" has "d" below it, so the level-1 trunk runs past b's subtree.
        assertEquals(listOf(AgentGuide(0, running = true), AgentGuide(1, running = true)), tree.rows[2].guides)
        assertEquals(listOf(AgentGuide(0, running = true)), tree.rows[3].guides)
        assertEquals(2, tree.running)
        assertEquals(2, tree.done)
        assertEquals(1, tree.failed)
        assertEquals(listOf("c"), tree.children("b").map { it.id })
        assertEquals("a", tree.parentOf(tree.rows[1])?.id)
        assertNull(tree.parentOf(tree.rows[4]))
    }

    @Test fun malformedParentsGoUnderTheRootWithoutLooping() {
        val tree = AgentTree.build(
            listOf(
                agent("self", parent = "self"),
                agent("gone", parent = "missing"),
                agent("x", parent = "y"),
                agent("y", parent = "x"),
                agent("z", parent = "x"),
                agent("ok"),
            ),
        )
        assertEquals(listOf("self", "gone", "x", "y", "z", "ok"), tree.rows.map { it.id })
        assertEquals(listOf(1, 1, 1, 1, 1, 1), tree.rows.map { it.level })
        assertEquals(6, tree.total)
    }

    @Test fun duplicateIdsKeepTheFirst() {
        val tree = AgentTree.build(listOf(agent("a", title = "first"), agent("a", title = "second")))
        assertEquals(1, tree.total)
        assertEquals("first", tree.rows.single().agent.title)
    }

    @Test fun deepTreesCapTheIndentButKeepTheLevel() {
        val chain = (1..6).map { i -> agent("n$i", parent = if (i == 1) null else "n${i - 1}") }
        val tree = AgentTree.build(chain)
        assertEquals((1..6).toList(), tree.rows.map { it.level })
        assertEquals(listOf(1, 2, 3, 3, 3, 3), tree.rows.map { it.column })
    }

    @Test fun emptyListAndMissingFieldsDecodeAsNull() {
        assertEquals(0, AgentTree.build(emptyList()).total)
        val decoded = json.decodeFromString<Agent>("""{"id":"a","title":"t","state":"running","started":5}""")
        assertNull(decoded.parent)
        assertNull(decoded.model)
        assertNull(decoded.ended)
        val withFields = json.decodeFromString<Agent>("""{"id":"b","parent":"a","model":"haiku","state":"failed","started":1,"ended":2}""")
        assertEquals("a", withFields.parent)
        assertEquals("haiku", withFields.model)
        assertTrue(AgentTree.build(listOf(withFields)).rows.single().isLast)
    }

    @Test fun levelTwoTrunkHangsUnderItsParentCard() {
        // p (level 1) > c (level 2) > g (level 3)
        val tree = AgentTree.build(listOf(agent("p"), agent("c", parent = "p"), agent("g", parent = "c")))
        val child = tree.rows.first { it.id == "c" }
        assertEquals(2, child.level)
        val parent = tree.rows.first { it.id == "p" }
        // The parent's card sits at its column; the level-2 row's trunk is 16dp inside that edge.
        assertEquals(agentColumn(parent.level) * AGENT_STEP_DP, agentCardLeftDp(parent.level), 0.001f)
        assertEquals(agentCardLeftDp(parent.level) + AGENT_TRUNK_INSET_DP, agentTrunkDp(parent.level), 0.001f)
        // The elbow of the level-2 row starts at its parent's trunk and runs into its own card.
        assertEquals(agentTrunkDp(parent.level), agentTrunkDp(child.level - 1), 0.001f)
        assertTrue(agentTrunkDp(child.level - 1) < agentCardLeftDp(child.level))
    }

    @Test fun cappedTrunksStayInTheGutter() {
        val chain = (1..5).map { i -> agent("n$i", parent = if (i == 1) null else "n${i - 1}") }
        val tree = AgentTree.build(chain)
        for (row in tree.rows.drop(1)) {
            val trunk = agentTrunkDp(row.level - 1)
            assertTrue("level ${row.level}", trunk < agentCardLeftDp(row.level))
        }
    }
}
