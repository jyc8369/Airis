package kr.airis.core

import java.io.IOException
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.job
import kotlinx.coroutines.launch
import kotlinx.coroutines.SupervisorJob
import kotlinx.serialization.SerializationException

/** The same words as the desktop, for a server that lacks fork or side questions (404). */
const val FEATURE_MISSING = "The server does not support this feature."

/** Doubles up to five minutes; a network change or returning to the app dials at once anyway. */
fun nextBackoff(millis: Long) = (millis * 2).coerceAtMost(300_000)

enum class Link { NOT_CONFIGURED, IDLE, CONNECTING, ONLINE, OFFLINE, AUTH_FAILED }

/** Result of the API contract check. Until a check passes, nothing from the server is loaded. */
sealed interface ApiStatus {
    data object Unchecked : ApiStatus
    data object Ok : ApiStatus
    data class Blocked(val verdict: ApiVerdict.Mismatch) : ApiStatus
}

data class AppState(
    val conversations: List<Conversation> = emptyList(),
    val listLoaded: Boolean = false,
    val chat: ChatState? = null,
    val link: Link = Link.NOT_CONFIGURED,
    val models: ModelCatalog = emptyMap(),
    /** A message to show once. */
    val notice: String? = null,
    val usage: UsageState = UsageState.Loading,
    val api: ApiStatus = ApiStatus.Unchecked,
) {
    val anyRunning get() = conversations.any { it.state.active }
}

/**
 * The single owner of server state. Every method and [scope] must be confined to one thread
 * (the main dispatcher in the app).
 */
class RelaySession(
    private val scope: CoroutineScope,
    private val now: () -> Long = System::currentTimeMillis,
    private val onTurnFinished: (Conversation, Done?) -> Unit = { _, _ -> },
) {
    private val mutable = MutableStateFlow(AppState())
    val state: StateFlow<AppState> = mutable.asStateFlow()

    private var client: RelayClient? = null
    private var stream: Job? = null
    private var wanted = false
    private var ping = 60
    private var requests = SupervisorJob(scope.coroutineContext[Job])
    private var listEvents: MutableList<ServerEvent>? = null
    private var listTicket = 0
    private var chatTicket = 0
    private var retryBase = 1000L

    fun configure(config: ServerConfig?) {
        stream?.cancel()
        stream = null
        requests.cancel()
        requests = SupervisorJob(scope.coroutineContext.job)
        listEvents = null
        client = config?.let(::RelayClient)
        mutable.value = AppState(link = if (client == null) Link.NOT_CONFIGURED else Link.IDLE)
        restart()
    }

    /** Whether the event stream should be up, and how often the server should ping it. */
    fun setWanted(on: Boolean, pingSeconds: Int) {
        if (on == wanted && pingSeconds == ping) return
        wanted = on
        ping = pingSeconds
        stream?.cancel()
        stream = null
        restart()
    }

    /** Drop the current connection and dial again at once, e.g. after the network came back. */
    fun reconnect() {
        stream?.cancel()
        stream = null
        restart()
    }

    private fun restart() {
        val api = client ?: return
        if (!wanted) {
            mutable.update { if (it.link == Link.AUTH_FAILED) it else it.copy(link = Link.IDLE) }
            return
        }
        if (stream?.isActive == true) return
        val seconds = ping
        stream = scope.launch(requests) {
            var wait = retryBase
            mutable.update { it.copy(link = Link.CONNECTING) }
            while (true) {
                try {
                    // The contract is checked on every connect; no data is read before it passes.
                    val verdict = judgeApi(api.health().api)
                    if (verdict is ApiVerdict.Mismatch) {
                        mutable.update { it.copy(api = ApiStatus.Blocked(verdict), link = Link.IDLE) }
                        return@launch
                    }
                    mutable.update { it.copy(api = ApiStatus.Ok) }
                    api.events(seconds).collect { item ->
                        when (item) {
                            StreamItem.Open -> {
                                wait = retryBase
                                mutable.update { it.copy(link = Link.ONLINE) }
                                reload()
                            }
                            is StreamItem.Event -> handle(item.event)
                        }
                    }
                } catch (e: CancellationException) {
                    throw e
                } catch (e: ApiException) {
                    if (e.status == 401) {
                        mutable.update { it.copy(link = Link.AUTH_FAILED, notice = e.message) }
                        return@launch
                    }
                    // Too many streams or failed logins: the server asks for a pause of up to a minute.
                    if (e.status == 429) wait = wait.coerceAtLeast(60_000)
                } catch (_: IOException) {
                }
                mutable.update { it.copy(link = Link.OFFLINE) }
                delay(wait)
                wait = nextBackoff(wait)
            }
        }
    }

    private fun handle(e: ServerEvent) {
        if (e.body == ServerEvent.Body.Reset) {
            reload()
            return
        }
        listEvents?.add(e)
        val before = mutable.value
        val conversations = before.conversations.apply(e)
        val deleted = e.body == ServerEvent.Body.Deleted && before.chat?.id == e.id
        mutable.value = before.copy(
            conversations = conversations,
            chat = if (deleted) null else before.chat?.apply(e, now()),
        )
        val body = e.body
        if (body is ServerEvent.Body.Finished) {
            conversations.find { it.id == e.id }?.let { onTurnFinished(it, body.done) }
        }
    }

    /**
     * Reads the subscription usage. Called only when the screen opens, on refresh, and when the app
     * comes back to the front; there is no polling.
     */
    fun loadUsage(refresh: Boolean) {
        val api = client
        if (api == null) {
            mutable.update { it.copy(usage = UsageState.Failed("Set a server address first.")) }
            return
        }
        if (blocked()) return
        mutable.update { it.copy(usage = UsageState.Loading) }
        scope.launch(requests) {
            val next = try {
                UsageState.Ready(usageCards(api.usage(refresh)))
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (e !is IOException && e !is SerializationException && e !is IllegalArgumentException) throw e
                usageFailure(e)
            }
            mutable.update { it.copy(usage = next) }
        }
    }

    /** Quiet on failure: without the list the pickers simply offer the default. */
    fun loadModels() {
        val api = client ?: return
        if (blocked()) return
        scope.launch(requests) {
            try {
                val models = api.models()
                mutable.update { it.copy(models = models) }
            } catch (_: IOException) {
            } catch (_: IllegalArgumentException) {
                // Also covers SerializationException.
            }
        }
    }

    fun reload() {
        loadModels()
        loadList()
        loadChat()
    }

    private fun loadList() = request {
        val ticket = ++listTicket
        val buffer = mutableListOf<ServerEvent>()
        listEvents = buffer
        try {
            val fetched = it.list()
            if (ticket != listTicket) return@request
            val old = mutable.value.conversations
            val list = buffer.fold(fetched) { acc, e -> acc.apply(e) }
            mutable.update { s -> s.copy(conversations = list, listLoaded = true) }
            // Ends that arrived as `done` events were reported already and are not active in `old`.
            finishedBetween(old, list).forEach { c -> onTurnFinished(c, null) }
        } finally {
            if (ticket == listTicket) listEvents = null
        }
    }

    private fun loadChat(retries: Int = 3) {
        val id = mutable.value.chat?.id ?: return
        val ticket = ++chatTicket
        mutable.update { it.copy(chat = it.chat?.startLoading()) }
        // Without a snapshot the chat would only buffer events, so a failed fetch is tried again.
        request(onFailure = {
            if (retries > 0) scope.launch(requests) {
                delay(retryBase * 2)
                if (ticket == chatTicket) loadChat(retries - 1)
            }
        }) {
            try {
                val snapshot = it.history(id)
                if (ticket == chatTicket) mutable.update { s -> s.copy(chat = s.chat?.load(snapshot, now())) }
            } catch (e: ApiException) {
                if (e.status == 404) mutable.update { s ->
                    s.copy(chat = null, conversations = s.conversations.filter { c -> c.id != id })
                }
                throw e
            }
        }
    }

    fun open(id: Long) {
        if (mutable.value.chat?.id != id) {
            mutable.update { s -> s.copy(chat = ChatState(id, info = s.conversations.find { it.id == id })) }
        }
        loadChat()
    }

    fun close() {
        chatTicket++
        mutable.update { it.copy(chat = null) }
    }

    fun create(engine: Engine, model: String?, effort: String?) = request {
        val c = it.create(engine, model, effort)
        mutable.update { s -> s.copy(conversations = s.conversations.upsert(c)) }
        open(c.id)
    }

    /**
     * [result] is told whether the server accepted the message, so the draft can be restored.
     * Files are checked against the limits first, then uploaded, and the message names them.
     */
    fun send(id: Long, text: String, files: List<OutgoingFile> = emptyList(), result: (Boolean) -> Unit = {}) {
        if (client == null || blocked()) return result(false)
        attachmentProblem(files.size, files.map { it.size })?.let { problem ->
            mutable.update { it.copy(notice = problem) }
            return result(false)
        }
        val previous = mutable.value.conversations.find { it.id == id }?.state
        // Marked before the request so the foreground service starts while the app is still in front.
        if (previous != null && !previous.active) setState(id, RunState.QUEUED)
        request(onFailure = {
            if (previous != null && !previous.active) setState(id, previous)
            result(false)
        }) {
            val ids = files.map { f -> it.upload(f.name, f.bytes).id }
            it.send(id, text, ids, queue = previous?.active == true)
            result(true)
            if (mutable.value.link != Link.ONLINE) reload()
        }
    }

    suspend fun dashboards(previous: List<Dashboard>): List<Dashboard> {
        val relay = client?.takeUnless { blocked() } ?: error("Relay unavailable")
        return relay.dashboards().map { summary ->
            previous.firstOrNull { it.id == summary.id && it.rev == summary.rev } ?: relay.dashboard(summary.id)
        }
    }

    suspend fun workDetail(id: Long, item: String) =
        client?.takeUnless { blocked() }?.workDetail(id, item) ?: error("Relay unavailable")

    fun queueAction(id: Long, qid: String, send: Boolean) = request {
        it.queueAction(id, qid, send)
        reload()
    }

    /** Blank titles are not sent. */
    fun rename(id: Long, title: String) {
        val trimmed = title.trim()
        if (trimmed.isEmpty()) return
        request { it.update(id, title = trimmed).let(::applyChanged) }
    }

    fun setArchived(id: Long, archived: Boolean) = request {
        it.update(id, archived = archived).let(::applyChanged)
    }

    /** The server answers 409 while the conversation is working, and 400 for engines without compaction. */
    fun compact(id: Long) = request {
        it.compact(id)
        if (mutable.value.link != Link.ONLINE) reload()
    }

    suspend fun delegateJobs(): List<DelegateJob> = if (blocked()) emptyList() else client?.delegateJobs().orEmpty()

    /** Bytes of a file in a message. Throws, so the caller can show a plain card instead. */
    suspend fun attachmentBytes(id: String): ByteArray {
        val api = client ?: throw ApiException(0, "Set a server address first.")
        if (blocked()) throw ApiException(0, "The server and API version don't match, so this can't be used.")
        return api.attachment(id)
    }

    private fun applyChanged(c: Conversation) {
        mutable.update { s ->
            s.copy(
                conversations = s.conversations.upsert(c),
                chat = s.chat?.takeIf { it.id == c.id }?.copy(info = c) ?: s.chat,
            )
        }
    }

    private fun setState(id: Long, state: RunState) = mutable.update { s ->
        val chat = s.chat?.let { c ->
            if (c.id != id) c else c.copy(
                info = c.info?.copy(state = state),
                runningSince = if (state.active) c.runningSince ?: now() else null,
            )
        }
        s.copy(conversations = s.conversations.withState(id, state), chat = chat)
    }

    fun interrupt(id: Long) = request {
        it.interrupt(id)
        if (mutable.value.link != Link.ONLINE) reload()
    }

    fun switchEngine(id: Long, engine: Engine, model: String?, effort: String?) = request {
        it.switchEngine(id, engine, model, effort)
        reload()
    }

    fun delete(id: Long) = request {
        it.delete(id)
        mutable.update { s ->
            s.copy(
                conversations = s.conversations.filter { c -> c.id != id },
                chat = s.chat?.takeIf { c -> c.id != id },
            )
        }
    }

    fun noticeShown() = mutable.update { it.copy(notice = null) }

    private fun blocked() = mutable.value.api is ApiStatus.Blocked

    /**
     * Forks the conversation and opens the new one. [first] is sent there as its first message, as
     * /fork with text does on the desktop. [result] says whether the fork was made, so the caller can
     * restore its draft when it was not.
     */
    fun fork(id: Long, first: String?, result: (Boolean) -> Unit) = request(onFailure = { result(false) }) {
        val c = try {
            it.fork(id)
        } catch (e: ApiException) {
            if (e.status == 404) throw ApiException(404, FEATURE_MISSING) else throw e
        }
        mutable.update { s -> s.copy(conversations = s.conversations.upsert(c)) }
        open(c.id)
        if (!first.isNullOrEmpty()) send(c.id, first)
        result(true)
    }

    /**
     * Asks one side question. [done] gets the answer, or the error message. Nothing is stored on the
     * conversation, and it keeps working while the question is answered.
     */
    fun askSide(id: Long, text: String, history: List<Exchange>, done: (answer: String?, error: String?) -> Unit) {
        val api = client ?: return done(null, "Set a server address first.")
        if (blocked()) return done(null, "The server and API version don't match, so this can't be used.")
        scope.launch(requests) {
            val outcome: Pair<String?, String?> = try {
                api.btw(id, text, history) to null
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                null to if (e is ApiException && e.status == 404) FEATURE_MISSING else messageOf(e)
            }
            done(outcome.first, outcome.second)
        }
    }

    private fun messageOf(e: Exception): String = when (e) {
        is ApiException -> e.message ?: "Server error (${e.status})"
        is IOException -> "Can't reach the server. Check Tailscale and the address."
        else -> "Couldn't read the server response."
    }

    /** Nothing is requested from a server whose API contract does not match. */
    private fun request(onFailure: () -> Unit = {}, block: suspend (RelayClient) -> Unit): Unit {
        val api = client ?: return
        if (blocked()) return
        scope.launch(requests) {
            try {
                block(api)
            } catch (e: CancellationException) {
                throw e
            } catch (e: Exception) {
                if (e !is IOException && e !is SerializationException && e !is IllegalArgumentException) throw e
                val message = messageOf(e)
                mutable.update {
                    it.copy(notice = message, link = if ((e as? ApiException)?.status == 401) Link.AUTH_FAILED else it.link)
                }
                onFailure()
            }
        }
    }
}
