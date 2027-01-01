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
        TopBar("설정", onBack.takeIf { canGoBack })
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            OutlinedTextField(
                server, { server = it; error = null }, Modifier.fillMaxWidth(),
                label = { Text("서버 주소") }, singleLine = true, shape = MaterialTheme.shapes.medium,
                placeholder = { Text(ServerAddress.EXAMPLE) },
                supportingText = if (server.isBlank()) {
                    { Text("서버 주소를 입력하세요. 예: ${ServerAddress.EXAMPLE}") }
                } else {
                    null
                },
                keyboardOptions = KeyboardOptions(keyboardType = KeyboardType.Uri, autoCorrectEnabled = false),
            )
            error?.let { Text(it, color = ErrorRed, style = MaterialTheme.typography.bodyMedium) }
            linkText(link)?.let { Text(it, color = Dim, style = MaterialTheme.typography.bodyMedium) }
            Text(
                "http는 Tailscale IP 주소(100.64.0.0/10)에만 허용됩니다. 그 밖의 주소는 https가 필요합니다. 휴대전화의 Tailscale이 켜져 있어야 합니다.",
                color = Dim, style = MaterialTheme.typography.bodySmall,
            )
            Text("푸시 알림: ${pushState.label}", color = Dim, style = MaterialTheme.typography.bodyMedium)
            Text("현재 버전 $appVersion", color = Dim, style = MaterialTheme.typography.bodyMedium)
            updateNotice?.let { Text(it, color = Dim, style = MaterialTheme.typography.bodySmall) }
            TextButton(onClick = onCheckUpdate, enabled = !checking) {
                Text(if (checking) "확인하는 중..." else "업데이트 확인")
            }
            Button(
                onClick = {
                    when (val parsed = ServerAddress.parse(server)) {
                        is ServerAddress.Result.Rejected -> error = parsed.reason
                        is ServerAddress.Result.Ok -> onSave(parsed.url)
                    }
                },
                modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp),
            ) { Text("저장하고 연결") }

            Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface1).padding(16.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(Modifier.weight(1f).padding(end = 12.dp)) {
                        Text("항상 연결", style = MaterialTheme.typography.titleMedium)
                        Text(
                            "배터리를 더 씁니다. 알림 하나가 계속 표시됩니다. 끄면 앱을 보고 있거나 작업 중일 때만 연결합니다.",
                            color = Dim, style = MaterialTheme.typography.bodySmall,
                        )
                    }
                    Switch(always, onAlways)
                }
                if (always) {
                    Text(
                        "화면이 꺼진 동안 알림이 늦으면 배터리 최적화에서 Airis를 제외하세요. 제외하면 배터리를 더 쓸 수 있습니다.",
                        Modifier.padding(top = 12.dp), color = Dim, style = MaterialTheme.typography.bodySmall,
                    )
                    TextButton({
                        // The system list screen; needs no permission.
                        runCatching { context.startActivity(Intent(Settings.ACTION_IGNORE_BATTERY_OPTIMIZATION_SETTINGS)) }
                    }) { Text("배터리 최적화 설정 열기") }
                }
            }
        }
    }
}
