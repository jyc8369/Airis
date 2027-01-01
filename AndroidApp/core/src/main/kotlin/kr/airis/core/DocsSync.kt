package kr.airis.core

import java.io.File
import java.io.IOException
import java.net.Proxy
import java.net.URLEncoder
import java.nio.file.Files
import java.nio.file.StandardCopyOption
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.Serializable
import okhttp3.OkHttpClient
import okhttp3.Request

/** 마지막으로 받은 목록. 파일 내용과 같은 폴더에 두지 않고 앱 전용 저장소의 루트에 둔다. */
@Serializable
data class LocalState(val syncedAt: Long, val revision: String, val files: List<DocEntry>)

/** 서버 쪽 문서 목록과 파일. 실패는 IOException(또는 DocsHttpException)으로 올린다. */
interface DocsRemote {
    suspend fun manifest(): DocManifest
    suspend fun file(path: String): ByteArray
}

class DocsHttpException(val status: Int, message: String) : IOException(message)

private val docsHttp = OkHttpClient.Builder()
    .followRedirects(false)
    .followSslRedirects(false)
    .proxy(Proxy.NO_PROXY)
    .connectTimeout(10, TimeUnit.SECONDS)
    .readTimeout(30, TimeUnit.SECONDS)
    .build()

/** Relay의 /v1/docs를 부른다. 주소 검사는 호출하는 쪽(ServerAddress)이 이미 했다고 본다. */
class RelayDocsRemote(private val baseUrl: String) : DocsRemote {
    override suspend fun manifest(): DocManifest = withContext(Dispatchers.IO) {
        parseManifest(get("$baseUrl/v1/docs").decodeToString())
    }

    override suspend fun file(path: String): ByteArray = withContext(Dispatchers.IO) {
        // URLEncoder는 공백을 +로 쓴다. 서버는 +를 글자 그대로 읽으므로 %20으로 바꾼다.
        val encoded = URLEncoder.encode(path, "UTF-8").replace("+", "%20")
        get("$baseUrl/v1/docs/file?path=$encoded")
    }

    private fun get(url: String): ByteArray {
        val request = Request.Builder().url(url).get().build()
        docsHttp.newCall(request).execute().use { response ->
            if (!response.isSuccessful) throw DocsHttpException(response.code, "서버 오류 (${response.code})")
            return response.body.bytes()
        }
    }
}

/**
 * 앱 전용 저장소. 파일은 임시 이름으로 쓴 뒤 이름을 바꾼다. 이름 바꾸기는 원자적이다.
 * 경로는 DocPaths.isSafe를 통과한 것만 받는다.
 */
class DocsStore(val root: File) {
    private val stateFile get() = File(root, STATE_NAME)

    fun load(): LocalState? = runCatching {
        if (!stateFile.isFile) null else docJson.decodeFromString(LocalState.serializer(), stateFile.readText())
    }.getOrNull()

    fun file(path: String): File {
        require(DocPaths.isSafe(path)) { "문서 경로가 올바르지 않습니다: $path" }
        return File(root, path)
    }

    fun hasFile(path: String): Boolean = runCatching { file(path).isFile }.getOrDefault(false)

    fun readText(path: String): String? = runCatching { file(path).takeIf { it.isFile }?.readText() }.getOrNull()

    fun readBytes(path: String): ByteArray? = runCatching { file(path).takeIf { it.isFile }?.readBytes() }.getOrNull()

    fun write(path: String, bytes: ByteArray) {
        val target = file(path)
        val parent = target.parentFile ?: root
        parent.mkdirs()
        val temp = File(parent, ".part-${target.name}")
        temp.writeBytes(bytes)
        move(temp, target)
    }

    /** 파일을 지우고, 비게 된 폴더도 루트 전까지 지운다. */
    fun delete(path: String) {
        val target = file(path)
        target.delete()
        var dir = target.parentFile
        while (dir != null && dir != root && dir.listFiles()?.isEmpty() == true) {
            dir.delete()
            dir = dir.parentFile
        }
    }

    fun save(state: LocalState) {
        root.mkdirs()
        val temp = File(root, "$STATE_NAME.part")
        temp.writeText(docJson.encodeToString(LocalState.serializer(), state))
        move(temp, stateFile)
    }

    private fun move(from: File, to: File) {
        Files.move(from.toPath(), to.toPath(), StandardCopyOption.REPLACE_EXISTING, StandardCopyOption.ATOMIC_MOVE)
    }

    companion object {
        /** 점으로 시작하므로 볼트 경로와 겹칠 수 없다. */
        const val STATE_NAME = ".manifest.json"
    }
}

/**
 * 목록과 바뀐 파일만 받는다. 내용은 목록의 해시와 맞아야 저장한다.
 * 실패하면 목록 저장본은 그대로 남아 이전 상태로 읽을 수 있고, 다음 동기화가 이어서 한다.
 * 목록은 모든 파일을 받은 뒤 마지막에 저장한다.
 */
class DocsSync(
    private val store: DocsStore,
    private val remote: DocsRemote,
    private val clock: () -> Long = System::currentTimeMillis,
) {
    data class Result(val downloaded: Int, val unchanged: Int, val removed: Int, val skipped: Int)

    suspend fun sync(): Result = withContext(Dispatchers.IO) {
        val manifest = remote.manifest()
        val safe = manifest.files.filter { DocPaths.isSafe(it.path) }.distinctBy { it.path }.sortedBy { it.path }
        val skipped = manifest.files.size - safe.size
        val previous = store.load()?.files?.associateBy { it.path }.orEmpty()

        var downloaded = 0
        var unchanged = 0
        for (entry in safe) {
            val known = previous[entry.path]
            if (known?.hash == entry.hash && store.hasFile(entry.path)) {
                unchanged++
                continue
            }
            val bytes = remote.file(entry.path)
            if (sha256Hex(bytes) != entry.hash) throw IOException("받은 파일이 목록과 다릅니다: ${entry.path}")
            store.write(entry.path, bytes)
            downloaded++
        }
        val keep = safe.mapTo(HashSet()) { it.path }
        var removed = 0
        for (path in previous.keys) {
            if (path !in keep) {
                store.delete(path)
                removed++
            }
        }
        store.save(LocalState(clock(), manifest.revision, safe))
        Result(downloaded, unchanged, removed, skipped)
    }
}
