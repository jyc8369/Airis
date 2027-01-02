package kr.airis.app.ui

import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp
import kr.airis.core.Conversation

@Composable
fun AgentsTab(conversations: List<Conversation>, onTab: (MainTab) -> Unit, onOpen: (Long) -> Unit) {
    Column(Modifier.fillMaxSize()) {
        TopBar("Agents")
        MainTabs(MainTab.AGENTS, onTab)
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(12.dp)) {
            items(conversations.filter { it.agents.isNotEmpty() || it.state.active }, key = { it.id }) { chat ->
                TextButton({ onOpen(chat.id) }) { Text(chat.displayTitle) }
                Text("${chat.runningAgents} running · ${chat.agents.size} agents", Modifier.padding(horizontal = 12.dp), color = Dim)
            }
        }
    }
}
