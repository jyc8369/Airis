package kr.airis.app.ui

import android.text.format.DateUtils
import androidx.compose.foundation.ExperimentalFoundationApi
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.ExtendedFloatingActionButton
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kr.airis.core.AppState
import kr.airis.core.Conversation
import kr.airis.core.Engine
import kr.airis.core.RunState

@Composable
fun SessionListScreen(
    state: AppState,
    onOpen: (Long) -> Unit,
    onCreate: (Engine, String?, String?) -> Unit,
    onDelete: (Long) -> Unit,
    onSettings: () -> Unit,
    onRetry: () -> Unit,
    onPick: () -> Unit = {},
    onUsage: () -> Unit = {},
) {
    var creating by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<Conversation?>(null) }
    val (active, recent) = state.conversations.partition { it.state.active }

    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            TopBar("Airis") {
                IconAction(Icons.Gauge, "사용량", onUsage)
                IconAction(Icons.Settings, "설정", onSettings)
            }
            linkText(state.link)?.let {
                Text(
                    it,
                    Modifier.padding(horizontal = 12.dp).fillMaxWidth().clip(MaterialTheme.shapes.small)
                        .background(Surface1).clickable(onClick = onRetry).padding(12.dp),
                    color = Dim, style = MaterialTheme.typography.bodyMedium,
                )
            }
            LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(start = 12.dp, end = 12.dp, top = 8.dp, bottom = 96.dp),
                verticalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                listOf("진행 중" to active, "최근" to recent).forEach { (title, list) ->
                    if (list.isNotEmpty()) {
                        item(key = title) {
                            Text(title, Modifier.padding(start = 4.dp, top = 8.dp), color = Dim, style = MaterialTheme.typography.titleSmall)
                        }
                        items(list, key = { it.id }) { c -> SessionRow(c, { onOpen(c.id) }, { deleting = c }) }
                    }
                }
                if (state.listLoaded && state.conversations.isEmpty()) {
                    item { Text("아직 대화가 없습니다.", Modifier.padding(16.dp), color = Dim) }
                }
            }
        }
        ExtendedFloatingActionButton(
            onClick = { onPick(); creating = true },
            modifier = Modifier.align(Alignment.BottomEnd).padding(20.dp),
            containerColor = Ink,
            contentColor = Color.Black,
            shape = MaterialTheme.shapes.extraLarge,
        ) {
            Icon(Icons.Plus, null)
            Spacer(Modifier.width(8.dp))
            Text("새 대화")
        }
    }

    if (creating) {
        EngineSheet("새 대화", "시작", Engine.CLAUDE, state.models, onDismiss = { creating = false }) { engine, model, effort ->
            creating = false
            onCreate(engine, model, effort)
        }
    }
    deleting?.let { c ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("대화를 삭제할까요?") },
            text = { Text(c.displayTitle) },
            confirmButton = { TextButton({ deleting = null; onDelete(c.id) }) { Text("삭제", color = ErrorRed) } },
            dismissButton = { TextButton({ deleting = null }) { Text("취소") } },
        )
    }
}

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRow(c: Conversation, onClick: () -> Unit, onLongClick: () -> Unit) {
    val status = when (c.state) {
        RunState.RUNNING -> "작업 중"
        RunState.QUEUED -> "대기 중"
        RunState.INTERRUPTED -> "중단됨"
        RunState.IDLE -> DateUtils.getRelativeTimeSpanString(c.updated, System.currentTimeMillis(), DateUtils.MINUTE_IN_MILLIS).toString()
    }
    Row(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface1)
            .combinedClickable(onClick = onClick, onLongClick = onLongClick, onLongClickLabel = "삭제")
            .padding(16.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        EngineDot(c.engine)
        Spacer(Modifier.width(14.dp))
        Column(Modifier.weight(1f)) {
            Text(c.displayTitle, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
            Text("${c.engine.label} · $status", color = Dim, style = MaterialTheme.typography.bodySmall)
        }
    }
}
