package kr.airis.app.ui

import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.window.DialogProperties
import kr.airis.core.API_VERSION
import kr.airis.core.ApiSide
import kr.airis.core.ApiVerdict

/** The popup text: both API versions, and which side to update when the numbers say so. */
fun apiBlockText(verdict: ApiVerdict.Mismatch, appApi: String = API_VERSION): String {
    val server = verdict.serverApi ?: "Unknown"
    val hint = when (verdict.side) {
        ApiSide.SERVER_OLDER -> "Update the server."
        ApiSide.APP_OLDER -> "Update the app."
        ApiSide.UNKNOWN -> if (verdict.serverApi == null) "The server may be an old version." else ""
    }
    return listOf(
        "The app and server API versions don't match, so this app can't be used.",
        "",
        "App API version: $appApi",
        "Server API version: $server",
        "",
        hint,
    ).joinToString("\n").trimEnd()
}

/** Blocking and not dismissable: only a re-check or a new server address gets past it. */
@Composable
fun ApiBlockedDialog(verdict: ApiVerdict.Mismatch, onRecheck: () -> Unit, onSettings: () -> Unit) {
    AlertDialog(
        onDismissRequest = {},
        properties = DialogProperties(dismissOnBackPress = false, dismissOnClickOutside = false),
        title = { Text("Can't use this app") },
        text = { Text(apiBlockText(verdict)) },
        confirmButton = { TextButton(onClick = onRecheck) { Text("Check again") } },
        dismissButton = { TextButton(onClick = onSettings) { Text("Open settings") } },
    )
}
