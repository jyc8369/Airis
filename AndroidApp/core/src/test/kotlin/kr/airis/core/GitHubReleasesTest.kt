package kr.airis.core

import java.io.File
import java.io.IOException
import java.nio.file.Files
import kotlinx.coroutines.runBlocking
import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Protocol
import okhttp3.Response
import okhttp3.ResponseBody.Companion.toResponseBody
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Test

class GitHubReleasesTest {
    private val sample = "hello\n".toByteArray()
    private val sampleSha = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03"
    private val apiSize = sample.size.toLong()

    /** A canned answer for one URL. Nothing leaves the process: OkHttp answers from this table. */
    private class Reply(val code: Int = 200, val body: ByteArray = ByteArray(0), val location: String? = null)

    private fun fakeHttp(routes: Map<String, Reply>, requested: MutableList<String> = mutableListOf()): OkHttpClient =
        OkHttpClient.Builder()
            .followRedirects(false)
            .followSslRedirects(false)
            .addInterceptor { chain ->
                val request = chain.request()
                requested += request.url.toString()
                val reply = routes[request.url.toString()] ?: Reply(404)
                Response.Builder()
                    .request(request)
                    .protocol(Protocol.HTTP_1_1)
                    .code(reply.code)
                    .message("fake")
                    .apply { reply.location?.let { header("Location", it) } }
                    .body(reply.body.toResponseBody("application/octet-stream".toMediaType()))
                    .build()
            }
            .build()

    private fun release(tag: String, draft: Boolean = false, prerelease: Boolean = false, withApk: Boolean = true, withSums: Boolean = true): GhRelease {
        val assets = mutableListOf<GhAsset>()
        val base = "https://github.com/jyc8369/Airis/releases/download/$tag"
        if (withApk) assets += GhAsset("airis-$tag-android.apk", apiSize, "$base/airis-$tag-android.apk")
        if (withSums) assets += GhAsset("SHA256SUMS.txt", 100, "$base/SHA256SUMS.txt")
        return GhRelease(tag, draft, prerelease, assets)
    }

    private val sums = "$sampleSha  %s\n"

    /** SUMS text for every release in [releases], keyed by the SUMS asset URL. */
    private fun sumsFor(releases: List<GhRelease>): Map<String, Reply> =
        releases.filter { r -> r.assets.any { it.name == GitHubUpdates.SUMS_NAME } }.associate { r ->
            val sumsAsset = r.assets.first { it.name == GitHubUpdates.SUMS_NAME }
            sumsAsset.url to Reply(body = sums.format("airis-${r.tagName}-android.apk").toByteArray())
        }

    private fun offerFrom(releases: List<GhRelease>, installed: String, routes: Map<String, Reply> = sumsFor(releases)): ReleaseOffer? {
        return runBlocking {
            GitHubUpdates.androidOffer(releases, installed) { url ->
                val reply = routes[url] ?: throw IOException("no SUMS")
                reply.body.decodeToString()
            }
        }
    }

    @Test fun releasesParseAndUnknownFieldsAreIgnored() {
        val text = """[{"tag_name":"v0.1.5","draft":false,"prerelease":false,"id":7,"assets":[
            {"name":"SHA256SUMS.txt","size":99,"browser_download_url":"https://github.com/a/b","label":""}]}]"""
        val releases = GitHubUpdates.parseReleases(text)
        assertEquals("v0.1.5", releases.single().tagName)
        assertEquals("SHA256SUMS.txt", releases.single().assets.single().name)
        assertEquals("https://github.com/a/b", releases.single().assets.single().url)
    }

    @Test fun sumsLinesParseInBothSha256sumForms() {
        val text = "$sampleSha  airis-v0.1.5-android.apk\n" +
            "ABCDEF0000000000000000000000000000000000000000000000000000000000 *airis-v0.1.5-windows-x64.exe\n" +
            "garbage line\n"
        val sums = GitHubUpdates.parseSums(text)
        assertEquals(sampleSha, sums["airis-v0.1.5-android.apk"])
        assertEquals("abcdef0000000000000000000000000000000000000000000000000000000000", sums["airis-v0.1.5-windows-x64.exe"])
        assertEquals(2, sums.size)
    }

    @Test fun downloadHostsAreAllowListed() {
        assertTrue(GitHubUpdates.isAllowedDownloadUrl("https://github.com/jyc8369/Airis/releases/download/v0.1.5/a.apk"))
        assertTrue(GitHubUpdates.isAllowedDownloadUrl("https://objects.githubusercontent.com/x/a.apk"))
        assertTrue(GitHubUpdates.isAllowedDownloadUrl("https://release-assets.githubusercontent.com/x"))
        assertFalse(GitHubUpdates.isAllowedDownloadUrl("http://github.com/a.apk"))
        assertFalse(GitHubUpdates.isAllowedDownloadUrl("https://evil.example/a.apk"))
        assertFalse(GitHubUpdates.isAllowedDownloadUrl("https://github.com.evil.example/a.apk"))
        assertFalse(GitHubUpdates.isAllowedDownloadUrl("https://evilgithubusercontent.com/a.apk"))
        assertFalse(GitHubUpdates.isAllowedDownloadUrl("https://user@github.com/a.apk"))
        assertFalse(GitHubUpdates.isAllowedDownloadUrl("not a url"))
    }

    @Test fun tagsOfThisPlatformAndAllBundlesAreCandidates() {
        assertEquals("0.1.5", GitHubUpdates.versionOfTag("v0.1.5"))
        assertEquals("0.1.5", GitHubUpdates.versionOfTag("android-v0.1.5"))
        assertNull(GitHubUpdates.versionOfTag("windows-v0.1.5"))
        assertNull(GitHubUpdates.versionOfTag("ios-v0.1.5"))
        assertNull(GitHubUpdates.versionOfTag("v0.1"))
    }

    @Test fun newestUsableReleaseWins() {
        val releases = listOf(
            release("v0.1.5"),
            release("android-v0.1.6"),
            release("windows-v0.1.9"),
        )
        val offer = offerFrom(releases, installed = "0.1.4")!!
        assertEquals("0.1.6", offer.version)
        assertEquals("https://github.com/jyc8369/Airis/releases/download/android-v0.1.6/airis-android-v0.1.6-android.apk", offer.url)
        assertEquals(apiSize, offer.size)
        assertEquals(sampleSha, offer.sha256)
    }

    @Test fun skipsDraftsPrereleasesAndIncompleteReleases() {
        val releases = listOf(
            release("v0.1.9", draft = true),
            release("v0.1.8", prerelease = true),
            release("v0.1.7", withApk = false),
            release("v0.1.6", withSums = false),
            release("v0.1.5"),
        )
        val offer = offerFrom(releases, installed = "0.1.4")!!
        assertEquals("0.1.5", offer.version)
    }

    @Test fun missingSumsLineSkipsTheRelease() {
        val releases = listOf(release("v0.1.6"), release("v0.1.5"))
        val routes = mapOf(
            releases[0].assets.first { it.name == GitHubUpdates.SUMS_NAME }.url to Reply(body = "$sampleSha  other.apk\n".toByteArray()),
            releases[1].assets.first { it.name == GitHubUpdates.SUMS_NAME }.url to Reply(body = sums.format("airis-v0.1.5-android.apk").toByteArray()),
        )
        assertEquals("0.1.5", offerFrom(releases, "0.1.4", routes)!!.version)
    }

    @Test fun neverDowngradesOrRepeatsTheInstalledVersion() {
        val releases = listOf(release("v0.1.4"), release("v0.1.3"))
        assertNull(offerFrom(releases, installed = "0.1.4"))
        assertNull(offerFrom(emptyList(), installed = "0.1.4"))
    }

    @Test fun oversizedApkIsNotOffered() {
        val big = release("v0.1.5").let { r ->
            r.copy(assets = r.assets.map { if (it.name.endsWith(".apk")) it.copy(size = GitHubUpdates.MAX_APK_BYTES + 1) else it })
        }
        assertNull(offerFrom(listOf(big), installed = "0.1.4"))
    }

    @Test fun releasesAreReadFromTheApi() = runBlocking {
        val body = """[{"tag_name":"v0.1.5","assets":[]}]""".toByteArray()
        val http = fakeHttp(mapOf(GitHubUpdates.RELEASES_URL to Reply(body = body)))
        assertEquals("v0.1.5", GitHubReleases(http).releases().single().tagName)
    }

    @Test fun apiErrorsAreReported() = runBlocking {
        val http = fakeHttp(mapOf(GitHubUpdates.RELEASES_URL to Reply(code = 403)))
        try {
            GitHubReleases(http).releases()
            fail("a rate limit must throw")
        } catch (e: IOException) {
            assertEquals("GitHub answered 403.", e.message)
        }
    }

    @Test fun downloadFollowsAllowedRedirectsAndWritesTheFile() = runBlocking {
        val url = "https://github.com/jyc8369/Airis/releases/download/v0.1.5/airis-v0.1.5-android.apk"
        val cdn = "https://objects.githubusercontent.com/assets/a.apk?X=1"
        val requested = mutableListOf<String>()
        val http = fakeHttp(
            mapOf(url to Reply(code = 302, location = cdn), cdn to Reply(body = sample)),
            requested,
        )
        val dir = Files.createTempDirectory("gh-dl").toFile()
        try {
            val dest = File(dir, "a.apk")
            GitHubReleases(http).download(url, dest, sample.size.toLong())
            assertEquals(listOf(url, cdn), requested)
            assertTrue(verifyDownload(dest, sample.size.toLong(), sampleSha))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun downloadRefusesRedirectsToOtherHosts() = runBlocking {
        val url = "https://github.com/jyc8369/Airis/releases/download/v0.1.5/a.apk"
        val http = fakeHttp(mapOf(url to Reply(code = 302, location = "https://evil.example/a.apk")))
        val dir = Files.createTempDirectory("gh-dl").toFile()
        try {
            val dest = File(dir, "a.apk")
            try {
                GitHubReleases(http).download(url, dest, sample.size.toLong())
                fail("a redirect off the allow-list must be refused")
            } catch (e: IOException) {
                assertTrue(e.message.orEmpty().contains("unknown host"))
            }
            assertFalse(dest.exists())
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun downloadRefusesPlainHttpAndOversizedBodies() = runBlocking {
        val dir = Files.createTempDirectory("gh-dl").toFile()
        try {
            val plain = "http://github.com/a.apk"
            val http = fakeHttp(mapOf(plain to Reply(body = sample)))
            try {
                GitHubReleases(http).download(plain, File(dir, "x.apk"), sample.size.toLong())
                fail("plain http must be refused")
            } catch (e: IOException) {
                assertTrue(e.message.orEmpty().contains("unknown host"))
            }

            val url = "https://github.com/a.apk"
            val small = GitHubReleases(fakeHttp(mapOf(url to Reply(body = sample))), maxBytes = 3)
            try {
                small.download(url, File(dir, "y.apk"), sample.size.toLong())
                fail("a body over the cap must be refused")
            } catch (e: IOException) {
                assertTrue(e.message.orEmpty().contains("larger than expected"))
            }
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun downloadFailsOnWrongSizeOrHttpError() = runBlocking {
        val url = "https://github.com/a.apk"
        val dir = Files.createTempDirectory("gh-dl").toFile()
        try {
            try {
                GitHubReleases(fakeHttp(mapOf(url to Reply(body = sample)))).download(url, File(dir, "a.apk"), 99)
                fail("a size that differs from the release must fail")
            } catch (e: IOException) {
                assertEquals("The download is the wrong size.", e.message)
            }
            try {
                GitHubReleases(fakeHttp(mapOf(url to Reply(code = 500)))).download(url, File(dir, "b.apk"), 6)
                fail("an HTTP error must fail")
            } catch (e: IOException) {
                assertEquals("GitHub answered 500.", e.message)
            }
        } finally {
            dir.deleteRecursively()
        }
    }
}
