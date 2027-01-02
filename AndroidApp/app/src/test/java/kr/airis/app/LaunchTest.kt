package kr.airis.app

import android.Manifest
import android.app.NotificationManager
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.junit4.v2.createAndroidComposeRule
import androidx.compose.ui.test.onNodeWithText
import androidx.compose.ui.test.performClick
import kr.airis.core.Conversation
import kr.airis.core.Done
import kr.airis.core.Engine
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.Robolectric
import org.robolectric.RobolectricTestRunner
import org.robolectric.Shadows.shadowOf
import org.robolectric.annotation.Config

/** Starts the real application, activity and service. The Keystore itself is not available here. */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [36], application = AirisApp::class)
class LaunchTest {
    @get:Rule val rule = createAndroidComposeRule<MainActivity>()

    @Test fun firstLaunchShowsSettings() {
        rule.onNodeWithText("Save and connect").assertIsDisplayed()
        // No address is assumed; the user is asked for one, and saving nothing does not crash.
        rule.onNodeWithText("Enter a server address. Example: http://100.64.0.1:8788", useUnmergedTree = true).assertExists()
        rule.onNodeWithText("Save and connect").performClick()
        rule.onNodeWithText("Enter a server address.").assertExists()
    }

    @Test fun serviceStartsInForegroundAndNotificationIsPosted() {
        val app = rule.activity.application as AirisApp
        rule.runOnUiThread {
            val service = Robolectric.buildService(RelayService::class.java).create().startCommand(0, 1)
            assertNotNull(shadowOf(service.get()).lastForegroundNotification)
            service.destroy()

            shadowOf(app).grantPermissions(Manifest.permission.POST_NOTIFICATIONS)
            Notifications.finished(app, Conversation(5, "점검", Engine.CODEX), Done(text = "끝"))
        }
        val manager = app.getSystemService(NotificationManager::class.java)
        val posted = shadowOf(manager).getNotification("5", 2)
        assertEquals("Task finished", posted.extras.getCharSequence("android.title").toString())
    }
}
