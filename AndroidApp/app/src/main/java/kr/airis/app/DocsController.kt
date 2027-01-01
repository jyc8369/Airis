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

/** 문서 화면이 보는 상태. entries와 syncedAt은 앱 저장소에 있는 것이고, 네트워크와 무관하게 읽힌다. */
data class DocsUi(
    val entries: List<DocEntry> = emptyList(),
    val syncedAt: Long? = null,
    val syncing: Boolean = false,
    /** 마지막 동기화가 실패했으면 그 이유(짧은 한국어). 성공하면 null. */
    val error: String? = null,
    val noServer: Boolean = false,
)

/** 문서 동기화와 저장본 읽기를 맡는다. 동기화는 한 번에 하나만 돈다. */
class DocsController(
    val store: DocsStore,
    /** 저장된 서버 주소(빈 값이면 서버 없음). */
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

    /** 목록과 바뀐 파일을 받는다. 실패하면 저장본을 그대로 보여 준다. */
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
        e is DocsHttpException && e.status == 404 -> "서버가 문서 기능을 지원하지 않습니다"
        else -> "연결 안 됨, 저장된 문서를 보는 중"
    }

    /** 문서 한 개의 글. 저장본이 없으면 null. 호출은 IO 스레드에서 한다. */
    suspend fun readNote(path: String): String? = withContext(Dispatchers.IO) { store.readText(path) }

    suspend fun readImage(path: String): ByteArray? = withContext(Dispatchers.IO) { store.readBytes(path) }

    /** 그래프는 동기화 시각이 바뀔 때만 다시 만든다. */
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
