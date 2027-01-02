package kr.airis.app.ui

import android.graphics.BitmapFactory
import android.graphics.Color as AndroidColor
import android.widget.Toast
import androidx.activity.compose.BackHandler
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.gestures.detectTransformGestures
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxHeight
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.statusBarsPadding
import androidx.compose.ui.draw.clip
import androidx.compose.ui.layout.onSizeChanged
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.offset
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.IntrinsicSize
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableFloatStateOf
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.runtime.saveable.listSaver
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.toMutableStateList
import androidx.compose.runtime.snapshots.SnapshotStateList
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.graphics.drawscope.Stroke
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalDensity
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.LinkAnnotation
import androidx.compose.ui.text.LinkInteractionListener
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextLinkStyles
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.text.withLink
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kr.airis.app.DocsController
import kr.airis.app.DocsUi
import androidx.compose.ui.geometry.CornerRadius
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.drawText
import androidx.compose.ui.text.rememberTextMeasurer
import kr.airis.core.LABEL_HEIGHT
import kr.airis.core.LabelPlan
import kr.airis.core.labelCentre
import kr.airis.core.ViewFit
import kr.airis.core.fitLabeledView
import kr.airis.core.labelSpecs
import kr.airis.core.planLabels
import kr.airis.core.stretchToAspect
import kr.airis.core.visibleLabels
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import kr.airis.core.Block
import kr.airis.core.DocBlock
import kr.airis.core.DocEntry
import kr.airis.core.DocGraph
import kr.airis.core.DocPaths
import kr.airis.core.WIKI_PREFIX
import kr.airis.core.findImage
import kr.airis.core.findNote
import kr.airis.core.listFolder
import kr.airis.core.parseDocBody
import kr.airis.core.parseDocInline
import kr.airis.core.shortcuts
import kr.airis.core.splitFrontmatter
import java.text.SimpleDateFormat
import java.util.Locale
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min

/** Accent color of the docs screen (orange in the design). Graph dot colors are set by airis-graph.json. */
private val DocAccent = Color(0xFFE8894A)
private val Edge = Color(0x55FFFFFF)

/**
 * Docs screen group. Screen positions are kept on a stack: "f:<folder>" folder, "d:<path>" doc, "s:progress|plans" shortcut list, "g" graph.
 */
@OptIn(ExperimentalMaterial3Api::class)
/**
 * The docs browser. [stack] is the route stack (owned by the caller, so the Docs tab and the docs sheet
 * share the same place). [onTab] is set on the Docs tab to show the Chat / Docs switch at the top.
 */
@Composable
fun DocsScreen(
    docs: DocsController,
    stack: SnapshotStateList<String>,
    active: Boolean,
    onClose: () -> Unit,
    onTab: ((MainTab) -> Unit)?,
) {
    val ui by docs.state.collectAsState()
    val context = LocalContext.current
    fun push(route: String) { stack += route }
    fun pop() { if (stack.size > 1) stack.removeAt(stack.lastIndex) else onClose() }
    fun openNote(target: String) {
        val found = findNote(target, ui.entries)
        if (found != null) push("d:${found.path}") else Toast.makeText(context, "Document not found: $target", Toast.LENGTH_SHORT).show()
    }
    BackHandler(enabled = active) { pop() }

    Column(Modifier.fillMaxSize()) {
        if (onTab != null) {
            Row(Modifier.fillMaxWidth().statusBarsPadding().padding(horizontal = 12.dp, vertical = 6.dp)) {
                MainTabs(MainTab.DOCS, onTab)
            }
        }
        Box(Modifier.weight(1f).fillMaxWidth()) {
            DocsRoutes(docs, ui, stack, ::push, ::pop, ::openNote, onClose)
        }
    }
}

@Composable
private fun DocsRoutes(
    docs: DocsController,
    ui: DocsUi,
    stack: SnapshotStateList<String>,
    push: (String) -> Unit,
    pop: () -> Unit,
    openNote: (String) -> Unit,
    onClose: () -> Unit,
) {
    val top = stack.last()
    when {
        top == "g" -> GraphScreen(docs, ui, onBack = pop, onOpen = { push("d:$it") })
        top.startsWith("d:") -> ReaderScreen(
            docs = docs,
            entries = ui.entries,
            path = top.removePrefix("d:"),
            onBack = pop,
            onWiki = openNote,
        )
        top.startsWith("s:") -> NoteListScreen(
            title = if (top == "s:plans") "Plans" else "In progress",
            notes = shortcuts(ui.entries).let { if (top == "s:plans") it.plans else it.inProgress },
            onBack = pop,
            onNote = { push("d:$it") },
        )
        else -> HomeScreen(
            ui = ui,
            folder = top.removePrefix("f:"),
            onBack = if (top == "f:") null else pop,
            onFolder = { push("f:$it") },
            onNote = { push("d:$it") },
            onShortcut = { push(it) },
            onGraph = { push("g") },
            onRefresh = docs::refresh,
        )
    }
}

private val timeFormat = SimpleDateFormat("yyyy-MM-dd HH:mm", Locale.US)

@OptIn(ExperimentalMaterial3Api::class)
@Composable
private fun HomeScreen(
    ui: DocsUi,
    folder: String,
    onBack: (() -> Unit)?,
    onFolder: (String) -> Unit,
    onNote: (String) -> Unit,
    onShortcut: (String) -> Unit,
    onGraph: () -> Unit,
    onRefresh: () -> Unit,
) {
    val listing = remember(ui.entries, folder) { listFolder(ui.entries, folder) }
    val short = remember(ui.entries) { shortcuts(ui.entries) }
    val root = folder.isEmpty()
    PullToRefreshBox(isRefreshing = ui.syncing, onRefresh = onRefresh, modifier = Modifier.fillMaxSize()) {
        LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 40.dp)) {
            item {
                TopBar(
                    title = if (root) "Docs" else DocPaths.name(folder),
                    onBack = onBack,
                    actions = { TextButton(onClick = onGraph) { Text("Graph", color = DocAccent) } },
                )
            }
            item { SyncStatus(ui) }
            if (root) {
                item {
                    Row(Modifier.padding(horizontal = 16.dp, vertical = 8.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                        ShortcutCard("In progress", "${short.inProgress.size} notes", Modifier.weight(1f), Color(0xFFE8894A)) { onShortcut("s:progress") }
                        ShortcutCard("Plans", "${short.plans.size} notes", Modifier.weight(1f), Color(0xFFA678F0)) { onShortcut("s:plans") }
                        ShortcutCard("On hold", null, Modifier.weight(1f), Color(0xFF8E8E93)) {
                            short.hold?.let { onNote(it.path) }
                        }
                    }
                }
                item { SectionLabel("Folders") }
            }
            if (listing.folders.isNotEmpty()) {
                item { Group { listing.folders.forEachIndexed { i, f -> FolderRow(f.name, "${f.count}", i > 0) { onFolder(f.path) } } } }
            }
            if (listing.notes.isNotEmpty()) {
                item { SectionLabel(if (root) "Docs" else "Docs in this folder") }
                item { Group { listing.notes.forEachIndexed { i, n -> NoteRow(n, i > 0) { onNote(n.path) } } } }
            }
            if (listing.folders.isEmpty() && listing.notes.isEmpty()) {
                item {
                    Text(
                        if (ui.syncedAt == null) "No docs synced yet. They download automatically once connected." else "No docs.",
                        Modifier.padding(20.dp), color = Dim,
                    )
                }
            }
        }
    }
}

@Composable
private fun SyncStatus(ui: DocsUi) {
    val now = remember(ui.syncedAt) { System.currentTimeMillis() }
    val (dot, text) = when {
        ui.noServer -> Color(0xFF8E8E93) to "Set a server address to sync docs"
        ui.syncing -> DocAccent to "Syncing…"
        ui.error != null -> DocAccent to ui.error
        ui.syncedAt != null -> Color(0xFF5DD38A) to
            (if (now - ui.syncedAt < 60_000) "Synced just now" else "Synced") + " · " + timeFormat.format(ui.syncedAt)
        else -> Color(0xFF8E8E93) to "Never synced"
    }
    val failed = ui.error != null
    Column(Modifier.padding(horizontal = 20.dp, vertical = 4.dp)) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
            Spacer(Modifier.width(8.dp))
            Text(text, color = if (failed) DocAccent else Dim, style = MaterialTheme.typography.bodyMedium)
        }
        // Even when the connection drops, show the last time data was received.
        if (failed && ui.syncedAt != null) {
            Text(
                "Last synced " + timeFormat.format(ui.syncedAt),
                color = Dim,
                style = MaterialTheme.typography.bodySmall,
                modifier = Modifier.padding(start = 16.dp),
            )
        }
    }
}

@Composable
private fun ShortcutCard(title: String, count: String?, modifier: Modifier, dot: Color, onClick: () -> Unit) {
    Column(
        modifier.clip(RoundedCornerShape(16.dp)).background(Surface2).clickable(onClick = onClick).padding(vertical = 14.dp),
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Row(verticalAlignment = Alignment.CenterVertically) {
            Box(Modifier.size(8.dp).clip(CircleShape).background(dot))
            Spacer(Modifier.width(6.dp))
            Text(title, color = Ink, style = MaterialTheme.typography.titleSmall)
        }
        if (count != null) Text(count, color = Dim, style = MaterialTheme.typography.bodySmall)
    }
}

@Composable
private fun SectionLabel(text: String) {
    Text(text, color = Dim, style = MaterialTheme.typography.labelLarge, modifier = Modifier.padding(start = 20.dp, top = 16.dp, bottom = 6.dp))
}

@Composable
private fun Group(content: @Composable () -> Unit) {
    Column(Modifier.padding(horizontal = 16.dp).fillMaxWidth().clip(RoundedCornerShape(14.dp)).background(Surface1)) { content() }
}

@Composable
private fun FolderRow(name: String, count: String, divider: Boolean, onClick: () -> Unit) {
    Column {
        if (divider) HorizontalDivider(color = Line)
        Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 14.dp), verticalAlignment = Alignment.CenterVertically) {
            Text(name, color = Ink, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
            Text(count, color = Dim, style = MaterialTheme.typography.bodyMedium)
            Icon(Icons.Chevron, null, tint = Dim, modifier = Modifier.padding(start = 6.dp).size(16.dp))
        }
    }
}

@Composable
private fun NoteRow(entry: DocEntry, divider: Boolean, onClick: () -> Unit) {
    Column {
        if (divider) HorizontalDivider(color = Line)
        Row(Modifier.fillMaxWidth().clickable(onClick = onClick).padding(horizontal = 16.dp, vertical = 12.dp), verticalAlignment = Alignment.CenterVertically) {
            Column(Modifier.weight(1f)) {
                Text(DocPaths.stem(entry.path), color = Ink, style = MaterialTheme.typography.bodyLarge, maxLines = 1, overflow = TextOverflow.Ellipsis)
                val folders = DocPaths.folders(entry.path)
                if (folders.isNotEmpty()) {
                    Text(folders.joinToString(" / "), color = Dim, style = MaterialTheme.typography.bodySmall, maxLines = 1, overflow = TextOverflow.Ellipsis)
                }
            }
            Icon(Icons.Chevron, null, tint = Dim, modifier = Modifier.padding(start = 6.dp).size(16.dp))
        }
    }
}

@Composable
private fun NoteListScreen(title: String, notes: List<DocEntry>, onBack: () -> Unit, onNote: (String) -> Unit) {
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 40.dp)) {
        item { TopBar(title, onBack) }
        if (notes.isEmpty()) item { Text("No docs.", Modifier.padding(20.dp), color = Dim) }
        item { Group { notes.forEachIndexed { i, n -> NoteRow(n, i > 0) { onNote(n.path) } } } }
    }
}

// ---- Reading a doc ----

@Composable
private fun ReaderScreen(
    docs: DocsController,
    entries: List<DocEntry>,
    path: String,
    onBack: () -> Unit,
    onWiki: (String) -> Unit,
) {
    val text by produceState<String?>(initialValue = null, path) { value = docs.readNote(path).orEmpty() }
    val entry = entries.firstOrNull { it.path == path }
    val blocks = remember(text) { text?.let { parseDocBody(splitFrontmatter(it).body) }.orEmpty() }
    val subtitle = DocPaths.folders(path).joinToString(" / ").ifEmpty { null }
        ?.let { s -> entry?.modified?.takeIf { it > 0 }?.let { "$s · modified ${timeFormat.format(it * 1000)}" } ?: s }
    LazyColumn(Modifier.fillMaxSize(), contentPadding = PaddingValues(bottom = 48.dp)) {
        item { TopBar(DocPaths.stem(path), onBack, subtitle = subtitle) }
        if (text != null && entry == null && text.isNullOrEmpty()) {
            item { Text("This doc isn't in the saved copy.", Modifier.padding(20.dp), color = Dim) }
        }
        items(blocks) { block ->
            Box(Modifier.padding(horizontal = 20.dp, vertical = 4.dp)) {
                when (block) {
                    is DocBlock.Text -> QuoteSelection(DocPaths.stem(path)) { BlockView(block.block, onWiki) }
                    is DocBlock.Image -> DocImage(docs, entries, block.name, block.width)
                }
            }
        }
    }
}

@Composable
private fun BlockView(block: Block, onWiki: (String) -> Unit) {
    when (block) {
        is Block.Paragraph -> Text(
            docInline(block.text, onWiki),
            style = MaterialTheme.typography.bodyLarge,
            color = BodyInk,
            modifier = Modifier.padding(vertical = 6.dp),
        )
        is Block.Heading -> Text(
            docInline(block.text, onWiki),
            color = Emphasis,
            fontWeight = FontWeight.Bold,
            style = when (block.level) {
                1 -> MaterialTheme.typography.headlineMedium
                2 -> MaterialTheme.typography.titleLarge
                else -> MaterialTheme.typography.titleMedium
            },
            modifier = Modifier.padding(top = 14.dp, bottom = 6.dp),
        )
        is Block.Code -> if (block.language.equals("mermaid", true)) Mermaid(block.code) else Box(
            Modifier.fillMaxWidth().padding(vertical = 6.dp).clip(RoundedCornerShape(10.dp)).background(Surface1).padding(12.dp)
                .horizontalScroll(rememberScrollState()),
        ) {
            Text(block.code, color = Ink, fontFamily = FontFamily.Monospace, style = MaterialTheme.typography.bodyMedium)
        }
        is Block.Item -> {
            val task = Regex("""^\[( |x|X)]\s+(.*)$""").find(block.text)
            Row(Modifier.fillMaxWidth().padding(start = (block.depth * 18).dp, top = 3.dp, bottom = 3.dp)) {
                if (task != null) {
                    val checked = task.groupValues[1] != " "
                    Box(
                        Modifier.padding(top = 4.dp, end = 10.dp).size(16.dp).border(1.dp, if (checked) DocAccent else Dim, RoundedCornerShape(4.dp))
                            .background(if (checked) DocAccent else Color.Transparent),
                        contentAlignment = Alignment.Center,
                    ) {
                        if (checked) Text("✓", color = Color.Black, style = MaterialTheme.typography.labelSmall)
                    }
                    Text(docInline(task.groupValues[2], onWiki), color = if (checked) Dim else BodyInk, style = MaterialTheme.typography.bodyLarge)
                } else {
                    Text(block.marker, color = Dim, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.width(22.dp))
                    Text(docInline(block.text, onWiki), color = BodyInk, style = MaterialTheme.typography.bodyLarge, modifier = Modifier.weight(1f))
                }
            }
        }
        is Block.Quote -> Row(Modifier.fillMaxWidth().padding(vertical = 6.dp).height(IntrinsicSize.Min)) {
            Box(Modifier.width(3.dp).fillMaxHeight().background(Line))
            Spacer(Modifier.width(12.dp))
            Text(docInline(block.text, onWiki), color = Dim, style = MaterialTheme.typography.bodyLarge)
        }
        is Block.Table -> Box(Modifier.fillMaxWidth().padding(vertical = 6.dp).horizontalScroll(rememberScrollState())) {
            Column(Modifier.border(1.dp, Line, RoundedCornerShape(8.dp))) {
                TableLine(block.header, header = true, onWiki = onWiki)
                block.rows.forEach { TableLine(it, header = false, onWiki = onWiki) }
            }
        }
        Block.Rule -> HorizontalDivider(Modifier.padding(vertical = 12.dp), color = Line)
    }
}

@Composable
private fun TableLine(cells: List<String>, header: Boolean, onWiki: (String) -> Unit) {
    Row(Modifier.background(if (header) Surface2 else Color.Transparent)) {
        cells.forEach { cell ->
            Box(Modifier.width(140.dp).border(0.5.dp, Line).padding(8.dp)) {
                Text(
                    docInline(cell, onWiki),
                    color = if (header) Emphasis else BodyInk,
                    fontWeight = if (header) FontWeight.Bold else null,
                    style = MaterialTheme.typography.bodyMedium,
                )
            }
        }
    }
}

/** Inline body text. Tapping [[target]] passes it to onWiki; external links open in the browser. */
private fun docInline(text: String, onWiki: (String) -> Unit): AnnotatedString = buildAnnotatedString {
    parseDocInline(text).forEach { span ->
        val style = SpanStyle(
            fontWeight = if (span.bold) FontWeight.Bold else null,
            color = if (span.bold) Emphasis else Color.Unspecified,
            fontStyle = if (span.italic) FontStyle.Italic else null,
            fontFamily = if (span.code) FontFamily.Monospace else null,
            background = if (span.code) Surface2 else Color.Unspecified,
            textDecoration = if (span.strike) TextDecoration.LineThrough else null,
        )
        val link = span.link
        val linkStyle = TextLinkStyles(SpanStyle(color = DocAccent, textDecoration = TextDecoration.Underline))
        when {
            link == null -> withStyle(style) { append(span.text) }
            link.startsWith(WIKI_PREFIX) -> {
                val target = link.removePrefix(WIKI_PREFIX)
                withLink(LinkAnnotation.Clickable(target, linkStyle, LinkInteractionListener { onWiki(target) })) {
                    withStyle(style) { append(span.text) }
                }
            }
            else -> withLink(LinkAnnotation.Url(link, linkStyle)) { withStyle(style) { append(span.text) } }
        }
    }
}

@Composable
private fun DocImage(docs: DocsController, entries: List<DocEntry>, name: String, width: Int?) {
    val entry = remember(entries, name) { findImage(name, entries) }
    val bitmap by produceState<ImageBitmap?>(initialValue = null, entry?.path) {
        value = entry?.let { e -> docs.readImage(e.path) }?.let { bytes ->
            withContext(Dispatchers.IO) { decodeSampled(bytes, 1600)?.asImageBitmap() }
        }
    }
    val modifier = if (width != null) Modifier.width(width.dp) else Modifier.fillMaxWidth()
    val loaded = bitmap
    var showing by remember(name) { mutableStateOf(false) }
    if (loaded != null) {
        Image(loaded, contentDescription = name, modifier = modifier.padding(vertical = 6.dp).clickable { showing = true }, contentScale = ContentScale.FillWidth)
        if (showing) ZoomImage(loaded, name) { showing = false }
    } else {
        Text("Image not found: $name", color = Dim, style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(vertical = 6.dp))
    }
}

/** Large images are scaled down so the longer side does not exceed maxSide. */
private fun decodeSampled(bytes: ByteArray, maxSide: Int): android.graphics.Bitmap? {
    val bounds = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, bounds)
    var sample = 1
    while (max(bounds.outWidth, bounds.outHeight) / sample > maxSide * 2) sample *= 2
    return BitmapFactory.decodeByteArray(bytes, 0, bytes.size, BitmapFactory.Options().apply { inSampleSize = sample })
}

// ---- Graph ----

/** View state used for screen coordinate conversion. Converts graph coordinates (dp, at scale 1) to screen pixels. */
private class GraphView(val scale: Float, val origin: Offset, val canvas: IntSize, val density: Float) {
    /** Converts graph coordinates (dx, dy) multiplied by the scale into screen-pixel positions (dp). */
    fun px(dx: Float, dy: Float): Offset = Offset(
        canvas.width / 2f + origin.x + dx * density,
        canvas.height / 2f + origin.y + dy * density,
    )

    fun at(x: Float, y: Float): Offset = px(x * scale, y * scale)
}

@Composable
private fun GraphScreen(docs: DocsController, ui: DocsUi, onBack: () -> Unit, onOpen: (String) -> Unit) {
    var graph by remember { mutableStateOf<DocGraph?>(null) }
    LaunchedEffect(ui.syncedAt, ui.entries.size) { graph = docs.graph() }
    val density = LocalDensity.current.density
    var canvasSize by remember { mutableStateOf(IntSize.Zero) }
    var userScale by remember { mutableStateOf<Float?>(null) }
    var userOffset by remember { mutableStateOf<Offset?>(null) }
    var selected by remember { mutableIntStateOf(-1) }

    // Use the layout stretched vertically to match the screen ratio. Keep it as-is until the screen size is known.
    val base = graph
    val g = remember(base, canvasSize) {
        if (base == null || canvasSize.width == 0) base
        else stretchToAspect(base, canvasSize.height.toFloat() / canvasSize.width)
    }
    val colors = remember(g) { g?.nodes?.map { Color(AndroidColor.parseColor(it.color)) }.orEmpty() }
    // Labels get their position and the first scale at which they appear, and are drawn at or above that scale.
    val specs = remember(g) { g?.let { labelSpecs(it) }.orEmpty() }
    val plans: List<LabelPlan> = remember(specs) { planLabels(specs) }
    // The initial fit keeps the dots and the label rectangles visible at that scale inside the screen.
    val fitView = remember(g, plans, canvasSize, density) {
        if (g == null || canvasSize.width == 0) ViewFit(1f, 0f, 0f)
        else fitLabeledView(g, specs, plans, canvasSize.width / density, canvasSize.height / density)
    }
    val scale = userScale ?: fitView.scale
    val origin = userOffset ?: Offset(-fitView.centreX * density, -fitView.centreY * density)
    val view = GraphView(scale, origin, canvasSize, density)
    // The gesture coroutine starts only once, so read the latest values through rememberUpdatedState.
    val latestView = rememberUpdatedState(view)
    val latestFit = rememberUpdatedState(fitView.scale)
    val latestOrigin = rememberUpdatedState(Offset(-fitView.centreX * density, -fitView.centreY * density))
    val latestGraph = rememberUpdatedState(g)
    val latestSelected = rememberUpdatedState(selected)
    val latestPlans = rememberUpdatedState(plans)
    val latestOpen = rememberUpdatedState(onOpen)
    val measurer = rememberTextMeasurer()
    val labelStyle = TextStyle(fontSize = 9.sp, color = Ink)
    val shownCount = if (g == null) 0 else visibleLabels(plans, scale) + if (selected >= 0 && plans[selected].zoom > scale) 1 else 0

    Column(Modifier.fillMaxSize()) {
        TopBar("Graph", onBack)
        Box(
            Modifier.weight(1f).fillMaxWidth().testTag("docs_graph")
                .semantics { contentDescription = "Graph, showing ${shownCount} names" }
                .onSizeChanged { canvasSize = it }
                .pointerInput(Unit) {
                    // Several events can arrive in one frame, so do not trust values from before the screen was redrawn,
                    // but read the current view state directly and accumulate. The defaults (fit scale and origin) do not change during a gesture.
                    detectTransformGestures { _, pan, zoom, _ ->
                        val s = userScale ?: latestFit.value
                        val o = userOffset ?: latestOrigin.value
                        userScale = (s * zoom).coerceIn(0.2f, 8f)
                        userOffset = o + pan
                    }
                }
                .pointerInput(Unit) {
                    detectTapGestures { tap ->
                        val graphNow = latestGraph.value ?: return@detectTapGestures
                        val v = latestView.value
                        val sel = latestSelected.value
                        val planNow = latestPlans.value
                        // Tapping a visible label opens the doc.
                        graphNow.nodes.forEachIndexed { i, n ->
                            val spec = specs.getOrNull(i) ?: return@forEachIndexed
                            val plan = planNow[i]
                            if (!(i == sel || plan.zoom <= v.scale)) return@forEachIndexed
                            val (lx, ly) = labelCentre(spec, plan.placement, v.scale)
                            val c = v.px(lx, ly)
                            val hw = spec.width * v.density / 2
                            val hh = LABEL_HEIGHT * v.density / 2
                            if (tap.x in (c.x - hw)..(c.x + hw) && tap.y in (c.y - hh)..(c.y + hh)) {
                                latestOpen.value(n.path)
                                return@detectTapGestures
                            }
                        }
                        // Otherwise a dot was tapped: highlight the nearest dot, or clear the highlight if it is the same dot.
                        var best = -1
                        var bestDistance = Float.MAX_VALUE
                        graphNow.nodes.forEachIndexed { i, n ->
                            val p = v.at(n.x, n.y)
                            val d = hypot(p.x - tap.x, p.y - tap.y)
                            val reach = n.radius * v.density + 14f * v.density
                            if (d <= reach && d < bestDistance) {
                                best = i
                                bestDistance = d
                            }
                        }
                        selected = if (best == sel) -1 else best
                    }
                },
        ) {
            if (g != null) {
                Canvas(Modifier.fillMaxSize()) {
                    g.edges.forEach { e ->
                        val a = g.nodes[e.from]
                        val b = g.nodes[e.to]
                        drawLine(Edge, view.at(a.x, a.y), view.at(b.x, b.y), strokeWidth = 1.dp.toPx())
                    }
                    g.nodes.forEachIndexed { i, n ->
                        val p = view.at(n.x, n.y)
                        val r = n.radius * density
                        drawCircle(colors[i], radius = r, center = p)
                        if (i == selected) {
                            drawCircle(Ink, radius = r + 3.dp.toPx(), center = p, style = Stroke(width = 2.dp.toPx()))
                        }
                    }
                    // Labels: small text. Labels that are hidden by overlap appear when zoomed in.
                    specs.forEachIndexed { i, spec ->
                        val plan = plans[i]
                        if (!(i == selected || plan.zoom <= scale)) return@forEachIndexed
                        val (lx, ly) = labelCentre(spec, plan.placement, scale)
                        val c = view.px(lx, ly)
                        val w = spec.width * density
                        val h = LABEL_HEIGHT * density
                        drawRoundRect(
                            color = if (i == selected) DocAccent else Color(0xB3000000),
                            topLeft = Offset(c.x - w / 2, c.y - h / 2),
                            size = Size(w, h),
                            cornerRadius = CornerRadius(3.dp.toPx()),
                        )
                        val laid = measurer.measure(spec.text, labelStyle)
                        drawText(laid, topLeft = Offset(c.x - laid.size.width / 2f, c.y - laid.size.height / 2f))
                    }
                }
            } else {
                Text("Building graph…", color = Dim, modifier = Modifier.align(Alignment.Center))
            }
        }
    }
}
