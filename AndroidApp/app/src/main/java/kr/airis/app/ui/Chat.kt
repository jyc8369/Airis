package kr.airis.app.ui

import androidx.compose.foundation.ExperimentalFoundationApi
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
import androidx.compose.foundation.lazy.LazyListState
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.content.ReceiveContentListener
import androidx.compose.foundation.content.TransferableContent
import androidx.compose.foundation.content.consume
import androidx.compose.foundation.content.contentReceiver
import androidx.compose.foundation.text.BasicTextField
import android.net.Uri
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
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.platform.LocalFocusManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.unit.dp
import java.util.Locale
import kotlinx.coroutines.delay
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.activity.result.contract.ActivityResultContracts
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.TextButton
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import kr.airis.core.ChatState
import kr.airis.core.MAX_ATTACHMENTS
import kr.airis.core.OutgoingFile
import kr.airis.core.UsageState
import kr.airis.core.attachmentProblem
import kr.airis.core.canCompact
import kr.airis.core.contextLevel
import kr.airis.core.contextPercent
import kr.airis.core.usageBars
import kr.airis.core.Engine
import kr.airis.core.Entry
import kr.airis.core.Link
import kr.airis.core.ModelCatalog
import kr.airis.core.Role
import kr.airis.core.replyTimeText
import android.content.ClipData
import android.content.ClipboardManager

@Composable
fun ChatScreen(
    chat: ChatState,
    link: Link,
    draft: String,
    onDraft: (String) -> Unit,
    onBack: () -> Unit,
    onSend: (String, List<OutgoingFile>, (Boolean) -> Unit) -> Unit,
    onStop: () -> Unit,
    onSwitch: (Engine, String?, String?) -> Unit,
    models: ModelCatalog = emptyMap(),
    onPick: () -> Unit = {},
    usage: UsageState = UsageState.Loading,
    onUsage: () -> Unit = {},
    onRename: (String) -> Unit = {},
    onArchive: (Boolean) -> Unit = {},
    onCompact: () -> Unit = {},
    onDelete: () -> Unit = {},
    load: suspend (String) -> ByteArray = { ByteArray(0) },
    onFork: () -> Unit = {},
    onDocs: () -> Unit = {},
    files: List<OutgoingFile> = emptyList(),
    onFiles: (List<OutgoingFile>) -> Unit = {},
    loadDelegateJobs: suspend () -> List<kr.airis.core.DelegateJob> = { emptyList() },
    lists: MutableMap<Long, LazyListState>? = null,
    onQueueAction: (String, Boolean) -> Unit = { _, _ -> },
    quotes: List<ChatQuote> = emptyList(),
    onQuotes: (List<ChatQuote>) -> Unit = {},
    loadWork: suspend (String) -> kr.airis.core.WorkDetail = { kr.airis.core.WorkDetail() },
) {
    var switching by remember { mutableStateOf(false) }
    var menu by remember { mutableStateOf(false) }
    var renaming by remember { mutableStateOf(false) }
    var deleting by remember { mutableStateOf(false) }
    var reporting by remember { mutableStateOf(false) }
    var agentsOpen by remember { mutableStateOf(false) }
    val focus = LocalFocusManager.current
    val info = chat.info
    val engine = info?.engine
    val context = info?.context
    val percent = contextPercent(context)

    Column(Modifier.fillMaxSize()) {
        TopBar(info?.displayTitle ?: "Chat", onBack, linkText(link)) {
            // The docs browser opens in a sheet, so this chat stays where it is.
            TextButton(onClick = onDocs) { Text("Docs", color = Dim) }
            if (engine != null) {
                Row(
                    Modifier.padding(end = 8.dp).clip(MaterialTheme.shapes.extraLarge).background(Surface1)
                        .clickable(onClickLabel = "Change engine") {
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
            if (info != null) {
                Box {
                    IconAction(Icons.More, "More") { focus.clearFocus(); menu = true }
                    ConversationMenu(
                        expanded = menu,
                        onDismiss = { menu = false },
                        archived = info.archived,
                        onRename = { renaming = true },
                        onArchive = { onArchive(!info.archived) },
                        onDelete = { deleting = true },
                        onCompact = if (canCompact(info.engine) && !chat.running) onCompact else null,
                        onFork = onFork,
                    )
                }
            }
        }
        UsageBarsRow(usageBars(usage), onUsage)
        // A new list per conversation so that scroll positions do not carry over.
        key(chat.id) { Transcript(chat, Modifier.weight(1f), load, lists?.getOrPut(chat.id) { LazyListState() }, loadWork) }
        AgentsLine(info?.agents.orEmpty()) { agentsOpen = true }
        DelegateJobsLine(loadDelegateJobs)
        if (!info?.queued.isNullOrEmpty()) {
            LazyColumn(Modifier.fillMaxWidth().heightIn(max = 180.dp).padding(horizontal = 12.dp)) {
                if (info?.queuePaused == true) item { Text("Queue paused", color = Dim) }
                items(info?.queued.orEmpty(), key = { it.id }) { held ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text(held.text.ifBlank { held.attachments.joinToString { it.name } },
                            Modifier.weight(1f), maxLines = 2)
                        TextButton({ onQueueAction(held.id, true) }) { Text("Send now") }
                        TextButton({ onQueueAction(held.id, false) }) { Text("Delete") }
                    }
                }
            }
        }
        Composer(
            chat, draft, onDraft, onSend, onStop,
            files = files, onFiles = onFiles, quotes = quotes, onQuotes = onQuotes, percent = percent, onContext = { reporting = true },
        )
    }

    if (switching && engine != null) {
        // Starts from the current choice, so confirming unchanged does not reset it.
        EngineSheet(
            "Change engine", "Change", engine, models, chat.info?.model, chat.info?.effort,
            onDismiss = { switching = false },
        ) { e, model, effort ->
            switching = false
            onSwitch(e, model, effort)
        }
    }
    // Opens without a percentage too, when the server has reported no usage yet.
    if (reporting && info != null) {
        ContextReportSheet(info, context, chat.running, onCompact = { reporting = false; onCompact() }, onDismiss = { reporting = false })
    }
    if (agentsOpen) {
        Dialog(onDismissRequest = { agentsOpen = false }, properties = DialogProperties(usePlatformDefaultWidth = false)) {
            AgentsScreen(
                info?.agents.orEmpty(),
                rootName = "${info?.engine?.label ?: "Claude"} (main chat)",
                rootSubtitle = info?.displayTitle.orEmpty(),
            ) { agentsOpen = false }
        }
    }
    if (renaming && info != null) {
        RenameDialog(info.title, onConfirm = { renaming = false; onRename(it) }, onDismiss = { renaming = false })
    }
    if (deleting && info != null) {
        AlertDialog(
            onDismissRequest = { deleting = false },
            title = { Text("Delete chat?") },
            text = { Text(info.displayTitle) },
            confirmButton = { TextButton({ deleting = false; onDelete() }) { Text("Delete", color = ErrorRed) } },
            dismissButton = { TextButton({ deleting = false }) { Text("Cancel") } },
        )
    }
}

@Composable
private fun Transcript(chat: ChatState, modifier: Modifier, load: suspend (String) -> ByteArray, kept: LazyListState?, loadWork: suspend (String) -> kr.airis.core.WorkDetail) {
    // A kept list (per conversation) survives leaving the chat; otherwise the list is local.
    val own = rememberLazyListState()
    val list = kept ?: own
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
            // 24dp between entries, as on the desktop.
            verticalArrangement = Arrangement.spacedBy(24.dp, Alignment.Top),
        ) {
            if (chat.running) item(key = "working") { Working(chat.runningSince) }
            if (chat.partial.isNotEmpty()) item(key = "partial") { Markdown(chat.partial) }
            if (chat.work.isNotEmpty()) item(key = "work") { WorkLog(chat.work.toSortedMap().values.toList(), 0, loadWork) }
            if (chat.statuses.isNotEmpty()) item(key = "status") { Statuses(chat.statuses) }
            items(chat.entries.asReversed(), key = { it.seq }) { EntryRow(it, load, loadWork) }
        }
    }
}

@Composable
private fun EntryRow(entry: Entry, load: suspend (String) -> ByteArray, loadWork: suspend (String) -> kr.airis.core.WorkDetail) {
    if (entry.role == Role.USER) {
        Box(Modifier.fillMaxWidth(), contentAlignment = Alignment.CenterEnd) {
            Column(
                Modifier.padding(start = 48.dp).clip(MaterialTheme.shapes.large).background(Surface2)
                    .padding(horizontal = 16.dp, vertical = 10.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                entry.attachments.forEach { MessageAttachment(it, load) }
                if (entry.text.isNotEmpty()) SelectionContainer { Text(entry.text) }
            }
        }
        return
    }
    Column(Modifier.fillMaxWidth(), verticalArrangement = Arrangement.spacedBy(8.dp)) {
        WorkLog(entry.work, entry.workDropped, loadWork)
        if (entry.text.isNotBlank()) QuoteSelection { Markdown(entry.text) }
        entry.attachments.forEach { MessageAttachment(it, load) }
        val note = entry.error ?: if (entry.stopped) "Stopped." else if (!entry.ok) "Failed." else null
        if (note != null) StatusRow(note, if (entry.stopped) Dim else ErrorRed)
        if (entry.text.isNotEmpty()) ReplyFooter(entry)
    }
}

/** A small dim row under a reply: Copy puts the raw markdown on the clipboard, then the reply time. */
@Composable
private fun ReplyFooter(entry: Entry) {
    val context = LocalContext.current
    var copied by remember { mutableStateOf(false) }
    LaunchedEffect(copied) {
        if (copied) {
            delay(1500)
            copied = false
        }
    }
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        Text(
            if (copied) "Copied" else "Copy",
            Modifier.clip(MaterialTheme.shapes.small).clickable(onClickLabel = "Copy reply") {
                context.getSystemService(ClipboardManager::class.java)
                    .setPrimaryClip(ClipData.newPlainText("reply", entry.text))
                copied = true
            }.padding(horizontal = 8.dp, vertical = 4.dp),
            color = Dim,
            style = MaterialTheme.typography.labelMedium,
        )
        if (entry.time > 0) {
            Text(
                replyTimeText(entry.time),
                Modifier.padding(start = 6.dp),
                color = Dim,
                style = MaterialTheme.typography.labelMedium,
            )
        }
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
    Text("Working · ${seconds}s", color = Dim, style = MaterialTheme.typography.bodySmall)
}

/** Model and effort under the composer. The context use is the pill beside it. */
fun footer(chat: ChatState): String = listOfNotNull(
    chat.model ?: "Default model",
    chat.effort,
).joinToString(" · ")

/**
 * Files pasted or sent by the keyboard (images, GIFs, documents). Plain text is left to the field,
 * so text paste works as before. Only items with a content URI are taken.
 */
@OptIn(ExperimentalFoundationApi::class)
private fun Modifier.pasteFiles(onUris: (List<Uri>) -> Unit): Modifier = contentReceiver(
    object : ReceiveContentListener {
        override fun onReceive(transferableContent: TransferableContent): TransferableContent? {
            val uris = mutableListOf<Uri>()
            val rest = transferableContent.consume { item -> item.uri?.let { uris += it; true } ?: false }
            onUris(uris)
            return rest
        }
    },
)

@Composable
private fun Composer(
    chat: ChatState,
    draft: String,
    onDraft: (String) -> Unit,
    onSend: (String, List<OutgoingFile>, (Boolean) -> Unit) -> Unit,
    onStop: () -> Unit,
    files: List<OutgoingFile>,
    onFiles: (List<OutgoingFile>) -> Unit,
    quotes: List<ChatQuote>,
    onQuotes: (List<ChatQuote>) -> Unit,
    percent: Double?,
    onContext: () -> Unit,
) {
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    // The picked files belong to the conversation and stay there until the server takes the message.
    val latestFiles = rememberUpdatedState(files)
    var problem by remember(chat.id) { mutableStateOf<String?>(null) }
    // Files from the file picker, the clipboard and the keyboard all come through here.
    fun addPicked(uris: List<Uri>) {
        if (uris.isEmpty()) return
        scope.launch {
            val picked = withContext(Dispatchers.IO) { uris.mapNotNull { runCatching { readPicked(context, it) }.getOrNull() } }
            val all = latestFiles.value + picked
            val why = attachmentProblem(all.size, all.map { it.size })
            if (why == null) {
                onFiles(all)
                problem = null
            } else {
                problem = why
            }
        }
    }
    val picker = rememberLauncherForActivityResult(ActivityResultContracts.GetMultipleContents()) { addPicked(it) }

    Column(Modifier.fillMaxWidth().padding(horizontal = 12.dp).padding(bottom = 6.dp)) {
        Column(
            Modifier.fillMaxWidth().clip(RoundedCornerShape(26.dp)).background(Surface1).padding(start = 18.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
        ) {
            QuoteChips(quotes, onQuotes)
            if (files.isNotEmpty()) {
                PendingChips(files) { gone -> onFiles(files - gone); problem = null }
            }
            if (files.isEmpty() && quotes.isEmpty() && draft.matches(Regex("/[a-z]*"))) {
                val names = kr.airis.core.SLASH_COMMANDS +
                    if (chat.info?.let { canCompact(it.engine) } == true && !chat.running) listOf("compact") else emptyList()
                names.filter { it.startsWith(draft.drop(1)) }.forEach { name ->
                    TextButton({ onDraft("/$name ") }) { Text("/$name") }
                }
            }
            BasicTextField(
                draft,
                onDraft,
                Modifier.fillMaxWidth().heightIn(min = 44.dp, max = 160.dp)
                    .pasteFiles(::addPicked)
                    .semantics { contentDescription = "Message input" },
                textStyle = MaterialTheme.typography.bodyLarge.copy(color = Ink),
                cursorBrush = SolidColor(Ink),
                decorationBox = { field ->
                    Box(Modifier.padding(vertical = 9.dp), contentAlignment = Alignment.CenterStart) {
                        if (draft.isEmpty()) Text(if (chat.running) "Queue a message" else "Message Airis", color = Dim)
                        field()
                    }
                },
            )
            Row(Modifier.fillMaxWidth().padding(top = 4.dp), verticalAlignment = Alignment.CenterVertically) {
                IconButton(
                    onClick = { problem = null; picker.launch("*/*") },
                    enabled = files.size < MAX_ATTACHMENTS,
                    modifier = Modifier.size(44.dp).clip(CircleShape).background(Surface2),
                ) { Icon(Icons.Plus, "Attach file", tint = Ink) }
                Spacer(Modifier.weight(1f))
                val text = draft.trim()
                val hasContent = text.isNotEmpty() || files.isNotEmpty() || quotes.isNotEmpty()
                // Running with nothing to send: the button stops. Anything to send turns it back into send.
                val stop = chat.running && !hasContent
                val enabled = stop || hasContent
                IconButton(
                    onClick = {
                        if (stop) onStop() else onSend(text, files) { ok -> if (ok) { onFiles(emptyList()); onQuotes(emptyList()) } }
                    },
                    enabled = enabled,
                    modifier = Modifier.size(44.dp).clip(CircleShape).background(if (enabled) Ink else Surface2),
                ) {
                    Icon(if (stop) Icons.Stop else Icons.Send, if (stop) "Stop" else "Send", tint = if (enabled) Color.Black else Dim)
                }
            }
        }
        problem?.let { Text(it, Modifier.padding(start = 18.dp, top = 4.dp), color = ErrorRed, style = MaterialTheme.typography.labelSmall) }
        Row(Modifier.fillMaxWidth().padding(start = 18.dp, end = 4.dp, top = 2.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(footer(chat), Modifier.weight(1f), color = Dim, style = MaterialTheme.typography.labelSmall)
            if (chat.info != null) ContextPill(percent, contextLevel(percent), onContext)
        }
    }
}
