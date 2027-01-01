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

/** Last received list. Kept at the root of app-private storage, not in the same folder as the file contents. */
@Serializable
data class LocalState(val syncedAt: Long, val revision: String, val files: List<DocEntry>)

/** Server-side doc list and files. Failures are thrown as IOException (or DocsHttpException). */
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

/** Calls Relay's /v1/docs. Assumes the caller (ServerAddress) has already validated the address. */
class RelayDocsRemote(private val baseUrl: String) : DocsRemote {
    override suspend fun manifest(): DocManifest = withContext(Dispatchers.IO) {
        parseManifest(get("$baseUrl/v1/docs").decodeToString())
    }

    override suspend fun file(path: String): ByteArray = withContext(Dispatchers.IO) {
        // URLEncoder writes spaces as +. The server reads + literally, so replace it with %20.
        val encoded = URLEncoder.encode(path, "UTF-8").replace("+", "%20")
        get("$baseUrl/v1/docs/file?path=$encoded")
    }

    private fun get(url: String): ByteArray {
        val request = Request.Builder().url(url).get().build()
        docsHttp.newCall(request).execute().use { response ->
            if (!response.isSuccessful) throw DocsHttpException(response.code, "Server error (${response.code})")
            return response.body.bytes()
        }
    }
}

/**
 * App-private storage. Files are written under a temporary name and then renamed. The rename is atomic.
 * Only paths that pass DocPaths.isSafe are accepted.
 */
class DocsStore(val root: File) {
    private val stateFile get() = File(root, STATE_NAME)

    fun load(): LocalState? = runCatching {
        if (!stateFile.isFile) null else docJson.decodeFromString(LocalState.serializer(), stateFile.readText())
    }.getOrNull()

    fun file(path: String): File {
        require(DocPaths.isSafe(path)) { "Invalid doc path: $path" }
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

    /** Deletes a file, and also deletes folders that become empty, up to the root. */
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
        /** Starts with a dot, so it cannot collide with a vault path. */
        const val STATE_NAME = ".manifest.json"
    }
}

/**
 * Fetches only the list and the changed files. Contents must match the hash in the list before they are saved.
 * On failure, the saved list stays, so the previous state can still be read; the next sync picks up from there.
 * The list is saved last, after all files are fetched.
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
            if (sha256Hex(bytes) != entry.hash) throw IOException("Downloaded file doesn't match the list: ${entry.path}")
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
