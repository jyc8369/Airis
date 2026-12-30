package kr.airis.app

import com.google.firebase.messaging.FirebaseMessagingService
import com.google.firebase.messaging.RemoteMessage
import kr.airis.core.pushConversation

/** Receives the FCM token and the "turn finished" push. Only runs when the app has a Firebase config. */
class PushService : FirebaseMessagingService() {
    private val app get() = application as AirisApp

    override fun onNewToken(token: String) {
        app.syncPush(token)
    }

    override fun onMessageReceived(message: RemoteMessage) {
        val id = pushConversation(message.data) ?: return
        // In front, the conversation already shows the result through the open event stream.
        if (app.foreground.value) return
        val title = message.data["title"] ?: message.notification?.title ?: "Airis"
        val body = message.data["body"] ?: message.notification?.body.orEmpty()
        Notifications.pushed(this, id, title, body)
    }
}
