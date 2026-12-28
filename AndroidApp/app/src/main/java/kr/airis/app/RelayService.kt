package kr.airis.app

import android.app.NotificationManager
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.collectLatest
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.launch
import kr.airis.core.Link

/**
 * Keeps the process, and with it the session's event stream, alive while something is running or
 * "always connected" is on. No wake lock: incoming data wakes the device.
 * The type is specialUse because dataSync would be cut off after six hours.
 */
class RelayService : Service() {
    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.Main.immediate)
    private var watching = false

    private val app get() = application as AirisApp

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val running = app.session.state.value.conversations.count { it.state.active }
        val notification = Notifications.service(this, running)
        try {
            if (Build.VERSION.SDK_INT >= 34) {
                startForeground(Notifications.SERVICE_ID, notification, ServiceInfo.FOREGROUND_SERVICE_TYPE_SPECIAL_USE)
            } else {
                startForeground(Notifications.SERVICE_ID, notification)
            }
        } catch (e: IllegalStateException) {
            // Android refused to (re)start it from the background.
            stopSelf()
            return START_NOT_STICKY
        }
        app.serviceRunning.value = true
        if (!watching) {
            watching = true
            watch()
        }
        return START_STICKY
    }

    private fun watch() {
        scope.launch {
            combine(app.alwaysConnected, app.session.state) { always, state ->
                val running = state.conversations.count { it.state.active }
                // After a sticky restart the list is not loaded yet; give it a moment before giving up.
                val unknown = !state.listLoaded && state.link != Link.NOT_CONFIGURED && state.link != Link.AUTH_FAILED
                Triple(serviceNeeded(state.link, always, running > 0), unknown, running)
            }.distinctUntilChanged().collectLatest { (needed, unknown, running) ->
                getSystemService(NotificationManager::class.java)
                    .notify(Notifications.SERVICE_ID, Notifications.service(this@RelayService, running))
                if (!needed) {
                    // A message added to a running turn can start a follow-up turn a few seconds
                    // after `done`, and a stopped service cannot be restarted from the background.
                    delay(if (unknown) 30_000 else 8_000)
                    app.serviceRunning.value = false
                    stopForeground(STOP_FOREGROUND_REMOVE)
                    stopSelf()
                }
            }
        }
    }

    override fun onDestroy() {
        app.serviceRunning.value = false
        scope.cancel()
        super.onDestroy()
    }

    companion object {
        fun start(context: Context) {
            // Refused if the app left the foreground in the meantime; then there is nothing to do.
            runCatching { context.startForegroundService(Intent(context, RelayService::class.java)) }
        }
    }
}
