package kr.airis.app

import java.io.File
import android.app.Application
import android.net.ConnectivityManager
import android.net.Network
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.ProcessLifecycleOwner
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Mutex
import kotlinx.coroutines.sync.withLock
import kr.airis.core.DocsStore
import kr.airis.core.Link
import kr.airis.core.PushState
import kr.airis.core.RelayClient
import kr.airis.core.RelaySession
import kr.airis.core.ServerAddress
import kr.airis.core.ServerConfig
import kr.airis.core.pushPlan
import kr.airis.core.pushState as decidePushState

/**
 * Whether the event stream is needed and its keep-alive interval: only while the app is in front or
 * the service runs, and pinged rarely when nothing is happening in the background.
 */
fun connectionPlan(foreground: Boolean, serviceRunning: Boolean, anyRunning: Boolean, always: Boolean): Pair<Boolean, Int> =
    (foreground || serviceRunning) to (if (!foreground && always && !anyRunning) 300 else 60)

fun serviceNeeded(link: Link, always: Boolean, anyRunning: Boolean): Boolean =
    link != Link.NOT_CONFIGURED && link != Link.AUTH_FAILED && (always || anyRunning)

class AirisApp : Application() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    lateinit var settings: Settings
        private set
    lateinit var session: RelaySession
        private set
    /** Checks for and installs newer Android builds from the Airis server. */
    lateinit var updates: UpdateController
        private set
    /** Sync and saved copy for the docs screen. */
    lateinit var docs: DocsController
        private set
    val foreground = MutableStateFlow(false)
    val serviceRunning = MutableStateFlow(false)
    val alwaysConnected = MutableStateFlow(false)
    /** The push state Settings shows. */
    val pushState = MutableStateFlow(PushState.NO_SERVER)
    /** Whether the server at the saved address reported FCM set up; null when it did not answer. */
    private var serverFcm: Boolean? = null
    private val pushLock = Mutex()

    override fun onCreate() {
        super.onCreate()
        settings = Settings(this)
        alwaysConnected.value = settings.alwaysConnected
        docs = DocsController(DocsStore(File(filesDir, "docs")), { settings.address }, scope)
        Notifications.createChannels(this)
        updates = UpdateController(this, scope, settings)
        session = RelaySession(scope, onTurnFinished = { conversation, done ->
            if (!foreground.value) Notifications.finished(this, conversation, done)
        })
        applySettings()

        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                foreground.value = true
                // The notification permission may have been changed in the system settings meanwhile.
                publishPushState()
                // Re-checks the API contract and the stream at once, without waiting out a backoff.
                session.reconnect()
                updates.checkIfDue()
            }

            override fun onStop(owner: LifecycleOwner) { foreground.value = false }
        })
        scope.launch {
            combine(foreground, serviceRunning, session.state, alwaysConnected) { front, service, state, always ->
                connectionPlan(front, service, state.anyRunning, always)
            }.distinctUntilChanged().collect { (wanted, ping) -> session.setWanted(wanted, ping) }
        }
        // A foreground service may only be started while the app is in front.
        scope.launch {
            combine(foreground, alwaysConnected, session.state) { front, always, state ->
                front && serviceNeeded(state.link, always, state.anyRunning)
            }.distinctUntilChanged().collect { if (it) RelayService.start(this@AirisApp) }
        }
        getSystemService(ConnectivityManager::class.java)?.registerDefaultNetworkCallback(
            object : ConnectivityManager.NetworkCallback() {
                private var current: Network? = null
                override fun onAvailable(network: Network) {
                    scope.launch {
                        val changed = current != network
                        current = network
                        if (changed || session.state.value.link == Link.OFFLINE) session.reconnect()
                    }
                }

                override fun onLost(network: Network) {
                    scope.launch { if (current == network) current = null }
                }
            },
        )
    }

    fun applySettings() {
        val address = ServerAddress.parse(settings.address)
        session.configure(if (address is ServerAddress.Result.Ok) ServerConfig(address.url) else null)
        syncPush()
    }

    /**
     * Brings the server in line with the device token: removes the registration at an old address
     * and sends the token to the current one. [token] is the fresh FCM token, if one was just received.
     * Failures are kept quiet and retried on the next call.
     */
    fun syncPush(token: String? = null) {
        scope.launch {
            pushLock.withLock {
                if (!PushRegistrar.configured(this@AirisApp)) {
                    pushState.value = PushState.NO_APP_CONFIG
                    return@withLock
                }
                // A failed token read keeps the stored token, so it is not taken off the server.
                val device = token ?: PushRegistrar.fetchToken() ?: settings.pushRegistration?.token
                val address = ServerAddress.parse(settings.address)
                val server = (address as? ServerAddress.Result.Ok)?.url
                val plan = pushPlan(settings.pushRegistration, server, device)
                plan.unregister?.let { old ->
                    // Best effort: an old server that cannot be reached keeps the entry until it expires.
                    runCatching { RelayClient(ServerConfig(old.server)).unregisterPush(old.token) }
                    settings.pushRegistration = null
                }
                plan.register?.let { new ->
                    runCatching { RelayClient(ServerConfig(new.server)).registerPush(new.token) }
                        .onSuccess { settings.pushRegistration = new }
                }
                serverFcm = server?.let {
                    runCatching { RelayClient(ServerConfig(it)).pushCapabilities().fcm }.getOrNull()
                }
                publishPushState()
            }
        }
    }

    private fun publishPushState() {
        val address = ServerAddress.parse(settings.address) is ServerAddress.Result.Ok
        pushState.value = decidePushState(
            appConfigured = PushRegistrar.configured(this),
            serverAddressSet = address,
            serverFcm = serverFcm == true,
            permitted = PushRegistrar.permitted(this),
        )
    }

    fun setAlwaysConnected(on: Boolean) {
        settings.setAlwaysConnected(on)
        alwaysConnected.value = on
    }
}
