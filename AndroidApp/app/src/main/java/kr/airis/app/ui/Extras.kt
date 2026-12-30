package kr.airis.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.border
import androidx.compose.foundation.layout.WindowInsets
import androidx.compose.foundation.layout.safeDrawing
import androidx.compose.foundation.layout.windowInsetsPadding
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.ui.draw.drawBehind
import androidx.compose.ui.graphics.Path
import androidx.compose.ui.text.font.FontWeight
import kr.airis.core.AgentRow
import kr.airis.core.AgentTree
import kr.airis.core.agentColumn
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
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

/** Colors of the agent tree: orange while running, green when done. Failed uses ErrorRed. */
private val RunOrange = Color(0xFFEB8A5E)
private val DoneGreen = Color(0xFF4CAF7D)

/** Horizontal step between two indent columns, in dp. */
private const val TREE_STEP_DP = 28f

private fun agentColor(state: AgentState): Color = when (state) {
    AgentState.RUNNING -> RunOrange
    AgentState.DONE -> DoneGreen
    AgentState.FAILED -> ErrorRed
}

private fun agentStateLabel(state: AgentState): String = when (state) {
    AgentState.RUNNING -> "작업 중"
    AgentState.DONE -> "완료"
    AgentState.FAILED -> "실패"
}

/**
 * The sub-agents of the open conversation as a tree under the main conversation.
 * Full screen (not a sheet) so that screenshot tests can capture it. Tapping a card opens its detail at the bottom.
 */
@Composable
fun AgentsScreen(agents: List<Agent>, rootName: String, rootSubtitle: String, onClose: () -> Unit) {
    val tree = remember(agents) { AgentTree.build(agents) }
    val now = rememberNow()
    var picked by remember { mutableStateOf<String?>(null) }
    val pickedRow = picked?.let { id -> tree.rows.firstOrNull { it.id == id } }

    Column(
        Modifier.fillMaxSize().background(Color.Black).windowInsetsPadding(WindowInsets.safeDrawing),
    ) {
        Row(Modifier.fillMaxWidth().height(56.dp).padding(horizontal = 8.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClickLabel = "뒤로 가기", onClick = onClose), contentAlignment = Alignment.Center) {
                Icon(Icons.Back, "뒤로 가기", tint = Ink, modifier = Modifier.size(22.dp))
            }
            Text("하위 에이전트", Modifier.weight(1f).padding(start = 4.dp), color = Ink, style = MaterialTheme.typography.titleLarge)
            Box(Modifier.size(44.dp).clip(CircleShape).clickable(onClickLabel = "닫기", onClick = onClose), contentAlignment = Alignment.Center) {
                Icon(Icons.Close, "닫기", tint = Ink, modifier = Modifier.size(22.dp))
            }
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Line))

        Row(
            Modifier.padding(horizontal = 20.dp, vertical = 14.dp),
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            SummaryChip("모두 ${tree.total}개", null)
            SummaryChip("작업 중 ${tree.running}", RunOrange)
            SummaryChip("완료 ${tree.done}", DoneGreen)
            if (tree.failed > 0) SummaryChip("실패 ${tree.failed}", ErrorRed)
        }

        Box(Modifier.weight(1f).fillMaxWidth()) {
            Column(
                Modifier.fillMaxSize().verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 24.dp),
            ) {
                RootCard(rootName, rootSubtitle, running = tree.running > 0)
                if (tree.rows.isEmpty()) {
                    Text("하위 에이전트가 없습니다.", Modifier.padding(top = 12.dp), color = Dim, style = MaterialTheme.typography.bodyMedium)
                }
                tree.rows.forEach { row ->
                    TreeRow(row, now) { picked = row.id }
                }
            }
            if (pickedRow != null) {
                Box(Modifier.fillMaxSize().background(Color.Black.copy(alpha = 0.5f)).clickable(onClick = { picked = null }))
                AgentDetailPanel(pickedRow, tree, rootName, now, Modifier.align(Alignment.BottomCenter))
            }
        }
    }
}

@Composable
private fun SummaryChip(text: String, dot: Color?) {
    Row(
        Modifier.clip(CircleShape).background(Surface1).padding(horizontal = 12.dp, vertical = 7.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (dot != null) {
            Box(Modifier.size(7.dp).clip(CircleShape).background(dot))
            Spacer(Modifier.width(6.dp))
        }
        Text(text, color = Dim, style = MaterialTheme.typography.labelLarge)
    }
}

/** The main conversation at the top of the tree. */
@Composable
private fun RootCard(name: String, subtitle: String, running: Boolean) {
    val shape = RoundedCornerShape(14.dp)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(Surface1)
            .border(1.dp, if (running) RunOrange.copy(alpha = 0.8f) else Line, shape)
            .padding(horizontal = 14.dp, vertical = 12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).clip(CircleShape).background(Ink))
            Spacer(Modifier.width(10.dp))
            Text(name, Modifier.weight(1f), color = Ink, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold), maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
        if (subtitle.isNotBlank()) {
            Text(subtitle, Modifier.padding(top = 6.dp), color = Dim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
        }
    }
}

/** One card with the elbow that joins it to its parent, and the lines of ancestors that still have siblings below. */
@Composable
private fun TreeRow(row: AgentRow, now: Long, onClick: () -> Unit) {
    val running = row.agent.state == AgentState.RUNNING
    Box(
        Modifier.fillMaxWidth().drawBehind {
            val step = TREE_STEP_DP.dp.toPx()
            val midY = size.height / 2
            val line = 1.5.dp.toPx()
            for (guide in row.guides) {
                val x = agentTrunk(guide.owner, step)
                drawLine(if (guide.running) RunOrange else Line, Offset(x, 0f), Offset(x, size.height), strokeWidth = line)
            }
            val x = agentTrunk(row.level - 1, step)
            val left = row.column * step
            val path = Path().apply {
                moveTo(x, 0f)
                lineTo(x, midY)
                lineTo(left, midY)
                if (!row.isLast) {
                    moveTo(x, midY)
                    lineTo(x, size.height)
                }
            }
            drawPath(path, if (running) RunOrange else Line, style = Stroke(line))
        }.padding(start = (row.column * TREE_STEP_DP).dp, top = 6.dp, bottom = 6.dp),
    ) {
        AgentCard(row.agent, now, onClick)
    }
}

/**
 * The x position (px) of the trunk that a node at [level] draws for its children.
 * The main conversation (level 0) and each level sit in the gap left of their cards, so lines never run under a card.
 */
private fun agentTrunk(level: Int, step: Float): Float =
    if (level <= 0) step / 2 else agentColumn(level) * step - step / 2

@Composable
private fun AgentCard(agent: Agent, now: Long, onClick: () -> Unit) {
    val running = agent.state == AgentState.RUNNING
    val shape = RoundedCornerShape(14.dp)
    val status = agent.status?.takeIf { it.isNotBlank() } ?: agentStateLabel(agent.state)
    Column(
        Modifier.fillMaxWidth().clip(shape).background(Surface1)
            .border(1.dp, if (running) RunOrange.copy(alpha = 0.8f) else Line, shape)
            .clickable(onClickLabel = "세부 보기", onClick = onClick)
            .padding(horizontal = 14.dp, vertical = 12.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).clip(CircleShape).background(agentColor(agent.state)))
            Spacer(Modifier.width(10.dp))
            Text(
                agent.title.ifBlank { "이름 없음" }, Modifier.weight(1f),
                color = Ink, style = MaterialTheme.typography.bodyLarge.copy(fontWeight = FontWeight.SemiBold),
                maxLines = 1, overflow = TextOverflow.Ellipsis,
            )
        }
        Text(
            "$status · ${durationText(agentElapsedSeconds(agent, now))}",
            Modifier.padding(top = 6.dp), color = Dim, style = MaterialTheme.typography.bodySmall,
            maxLines = 2, overflow = TextOverflow.Ellipsis,
        )
    }
}

/** The bottom detail of one agent. Only the fields the agent actually has are shown. */
@Composable
private fun AgentDetailPanel(row: AgentRow, tree: AgentTree, rootName: String, now: Long, modifier: Modifier) {
    val agent = row.agent
    val children = tree.children(agent.id)
    Column(
        modifier.fillMaxWidth().clip(RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp)).background(Surface2)
            .clickable(onClick = {}) // Taps on the panel do not reach the scrim behind it.
            .padding(start = 20.dp, end = 20.dp, top = 10.dp, bottom = 28.dp),
    ) {
        Box(Modifier.align(Alignment.CenterHorizontally).size(width = 36.dp, height = 4.dp).clip(CircleShape).background(Dim.copy(alpha = 0.5f)))
        Row(Modifier.padding(top = 16.dp), verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).clip(CircleShape).background(agentColor(agent.state)))
            Spacer(Modifier.width(10.dp))
            Text(
                agent.title.ifBlank { "이름 없음" }, Modifier.weight(1f),
                color = Ink, style = MaterialTheme.typography.titleMedium, maxLines = 2, overflow = TextOverflow.Ellipsis,
            )
        }
        Spacer(Modifier.height(10.dp))
        DetailField("맡긴 쪽", tree.parentOf(row)?.title?.ifBlank { "이름 없음" } ?: rootName)
        agent.model?.takeIf { it.isNotBlank() }?.let { DetailField("모델", it) }
        agent.status?.takeIf { it.isNotBlank() }?.let { DetailField("지금 하는 일", it) }
        DetailField("걸린 시간", durationText(agentElapsedSeconds(agent, now)))
        if (children.isNotEmpty()) {
            DetailField("아래에 맡긴 것", "${children.size}개 (${children.joinToString { it.title.ifBlank { "이름 없음" } }})")
        }
    }
}

@Composable
private fun DetailField(label: String, value: String) {
    Column {
        Row(Modifier.fillMaxWidth().padding(vertical = 12.dp), verticalAlignment = Alignment.Top) {
            Text(label, color = Dim, style = MaterialTheme.typography.bodyMedium)
            Spacer(Modifier.width(12.dp))
            Text(value, Modifier.weight(1f), color = Ink, style = MaterialTheme.typography.bodyMedium, textAlign = TextAlign.End)
        }
        Box(Modifier.fillMaxWidth().height(1.dp).background(Line))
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
