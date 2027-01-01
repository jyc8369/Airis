package kr.airis.core

import java.io.File
import java.nio.file.Files
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdatesTest {
    private val sample = "hello\n".toByteArray()
    private val sampleSha = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03"

    private fun apk(code: Long = 6) = PlatformUpdate("0.1.2", code, sample.size.toLong(), sampleSha)

    @Test fun manifestWithMissingPlatformsParses() {
        val manifest = json.decodeFromString(
            UpdateManifest.serializer(),
            """{"android":{"version":"0.1.2","code":6,"size":6,"sha256":"ab"},"macos":{"version":"0.1.2","size":1,"sha256":"cd"}}""",
        )
        assertEquals("0.1.2", manifest.of(UpdatePlatform.ANDROID)?.version)
        assertEquals(6L, manifest.of(UpdatePlatform.ANDROID)?.code)
        assertNull(manifest.of(UpdatePlatform.WINDOWS))
        assertNull(manifest.of(UpdatePlatform.MACOS)?.code)
    }

    @Test fun androidNewerOnlyByCode() {
        assertTrue(UpdatePolicy.androidNewer(apk(6), installedCode = 5))
        assertFalse(UpdatePolicy.androidNewer(apk(5), installedCode = 5))
        assertFalse(UpdatePolicy.androidNewer(apk(4), installedCode = 5))
        assertFalse(UpdatePolicy.androidNewer(apk().copy(code = null), installedCode = 5))
    }

    @Test fun desktopNewerIsStrictAndNeverLowers() {
        assertTrue(UpdatePolicy.desktopNewer("0.1.2", "0.1.1"))
        assertTrue(UpdatePolicy.desktopNewer("0.2", "0.1.9"))
        assertFalse(UpdatePolicy.desktopNewer("0.1.1", "0.1.1"))
        assertFalse(UpdatePolicy.desktopNewer("0.1.0", "0.1.1"))
        assertFalse(UpdatePolicy.desktopNewer("x.y", "0.1.1"))
    }

    @Test fun checkIsDueAtMostHourly() {
        val hour = UpdatePolicy.RESUME_INTERVAL_MS
        assertTrue(UpdatePolicy.checkDue(null, 1_000))
        assertFalse(UpdatePolicy.checkDue(1_000, 1_000 + hour - 1))
        assertTrue(UpdatePolicy.checkDue(1_000, 1_000 + hour))
        // A clock that went backwards must not block checks for a long time.
        assertTrue(UpdatePolicy.checkDue(5_000_000, 1_000))
    }

    @Test fun installIsSilentOnlyWhenAllConditionsHold() {
        assertEquals(InstallMode.SILENT, UpdatePolicy.installMode(34, "kr.airis.app", "kr.airis.app", true))
        assertEquals(InstallMode.CONFIRM, UpdatePolicy.installMode(30, "kr.airis.app", "kr.airis.app", true))
        assertEquals(InstallMode.CONFIRM, UpdatePolicy.installMode(34, "kr.airis.app", "kr.airis.app", false))
        assertEquals(InstallMode.CONFIRM, UpdatePolicy.installMode(34, "com.android.vending", "kr.airis.app", true))
        assertEquals(InstallMode.CONFIRM, UpdatePolicy.installMode(34, null, "kr.airis.app", true))
    }

    @Test fun downloadIsVerifiedBySizeAndHash() {
        val dir = Files.createTempDirectory("updates-test").toFile()
        try {
            val file = File(dir, "a.apk")
            assertFalse(verifyDownload(file, apk()))
            file.writeBytes(sample)
            assertEquals(sampleSha, sha256Hex(file))
            assertTrue(verifyDownload(file, apk()))
            assertFalse(verifyDownload(file, apk().copy(size = 7)))
            assertFalse(verifyDownload(file, apk().copy(sha256 = "00")))
        } finally {
            dir.deleteRecursively()
        }
    }

    @Test fun clientReadsManifestAndDownloadsFile() = runBlocking {
        FakeRelay().use { relay ->
            relay.updates = """{"android":{"version":"0.1.2","code":6,"size":6,"sha256":"$sampleSha"}}"""
            relay.updateFiles["android"] = sample
            val client = RelayClient(ServerConfig(relay.url))
            val manifest = client.updates()!!
            assertEquals(6L, manifest.android?.code)
            val dir = Files.createTempDirectory("updates-dl").toFile()
            try {
                val dest = File(dir, "android.apk")
                client.downloadUpdate(UpdatePlatform.ANDROID, dest)
                assertTrue(verifyDownload(dest, manifest.android!!))
            } finally {
                dir.deleteRecursively()
            }
        }
    }

    @Test fun missingRouteIsNotAnError() = runBlocking {
        FakeRelay().use { relay ->
            assertNull(RelayClient(ServerConfig(relay.url)).updates())
        }
    }
}
