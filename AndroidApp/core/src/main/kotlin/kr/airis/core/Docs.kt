package kr.airis.core

import java.security.MessageDigest
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.sin
import kotlinx.serialization.Serializable
import kotlinx.serialization.json.Json

/**
 * Pure logic for docs (read-only view of the vault): path rules, frontmatter, body fragments, graph.
 * Does not depend on the network or the screen. The contract is in DOCS_SPEC.md and the "Docs" section of Relay/API.md.
 */

const val GRAPH_FILE = "airis-graph.json"
const val GRAPH_GRAY = "#8E8E93"
const val DEFAULT_NODE_SIZE = 15
const val ROOT_NOTE = "Airis"
/** Wiki-link targets are stored in Span.link with this prefix. */
const val WIKI_PREFIX = "wiki:"

private val docExtensions = setOf("md", "png", "jpg", "jpeg", "gif", "webp")
private val colorPattern = Regex("""#[0-9A-Fa-f]{6}""")
internal val docJson = Json { ignoreUnknownKeys = true }

@Serializable
data class DocEntry(val path: String, val hash: String, val size: Long = 0, val modified: Long = 0)

@Serializable
data class DocManifest(val revision: String = "", val files: List<DocEntry> = emptyList())

fun parseManifest(text: String): DocManifest = docJson.decodeFromString(DocManifest.serializer(), text)

fun sha256Hex(bytes: ByteArray): String =
    MessageDigest.getInstance("SHA-256").digest(bytes).joinToString("") { "%02x".format(it) }

object DocPaths {
    /** Whether a path is a relative path allowed in the list. Same rules as the server; used to filter the received list. */
    fun isSafe(path: String): Boolean {
        if (path.isEmpty() || path.startsWith('/') || '\\' in path || '\u0000' in path) return false
        if (path == GRAPH_FILE) return true
        val parts = path.split('/')
        if (parts.any { it.isEmpty() || it == "." || it == ".." || it.startsWith('.') }) return false
        val name = parts.last()
        val dot = name.lastIndexOf('.')
        return dot > 0 && name.substring(dot + 1).lowercase() in docExtensions
    }

    fun name(path: String): String = path.substringAfterLast('/')
    fun folders(path: String): List<String> = path.split('/').dropLast(1)
    fun isNote(path: String): Boolean = path.endsWith(".md", ignoreCase = true)
    fun stem(path: String): String = name(path).substringBeforeLast('.')
}

// ---- Frontmatter ----

class SplitDoc(val meta: Map<String, String>, val body: String)

/** Strips the leading --- frontmatter. Only "key: value" lines are read. */
fun splitFrontmatter(text: String): SplitDoc {
    val lines = text.replace("\r\n", "\n").split('\n')
    if (lines.firstOrNull() != "---") return SplitDoc(emptyMap(), text)
    val end = (1 until lines.size).firstOrNull { lines[it] == "---" } ?: return SplitDoc(emptyMap(), text)
    val meta = LinkedHashMap<String, String>()
    for (line in lines.subList(1, end)) {
        val colon = line.indexOf(':')
        if (colon <= 0) continue
        val key = line.substring(0, colon).trim()
        val value = line.substring(colon + 1).trim().removeSurrounding("\"").removeSurrounding("'")
        meta[key] = value
    }
    return SplitDoc(meta, lines.subList(end + 1, lines.size).joinToString("\n"))
}

/** node_size from frontmatter. Null if missing or not a number; if a number, clamped to 1..100. */
fun nodeSizeOf(meta: Map<String, String>): Int? = meta["node_size"]?.toIntOrNull()?.coerceIn(1, 100)

/** Dot radius (dp/pt) = 3 + size * 0.09. */
fun nodeRadius(size: Int): Float = 3f + size.coerceIn(1, 100) * 0.09f

// ---- Body fragments ----

sealed interface DocBlock {
    data class Text(val block: Block) : DocBlock
    /** ![[image.png|width]]. width is in dp, null if absent. */
    data class Image(val name: String, val width: Int?) : DocBlock
}

private val embed = Regex("""!\[\[([^\[\]]+)]]""")
private val fenceLine = Regex("""^\s*(```|~~~)""")
private val wikiLink = Regex("""(?<!!)\[\[([^\[\]|#]+)(?:#[^\[\]|]*)?(?:\|([^\[\]]*))?]]""")

/** Splits the body into paragraph, heading, list and image fragments. Image syntax inside code blocks is kept as-is. */
fun parseDocBody(body: String): List<DocBlock> {
    val out = mutableListOf<DocBlock>()
    val segment = mutableListOf<String>()
    fun flush() {
        if (segment.isNotEmpty()) {
            parseMarkdown(segment.joinToString("\n")).forEach { out += DocBlock.Text(it) }
            segment.clear()
        }
    }
    var inFence = false
    for (line in body.replace("\r\n", "\n").split('\n')) {
        if (fenceLine.containsMatchIn(line)) {
            inFence = !inFence
            segment += line
            continue
        }
        if (inFence || !line.contains("![[")) {
            segment += line
            continue
        }
        val rest = line.replace(embed, "").trim()
        if (rest.isNotEmpty()) segment += rest
        flush()
        for (m in embed.findAll(line)) {
            val parts = m.groupValues[1].split('|')
            val name = parts[0].trim().substringBefore('#')
            val width = parts.getOrNull(1)?.trim()?.toIntOrNull()?.coerceIn(20, 2000)
            out += DocBlock.Image(name, width)
        }
    }
    flush()
    return out
}

/** Body inline. [[target]] and [[target|label]] are stored as link = WIKI_PREFIX + target. */
fun parseDocInline(text: String, base: Span = Span("")): List<Span> {
    val out = mutableListOf<Span>()
    var at = 0
    for (m in wikiLink.findAll(text)) {
        if (m.range.first > at) out += parseInline(text.substring(at, m.range.first), base)
        val target = m.groupValues[1].trim()
        val label = m.groupValues[2].ifBlank { target }
        out += parseInline(label, base.copy(link = WIKI_PREFIX + target))
        at = m.range.last + 1
    }
    if (at < text.length) out += parseInline(text.substring(at), base)
    return out
}

/** Body with code blocks removed. When counting or finding wiki-links, text inside code is ignored. */
fun proseOnly(body: String): String {
    val out = StringBuilder()
    var inFence = false
    for (line in body.replace("\r\n", "\n").split('\n')) {
        if (fenceLine.containsMatchIn(line)) {
            inFence = !inFence
            continue
        }
        if (!inFence) out.append(line).append('\n')
    }
    return out.toString()
}

/** Wiki-link targets in the body (image embeds excluded). */
fun wikiTargets(body: String): List<String> =
    wikiLink.findAll(proseOnly(body)).map { it.groupValues[1].trim() }.toList()

/** Finds a note path from a wiki-link target name. For the same name, the one first in path order wins. */
fun findNote(target: String, entries: List<DocEntry>): DocEntry? {
    val base = noteBaseName(target)
    val notes = entries.filter { DocPaths.isNote(it.path) }.sortedBy { it.path }
    return notes.firstOrNull { DocPaths.stem(it.path) == base }
        ?: notes.firstOrNull { DocPaths.stem(it.path).equals(base, ignoreCase = true) }
}

/** Finds an image file by its name (the name may include a path). */
fun findImage(name: String, entries: List<DocEntry>): DocEntry? {
    val base = name.trim().substringAfterLast('/')
    val images = entries.filter { !DocPaths.isNote(it.path) && it.path != GRAPH_FILE }.sortedBy { it.path }
    return images.firstOrNull { DocPaths.name(it.path) == base }
        ?: images.firstOrNull { DocPaths.name(it.path).equals(base, ignoreCase = true) }
}

private fun noteBaseName(target: String): String =
    target.trim().substringAfterLast('/').let { if (it.endsWith(".md", ignoreCase = true)) it.dropLast(3) else it }

// ---- Folder browsing and first-screen shortcuts ----

data class FolderItem(val path: String, val name: String, val count: Int)

data class FolderListing(val path: String, val folders: List<FolderItem>, val notes: List<DocEntry>)

/** Direct subfolders of one folder (note counts include everything below) and its direct notes. folder "" means the vault root. */
fun listFolder(entries: List<DocEntry>, folder: String): FolderListing {
    val prefix = if (folder.isEmpty()) "" else "$folder/"
    val counts = LinkedHashMap<String, Int>()
    val notes = mutableListOf<DocEntry>()
    for (e in entries) {
        if (!DocPaths.isNote(e.path) || !e.path.startsWith(prefix)) continue
        val rest = e.path.substring(prefix.length)
        val slash = rest.indexOf('/')
        if (slash < 0) {
            notes += e
        } else {
            val child = prefix + rest.substring(0, slash)
            counts[child] = (counts[child] ?: 0) + 1
        }
    }
    val folders = counts.map { FolderItem(it.key, it.key.substringAfterLast('/'), it.value) }.sortedBy { it.name }
    return FolderListing(folder, folders, notes.sortedBy { it.path })
}

data class Shortcuts(val inProgress: List<DocEntry>, val plans: List<DocEntry>, val hold: DocEntry?)

/** First-screen shortcuts: the "진행 중" (in progress) folder, the "계획" (plan) or "40 Roadmap" folder, and the "보류" (on hold) note in 00 Home. */
fun shortcuts(entries: List<DocEntry>): Shortcuts {
    val notes = entries.filter { DocPaths.isNote(it.path) }.sortedBy { it.path }
    return Shortcuts(
        inProgress = notes.filter { "진행 중" in DocPaths.folders(it.path) },
        plans = notes.filter { p -> DocPaths.folders(p.path).any { it == "계획" || it == "40 Roadmap" } },
        hold = entries.firstOrNull { it.path == "00 Home/보류.md" },
    )
}

// ---- Graph settings and styles ----

@Serializable
data class FolderColor(val match: String = "", val color: String? = null)

@Serializable
data class NoteStyle(val color: String? = null, val size: Int? = null)

@Serializable
data class GraphConfig(
    val default: String? = null,
    val folders: List<FolderColor> = emptyList(),
    val notes: Map<String, NoteStyle> = emptyMap(),
)

/** If the settings file is missing or broken, returns settings where every dot is gray. */
fun parseGraphConfig(text: String?): GraphConfig {
    if (text == null) return GraphConfig()
    return runCatching { docJson.decodeFromString(GraphConfig.serializer(), text) }.getOrElse { GraphConfig() }
}

private fun validColor(c: String?): String? = c?.takeIf { colorPattern.matches(it) }?.uppercase()

/** Color: notes > folders (top to bottom, matched by folder name in the path) > default > gray. Size: notes.size > node_size > 15. */
fun resolveStyle(name: String, path: String, nodeSize: Int?, config: GraphConfig): Pair<String, Int> {
    val note = config.notes[name]
    val folders = DocPaths.folders(path)
    val color = validColor(note?.color)
        ?: config.folders.firstNotNullOfOrNull { f -> if (f.match in folders) validColor(f.color) else null }
        ?: validColor(config.default)
        ?: GRAPH_GRAY
    val size = note?.size?.coerceIn(1, 100) ?: nodeSize ?: DEFAULT_NODE_SIZE
    return color to size
}

// ---- Graph ----

class NoteSource(val path: String, val text: String)

data class GraphNode(
    val name: String,
    val path: String,
    val x: Float,
    val y: Float,
    val radius: Float,
    val color: String,
)

data class GraphEdge(val from: Int, val to: Int)

data class DocGraph(val nodes: List<GraphNode>, val edges: List<GraphEdge>)

private const val RING = 95.0

/**
 * Builds the graph from notes. Dots are .md notes; lines are wiki-links (deduplicated, undirected, excluding self-links).
 * Positions are deterministic: the 'Airis' note is centered with a BFS radial tree; unconnected notes go on the outer ring.
 */
fun buildGraph(notes: List<NoteSource>, config: GraphConfig): DocGraph {
    val sorted = notes.filter { DocPaths.isNote(it.path) }.sortedBy { it.path }
    val exact = HashMap<String, Int>()
    val lower = HashMap<String, Int>()
    sorted.forEachIndexed { i, n ->
        val stem = DocPaths.stem(n.path)
        exact.putIfAbsent(stem, i)
        lower.putIfAbsent(stem.lowercase(), i)
    }
    val splits = sorted.map { splitFrontmatter(it.text) }
    val pairs = HashSet<Pair<Int, Int>>()
    sorted.forEachIndexed { i, _ ->
        for (target in wikiTargets(splits[i].body)) {
            val base = noteBaseName(target)
            val j = exact[base] ?: lower[base.lowercase()] ?: continue
            if (j != i) pairs += if (i < j) i to j else j to i
        }
    }
    val edges = pairs.sortedWith(compareBy({ it.first }, { it.second })).map { GraphEdge(it.first, it.second) }
    val root = sorted.indexOfFirst { DocPaths.stem(it.path) == ROOT_NOTE }.takeIf { it >= 0 }
    val positions = layoutRadial(sorted.size, edges, root)
    val nodes = sorted.mapIndexed { i, n ->
        val stem = DocPaths.stem(n.path)
        val (color, size) = resolveStyle(stem, n.path, nodeSizeOf(splits[i].meta), config)
        GraphNode(stem, n.path, positions[i].first.toFloat(), positions[i].second.toFloat(), nodeRadius(size), color)
    }
    return DocGraph(nodes, edges)
}

/** Radial tree layout. Returns (x, y) in node-index order. If there is no root, all nodes go on the outer ring. */
fun layoutRadial(count: Int, edges: List<GraphEdge>, root: Int?): List<Pair<Double, Double>> {
    val adj = Array(count) { mutableListOf<Int>() }
    for (e in edges) {
        adj[e.from] += e.to
        adj[e.to] += e.from
    }
    adj.forEach { it.sort() }
    val depth = IntArray(count) { -1 }
    val children = Array(count) { mutableListOf<Int>() }
    val order = mutableListOf<Int>()
    if (root != null) {
        depth[root] = 0
        order += root
        var head = 0
        while (head < order.size) {
            val v = order[head++]
            for (w in adj[v]) {
                if (depth[w] < 0) {
                    depth[w] = depth[v] + 1
                    children[v] += w
                    order += w
                }
            }
        }
    }
    // Divide angles by leaf count. Counting from the back means children are computed first.
    val leaves = IntArray(count) { 1 }
    for (v in order.asReversed()) {
        if (children[v].isNotEmpty()) leaves[v] = children[v].sumOf { leaves[it] }
    }
    val start = DoubleArray(count)
    val span = DoubleArray(count)
    val pos = Array<Pair<Double, Double>>(count) { 0.0 to 0.0 }
    if (root != null) {
        span[root] = 2 * PI
        for (v in order) {
            val total = children[v].sumOf { leaves[it] }.toDouble()
            var a = start[v]
            for (c in children[v]) {
                val s = span[v] * leaves[c] / total
                start[c] = a
                span[c] = s
                a += s
            }
        }
        for (v in order) {
            val r = depth[v] * RING
            val theta = start[v] + span[v] / 2 - PI / 2
            pos[v] = r * cos(theta) to r * sin(theta)
        }
    }
    val rest = (0 until count).filter { depth[it] < 0 }
    if (rest.isNotEmpty()) {
        val maxDepth = order.maxOfOrNull { depth[it] } ?: 0
        // Grow the radius with the circumference so dots do not overlap (about 12 units per dot).
        val ring = max((maxDepth + 1) * RING, rest.size * 12.0 / (2 * PI))
        rest.forEachIndexed { k, v ->
            val theta = 2 * PI * k / rest.size - PI / 2
            pos[v] = ring * cos(theta) to ring * sin(theta)
        }
    }
    return pos.toList()
}

// ---- Dot labels ----

/** Label height and the gap from the dot edge (dp, screen basis). The UI draws the text at 9sp. */
const val LABEL_HEIGHT = 12f
const val LABEL_GAP = 2f
/** Maximum label width (dp). Longer labels are cut with an ellipsis. */
const val LABEL_MAX_WIDTH = 96f
private const val LABEL_PAD = 6f
private const val LABEL_ASCII = 5.6f
private const val LABEL_WIDE = 10f

/** Label placement candidates. Search order: below, above, right, left. */
const val PLACE_BELOW = 0
const val PLACE_ABOVE = 1
const val PLACE_RIGHT = 2
const val PLACE_LEFT = 3

/** Zoom steps. Once a label's first visible step is set, it stays visible at that scale and above. */
val ZOOM_LEVELS: List<Float> = generateSequence(0.2f) { it * 1.15f }.takeWhile { it <= 8.01f }.toList()

/** Width of one label character (dp). Wide characters such as Hangul count wider. */
private fun charWidth(c: Char): Float = if (c.code < 0x80) LABEL_ASCII else LABEL_WIDE

/** Width of the label text (dp), including side padding. */
fun labelWidth(text: String): Float = text.sumOf { charWidth(it).toDouble() }.toFloat() + LABEL_PAD

/** Label text trimmed to the maximum width. Overflow ends with an ellipsis (…). */
fun labelText(name: String): String {
    if (labelWidth(name) <= LABEL_MAX_WIDTH) return name
    var end = name.length
    while (end > 0 && labelWidth(name.substring(0, end) + "…") > LABEL_MAX_WIDTH) end--
    return name.substring(0, end) + "…"
}

/** Info for one dot that gets a label. x, y, radius are graph coordinates (dp, at scale 1). */
data class LabelSpec(val text: String, val x: Float, val y: Float, val radius: Float) {
    val width: Float get() = labelWidth(text)
}

/** Label layout result. zoom is the first visible scale (+infinity means hidden at every scale); placement is the chosen candidate position. */
data class LabelPlan(val zoom: Float, val placement: Int)

fun labelSpecs(graph: DocGraph): List<LabelSpec> =
    graph.nodes.map { LabelSpec(labelText(it.name), it.x, it.y, it.radius) }

/**
 * Label center (dp, relative to the graph origin) at scale. Dot positions spread apart as the scale grows,
 * while label size and the gap from the dot stay the same.
 */
fun labelCentre(spec: LabelSpec, placement: Int, scale: Float): Pair<Float, Float> {
    val ax = spec.x * scale
    val ay = spec.y * scale
    val gap = spec.radius + LABEL_GAP
    val halfW = spec.width / 2
    val halfH = LABEL_HEIGHT / 2
    return when (placement) {
        PLACE_BELOW -> ax to ay + gap + halfH
        PLACE_ABOVE -> ax to ay - gap - halfH
        PLACE_RIGHT -> ax + gap + halfW to ay
        else -> ax - gap - halfW to ay
    }
}

/** Whether two labels overlap at scale. */
fun labelsOverlap(a: LabelSpec, pa: Int, b: LabelSpec, pb: Int, scale: Float): Boolean {
    val (ax, ay) = labelCentre(a, pa, scale)
    val (bx, by) = labelCentre(b, pb, scale)
    return abs(ax - bx) < (a.width + b.width) / 2 && abs(ay - by) < LABEL_HEIGHT
}

/**
 * Chooses each dot's label position and the first scale at which it appears.
 * Handles larger dots first. Among the four candidate positions (below, above, right, left), picks the one that does not overlap
 * labels already placed and is visible at the lowest scale. It also does not overlap at any step above that scale.
 */
fun planLabels(specs: List<LabelSpec>, levels: List<Float> = ZOOM_LEVELS): List<LabelPlan> {
    val n = specs.size
    val top = levels.size
    val shown = IntArray(n) { -1 }
    val place = IntArray(n) { PLACE_BELOW }
    val placed = mutableListOf<Int>()
    val order = specs.indices.sortedWith(compareByDescending<Int> { specs[it].radius }.thenBy { it })
    for (i in order) {
        var bestFrom = top
        var bestPlace = PLACE_BELOW
        for (p in PLACE_BELOW..PLACE_LEFT) {
            // conflict[k]: whether this candidate overlaps a label already visible at step k.
            val conflict = BooleanArray(top) { k ->
                placed.any { j -> shown[j] in 0..k && labelsOverlap(specs[i], p, specs[j], place[j], levels[k]) }
            }
            // Going down from the top step, find the lowest step of the non-overlapping range.
            var from = top
            for (k in top - 1 downTo 0) {
                if (conflict[k]) break
                from = k
            }
            if (from < bestFrom) {
                bestFrom = from
                bestPlace = p
            }
        }
        place[i] = bestPlace
        if (bestFrom < top) {
            shown[i] = bestFrom
            placed += i
        }
    }
    return List(n) { LabelPlan(if (shown[it] >= 0) levels[shown[it]] else Float.POSITIVE_INFINITY, place[it]) }
}

/** Number of labels visible at scale. */
fun visibleLabels(plans: List<LabelPlan>, scale: Float): Int = plans.count { it.zoom <= scale }

/**
 * Stretches the graph vertically to match the screen ratio (elliptical layout, uses the empty space). aspect is screen height / width.
 * Not stretched horizontally. The stretch factor is clamped to 1..3.
 */
fun stretchToAspect(graph: DocGraph, aspect: Float): DocGraph {
    val k = aspect.coerceIn(1f, 3f)
    if (k == 1f) return graph
    return graph.copy(nodes = graph.nodes.map { it.copy(y = it.y * k) })
}

/** Initial view: the scale and the center of the content (screen dp, coordinates already multiplied by the scale). */
data class ViewFit(val scale: Float, val centreX: Float, val centreY: Float)

/**
 * Initial fit. Not only the dots: picks the largest scale at which the label rectangles visible at that scale also stay inside the screen.
 * This keeps edge labels from being cut off. widthDp and heightDp are the size of the drawing area (dp).
 */
fun fitLabeledView(
    graph: DocGraph,
    specs: List<LabelSpec>,
    plans: List<LabelPlan>,
    widthDp: Float,
    heightDp: Float,
    margin: Float = 6f,
): ViewFit {
    if (graph.nodes.isEmpty() || widthDp <= 0f || heightDp <= 0f) return ViewFit(1f, 0f, 0f)
    val availW = widthDp - 2 * margin
    val availH = heightDp - 2 * margin
    var s = 2f
    while (s >= 0.2f - 1e-4f) {
        var minX = Float.MAX_VALUE
        var maxX = -Float.MAX_VALUE
        var minY = Float.MAX_VALUE
        var maxY = -Float.MAX_VALUE
        fun include(l: Float, t: Float, r: Float, b: Float) {
            minX = minOf(minX, l); maxX = maxOf(maxX, r); minY = minOf(minY, t); maxY = maxOf(maxY, b)
        }
        for (n in graph.nodes) {
            val cx = n.x * s
            val cy = n.y * s
            include(cx - n.radius, cy - n.radius, cx + n.radius, cy + n.radius)
        }
        specs.forEachIndexed { i, spec ->
            val plan = plans[i]
            if (plan.zoom > s) return@forEachIndexed
            val (cx, cy) = labelCentre(spec, plan.placement, s)
            include(cx - spec.width / 2, cy - LABEL_HEIGHT / 2, cx + spec.width / 2, cy + LABEL_HEIGHT / 2)
        }
        if (maxX - minX <= availW && maxY - minY <= availH) {
            return ViewFit(s, (minX + maxX) / 2, (minY + maxY) / 2)
        }
        s = ((s - 0.01f) * 100).toInt() / 100f
    }
    return ViewFit(0.2f, 0f, 0f)
}

