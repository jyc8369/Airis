package kr.airis.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.shape.CircleShape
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
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.produceState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.delay
import kr.airis.core.UsageCard
import kr.airis.core.UsageLevel
import kr.airis.core.UsageRow
import kr.airis.core.UsageState
import kr.airis.core.resetLabel

private val Warn = Color(0xFFFBBF24)

private fun UsageLevel.tint(base: Color) = when (this) {
    UsageLevel.NORMAL -> base
    UsageLevel.WARN -> Warn
    UsageLevel.DANGER -> ErrorRed
}

@Composable
fun UsageScreen(state: UsageState, onBack: () -> Unit, onRefresh: () -> Unit) {
    // Re-read the clock every 10 seconds so the remaining time counts down while the screen is open.
    val now by produceState(System.currentTimeMillis()) {
        while (true) {
            delay(10_000)
            value = System.currentTimeMillis()
        }
    }
    Column(Modifier.fillMaxSize()) {
        TopBar("Usage", onBack = onBack) { IconAction(Icons.Refresh, "Refresh", onRefresh) }
        when (state) {
            UsageState.Loading -> Message("Loading…", Dim)
            UsageState.Old -> Message("This server doesn't support usage. Please update the server.", ErrorRed)
            UsageState.Offline -> Message("Can't reach the server. Check Tailscale and the address, then tap Refresh.", ErrorRed)
            is UsageState.Failed -> Message(state.message, ErrorRed)
            is UsageState.Ready -> LazyColumn(
                Modifier.fillMaxSize(),
                contentPadding = PaddingValues(12.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                items(state.cards, key = { it.name }) { UsageCardView(it, now) }
            }
        }
    }
}

@Composable
private fun Message(text: String, color: Color) {
    Box(Modifier.fillMaxSize().padding(24.dp), contentAlignment = Alignment.Center) {
        Text(text, color = color, style = MaterialTheme.typography.bodyLarge)
    }
}

@Composable
private fun UsageCardView(card: UsageCard, now: Long) {
    val base = card.engine?.color ?: Dim
    Column(
        Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface1).padding(16.dp),
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(9.dp).clip(CircleShape).background(base))
            Spacer(Modifier.width(10.dp))
            Text(card.name, style = MaterialTheme.typography.titleMedium)
            card.plan?.let {
                Spacer(Modifier.width(8.dp))
                Text(it, color = Dim, style = MaterialTheme.typography.bodySmall)
            }
        }
        card.error?.let {
            Text(it, Modifier.padding(top = 10.dp), color = ErrorRed, style = MaterialTheme.typography.bodyMedium)
        }
        card.rows.forEach { UsageRowView(it, base, now) }
    }
}

@Composable
private fun UsageRowView(row: UsageRow, base: Color, now: Long) {
    val tint = row.level.tint(base)
    Column(Modifier.fillMaxWidth().padding(top = 14.dp)) {
        Row(Modifier.fillMaxWidth(), horizontalArrangement = Arrangement.SpaceBetween) {
            Text(row.name, style = MaterialTheme.typography.bodyMedium)
            Text(row.percentText, color = tint, style = MaterialTheme.typography.bodyMedium)
        }
        LinearProgressIndicator(
            progress = { (row.percent / 100.0).toFloat() },
            modifier = Modifier.fillMaxWidth().padding(vertical = 6.dp).height(8.dp).clip(MaterialTheme.shapes.small),
            color = tint,
            trackColor = Surface2,
        )
        row.resetsAt?.let { Text(resetLabel(now, it), color = Dim, style = MaterialTheme.typography.bodySmall) }
    }
}
