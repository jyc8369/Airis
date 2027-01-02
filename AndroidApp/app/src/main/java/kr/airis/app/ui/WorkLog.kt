package kr.airis.app.ui

import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kr.airis.core.WorkItem
import kr.airis.core.WorkDetail

@Composable
fun WorkLog(items: List<WorkItem>, dropped: Int, load: suspend (String) -> WorkDetail) {
    if (items.isEmpty() && dropped == 0) return
    var expanded by remember { mutableStateOf(false) }
    var selected by remember { mutableStateOf<WorkItem?>(null) }
    val commands = items.count { it.kind == "command" }
    Column {
        TextButton({ expanded = !expanded }) {
            Text(if (commands > 0) "Ran $commands commands · ${items.size} activities" else "${items.size} activities")
        }
        if (expanded) {
            if (dropped > 0) Text("$dropped older activities omitted")
            items.forEach { item ->
                val title = when (item.kind) {
                    "agent" -> "Report from subagent: ${item.title}"
                    "edit" -> "${item.title} +${item.added ?: 0} −${item.removed ?: 0}"
                    else -> item.title
                }
                TextButton({ selected = item }, enabled = !item.hidden) { Text(title) }
            }
        }
    }
    selected?.let { item ->
        var detail by remember(item.id) { mutableStateOf<WorkDetail?>(null) }
        var failed by remember(item.id) { mutableStateOf(false) }
        LaunchedEffect(item.id) { runCatching { load(item.id) }.onSuccess { detail = it }.onFailure { failed = true } }
        AlertDialog(onDismissRequest = { selected = null }, title = { Text(item.title) },
            text = {
                Column(Modifier.heightIn(max = 480.dp).verticalScroll(rememberScrollState())) {
                    if (failed) Text("Detail unavailable") else if (detail == null) Text("Loading…")
                    detail?.command?.let { Text(it.text) }
                    detail?.output?.let { Text(it.text) }
                    detail?.diff?.lines?.forEach { Text("${it.op} ${it.text}") }
                    detail?.report?.let { Markdown(it.text) }
                }
            }, confirmButton = { TextButton({ selected = null }) { Text("Close") } })
    }
}
