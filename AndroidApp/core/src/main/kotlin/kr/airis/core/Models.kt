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
) {
    val displayTitle get() = title.ifBlank { "새 대화" }
}

/** A model offered by `GET /v1/models`, with the reasoning efforts it accepts. */
@Serializable
data class ModelOption(val id: String, val label: String = id, val efforts: List<String> = emptyList())

typealias ModelCatalog = Map<Engine, List<ModelOption>>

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
