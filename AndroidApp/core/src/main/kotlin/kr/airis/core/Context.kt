package kr.airis.core

/** 80% or more is a warning, 95% or more is danger (as on the desktop). */
enum class ContextLevel { NORMAL, WARN, DANGER }

fun contextPercent(context: ContextUsage?): Double? {
    val window = context?.window?.takeIf { it > 0 } ?: return null
    return clampPercent(context.used.toDouble() / window * 100)
}

fun contextLevel(percent: Double?): ContextLevel = when {
    percent == null -> ContextLevel.NORMAL
    percent >= 95.0 -> ContextLevel.DANGER
    percent >= 80.0 -> ContextLevel.WARN
    else -> ContextLevel.NORMAL
}

/** Share of the pill track to fill, 0 to 1. Unknown is empty. */
fun contextFraction(percent: Double?): Float = ((percent ?: 0.0) / 100).coerceIn(0.0, 1.0).toFloat()

/** Tokens left in the window, or null without a window size. */
fun contextRemaining(context: ContextUsage?): Long? =
    context?.window?.takeIf { it > 0 }?.let { (it - context.used).coerceAtLeast(0) }

/** Compaction is a Claude-only request; the server answers 400 for other engines. */
fun canCompact(engine: Engine) = engine == Engine.CLAUDE

/** Sub-agents that are still working, by the line shown under the chat. */
fun agentsLine(agents: List<Agent>): String? {
    val running = agents.count { it.state == AgentState.RUNNING }
    return when {
        running > 0 -> "${running} sub-agents running"
        agents.isNotEmpty() -> "${agents.size} sub-agents"
        else -> null
    }
}

/** Elapsed seconds of a sub-agent at [now], or until it ended. */
fun agentElapsedSeconds(agent: Agent, now: Long): Long = maxOf(((agent.ended ?: now) - agent.started) / 1000, 0)

/** "4m 48s" or "30s". */
fun durationText(seconds: Long): String = if (seconds >= 60) "${seconds / 60}m ${seconds % 60}s" else "${seconds}s"

/** Context line for the report sheet and the footer. Null when the server has no usage yet. */
fun contextSummary(context: ContextUsage?): String? {
    val c = context ?: return null
    val pct = contextPercent(c) ?: return null
    return "${Math.round(pct)}%"
}

/** Archived conversations are kept apart from the active list, newest first. */
fun partitionConversations(list: List<Conversation>): Triple<List<Conversation>, List<Conversation>, List<Conversation>> {
    val archived = list.filter { it.archived }
    val live = list.filter { !it.archived }
    val (active, recent) = live.partition { it.state.active }
    return Triple(active, recent, archived)
}
