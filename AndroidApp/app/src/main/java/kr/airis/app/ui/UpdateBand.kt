package kr.airis.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.unit.dp

/** The strip over the top of every screen when a newer Android build is downloaded and ready. */
@Composable
fun UpdateBand(version: String, onInstall: () -> Unit) {
    Row(
        Modifier
            .fillMaxWidth()
            .background(Surface2)
            .statusBarsPadding()
            .clickable(onClick = onInstall)
            .padding(horizontal = 16.dp, vertical = 10.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        Text("Install version $version", color = Ink, style = MaterialTheme.typography.bodyMedium)
    }
}
