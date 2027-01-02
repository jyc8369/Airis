package kr.airis.core

import java.io.File
import java.security.MessageDigest

/** How an Android update is installed: without asking the user, or with the system confirmation. */
enum class InstallMode { SILENT, CONFIRM }

object UpdatePolicy {
    /** The app checks for a new release at most this often when it comes back to the front. */
    const val RESUME_INTERVAL_MS = 60L * 60 * 1000

    /** True when a check is due: never checked, the last check is an hour old, or the clock went back. */
    fun checkDue(lastCheckedMs: Long?, nowMs: Long): Boolean =
        lastCheckedMs == null || nowMs < lastCheckedMs || nowMs - lastCheckedMs >= RESUME_INTERVAL_MS

    /** True when [offered] is strictly greater than [installed], both A.B.C. Nothing is ever lowered. */
    fun isNewer(offered: String, installed: String): Boolean =
        (compareReleaseVersions(offered, installed) ?: 0) > 0

    /**
     * Silent install needs Android 12+ (setRequireUserAction), the UPDATE_PACKAGES_WITHOUT_USER_ACTION
     * permission, and Airis as the installer of record (it installed the copy that is running).
     */
    fun installMode(sdk: Int, installerOfRecord: String?, self: String, silentPermission: Boolean): InstallMode =
        if (sdk >= 31 && silentPermission && installerOfRecord == self) InstallMode.SILENT else InstallMode.CONFIRM
}

/**
 * Compares two strict A.B.C versions (digits only). Returns null when either one is not A.B.C,
 * so that a malformed name is never treated as newer.
 */
fun compareReleaseVersions(a: String, b: String): Int? {
    val pa = parseReleaseVersion(a) ?: return null
    val pb = parseReleaseVersion(b) ?: return null
    for (i in 0..2) if (pa[i] != pb[i]) return pa[i].compareTo(pb[i])
    return 0
}

private val RELEASE_VERSION = Regex("""(\d{1,6})\.(\d{1,6})\.(\d{1,6})""")

private fun parseReleaseVersion(text: String): IntArray? {
    val m = RELEASE_VERSION.matchEntire(text) ?: return null
    return IntArray(3) { m.groupValues[it + 1].toInt() }
}

/** True when [file] has exactly the size and SHA-256 that were promised. A missing file is not valid. */
fun verifyDownload(file: File, size: Long, sha256: String): Boolean =
    file.isFile && file.length() == size && sha256Hex(file).equals(sha256, ignoreCase = true)

fun sha256Hex(file: File): String {
    val digest = MessageDigest.getInstance("SHA-256")
    file.inputStream().use { input ->
        val buffer = ByteArray(64 * 1024)
        while (true) {
            val n = input.read(buffer)
            if (n < 0) break
            digest.update(buffer, 0, n)
        }
    }
    return digest.digest().joinToString("") { "%02x".format(it) }
}
