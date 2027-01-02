package kr.airis.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.text.BasicTextField
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.ModalBottomSheet
import androidx.compose.material3.Text
import androidx.compose.material3.rememberModalBottomSheetState
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kr.airis.core.ConvSide
import kr.airis.core.SideTab
import kr.airis.core.sideTabTitle

/**
 * The side chat sheet: questions asked beside the conversation. Tabs and answers stay in memory only
 * and are never added to the conversation, as on the desktop side panel.
 */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SideChatSheet(
    side: ConvSide,
    onSelect: (Int) -> Unit,
    onNewTab: () -> Unit,
    onCloseTab: (Int) -> Unit,
    onAsk: (String) -> Unit,
    onDismiss: () -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Surface1,
    ) {
        Column(
            Modifier.fillMaxWidth().heightIn(min = 320.dp, max = 640.dp).padding(horizontal = 20.dp).padding(bottom = 20.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Text("Side chat", style = MaterialTheme.typography.titleLarge)
            Text(
                "Answers here are not added to the chat.",
                color = Dim, style = MaterialTheme.typography.bodySmall,
            )
            Row(verticalAlignment = Alignment.CenterVertically) {
                LazyRow(Modifier.weight(1f), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                    items(side.tabs, key = { it.id }) { tab ->
                        SideTabChip(tab, selected = tab.id == side.active, onSelect = { onSelect(tab.id) }, onClose = { onCloseTab(tab.id) })
                    }
                }
                IconButton(onClick = onNewTab, modifier = Modifier.size(40.dp)) {
                    Icon(Icons.Plus, "New side chat", tint = Ink)
                }
            }
            Column(
                Modifier.weight(1f, fill = false).fillMaxWidth().verticalScroll(rememberScrollState()),
                verticalArrangement = Arrangement.spacedBy(16.dp),
            ) {
                val tab = side.activeTab()
                if (tab == null) {
                    Text("Open a new side chat or type a question below.", color = Dim, style = MaterialTheme.typography.bodyMedium)
                } else {
                    tab.turns.forEach { turn ->
                        Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                            Column(
                                Modifier.fillMaxWidth().clip(MaterialTheme.shapes.large).background(Surface2).padding(horizontal = 14.dp, vertical = 10.dp),
                            ) { Text(turn.question) }
                            when {
                                turn.pending -> Text("Waiting for an answer…", color = Dim, style = MaterialTheme.typography.bodySmall)
                                turn.error != null -> Text(turn.error.orEmpty(), color = ErrorRed, style = MaterialTheme.typography.bodyMedium)
                                else -> Markdown(turn.answer.orEmpty())
                            }
                        }
                    }
                }
            }
            SideInput(onAsk)
        }
    }
}

@Composable
private fun SideTabChip(tab: SideTab, selected: Boolean, onSelect: () -> Unit, onClose: () -> Unit) {
    Row(
        Modifier.clip(CircleShape).background(if (selected) Surface2 else Surface1)
            .clickable(onClickLabel = "Select side chat", onClick = onSelect)
            .padding(start = 14.dp, end = 6.dp, top = 8.dp, bottom = 8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text(sideTabTitle(tab), color = if (selected) Ink else Dim, style = MaterialTheme.typography.labelLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
        Spacer(Modifier.width(6.dp))
        Box(
            Modifier.size(22.dp).clip(CircleShape).clickable(onClickLabel = "Close side chat", onClick = onClose)
                .semantics { contentDescription = "Close side chat" },
            contentAlignment = Alignment.Center,
        ) { Icon(Icons.Close, null, tint = Dim, modifier = Modifier.size(14.dp)) }
    }
}

@Composable
private fun SideInput(onAsk: (String) -> Unit) {
    var text by remember { mutableStateOf("") }
    val ready = text.isNotBlank()
    Row(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.large).background(Surface2).padding(start = 16.dp, end = 6.dp, top = 6.dp, bottom = 6.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        BasicTextField(
            text,
            { text = it },
            Modifier.weight(1f).heightIn(min = 40.dp, max = 120.dp).semantics { contentDescription = "Side question" },
            textStyle = MaterialTheme.typography.bodyLarge.copy(color = Ink),
            cursorBrush = SolidColor(Ink),
            decorationBox = { field ->
                Box(Modifier.padding(vertical = 8.dp), contentAlignment = Alignment.CenterStart) {
                    if (text.isEmpty()) Text("Ask a side question", color = Dim)
                    field()
                }
            },
        )
        IconButton(
            onClick = { val q = text.trim(); text = ""; onAsk(q) },
            enabled = ready,
            modifier = Modifier.size(44.dp).clip(CircleShape).background(if (ready) Ink else Surface1),
        ) { Icon(Icons.Send, "Ask", tint = if (ready) Color.Black else Dim) }
    }
}
