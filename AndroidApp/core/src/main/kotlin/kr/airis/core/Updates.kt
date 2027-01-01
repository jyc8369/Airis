package kr.airis.core

import java.io.File
import java.security.MessageDigest
import kotlinx.serialization.Serializable

/** The platforms the server can publish an app for. [wire] is the path part of GET /v1/updates/{wire}. */
enum class UpdatePlatform(val wire: String) { ANDROID("android"), WINDOWS("windows"), MACOS("macos") }

/** One platform's published build. [code] is only sent for Android. */
@Serializable
data class PlatformUpdate(val version: String, val code: Long? = null, val size: Long, val sha256: String)

/** GET /v1/updates. A platform with nothing published has no key, so its field is null. */
@Serializable
data class UpdateManifest(
    val android: PlatformUpdate? = null,
    val windows: PlatformUpdate? = null,
    val macos: PlatformUpdate? = null,
) {
    fun of(platform: UpdatePlatform): PlatformUpdate? = when (platform) {
        UpdatePlatform.ANDROID -> android
        UpdatePlatform.WINDOWS -> windows
        UpdatePlatform.MACOS -> macos
    }
}

/** How an Android update is installed: without asking the user, or with the system confirmation. */
enum class InstallMode { SILENT, CONFIRM }

object UpdatePolicy {
    /** The app asks the server at most this often when it comes back to the front. */
    const val RESUME_INTERVAL_MS = 60L * 60 * 1000

    /** True when a check is due: never checked, the last check is an hour old, or the clock went back. */
    fun checkDue(lastCheckedMs: Long?, nowMs: Long): Boolean =
        lastCheckedMs == null || nowMs < lastCheckedMs || nowMs - lastCheckedMs >= RESUME_INTERVAL_MS

    /** Android: the offered versionCode must be greater than the installed one. */
    fun androidNewer(offered: PlatformUpdate, installedCode: Long): Boolean =
        offered.code != null && offered.code > installedCode

    /** Desktop: an A.B.C comparison where the offer is strictly greater. Nothing is ever lowered. */
    fun desktopNewer(offered: String, current: String): Boolean =
        (compareApiVersions(offered, current) ?: 0) > 0

    /**
     * Silent install needs Android 12+ (setRequireUserAction), the UPDATE_PACKAGES_WITHOUT_USER_ACTION
     * permission, and Airis as the installer of record (it installed the copy that is running).
     */
    fun installMode(sdk: Int, installerOfRecord: String?, self: String, silentPermission: Boolean): InstallMode =
        if (sdk >= 31 && silentPermission && installerOfRecord == self) InstallMode.SILENT else InstallMode.CONFIRM
}

/** True when [file] has exactly the size and SHA-256 the server promised. A missing file is not valid. */
fun verifyDownload(file: File, expected: PlatformUpdate): Boolean =
    file.isFile && file.length() == expected.size && sha256Hex(file).equals(expected.sha256, ignoreCase = true)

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
