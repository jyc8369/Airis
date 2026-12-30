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
    val server = verdict.serverApi ?: "알 수 없음"
    val hint = when (verdict.side) {
        ApiSide.SERVER_OLDER -> "서버를 업데이트하세요."
        ApiSide.APP_OLDER -> "앱을 업데이트하세요."
        ApiSide.UNKNOWN -> if (verdict.serverApi == null) "구버전 서버일 수 있습니다." else ""
    }
    return listOf(
        "앱과 서버의 API 버전이 맞지 않아 이 앱을 사용할 수 없습니다.",
        "",
        "앱 API 버전: $appApi",
        "서버 API 버전: $server",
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
        title = { Text("사용할 수 없습니다") },
        text = { Text(apiBlockText(verdict)) },
        confirmButton = { TextButton(onClick = onRecheck) { Text("다시 확인") } },
        dismissButton = { TextButton(onClick = onSettings) { Text("설정 열기") } },
    )
}
