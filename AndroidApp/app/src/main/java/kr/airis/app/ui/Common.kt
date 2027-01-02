package kr.airis.app.ui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.selection.selectable
import androidx.compose.ui.semantics.Role
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.RowScope
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.DropdownMenu
import androidx.compose.material3.DropdownMenuItem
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
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kr.airis.core.Engine
import kr.airis.core.Link
import kr.airis.core.ModelCatalog
import kr.airis.core.offeredEngines

@Composable
fun TopBar(title: String, onBack: (() -> Unit)? = null, subtitle: String? = null, actions: @Composable RowScope.() -> Unit = {}) {
    Row(
        Modifier.fillMaxWidth().statusBarsPadding().heightIn(min = 56.dp).padding(horizontal = 4.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (onBack != null) IconAction(Icons.Back, "Back", onBack) else Spacer(Modifier.width(16.dp))
        Column(Modifier.weight(1f).padding(horizontal = 4.dp)) {
            Text(title, style = MaterialTheme.typography.titleLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
            if (subtitle != null) Text(subtitle, style = MaterialTheme.typography.bodySmall, color = Dim)
        }
        actions()
    }
}

/** The Chat / Docs switch: two tabs, the selected one filled. */
@Composable
fun MainTabs(selected: MainTab, onSelect: (MainTab) -> Unit) {
    Row(Modifier.clip(CircleShape).background(Surface1).padding(3.dp)) {
        MainTab.entries.forEach { tab ->
            val on = tab == selected
            val label = if (tab == MainTab.CHAT) "Chat" else "Docs"
            Text(
                label,
                Modifier.clip(CircleShape)
                    .background(if (on) Surface2 else Surface1)
                    .selectable(selected = on, role = Role.Tab, onClick = { if (!on) onSelect(tab) })
                    .padding(horizontal = 14.dp, vertical = 7.dp),
                color = if (on) Ink else Dim,
                style = MaterialTheme.typography.labelLarge,
            )
        }
    }
}

@Composable
fun IconAction(icon: ImageVector, label: String, onClick: () -> Unit) {
    IconButton(onClick) { Icon(icon, label, tint = Ink) }
}

fun linkText(link: Link): String? = when (link) {
    Link.CONNECTING -> "Connecting…"
    Link.OFFLINE -> "Disconnected · retrying"
    Link.AUTH_FAILED -> "The server refused the connection. Check the server address."
    else -> null
}

/** Engine, model and effort choice, for new conversations and engine switching. */
@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun EngineSheet(
    title: String,
    confirm: String,
    initial: Engine,
    models: ModelCatalog,
    initialModel: String? = null,
    initialEffort: String? = null,
    onDismiss: () -> Unit,
    onConfirm: (Engine, String?, String?) -> Unit,
) {
    ModalBottomSheet(
        onDismissRequest = onDismiss,
        sheetState = rememberModalBottomSheetState(skipPartiallyExpanded = true),
        containerColor = Surface1,
    ) {
        // The sheet itself keeps its content clear of the system bars.
        EnginePicker(title, confirm, initial, models, initialModel, initialEffort, onConfirm)
    }
}

/** A null model or effort means the default: nothing is sent. */
@Composable
fun EnginePicker(
    title: String,
    confirm: String,
    initial: Engine,
    models: ModelCatalog,
    initialModel: String?,
    initialEffort: String?,
    onConfirm: (Engine, String?, String?) -> Unit,
) {
    var engine by remember { mutableStateOf(initial) }
    var model by remember { mutableStateOf(initialModel) }
    var effort by remember { mutableStateOf(initialEffort) }
    val options = models[engine].orEmpty()
    val chosen = options.find { it.id == model }
    // Offered engines, plus the conversation's own engine so that an existing Grok chat still shows its choice.
    val offered = offeredEngines(models)
    val engines = Engine.entries.filter { it in offered || it == initial }

    Column(
        Modifier.verticalScroll(rememberScrollState()).padding(horizontal = 20.dp).padding(bottom = 16.dp),
        verticalArrangement = Arrangement.spacedBy(10.dp),
    ) {
        Text(title, style = MaterialTheme.typography.titleLarge)
        engines.forEach {
            Row(
                Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium)
                    .background(if (it == engine) Surface2 else Surface1)
                    .clickable {
                        if (it != engine) {
                            engine = it
                            model = null
                            effort = null
                        }
                    }
                    .padding(16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                EngineDot(it)
                Spacer(Modifier.width(12.dp))
                Text(it.label, Modifier.weight(1f))
                if (it == engine) Text("Selected", color = Dim, style = MaterialTheme.typography.bodySmall)
            }
        }
        Picker("Model", chosen?.label ?: model ?: DEFAULT, options.map { it.id to it.label }) {
            model = it
            if (effort !in options.find { o -> o.id == it }?.efforts.orEmpty()) effort = null
        }
        Picker("Effort", effort ?: DEFAULT, chosen?.efforts.orEmpty().map { it to it }) { effort = it }
        Button({ onConfirm(engine, model, effort) }, Modifier.fillMaxWidth().heightIn(min = 48.dp)) {
            Text(confirm)
        }
    }
}

private const val DEFAULT = "Default"

/** A row that opens a list; the first choice is always the default. */
@Composable
private fun Picker(label: String, value: String, options: List<Pair<String, String>>, onPick: (String?) -> Unit) {
    var open by remember { mutableStateOf(false) }
    Box {
        Row(
            Modifier.fillMaxWidth().clip(MaterialTheme.shapes.medium).background(Surface2)
                .clickable(onClickLabel = "Choose $label") { open = true }
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(label, color = Dim)
            Text(value, Modifier.weight(1f).padding(horizontal = 12.dp), textAlign = TextAlign.End, maxLines = 1, overflow = TextOverflow.Ellipsis)
            Icon(Icons.Down, null, tint = Dim)
        }
        DropdownMenu(open, { open = false }, shape = MaterialTheme.shapes.medium, containerColor = Surface2) {
            DropdownMenuItem(text = { Text(DEFAULT) }, onClick = { open = false; onPick(null) })
            options.forEach { (id, name) ->
                DropdownMenuItem(text = { Text(name) }, onClick = { open = false; onPick(id) })
            }
        }
    }
}
