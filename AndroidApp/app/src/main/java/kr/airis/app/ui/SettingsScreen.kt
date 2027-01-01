package kr.airis.app.ui

import android.content.Intent
import android.provider.Settings
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import kr.airis.core.Link
import kr.airis.core.PushState
import kr.airis.core.ServerAddress

@Composable
fun SettingsScreen(
    address: String,
    link: Link,
    always: Boolean,
    canGoBack: Boolean,
    onBack: () -> Unit,
    onAlways: (Boolean) -> Unit,
    onSave: (String) -> Unit,
    pushState: PushState = PushState.NO_SERVER,
    appVersion: String = "",
    updateNotice: String? = null,
    checking: Boolean = false,
    onCheckUpdate: () -> Unit = {},
) {
    var server by rememberSaveable { mutableStateOf(address) }
    var error by remember { mutableStateOf<String?>(null) }
    val context = LocalContext.current

    Column(Modifier.fillMaxSize()) {
        TopBar("Settings", onBack.takeIf { canGoBack })
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                server, { server = it; error = null }, Modifier.fillMaxWidth(),
                label = { Text("Server address") }, singleLine = true, shape = MaterialTheme.shapes.medium,
                placeholder = { Text(ServerAddress.EXAMPLE) },
                supportingText = if (server.isBlank()) {
                    { Text("Enter a server address. Example: ${ServerAddress.EXAMPLE}") }
                } else {
                    null
                },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
            )
            error?.let { Text(it, color = ErrorRed, style = MaterialTheme.typography.bodyMedium) }
            linkText(link)?.let { Text(it, color = Dim, style = MaterialTheme.typography.bodyMedium) }
            Text(
                "Plain http is allowed only for Tailscale IP addresses (100.64.0.0/10). Other addresses need https. Tailscale must be on for this phone.",
                color = Dim, style = MaterialTheme.typography.bodySmall,
            )
            Text("Push notifications: ${pushState.label}", color = Dim, style = MaterialTheme.typography.bodyMedium)
            Text("Current version $appVersion", color = Dim, style = MaterialTheme.typography.bodyMedium)
            updateNotice?.let { Text(it, color = Dim, style = MaterialTheme.typography.bodySmall) }
            TextButton(onClick = onCheckUpdate, enabled = !checking) {
                Text(if (checking) "Checking..." else "Check for updates")
            }
            Button(
                onClick = {
                    when (val parsed = ServerAddress.parse(server)) {
                        is ServerAddress.Result.Rejected -> error = parsed.reason
                        is ServerAddress.Result.Ok -> onSave(parsed.url)
                    }
                },
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            ) { Text("Save and connect") }

            Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface1).padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text("Always connected", style = MaterialTheme.typography.titleMedium)
                        Text(
                            "Uses more battery. One notification stays visible. Turn off to connect only while you're viewing the app or a task is running.",
                            color = Dim, style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Switch(always, onAlways)
                }
                if (always) {
                    Text(
                        "If notifications are late while the screen is off, exclude Airis from battery optimization. Excluding it uses more battery.",
                        Modifier.padding(top = 12.dp), color = Dim, style = MaterialTheme.typography.bodySmall,
                    )
                    TextButton({
                        // The system list screen; needs no permission.
                        runCatching { context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }
                    }) { Text("Open battery optimization settings") }
                }
            }
        }
    }
}
