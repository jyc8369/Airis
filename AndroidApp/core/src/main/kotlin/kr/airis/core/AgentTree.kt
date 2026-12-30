package kr.airis.core

/** Indent columns are capped at this level; deeper cards keep the last column. */
const val AGENT_MAX_INDENT = 3

/** The indent column for a node at [level] (0 = the main conversation, 1 = its child, ...). */
fun agentColumn(level: Int): Int = level.coerceIn(0, AGENT_MAX_INDENT)

/** Horizontal distance between two indent columns, in dp. */
const val AGENT_STEP_DP = 28f

/** A trunk sits this far right of its parent card's left edge. */
const val AGENT_TRUNK_INSET_DP = 16f

/** When the column is capped, children share their parent's column, so the trunk sits this far left of the cards. */
const val AGENT_CAPPED_TRUNK_DP = 8f

/** Left edge of the card at [level], in dp from the tree's left edge. */
fun agentCardLeftDp(level: Int): Float = agentColumn(level) * AGENT_STEP_DP

/**
 * The x of the vertical trunk that a node at [level] draws for its children, in dp.
 * It sits [AGENT_TRUNK_INSET_DP] right of the node's card edge, so each child's elbow starts under its parent.
 */
fun agentTrunkDp(level: Int): Float {
    val column = agentColumn(level)
    return if (column < AGENT_MAX_INDENT) column * AGENT_STEP_DP + AGENT_TRUNK_INSET_DP
    else column * AGENT_STEP_DP - AGENT_CAPPED_TRUNK_DP
}

/**
 * A vertical line that runs past a row: an ancestor's branch that still has siblings below.
 * [owner] is the level whose trunk this line sits on (0 = the main conversation).
 */
data class AgentGuide(val owner: Int, val running: Boolean)

/** One card of the tree. [level] is 1 for a child of the main conversation, 2 for a grandchild, ... */
data class AgentRow(
    val agent: Agent,
    val level: Int,
    /** The parent agent's id, or null when the agent hangs directly under the main conversation. */
    val parentId: String?,
    /** True for the last child of its parent: the elbow stops here. */
    val isLast: Boolean,
    val guides: List<AgentGuide>,
) {
    val id: String get() = agent.id
    val column: Int get() = agentColumn(level)
}

/**
 * The sub-agents of one conversation arranged as a tree under the main conversation.
 *
 * Malformed lists never crash or loop: an agent whose parent is missing, is itself, or
 * whose parent chain never reaches the root (a cycle) goes directly under the root.
 * A repeated id keeps its first occurrence. Depth is unlimited in the data; drawing caps the indent.
 */
class AgentTree private constructor(
    val rows: List<AgentRow>,
    private val byId: Map<String, Agent>,
    private val childIds: Map<String, List<String>>,
    val rootIds: List<String>,
) {
    val total: Int get() = rows.size
    val running: Int get() = rows.count { it.agent.state == AgentState.RUNNING }
    val done: Int get() = rows.count { it.agent.state == AgentState.DONE }
    val failed: Int get() = rows.count { it.agent.state == AgentState.FAILED }

    /** The agents that were handed work by [id], in list order. */
    fun children(id: String): List<Agent> = (childIds[id] ?: emptyList()).mapNotNull { byId[it] }

    /** The agent that handed [row] its work, or null when it hangs under the main conversation. */
    fun parentOf(row: AgentRow): Agent? = row.parentId?.let { byId[it] }

    companion object {
        val EMPTY = AgentTree(emptyList(), emptyMap(), emptyMap(), emptyList())

        fun build(agents: List<Agent>): AgentTree {
            val seen = HashSet<String>()
            val unique = agents.filter { seen.add(it.id) }
            val byId = unique.associateBy { it.id }

            // The parent this agent really has: a known id other than itself, or null.
            fun knownParent(agent: Agent): String? {
                val parent = agent.parent ?: return null
                return if (parent != agent.id && byId.containsKey(parent)) parent else null
            }

            // Keep a parent only when walking up from the agent reaches the root without repeating an id.
            val parentOf = HashMap<String, String>()
            for (agent in unique) {
                val first = knownParent(agent) ?: continue
                val visited = hashSetOf(agent.id)
                var current: String? = first
                var reaches = true
                while (current != null) {
                    val node = byId[current]
                    if (node == null || !visited.add(current)) {
                        reaches = false
                        break
                    }
                    current = knownParent(node)
                }
                if (reaches) parentOf[agent.id] = first
            }

            val childIds = HashMap<String, MutableList<String>>()
            val rootIds = mutableListOf<String>()
            for (agent in unique) {
                val parent = parentOf[agent.id]
                if (parent != null) childIds.getOrPut(parent) { mutableListOf() }.add(agent.id) else rootIds.add(agent.id)
            }

            // Depth-first, parents before children, without recursion.
            class Frame(val id: String, val level: Int, val guides: List<AgentGuide>, val isLast: Boolean)
            val stack = ArrayDeque<Frame>()
            fun push(ids: List<String>, level: Int, guides: List<AgentGuide>) {
                for (index in ids.indices.reversed()) {
                    stack.addLast(Frame(ids[index], level, guides, index == ids.size - 1))
                }
            }

            val rows = mutableListOf<AgentRow>()
            push(rootIds, 1, emptyList())
            while (stack.isNotEmpty()) {
                val frame = stack.removeLast()
                val agent = byId[frame.id] ?: continue
                rows += AgentRow(agent, frame.level, parentOf[frame.id], frame.isLast, frame.guides)
                val kids = childIds[frame.id].orEmpty()
                if (kids.isNotEmpty()) {
                    // The branch line continues past the subtree only when this agent has siblings below it.
                    val guides = if (frame.isLast) frame.guides
                    else frame.guides + AgentGuide(frame.level - 1, agent.state == AgentState.RUNNING)
                    push(kids, frame.level + 1, guides)
                }
            }

            return AgentTree(rows, byId, childIds, rootIds)
        }
    }
}
