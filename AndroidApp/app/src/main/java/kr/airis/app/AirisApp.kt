package kr.airis.app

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
import kr.airis.core.Link
import kr.airis.core.RelaySession
import kr.airis.core.ServerAddress
import kr.airis.core.ServerConfig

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
    val foreground = MutableStateFlow(false)
    val serviceRunning = MutableStateFlow(false)
    val alwaysConnected = MutableStateFlow(false)

    override fun onCreate() {
        super.onCreate()
        settings = Settings(this)
        alwaysConnected.value = settings.alwaysConnected
        Notifications.createChannels(this)
        session = RelaySession(scope, onTurnFinished = { conversation, done ->
            if (!foreground.value) Notifications.finished(this, conversation, done)
        })
        applySettings()

        ProcessLifecycleOwner.get().lifecycle.addObserver(object : DefaultLifecycleObserver {
            override fun onStart(owner: LifecycleOwner) {
                foreground.value = true
                // Do not make the user sit out a long backoff.
                if (session.state.value.link == Link.OFFLINE) session.reconnect()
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
        val token = settings.token()
        val address = ServerAddress.parse(settings.address)
        session.configure(
            if (token != null && address is ServerAddress.Result.Ok) ServerConfig(address.url, token) else null,
        )
    }

    fun setAlwaysConnected(on: Boolean) {
        settings.setAlwaysConnected(on)
        alwaysConnected.value = on
    }
}
