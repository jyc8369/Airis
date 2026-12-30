package kr.airis.app

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.SystemBarStyle
import androidx.activity.compose.setContent
import androidx.activity.enableEdgeToEdge
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.runtime.mutableStateOf
import kr.airis.app.ui.AirisRoot

class MainActivity : ComponentActivity() {
    private val permission = registerForActivityResult(ActivityResultContracts.RequestPermission()) {
        // A newly granted permission lets the device token reach the server.
        (application as AirisApp).syncPush()
    }
    private var askedThisRun = false
    private val openRequest = mutableStateOf<Long?>(null)

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val black = SystemBarStyle.dark(android.graphics.Color.TRANSPARENT)
        enableEdgeToEdge(black, black)
        if (savedInstanceState == null) take(intent)
        val app = application as AirisApp
        setContent { AirisRoot(app, openRequest, ::askNotifications) }
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        take(intent)
    }

    private fun take(intent: Intent) {
        // Local notifications pass a long; the push system passes the id from its data as text.
        val id = intent.getLongExtra(Notifications.EXTRA_CONVERSATION, -1).takeIf { it >= 0 }
            ?: intent.getStringExtra(Notifications.EXTRA_CONVERSATION)?.toLongOrNull()
        if (id != null && id >= 0) openRequest.value = id
    }

    private fun askNotifications() {
        if (Build.VERSION.SDK_INT >= 33 && !askedThisRun &&
            checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
        ) {
            askedThisRun = true
            permission.launch(Manifest.permission.POST_NOTIFICATIONS)
        }
    }
}
