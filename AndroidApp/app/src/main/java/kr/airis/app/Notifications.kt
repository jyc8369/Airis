package kr.airis.app

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import kr.airis.core.Conversation
import kr.airis.core.Done
import kr.airis.core.RunState

object Notifications {
    private const val SERVICE = "connection"
    private const val DONE = "done"
    const val SERVICE_ID = 1
    const val EXTRA_CONVERSATION = "conversation"

    fun createChannels(context: Context) {
        val manager = context.getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(NotificationChannel(SERVICE, "Connection", NotificationManager.IMPORTANCE_LOW))
        manager.createNotificationChannel(NotificationChannel(DONE, "Task done", NotificationManager.IMPORTANCE_HIGH))
    }

    private fun open(context: Context, id: Long?): PendingIntent {
        val intent = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP)
        if (id != null) intent.putExtra(EXTRA_CONVERSATION, id)
        return PendingIntent.getActivity(
            context, id?.hashCode() ?: 0, intent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )
    }

    fun service(context: Context, running: Int): Notification =
        Notification.Builder(context, SERVICE)
            .setSmallIcon(R.drawable.ic_stat)
            .setContentTitle(if (running > 0) "${running} chats running" else "Keeping the server connection")
            .setContentIntent(open(context, null))
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .build()

    fun finished(context: Context, conversation: Conversation, done: Done?) {
        val title = when {
            done?.stopped == true -> "Task stopped"
            done?.ok == false -> "Task failed"
            done == null && conversation.state == RunState.INTERRUPTED -> "Task interrupted"
            else -> "Task finished"
        }
        val detail = (done?.error ?: done?.text)?.take(200)?.takeIf { it.isNotBlank() }
        val text = listOfNotNull(conversation.displayTitle, detail).joinToString("\n")
        post(context, conversation.id, title, text)
    }

    /**
     * A "turn finished" push. It uses the same tag and id as [finished], so it replaces the local
     * notification of that conversation instead of adding a second one.
     */
    fun pushed(context: Context, id: Long, title: String, body: String) = post(context, id, title, body)

    private fun post(context: Context, id: Long, title: String, text: String) {
        if (Build.VERSION.SDK_INT >= 33 &&
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) return
        val notification = Notification.Builder(context, DONE)
            .setSmallIcon(R.drawable.ic_stat)
            .setContentTitle(title)
            .setContentText(text)
            .setStyle(Notification.BigTextStyle().bigText(text))
            .setContentIntent(open(context, id))
            .setAutoCancel(true)
            // The answer stays hidden on a locked screen that hides sensitive content.
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .build()
        context.getSystemService(NotificationManager::class.java)
            .notify(id.toString(), 2, notification)
    }

    fun cancel(context: Context, id: Long) =
        context.getSystemService(NotificationManager::class.java).cancel(id.toString(), 2)
}
