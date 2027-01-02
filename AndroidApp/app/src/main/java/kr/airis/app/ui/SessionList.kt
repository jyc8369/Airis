package kr.airis.app.ui

import kr.airis.core.relativeTimeText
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
import androidx.compose.foundation.layout.size
import androidx.compose.material3.AlertDialog
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.draw.rotate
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
import kr.airis.core.defaultEngine
import kr.airis.core.offeredEngines
import kr.airis.core.RunState
import kr.airis.core.partitionConversations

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
    onRename: (Long, String) -> Unit = { _, _ -> },
    onArchive: (Long, Boolean) -> Unit = { _, _ -> },
    onDocs: () -> Unit = {},
    onFork: (Long) -> Unit = {},
) {
    var creating by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf<Conversation?>(null) }
    var renaming by remember { mutableStateOf<Conversation?>(null) }
    var archiveOpen by rememberSaveable { mutableStateOf(false) }
    val (active, recent, archived) = partitionConversations(state.conversations)

    Box(Modifier.fillMaxSize()) {
        Column(Modifier.fillMaxSize()) {
            TopBar("Airis") {
                MainTabs(MainTab.CHAT, onSelect = { if (it == MainTab.DOCS) onDocs() })
                IconAction(Icons.Gauge, "Usage", onUsage)
                IconAction(Icons.Settings, "Settings", onSettings)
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
                listOf("In progress" to active, "Recent" to recent).forEach { (title, list) ->
                    if (list.isNotEmpty()) {
                        item(key = title) {
                            Text(title, Modifier.padding(start = 4.dp, top = 8.dp), color = Dim, style = MaterialTheme.typography.titleSmall)
                        }
                        items(list, key = { it.id }) { c -> SessionRow(c, actions(c, onRename = { renaming = it }, onArchive, onDelete = { deleting = it }, onFork = onFork), { onOpen(c.id) }) }
                    }
                }
                if (archived.isNotEmpty()) {
                    item(key = "archive") {
                        Row(
                            Modifier.fillMaxWidth().padding(top = 12.dp).clip(MaterialTheme.shapes.small)
                                .clickable(onClickLabel = "Expand archive") { archiveOpen = !archiveOpen }
                                .padding(horizontal = 4.dp, vertical = 6.dp),
                            verticalAlignment = Alignment.CenterVertically,
                        ) {
                            Icon(Icons.Chevron, null, tint = Dim, modifier = Modifier.size(16.dp).rotate(if (archiveOpen) 90f else 0f))
                            Spacer(Modifier.width(6.dp))
                            Text("Archive · ${archived.size}", color = Dim, style = MaterialTheme.typography.titleSmall)
                        }
                    }
                    if (archiveOpen) {
                        items(archived, key = { "archived-${it.id}" }) { c ->
                            SessionRow(c, actions(c, onRename = { renaming = it }, onArchive, onDelete = { deleting = it }, onFork = onFork), { onOpen(c.id) })
                        }
                    }
                }
                if (state.listLoaded && state.conversations.isEmpty()) {
                    item { Text("No chats yet.", Modifier.padding(16.dp), color = Dim) }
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
            Text("New chat")
        }
    }

    if (creating) {
        EngineSheet("New chat", "Start", defaultEngine(Engine.CLAUDE, offeredEngines(state.models)), state.models, onDismiss = { creating = false }) { engine, model, effort ->
            creating = false
            onCreate(engine, model, effort)
        }
    }
    renaming?.let { c ->
        RenameDialog(c.title, onConfirm = { renaming = null; onRename(c.id, it) }, onDismiss = { renaming = null })
    }
    deleting?.let { c ->
        AlertDialog(
            onDismissRequest = { deleting = null },
            title = { Text("Delete chat?") },
            text = { Text(c.displayTitle) },
            confirmButton = { TextButton({ deleting = null; onDelete(c.id) }) { Text("Delete", color = ErrorRed) } },
            dismissButton = { TextButton({ deleting = null }) { Text("Cancel") } },
        )
    }
}

/** What a long press on a row offers. */
private class RowActions(
    val rename: () -> Unit,
    val archive: () -> Unit,
    val delete: () -> Unit,
    val fork: () -> Unit,
)

private fun actions(
    c: Conversation,
    onRename: (Conversation) -> Unit,
    onArchive: (Long, Boolean) -> Unit,
    onDelete: (Conversation) -> Unit,
    onFork: (Long) -> Unit,
) = RowActions(
    rename = { onRename(c) },
    archive = { onArchive(c.id, !c.archived) },
    delete = { onDelete(c) },
    fork = { onFork(c.id) },
)

@OptIn(ExperimentalFoundationApi::class)
@Composable
private fun SessionRow(c: Conversation, actions: RowActions, onClick: () -> Unit) {
    val status = when (c.state) {
        RunState.RUNNING -> "Running"
        RunState.QUEUED -> "Queued"
        RunState.INTERRUPTED -> "Interrupted"
        RunState.IDLE -> relativeTimeText(c.updated, System.currentTimeMillis())
    }
    val agents = c.runningAgents.takeIf { it > 0 }?.let { " · $it sub-agents" }
    var menu by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface1)
                .combinedClickable(onClick = onClick, onLongClick = { menu = true }, onLongClickLabel = "Menu")
                .padding(16.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            EngineDot(c.engine)
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f)) {
                Text(c.displayTitle, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.titleMedium)
                Text("${c.engine.label} · $status${agents.orEmpty()}", color = Dim, style = MaterialTheme.typography.bodySmall)
            }
        }
        ConversationMenu(
            expanded = menu,
            onDismiss = { menu = false },
            archived = c.archived,
            onRename = actions.rename,
            onArchive = actions.archive,
            onDelete = actions.delete,
            onFork = actions.fork,
        )
    }
}
