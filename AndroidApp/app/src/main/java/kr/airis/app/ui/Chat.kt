package kr.airis.app.ui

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
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.key
import androidx.compose.runtime.mutableLongStateOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.delay
import kr.airis.core.ChatState
import kr.airis.core.Engine
import kr.airis.core.Entry
import kr.airis.core.Link
import kr.airis.core.ModelCatalog
import kr.airis.core.Role

@Composable
fun ChatScreen(
    chat: ChatState,
    link: Link,
    draft: String,
    onDraft: (String) -> Unit,
    onBack: () -> Unit,
    onSend: (String) -> Unit,
    onStop: () -> Unit,
    onSwitch: (Engine, String?, String?) -> Unit,
    models: ModelCatalog = emptyMap(),
    onPick: () -> Unit = {},
) {
    var switching by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val engine = chat.info?.engine

    Column(Modifier.fillMaxSize()) {
        TopBar(chat.info?.displayTitle ?: "대화", onBack, linkText(link)) {
            if (engine != null) {
                Row(
                    Modifier.padding(end = 8.dp).clip(MaterialTheme.shapes.extraLarge).background(Surface1)
                        .clickable(onClickLabel = "엔진 바꾸기") {
                            // The keyboard must not stay up over the sheet.
                            focus.clearFocus()
                            onPick()
                            switching = true
                        }
                        .padding(horizontal = 12.dp, vertical = 8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    EngineDot(engine)
                    Spacer(Modifier.width(8.dp))
                    Text(engine.label, style = MaterialTheme.typography.labelLarge)
                }
            }
        }
        // A new list per conversation so that scroll positions do not carry over.
        key(chat.id) { Transcript(chat, Modifier.weight(1f)) }
        Composer(chat, draft, onDraft, onSend, onStop)
    }

    if (switching && engine != null) {
        // Starts from the current choice, so confirming unchanged does not reset it.
        EngineSheet(
            "엔진 바꾸기", "바꾸기", engine, models, chat.info?.model, chat.info?.effort,
            onDismiss = { switching = false },
        ) { e, model, effort ->
            switching = false
            onSwitch(e, model, effort)
        }
    }
}

@Composable
private fun Transcript(chat: ChatState, modifier: Modifier) {
    val list = rememberLazyListState()
    // The list is laid out bottom-up: index 0 is the newest row and stays pinned while it grows.
    LaunchedEffect(chat.entries.size, chat.statuses.size, chat.partial.isEmpty()) {
        if (list.firstVisibleItemIndex <= 3) list.scrollToItem(0)
    }
    LaunchedEffect(chat.entries.lastOrNull()?.takeIf { it.role == Role.USER }?.seq) { list.scrollToItem(0) }

    Box(modifier.fillMaxWidth()) {
        if (!chat.loaded && chat.entries.isEmpty()) {
            CircularProgressIndicator(Modifier.align(Alignment.Center).size(28.dp), color = Dim, strokeWidth = 2.dp)
        }
        LazyColumn(
            Modifier.fillMaxSize(),
            state = list,
            reverseLayout = true,
            contentPadding = PaddingValues(horizontal = 16.dp, vertical = 12.dp),
            verticalArrangement = Arrangement.spacedBy(14.dp, Alignment.Top),
        ) {
            if (chat.running) item(key = "working") { Working(chat.runningSince) }
            if (chat.partial.isNotEmpty()) item(key = "partial") { Markdown(chat.partial) }
            if (chat.statuses.isNotEmpty()) item(key = "status") { Statuses(chat.statuses) }
            items(chat.entries.asReversed(), key = { it.seq }) { EntryRow(it) }
        }
    }
}

@Composable
private fun EntryRow(entry: Entry) {
    if (entry.role == Role.USER) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
            SelectionContainer {
                Text(
                    entry.text,
                    Modifier.padding(start = 48.dp).clip(MaterialTheme.shapes.large).background(Surface2)
                        .padding(horizontal = 16.dp, vertical = 10.dp),
                )
            }
        }
        return
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        if (entry.text.isNotBlank()) SelectionContainer { Markdown(entry.text) }
        val note = entry.error ?: if (entry.stopped) "멈췄습니다." else if (!entry.ok) "실패했습니다." else null
        if (note != null) StatusRow(note, if (entry.stopped) Dim else ErrorRed)
    }
}

@Composable
private fun StatusRow(text: String, color: Color = Dim) {
    Row(
        Modifier.clip(MaterialTheme.shapes.small).background(Surface1).padding(horizontal = 12.dp, vertical = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Box(Modifier.size(5.dp).clip(CircleShape).background(color))
        Spacer(Modifier.width(8.dp))
        Text(text, color = color, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun Statuses(statuses: List<String>) {
    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) { statuses.forEach { StatusRow(it) } }
}

@Composable
private fun Working(since: Long?) {
    var now by remember { mutableLongStateOf(System.currentTimeMillis()) }
    LaunchedEffect(Unit) {
        while (true) {
            now = System.currentTimeMillis()
            delay(1000)
        }
    }
    val seconds = ((now - (since ?: now)) / 1000).coerceAtLeast(0)
    Text("작업 중 · ${seconds}초", color = Dim, style = MaterialTheme.typography.bodySmall)
}

fun footer(chat: ChatState): String = listOfNotNull(
    chat.model ?: "기본 모델",
    chat.effort,
    chat.context?.let {
        if (it < 1000) "컨텍스트 $it" else "컨텍스트 " + String.format(Locale.US, "%.1fk", it / 1000.0)
    },
).joinToString(" · ")

@Composable
private fun Composer(chat: ChatState, draft: String, onDraft: (String) -> Unit, onSend: (String) -> Unit, onStop: () -> Unit) {
    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 6.dp)) {
        Row(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(Surface1).padding(start = 18.dp, end = 6.dp, top = 4.dp, bottom = 4.dp),
            verticalAlignment = Alignment.Bottom,
        ) {
            BasicTextField(
                draft,
                onDraft,
                Modifier.weight(1f).heightIn(min = 44.dp, max = 160.dp).semantics { contentDescription = "메시지 입력" },
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = Ink),
                cursorBrush = SolidColor(Ink),
                decorationBox = { field ->
                    Box(Modifier.padding(vertical = 9.dp), contentAlignment = Alignment.CenterStart) {
                        if (draft.isEmpty()) Text(if (chat.running) "진행 중인 작업에 덧붙이기" else "메시지", color = Dim)
                        field()
                    }
                },
            )
            val text = draft.trim()
            // Running with nothing typed: the button stops. Typing turns it back into send.
            val stop = chat.running && text.isEmpty()
            val enabled = stop || text.isNotEmpty()
            IconButton(
                onClick = { if (stop) onStop() else onSend(text) },
                enabled = enabled,
                modifier = Modifier.size(44.dp).clip(CircleShape).background(if (enabled) Ink else Surface2),
            ) {
                Icon(if (stop) Icons.Stop else Icons.Send, if (stop) "멈춤" else "보내기", tint = if (enabled) Color.Black else Dim)
            }
        }
        Text(footer(chat), Modifier.padding(start = 18.dp, top = 4.dp), color = Dim, style = MaterialTheme.typography.labelSmall)
    }
}
