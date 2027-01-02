package kr.airis.core

import java.io.File
import java.io.IOException
import java.net.Proxy
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlinx.serialization.SerialName
import kotlinx.serialization.Serializable
import kotlinx.serialization.builtins.ListSerializer
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.Response
import okhttp3.HttpUrl.Companion.toHttpUrlOrNull

/** One asset of a GitHub release. [url] is browser_download_url. */
@Serializable
data class GhAsset(
    val name: String,
    val size: Long,
    @SerialName("browser_download_url") val url: String,
)

/** One entry of GET /repos/{owner}/{repo}/releases. */
@Serializable
data class GhRelease(
    @SerialName("tag_name") val tagName: String,
    val draft: Boolean = false,
    val prerelease: Boolean = false,
    val assets: List<GhAsset> = emptyList(),
)

/** The Android build to offer: where it is, how big it is, and the SHA-256 that SUMS promised. */
data class ReleaseOffer(val version: String, val url: String, val size: Long, val sha256: String)

object GitHubUpdates {
    const val RELEASES_URL = "https://api.github.com/repos/jyc8369/Airis/releases?per_page=50"
    const val SUMS_NAME = "SHA256SUMS.txt"

    /** Largest APK the app will download. */
    const val MAX_APK_BYTES = 300L * 1024 * 1024

    /** The SUMS file is a few lines; anything bigger is not the file we expect. */
    const val MAX_SUMS_BYTES = 1024 * 1024

    private val TAG = Regex("""(?:android-)?v(\d+\.\d+\.\d+)""")

    fun parseReleases(text: String): List<GhRelease> =
        json.decodeFromString(ListSerializer(GhRelease.serializer()), text)

    /** Lines of sha256sum output ("<hex>  <name>", or "<hex> *<name>" in binary mode), keyed by name. */
    fun parseSums(text: String): Map<String, String> {
        val sums = LinkedHashMap<String, String>()
        for (line in text.lines()) {
            val m = SUMS_LINE.matchEntire(line.trimEnd()) ?: continue
            sums.putIfAbsent(m.groupValues[2], m.groupValues[1].lowercase())
        }
        return sums
    }

    private val SUMS_LINE = Regex("""([0-9a-fA-F]{64}) [ *](.+)""")

    /** Only https URLs on github.com or its download hosts (*.githubusercontent.com) may be fetched. */
    fun isAllowedDownloadUrl(url: String): Boolean {
        val parsed = url.toHttpUrlOrNull() ?: return false
        if (parsed.scheme != "https" || parsed.username.isNotEmpty() || parsed.password.isNotEmpty()) return false
        val host = parsed.host
        return host == "github.com" || host.endsWith(".githubusercontent.com")
    }

    /** The A.B.C version of a tag "vA.B.C" (all bundles) or "android-vA.B.C" (this platform only). */
    fun versionOfTag(tag: String): String? = TAG.matchEntire(tag)?.groupValues?.get(1)

    /**
     * Android candidates that are published (not draft or prerelease), newer than [installed], and carry the
     * APK asset "airis-<tag>-android.apk". Newest first. Whether a SUMS line exists is checked by [androidOffer].
     */
    fun androidCandidates(releases: List<GhRelease>, installed: String): List<Pair<String, GhRelease>> =
        releases
            .filter { !it.draft && !it.prerelease }
            .mapNotNull { release -> versionOfTag(release.tagName)?.let { it to release } }
            .filter { (version, _) -> UpdatePolicy.isNewer(version, installed) }
            .sortedWith { a, b -> compareReleaseVersions(b.first, a.first) ?: 0 }

    /**
     * The newest Android release that has its APK and a matching SUMS line. [loadSums] returns the text of the
     * release's SHA256SUMS.txt by URL. A release that fails these checks is skipped, never downgraded to.
     */
    suspend fun androidOffer(
        releases: List<GhRelease>,
        installed: String,
        loadSums: suspend (String) -> String,
    ): ReleaseOffer? {
        for ((version, release) in androidCandidates(releases, installed)) {
            val apk = release.assets.firstOrNull { it.name == "airis-${release.tagName}-android.apk" } ?: continue
            val sums = release.assets.firstOrNull { it.name == SUMS_NAME } ?: continue
            if (apk.size <= 0 || apk.size > MAX_APK_BYTES || !isAllowedDownloadUrl(apk.url)) continue
            if (!isAllowedDownloadUrl(sums.url)) continue
            val sha = parseSums(loadSums(sums.url))[apk.name] ?: continue
            return ReleaseOffer(version, apk.url, apk.size, sha)
        }
        return null
    }
}

/**
 * Talks to the public GitHub releases API and downloads assets. Downloads follow redirects by hand so that every
 * hop is checked against the host allow-list. Calls are made without a token.
 */
class GitHubReleases(
    private val http: OkHttpClient = defaultHttp(),
    private val maxBytes: Long = GitHubUpdates.MAX_APK_BYTES,
) {
    suspend fun releases(): List<GhRelease> = withContext(Dispatchers.IO) {
        val request = Request.Builder()
            .url(GitHubUpdates.RELEASES_URL)
            .header("User-Agent", USER_AGENT)
            .header("Accept", "application/vnd.github+json")
            .build()
        http.newCall(request).execute().use { response ->
            if (!response.isSuccessful) throw IOException("GitHub answered ${response.code}.")
            GitHubUpdates.parseReleases(response.body.string())
        }
    }

    /** The offer for [installed], with the SUMS file read from GitHub. Null when nothing newer is usable. */
    suspend fun androidOffer(installed: String): ReleaseOffer? =
        GitHubUpdates.androidOffer(releases(), installed) { url ->
            withContext(Dispatchers.IO) {
                open(url).use { response ->
                    val body = response.body
                    if (body.contentLength() > GitHubUpdates.MAX_SUMS_BYTES) throw IOException("The SUMS file is too large.")
                    body.bytes().also { if (it.size > GitHubUpdates.MAX_SUMS_BYTES) throw IOException("The SUMS file is too large.") }
                        .decodeToString()
                }
            }
        }

    /**
     * Downloads [url] into [dest], written as it arrives. Fails when the size is over the cap or differs from
     * [expectedSize]. The caller still checks the SHA-256 (see [verifyDownload]).
     */
    suspend fun download(url: String, dest: File, expectedSize: Long) = withContext(Dispatchers.IO) {
        open(url).use { response ->
            val limit = minOf(maxBytes, expectedSize)
            var total = 0L
            response.body.byteStream().use { input ->
                dest.outputStream().use { out ->
                    val buffer = ByteArray(64 * 1024)
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        total += n
                        if (total > limit) throw IOException("The download is larger than expected.")
                        out.write(buffer, 0, n)
                    }
                }
            }
            if (total != expectedSize) throw IOException("The download is the wrong size.")
        }
    }

    /** GET [start] following redirects, refusing any URL outside the allow-list. The caller closes the response. */
    private fun open(start: String): Response {
        var url = start
        for (hop in 0..MAX_REDIRECTS) {
            if (!GitHubUpdates.isAllowedDownloadUrl(url)) throw IOException("Refused a download from an unknown host.")
            val response = http.newCall(Request.Builder().url(url).header("User-Agent", USER_AGENT).build()).execute()
            if (response.code !in 300..399) {
                if (!response.isSuccessful) {
                    response.close()
                    throw IOException("GitHub answered ${response.code}.")
                }
                return response
            }
            val location = response.header("Location")
            val base = response.request.url
            response.close()
            if (location == null) throw IOException("GitHub sent a redirect without a target.")
            url = base.resolve(location)?.toString() ?: throw IOException("GitHub sent a bad redirect.")
        }
        throw IOException("Too many redirects.")
    }

    companion object {
        private const val USER_AGENT = "Airis-app"
        private const val MAX_REDIRECTS = 5

        private fun defaultHttp(): OkHttpClient = OkHttpClient.Builder()
            .followRedirects(false)
            .followSslRedirects(false)
            .proxy(Proxy.NO_PROXY)
            .connectTimeout(10, TimeUnit.SECONDS)
            .readTimeout(30, TimeUnit.SECONDS)
            .build()
    }
}
