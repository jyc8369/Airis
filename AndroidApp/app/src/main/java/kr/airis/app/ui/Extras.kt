package kr.airis.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import java.text.SimpleDateFormat
import java.util.Locale
import kotlinx.coroutines.delay
import kr.airis.core.Agent
import kr.airis.core.AgentState
import kr.airis.core.ContextLevel
import kr.airis.core.ContextUsage
import kr.airis.core.Conversation
import kr.airis.core.UsageBar
import kr.airis.core.agentElapsedSeconds
import kr.airis.core.agentsLine
import kr.airis.core.canCompact
import kr.airis.core.clampPercent
import kr.airis.core.contextLevel
import kr.airis.core.contextPercent
import kr.airis.core.contextRemaining
import kr.airis.core.durationText
import kr.airis.core.sizeText

/** A clock that ticks once a second, for elapsed times on screen. */
@Composable
fun rememberNow(): Long {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            now = System.currentTimeMillis()
            delay(1000)
        }
    }
    return now
}

private val Warn = Color(0xFFFBBF24)

fun ContextLevel.tint(): Color = when (this) {
    ContextLevel.NORMAL -> Ink
    ContextLevel.WARN -> Warn
    ContextLevel.DANGER -> ErrorRed
}

/** Circle showing how full the context window is. Hidden by the caller when the server sends no window. */
@Composable
fun ContextRing(percent: Double, level: ContextLevel, onClick: () -> Unit) {
    Box(
        Modifier.padding(end = 4.dp).size(40.dp).clip(CircleShape).clickable(onClickLabel = "컨텍스트 사용량", onClick = onClick),
        contentAlignment = Alignment.Center,
    ) {
        Canvas(Modifier.size(32.dp)) {
            val stroke = 3.dp.toPx()
            val inset = stroke / 2
            val arc = Size(size.width - stroke, size.height - stroke)
            drawArc(Line, 0f, 360f, useCenter = false, topLeft = Offset(inset, inset), size = arc, style = Stroke(stroke))
            drawArc(
                level.tint(), -90f, (percent / 100 * 360).toFloat(), useCenter = false,
                topLeft = Offset(inset, inset), size = arc, style = Stroke(stroke),
            )
        }
        Text(Math.round(percent).toString(), style = MaterialTheme.typography.labelSmall.copy(fontSize = 10.sp), color = Ink)
    }
}

/** Compact summary of the bars for Claude, Codex and Grok. Unknown engines show a dash. */
@Composable
fun UsageBarsRow(bars: List<UsageBar>, onClick: () -> Unit) {
    Row(
        Modifier.fillMaxWidth().clickable(onClickLabel = "사용량 보기", onClick = onClick).padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        bars.forEach { bar ->
            Text(bar.engine.label, color = Dim, style = MaterialTheme.typography.bodySmall)
            Spacer(Modifier.width(6.dp))
            val percent = bar.percent?.let(::clampPercent)
            Box(Modifier.width(44.dp).height(4.dp).clip(CircleShape).background(Line)) {
                if (percent != null) {
                    Box(Modifier.fillMaxWidth((percent / 100).toFloat()).height(4.dp).clip(CircleShape).background(bar.engine.color))
                }
            }
            Spacer(Modifier.width(6.dp))
            Text(percent?.let { Math.round(it).toString() } ?: "–", color = Ink, style = MaterialTheme.typography.labelMedium)
            Spacer(Modifier.width(16.dp))
        }
        Spacer(Modifier.weight(1f))
        Icon(Icons.Chevron, null, tint = Dim, modifier = Modifier.size(18.dp))
    }
}

/** The context report: what the server reported, nothing more. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ContextReportSheet(
    info: Conversation,
    context: ContextUsage,
    running: Boolean,
    onCompact: () -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Surface1,
    ) {
        Column(
            Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("컨텍스트 사용량", style = MaterialTheme.typography.titleLarge)
            val percent = contextPercent(context)
            Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface2).padding(18.dp)) {
                if (percent != null) {
                    Text("${Math.round(percent)}%", style = MaterialTheme.typography.headlineSmall, color = contextLevel(percent).tint())
                    LinearProgressIndicator(
                        progress = { (percent / 100).toFloat() },
                        modifier = Modifier.fillMaxWidth().padding(vertical = 10.dp).height(8.dp).clip(MaterialTheme.shapes.small),
                        color = contextLevel(percent).tint(),
                        trackColor = Line,
                    )
                }
                Text(
                    buildString {
                        append("사용 ${"%,d".format(context.used)}")
                        context.window?.takeIf { it > 0 }?.let { append(" / 전체 ${"%,d".format(it)}") }
                    },
                    color = Dim, style = MaterialTheme.typography.bodySmall,
                )
                contextRemaining(context)?.let {
                    Text("남은 토큰 ${"%,d".format(it)}", color = Dim, style = MaterialTheme.typography.bodySmall)
                }
            }
            Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface2).padding(horizontal = 18.dp, vertical = 6.dp)) {
                ReportRow("AI", info.engine.label)
                context.model?.takeIf { it.isNotBlank() }?.let { ReportRow("모델", it) }
                ReportRow("압축 횟수", "${context.compactions}번")
                if (context.updated > 0) ReportRow("마지막 갱신", stamp(context.updated))
            }
            if (canCompact(info.engine) && !running) {
                Row(
                    Modifier.fillMaxWidth().height(52.dp).clip(MaterialTheme.shapes.large).background(Ink)
                        .clickable(onClickLabel = "컨텍스트 압축", onClick = onCompact),
                    horizontalArrangement = Arrangement.Center,
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Icon(Icons.Compact, null, tint = Color.Black, modifier = Modifier.size(18.dp))
                    Spacer(Modifier.width(8.dp))
                    Text("컨텍스트 압축", color = Color.Black, style = MaterialTheme.typography.titleMedium)
                }
            }
        }
    }
}

@Composable
private fun ReportRow(label: String, value: String) {
    Row(Modifier.fillMaxWidth().padding(vertical = 10.dp), verticalAlignment = Alignment.CenterVertically) {
        Text(label, color = Dim, style = MaterialTheme.typography.bodyMedium)
        Spacer(Modifier.weight(1f))
        Text(value, color = Ink, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.End)
    }
}

private fun stamp(ms: Long): String = SimpleDateFormat("yyyy년 M월 d일 a h:mm", Locale.KOREA).format(ms)

/** A line under the conversation that opens the list of sub-agents. */
@Composable
fun AgentsLine(agents: List<Agent>, onClick: () -> Unit) {
    val text = agentsLine(agents) ?: return
    Row(
        Modifier.padding(horizontal = 12.dp).fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface1)
            .clickable(onClickLabel = "하위 에이전트 보기", onClick = onClick).padding(horizontal = 14.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Icon(Icons.Users, null, tint = Dim, modifier = Modifier.size(18.dp))
        Spacer(Modifier.width(10.dp))
        Text(text, Modifier.weight(1f), color = Dim, style = MaterialTheme.typography.bodyMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Icon(Icons.Chevron, null, tint = Dim, modifier = Modifier.size(18.dp))
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun AgentsSheet(agents: List<Agent>, onDismiss: () -> Unit) {
    val now = rememberNow()
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Surface1,
    ) {
        LazyColumn(
            Modifier.fillMaxWidth(),
            contentPadding = PaddingValues(start = 20.dp, end = 20.dp, bottom = 24.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            item { Text("하위 에이전트", style = MaterialTheme.typography.titleLarge, modifier = Modifier.padding(bottom = 6.dp)) }
            items(agents, key = { it.id }) { agent ->
                Column(Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface2).padding(16.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(agent.title.ifBlank { "이름 없는 작업" }, Modifier.weight(1f), style = MaterialTheme.typography.titleMedium, maxLines = 1, overflow = TextOverflow.Ellipsis)
                        val (label, tint) = when (agent.state) {
                            AgentState.RUNNING -> "작업 중" to Warn
                            AgentState.DONE -> "완료" to Dim
                            AgentState.FAILED -> "실패" to ErrorRed
                        }
                        Text(label, color = tint, style = MaterialTheme.typography.labelMedium)
                    }
                    val detail = listOfNotNull(
                        durationText(agentElapsedSeconds(agent, now)),
                        agent.status?.takeIf { it.isNotBlank() },
                    ).joinToString("  ")
                    Text(detail, color = Dim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(top = 4.dp))
                }
            }
        }
    }
}

/** Rename dialog; a blank title is not accepted. */
@Composable
fun RenameDialog(current: String, onConfirm: (String) -> Unit, onDismiss: () -> Unit) {
    var text by remember { mutableStateOf(current) }
    AlertDialog(
        onDismissRequest = onDismiss,
        title = { Text("이름 바꾸기") },
        text = {
            OutlinedTextField(
                value = text,
                onValueChange = { text = it },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )
        },
        confirmButton = {
            TextButton(onClick = { if (text.isNotBlank()) onConfirm(text.trim()) }, enabled = text.isNotBlank()) { Text("저장") }
        },
        dismissButton = { TextButton(onClick = onDismiss) { Text("취소") } },
    )
}

/** The actions of one conversation, as a popup menu. */
@Composable
fun ConversationMenu(
    expanded: Boolean,
    onDismiss: () -> Unit,
    archived: Boolean,
    onRename: () -> Unit,
    onArchive: () -> Unit,
    onDelete: () -> Unit,
    onCompact: (() -> Unit)? = null,
) {
    DropdownMenu(expanded, onDismiss, shape = MaterialTheme.shapes.medium, containerColor = Surface2) {
        DropdownMenuItem(text = { Text("이름 바꾸기") }, leadingIcon = { Icon(Icons.Pencil, null, tint = Ink) }, onClick = { onDismiss(); onRename() })
        if (onCompact != null) {
            DropdownMenuItem(text = { Text("컨텍스트 압축") }, leadingIcon = { Icon(Icons.Compact, null, tint = Ink) }, onClick = { onDismiss(); onCompact() })
        }
        DropdownMenuItem(
            text = { Text(if (archived) "아카이브 해제" else "아카이브") },
            leadingIcon = { Icon(Icons.Archive, null, tint = Ink) },
            onClick = { onDismiss(); onArchive() },
        )
        DropdownMenuItem(text = { Text("삭제", color = ErrorRed) }, leadingIcon = { Icon(Icons.Trash, null, tint = ErrorRed) }, onClick = { onDismiss(); onDelete() })
    }
}
