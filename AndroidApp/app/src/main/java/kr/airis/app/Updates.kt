package kr.airis.app

import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager
import android.os.Build
import java.io.File
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kotlinx.coroutines.withContext
import kr.airis.core.InstallMode
import kr.airis.core.PlatformUpdate
import kr.airis.core.RelayClient
import kr.airis.core.ServerAddress
import kr.airis.core.ServerConfig
import kr.airis.core.UpdatePlatform
import kr.airis.core.UpdatePolicy
import kr.airis.core.verifyDownload

/** A downloaded, verified Android build waiting to be installed. */
data class ReadyUpdate(val version: String, val code: Long, val file: File)

data class UpdateUi(
    val checking: Boolean = false,
    /** The newest downloaded build, whether or not it is newer than the running one. */
    val ready: ReadyUpdate? = null,
    /** Last message for the settings screen; null when there is nothing to say. */
    val notice: String? = null,
)

/**
 * Checks the Airis server for a newer Android build, downloads it, and installs it through PackageInstaller.
 * Failures are kept quiet (the app keeps working); a manual check reports them in [UpdateUi.notice].
 */
class UpdateController(
    private val app: AirisApp,
    private val scope: CoroutineScope,
    private val settings: Settings,
) {
    private val _state = MutableStateFlow(UpdateUi())
    val state: StateFlow<UpdateUi> = _state
    private val lock = Mutex()

    val installedName: String = app.packageManager.getPackageInfo(app.packageName, 0).versionName.orEmpty()
    val installedCode: Long = app.packageManager.getPackageInfo(app.packageName, 0).longVersionCode

    init {
        // A verified download from an earlier run is still there; show it without waiting for the next check.
        newestDownload()?.let { ready -> _state.update { it.copy(ready = ready) } }
    }

    private fun newestDownload(): ReadyUpdate? = File(app.noBackupFilesDir, "updates").listFiles()
        ?.mapNotNull { file -> DOWNLOAD_NAME.matchEntire(file.name)?.let { m ->
            ReadyUpdate(m.groupValues[2], m.groupValues[1].toLongOrNull() ?: return@let null, file)
        } }
        ?.filter { it.code > installedCode && it.file.isFile }
        ?.maxByOrNull { it.code }

    /** The downloaded build when it is newer than the running one; the band shows only this. */
    fun pending(ui: UpdateUi = _state.value): ReadyUpdate? = ui.ready?.takeIf { it.code > installedCode }

    /** Called at start and when the app comes back to the front; asks the server at most about hourly. */
    fun checkIfDue() {
        scope.launch { check(manual = false) }
    }

    fun checkNow() {
        scope.launch { check(manual = true) }
    }

    private suspend fun check(manual: Boolean) = lock.withLock {
        val now = System.currentTimeMillis()
        if (!manual && !UpdatePolicy.checkDue(settings.lastUpdateCheck, now)) return@withLock
        settings.lastUpdateCheck = now
        val address = ServerAddress.parse(settings.address) as? ServerAddress.Result.Ok
        if (address == null) {
            if (manual) _state.update { it.copy(notice = "Save a server address first.") }
            return@withLock
        }
        _state.update { it.copy(checking = true) }
        val client = RelayClient(ServerConfig(address.url))
        try {
            val manifest = client.updates()
            val offer = manifest?.android
            when {
                manifest == null -> notice(manual, "This server has no update feature.")
                offer == null || !UpdatePolicy.androidNewer(offer, installedCode) ->
                    notice(manual, "You're up to date. (current $installedName)")
                else -> fetch(client, offer)
            }
        } catch (e: CancellationException) {
            throw e
        } catch (e: Exception) {
            notice(manual, "Couldn't check for updates. ${e.message.orEmpty()}".trim())
        } finally {
            _state.update { it.copy(checking = false) }
        }
    }

    private fun notice(manual: Boolean, text: String) {
        if (manual) _state.update { it.copy(notice = text) }
    }

    /** Keeps one verified copy per version: a file that already matches is reused, the rest are removed. */
    private suspend fun fetch(client: RelayClient, offer: PlatformUpdate) {
        val code = offer.code ?: return
        val dir = File(app.noBackupFilesDir, "updates").apply { mkdirs() }
        val target = File(dir, "airis-$code-${offer.version}.apk")
        if (!verifyDownload(target, offer)) {
            val part = File(dir, "airis-$code.part")
            try {
                client.downloadUpdate(UpdatePlatform.ANDROID, part)
                if (!verifyDownload(part, offer)) {
                    throw IllegalStateException("The downloaded file doesn't match the server's info.")
                }
                if (!part.renameTo(target)) throw IllegalStateException("Couldn't save the downloaded file.")
            } finally {
                part.delete()
            }
        }
        dir.listFiles()?.filter { it.name != target.name }?.forEach { it.delete() }
        _state.update {
            it.copy(ready = ReadyUpdate(offer.version, code, target), notice = "New version ${offer.version} downloaded.")
        }
    }

    /**
     * Starts the install of [ready]. Without the "install unknown apps" permission this opens its settings page
     * instead. The result arrives at [UpdateReceiver] through [onInstallResult].
     */
    fun install(ready: ReadyUpdate) {
        if (!app.packageManager.canRequestPackageInstalls()) {
            val intent = Intent(
                android.provider.Settings.ACTION_MANAGE_UNKNOWN_APP_SOURCES,
                android.net.Uri.parse("package:${app.packageName}"),
            ).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            runCatching { app.startActivity(intent) }
            _state.update { it.copy(notice = "Allow app installs from this source, then tap again.") }
            return
        }
        scope.launch(Dispatchers.IO) {
            runCatching { writeSession(ready) }
                .onFailure { _state.update { s -> s.copy(notice = "Couldn't start the install. ${it.message.orEmpty()}".trim()) } }
        }
    }

    private fun writeSession(ready: ReadyUpdate) {
        val installer = app.packageManager.packageInstaller
        val silentPermitted = app.checkSelfPermission("android.permission.UPDATE_PACKAGES_WITHOUT_USER_ACTION") ==
            PackageManager.PERMISSION_GRANTED
        val mode = UpdatePolicy.installMode(Build.VERSION.SDK_INT, installerOfRecord(), app.packageName, silentPermitted)
        val params = PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL).apply {
            setAppPackageName(app.packageName)
            setSize(ready.file.length())
            if (Build.VERSION.SDK_INT >= 31) {
                setRequireUserAction(
                    if (mode == InstallMode.SILENT) PackageInstaller.SessionParams.USER_ACTION_NOT_REQUIRED
                    else PackageInstaller.SessionParams.USER_ACTION_REQUIRED,
                )
            }
        }
        val id = installer.createSession(params)
        installer.openSession(id).use { session ->
            session.openWrite("base.apk", 0, ready.file.length()).use { out ->
                ready.file.inputStream().use { it.copyTo(out) }
                session.fsync(out)
            }
            val result = Intent(app, UpdateReceiver::class.java).setAction(UpdateReceiver.ACTION_RESULT)
            // Mutable so that the system can add the status extras to the intent.
            val pending = PendingIntent.getBroadcast(
                app, id, result, PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_MUTABLE,
            )
            session.commit(pending.intentSender)
        }
    }

    @Suppress("DEPRECATION")
    private fun installerOfRecord(): String? =
        if (Build.VERSION.SDK_INT >= 30) app.packageManager.getInstallSourceInfo(app.packageName).installingPackageName
        else app.packageManager.getInstallerPackageName(app.packageName)

    /** Called by [UpdateReceiver] when the system reports the install's result (not for a pending user step). */
    fun onInstallResult(status: Int, message: String?) {
        if (status == PackageInstaller.STATUS_SUCCESS) return
        _state.update { it.copy(notice = "Couldn't install (code $status). ${message.orEmpty()}".trim()) }
    }
}

/** File name of a verified download: airis-<versionCode>-<version>.apk */
private val DOWNLOAD_NAME = Regex("""airis-(\d+)-(.+)\.apk""")

/** Receives the PackageInstaller status; asks the user to confirm when the system requires it. */
class UpdateReceiver : android.content.BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        val status = intent.getIntExtra(PackageInstaller.EXTRA_STATUS, PackageInstaller.STATUS_FAILURE)
        if (status == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            @Suppress("DEPRECATION")
            val confirm = intent.getParcelableExtra<Intent>(Intent.EXTRA_INTENT)
            confirm?.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)
            if (confirm != null) runCatching { context.startActivity(confirm) }
            return
        }
        (context.applicationContext as AirisApp).updates.onInstallResult(
            status,
            intent.getStringExtra(PackageInstaller.EXTRA_STATUS_MESSAGE),
        )
    }

    companion object {
        const val ACTION_RESULT = "kr.airis.app.UPDATE_RESULT"
    }
}
