package kr.airis.core

/** The open conversation. */
data class ChatState(
    val id: Long,
    val info: Conversation? = null,
    val entries: List<Entry> = emptyList(),
    val partial: String = "",
    /** Activities of the current turn, oldest first. */
    val statuses: List<String> = emptyList(),
    val cursor: Long = 0,
    /** False while a snapshot is being fetched; events are held in [pending] meanwhile. */
    val loaded: Boolean = false,
    val pending: List<ServerEvent> = emptyList(),
    val runningSince: Long? = null,
    val model: String? = null,
    val effort: String? = null,
    val context: Long? = null,
    val work: Map<Int, WorkItem> = emptyMap(),
) {
    val running get() = info?.state?.active == true
}

const val MAX_STATUSES = 6

fun ChatState.startLoading() = copy(loaded = false)

fun ChatState.load(s: Snapshot, now: Long): ChatState {
    if (s.info.id != id) return this
    val since = if (!s.info.state.active) null else runningSince
        ?: s.entries.lastOrNull { it.role == Role.USER }?.time?.coerceAtMost(now)
        ?: now
    val base = copy(
        info = s.info,
        entries = s.entries.sortedBy { it.seq },
        partial = s.partial,
        statuses = s.status?.let { if (statuses.lastOrNull() == it) statuses else listOf(it) } ?: emptyList(),
        cursor = s.cursor,
        loaded = true,
        pending = emptyList(),
        runningSince = since,
        model = s.info.model ?: model,
        effort = s.info.effort ?: effort,
    )
    return pending.fold(base) { state, e -> state.apply(e, now) }
}

fun ChatState.apply(e: ServerEvent, now: Long): ChatState {
    if (e.id != id || e.body == ServerEvent.Body.Reset) return this
    if (!loaded) return copy(pending = pending + e)
    if (e.n <= cursor) return this
    return when (val b = e.body) {
        ServerEvent.Body.TurnStarted ->
            copy(partial = "", statuses = emptyList(), work = emptyMap(), runningSince = runningSince ?: now)
        is ServerEvent.Body.Work -> copy(work = work + (b.index to b.item))
        is ServerEvent.Body.Text -> copy(partial = partial + b.text)
        is ServerEvent.Body.Status ->
            if (statuses.lastOrNull() == b.text) this
            else copy(statuses = (statuses + b.text).takeLast(MAX_STATUSES))
        is ServerEvent.Body.Message -> {
            val merged = (entries.filter { it.seq != b.entry.seq } + b.entry).sortedBy { it.seq }
            // The saved answer replaces the streamed one.
            if (b.entry.role == Role.ASSISTANT) copy(entries = merged, partial = "", statuses = emptyList(), work = emptyMap())
            else copy(entries = merged)
        }
        is ServerEvent.Body.Finished -> copy(
            partial = "",
            statuses = emptyList(),
            runningSince = null,
            work = emptyMap(),
            model = b.done.model ?: model,
            effort = b.done.effort ?: effort,
            context = b.done.context ?: context,
        )
        is ServerEvent.Body.Changed -> {
            val switched = info != null && info.engine != b.info.engine
            copy(
                info = b.info,
                runningSince = if (b.info.state.active) runningSince ?: now else null,
                model = b.info.model ?: if (switched) null else model,
                effort = b.info.effort ?: if (switched) null else effort,
                context = if (switched) null else context,
            )
        }
        ServerEvent.Body.Deleted, ServerEvent.Body.Reset -> this
    }
}

private val newestFirst = compareByDescending<Conversation> { it.updated }.thenByDescending { it.id }

fun List<Conversation>.upsert(c: Conversation) = (filter { it.id != c.id } + c).sortedWith(newestFirst)

fun List<Conversation>.apply(e: ServerEvent): List<Conversation> = when (val b = e.body) {
    is ServerEvent.Body.Changed -> upsert(b.info)
    ServerEvent.Body.Deleted -> filter { it.id != e.id }
    ServerEvent.Body.TurnStarted -> withState(e.id, RunState.RUNNING)
    // A following turn, if any, is announced by `changed` or `turn_started`.
    is ServerEvent.Body.Finished -> withState(e.id, RunState.IDLE)
    else -> this
}

fun List<Conversation>.withState(id: Long, state: RunState) =
    map { if (it.id == id) it.copy(state = state) else it }

/** Conversations that stopped working between two lists (turns that ended while disconnected). */
fun finishedBetween(old: List<Conversation>, new: List<Conversation>): List<Conversation> {
    val active = old.filter { it.state.active }.map { it.id }.toSet()
    return new.filter { it.id in active && !it.state.active }
}
