package kr.airis.app.ui

import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kr.airis.core.Dashboard
import kr.airis.core.DashboardBlock

@Composable
fun DashboardScreen(active: Boolean, load: suspend (List<Dashboard>) -> List<Dashboard>, onTab: (MainTab) -> Unit) {
    var boards by remember { mutableStateOf(emptyList<Dashboard>()) }
    var status by remember { mutableStateOf("Loading…") }
    LaunchedEffect(active) {
        if (active) while (true) {
            runCatching { load(boards) }.onSuccess { boards = it; status = if (it.isEmpty()) "No dashboards" else "" }
                .onFailure { status = "Dashboards unavailable"; boards = emptyList() }
            delay(3000)
        }
    }
    Column(Modifier.fillMaxSize()) {
        TopBar("Dashboard")
        MainTabs(MainTab.DASHBOARD, onTab)
        if (status.isNotEmpty()) Text(status, Modifier.padding(16.dp), color = Dim)
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            boards.forEach { board ->
                item { Text(board.title, style = MaterialTheme.typography.titleLarge) }
                items(board.blocks.values.sortedWith(compareBy({ it.y }, { it.x }))) { block -> DashboardCard(block) }
            }
        }
    }
}

@Composable
private fun DashboardCard(block: DashboardBlock) {
    Column(Modifier.fillMaxWidth().background(Surface1).padding(12.dp)) {
        Text(block.title, style = MaterialTheme.typography.titleMedium)
        when (block.kind) {
            "progress" -> { Text("${block.number ?: 0.0}%"); LinearProgressIndicator(progress = { ((block.number ?: 0.0)/100).toFloat().coerceIn(0f,1f) }) }
            "line" -> {
                val points = block.points
                val low = points.minOfOrNull { it.second } ?: 0.0
                val span = ((points.maxOfOrNull { it.second } ?: low) - low).takeIf { it > 0 } ?: 1.0
                Canvas(Modifier.fillMaxWidth().height(100.dp)) {
                    points.zipWithNext().forEachIndexed { i, (a,b) ->
                        val step = size.width / (points.size - 1)
                        drawLine(Ink, Offset(i * step, size.height * (1 - (a.second-low)/span).toFloat()), Offset((i+1)*step, size.height*(1-(b.second-low)/span).toFloat()), 2.dp.toPx())
                    }
                }
            }
            "table" -> block.table.forEach { Text(it.joinToString("  |  ")) }
            else -> Text(block.text.ifEmpty { "—" })
        }
        if (block.isStale(System.currentTimeMillis())) Text("Stale", color = Dim)
        block.error?.let { Text(it, color = ErrorRed) }
    }
}
