package kr.airis.core

import java.io.File
import java.nio.file.Files
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class UpdatesTest {
    private val sample = "hello\n".toByteArray()
    private val sampleSha = "5891b5b522d5df086d0ff0b110fbd9d21bb4fc7163af34d08286a2e846f6be03"

    @Test fun versionNamesCompareAsNumbers() {
        assertEquals(1, compareReleaseVersions("0.1.10", "0.1.9"))
        assertEquals(-1, compareReleaseVersions("0.1.4", "0.1.5"))
        assertEquals(0, compareReleaseVersions("0.1.5", "0.1.5"))
        assertEquals(1, compareReleaseVersions("1.0.0", "0.99.99"))
        assertNull(compareReleaseVersions("0.1", "0.1.5"))
        assertNull(compareReleaseVersions("0.1.5-beta", "0.1.4"))
        assertNull(compareReleaseVersions("x.y.z", "0.1.4"))
    }

    @Test fun onlyStrictlyNewerVersionsAreOffered() {
        assertTrue(UpdatePolicy.isNewer("0.1.5", "0.1.4"))
        assertFalse(UpdatePolicy.isNewer("0.1.4", "0.1.4"))
        assertFalse(UpdatePolicy.isNewer("0.1.3", "0.1.4"))
        assertFalse(UpdatePolicy.isNewer("0.1", "0.1.4"))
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
            assertFalse(verifyDownload(file, sample.size.toLong(), sampleSha))
            file.writeBytes(sample)
            assertEquals(sampleSha, sha256Hex(file))
            assertTrue(verifyDownload(file, sample.size.toLong(), sampleSha))
            assertTrue(verifyDownload(file, sample.size.toLong(), sampleSha.uppercase()))
            assertFalse(verifyDownload(file, 7, sampleSha))
            assertFalse(verifyDownload(file, sample.size.toLong(), "00"))
        } finally {
            dir.deleteRecursively()
        }
    }
}
