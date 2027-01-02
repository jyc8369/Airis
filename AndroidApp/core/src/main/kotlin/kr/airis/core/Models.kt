package kr.airis.core

import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable

@Serializable
enum class Engine(val wire: String, val label: String) {
    @SerialName("claude") CLAUDE("claude", "Claude"),
    @SerialName("codex") CODEX("codex", "Codex"),
    @SerialName("grok") GROK("grok", "Grok"),
}

@Serializable
enum class RunState {
    @SerialName("idle") IDLE,
    @SerialName("queued") QUEUED,
    @SerialName("running") RUNNING,
    @SerialName("interrupted") INTERRUPTED;

    val active get() = this == QUEUED || this == RUNNING
}

@Serializable
data class Conversation(
    val id: Long,
    val title: String = "",
    val engine: Engine,
    val model: String? = null,
    val effort: String? = null,
    val state: RunState = RunState.IDLE,
    val updated: Long = 0,
    val archived: Boolean = false,
    /** Context window use; null when the server has not reported it. */
    val context: ContextUsage? = null,
    /** Sub-agents of this conversation; empty when none or when the server does not report them. */
    val agents: List<Agent> = emptyList(),
) {
    val displayTitle get() = title.ifBlank { "New chat" }
    val runningAgents get() = agents.count { it.state == AgentState.RUNNING }
}

/** Context window use. [window] is null when the server does not know the size. */
@Serializable
data class ContextUsage(
    val used: Long = 0,
    val window: Long? = null,
    val model: String? = null,
    val compactions: Int = 0,
    val updated: Long = 0,
)

@Serializable
enum class AgentState {
    @SerialName("running") RUNNING,
    @SerialName("done") DONE,
    @SerialName("failed") FAILED,
}

/** A sub-agent. Times are Unix milliseconds. Unknown states count as finished. */
@Serializable
data class Agent(
    val id: String = "",
    val title: String = "",
    val state: AgentState = AgentState.DONE,
    val started: Long = 0,
    val ended: Long? = null,
    val status: String? = null,
    /** The sub-agent that handed this one work; null when the conversation did. */
    val parent: String? = null,
    /** The model the agent was asked to use, as the tool input gave it; null when not given. */
    val model: String? = null,
)

/** A file sent with a message. [id] is null on servers that do not keep the file. */
@Serializable
data class Attachment(val id: String? = null, val name: String = "", val size: Long = 0)

/** A model offered by `GET /v1/models`, with the reasoning efforts it accepts. */
@Serializable
data class ModelOption(val id: String, val label: String = id, val efforts: List<String> = emptyList())

typealias ModelCatalog = Map<Engine, List<ModelOption>>

/**
 * Engines to offer in the pickers. Grok is offered only when the server's models list includes it.
 * Before that list arrives (or on a server without one), only Claude and Codex are offered.
 */
fun offeredEngines(models: ModelCatalog): List<Engine> =
    if (models.isEmpty()) listOf(Engine.CLAUDE, Engine.CODEX) else Engine.entries.filter { it in models }

/** The engine a new chat starts with: the saved one when offered, else Claude, else the first offered one. */
fun defaultEngine(saved: Engine, offered: List<Engine>): Engine = when {
    saved in offered -> saved
    Engine.CLAUDE in offered -> Engine.CLAUDE
    else -> offered.firstOrNull() ?: saved
}

@Serializable
enum class Role {
    @SerialName("user") USER,
    @SerialName("assistant") ASSISTANT,
}

@Serializable
data class Entry(
    val seq: Long,
    val role: Role,
    val engine: Engine,
    val text: String = "",
    val ok: Boolean = true,
    val stopped: Boolean = false,
    val error: String? = null,
    val time: Long = 0,
    val attachments: List<Attachment> = emptyList(),
)

@Serializable
data class Done(
    val ok: Boolean = true,
    val text: String = "",
    val stopped: Boolean = false,
    val error: String? = null,
    val model: String? = null,
    val effort: String? = null,
    val thinking: Long? = null,
    val context: Long? = null,
)

@Serializable
data class Snapshot(
    val info: Conversation,
    val entries: List<Entry> = emptyList(),
    val partial: String = "",
    val status: String? = null,
    val cursor: Long = 0,
)

/** One SSE notice. `n` is the server-wide sequence number. */
data class ServerEvent(val n: Long, val id: Long, val body: Body) {
    sealed interface Body {
        data object TurnStarted : Body
        data class Text(val text: String) : Body
        data class Status(val text: String) : Body
        data class Finished(val done: Done) : Body
        data class Changed(val info: Conversation) : Body
        data class Message(val entry: Entry) : Body
        data object Deleted : Body
        data object Reset : Body
    }
}
