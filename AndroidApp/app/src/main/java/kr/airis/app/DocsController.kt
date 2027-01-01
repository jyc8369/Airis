package kr.airis.app

import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kr.airis.core.DocEntry
import kr.airis.core.DocGraph
import kr.airis.core.DocsHttpException
import kr.airis.core.DocsRemote
import kr.airis.core.DocsStore
import kr.airis.core.DocsSync
import kr.airis.core.GRAPH_FILE
import kr.airis.core.NoteSource
import kr.airis.core.RelayDocsRemote
import kr.airis.core.ServerAddress
import kr.airis.core.buildGraph
import kr.airis.core.parseGraphConfig

/** State shown by the docs screen. entries and syncedAt come from app storage and are read regardless of network. */
data class DocsUi(
    val entries: List<DocEntry> = emptyList(),
    val syncedAt: Long? = null,
    val syncing: Boolean = false,
    /** Reason the last sync failed (a short Korean message). Null on success. */
    val error: String? = null,
    val noServer: Boolean = false,
)

/** Handles docs sync and reading the saved copy. Only one sync runs at a time. */
class DocsController(
    val store: DocsStore,
    /** Saved server address (empty means no server). */
    private val address: () -> String,
    private val scope: CoroutineScope,
) {
    private val lock = Mutex()
    private val _state = MutableStateFlow(load())
    val state: StateFlow<DocsUi> = _state

    private var graphCache: Pair<Long?, DocGraph>? = null

    private fun load(): DocsUi {
        val saved = store.load()
        return DocsUi(entries = saved?.files.orEmpty(), syncedAt = saved?.syncedAt)
    }

    /** Fetches the list and changed files. On failure, the saved copy is shown as-is. */
    fun refresh() {
        if (lock.isLocked) return
        scope.launch {
            lock.withLock {
                val server = ServerAddress.parse(address())
                if (server !is ServerAddress.Result.Ok) {
                    _state.value = _state.value.copy(noServer = true, error = null)
                    return@launch
                }
                _state.value = _state.value.copy(syncing = true)
                val remote: DocsRemote = RelayDocsRemote(server.url)
                val outcome = runCatching { DocsSync(store, remote).sync() }
                val saved = load()
                _state.value = saved.copy(
                    syncing = false,
                    noServer = false,
                    error = outcome.exceptionOrNull()?.let(::describe),
                )
            }
        }
    }

    private fun describe(e: Throwable): String = when {
        e is DocsHttpException && e.status == 404 -> "This server does not support docs"
        else -> "Offline, showing saved docs"
    }

    /** One doc's content. Null if there is no saved copy. Call from an IO thread. */
    suspend fun readNote(path: String): String? = withContext(Dispatchers.IO) { store.readText(path) }

    suspend fun readImage(path: String): ByteArray? = withContext(Dispatchers.IO) { store.readBytes(path) }

    /** The graph is rebuilt only when the sync time changes. */
    suspend fun graph(): DocGraph = withContext(Dispatchers.IO) {
        val syncedAt = _state.value.syncedAt
        graphCache?.takeIf { it.first == syncedAt }?.let { return@withContext it.second }
        val notes = _state.value.entries.filter { it.path.endsWith(".md", ignoreCase = true) }.map {
            NoteSource(it.path, store.readText(it.path).orEmpty())
        }
        val config = parseGraphConfig(store.readText(GRAPH_FILE))
        buildGraph(notes, config).also { graphCache = syncedAt to it }
    }
}
