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
 * 문서(볼트 읽기 전용 보기)의 순수 로직: 경로 규칙, 머리말, 본문 조각, 그래프.
 * 네트워크와 화면에 기대지 않는다. 약속은 DOCS_SPEC.md와 Relay/API.md의 "문서" 절.
 */

const val GRAPH_FILE = "airis-graph.json"
const val GRAPH_GRAY = "#8E8E93"
const val DEFAULT_NODE_SIZE = 15
const val ROOT_NOTE = "Airis"
/** 위키링크 대상은 Span.link에 이 접두사를 붙여 담는다. */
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
    /** 목록에 들어갈 수 있는 상대 경로인가. 서버와 같은 규칙이며, 받은 목록을 거르는 데 쓴다. */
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

// ---- 머리말 ----

class SplitDoc(val meta: Map<String, String>, val body: String)

/** 맨 위의 `---` 머리말을 떼어 낸다. 머리말은 `키: 값` 줄만 읽는다. */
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

/** 머리말 node_size. 없거나 숫자가 아니면 null, 숫자면 1~100으로 제한한다. */
fun nodeSizeOf(meta: Map<String, String>): Int? = meta["node_size"]?.toIntOrNull()?.coerceIn(1, 100)

/** 점 반지름(dp/pt) = 3 + size * 0.09. */
fun nodeRadius(size: Int): Float = 3f + size.coerceIn(1, 100) * 0.09f

// ---- 본문 조각 ----

sealed interface DocBlock {
    data class Text(val block: Block) : DocBlock
    /** ![[그림.png|너비]]. width는 dp이며 없으면 null. */
    data class Image(val name: String, val width: Int?) : DocBlock
}

private val embed = Regex("""!\[\[([^\[\]]+)]]""")
private val fenceLine = Regex("""^\s*(```|~~~)""")
private val wikiLink = Regex("""(?<!!)\[\[([^\[\]|#]+)(?:#[^\[\]|]*)?(?:\|([^\[\]]*))?]]""")

/** 본문을 문단/제목/목록 등과 그림 조각으로 나눈다. 코드 블록 안의 그림 표기는 글자 그대로 둔다. */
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

/** 본문 인라인. [[대상]]과 [[대상|표시]]는 link = WIKI_PREFIX + 대상으로 담는다. */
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

/** 코드 블록을 뺀 본문. 위키링크를 세거나 찾을 때 코드 안의 글자는 무시한다. */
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

/** 본문의 위키링크 대상들(그림 삽입 제외). */
fun wikiTargets(body: String): List<String> =
    wikiLink.findAll(proseOnly(body)).map { it.groupValues[1].trim() }.toList()

/** 위키링크 대상 이름을 노트 경로로 찾는다. 같은 이름이면 경로 순서가 앞선 것. */
fun findNote(target: String, entries: List<DocEntry>): DocEntry? {
    val base = noteBaseName(target)
    val notes = entries.filter { DocPaths.isNote(it.path) }.sortedBy { it.path }
    return notes.firstOrNull { DocPaths.stem(it.path) == base }
        ?: notes.firstOrNull { DocPaths.stem(it.path).equals(base, ignoreCase = true) }
}

/** 그림 이름(경로가 섞여도 됨)으로 그림 파일을 찾는다. */
fun findImage(name: String, entries: List<DocEntry>): DocEntry? {
    val base = name.trim().substringAfterLast('/')
    val images = entries.filter { !DocPaths.isNote(it.path) && it.path != GRAPH_FILE }.sortedBy { it.path }
    return images.firstOrNull { DocPaths.name(it.path) == base }
        ?: images.firstOrNull { DocPaths.name(it.path).equals(base, ignoreCase = true) }
}

private fun noteBaseName(target: String): String =
    target.trim().substringAfterLast('/').let { if (it.endsWith(".md", ignoreCase = true)) it.dropLast(3) else it }

// ---- 폴더 탐색과 첫 화면 바로가기 ----

data class FolderItem(val path: String, val name: String, val count: Int)

data class FolderListing(val path: String, val folders: List<FolderItem>, val notes: List<DocEntry>)

/** 한 폴더의 직속 하위 폴더(안의 노트 수는 하위 전체)와 직속 노트. folder가 ""면 볼트 루트. */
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

/** 첫 화면의 바로가기. "진행 중" 폴더, "계획" 또는 "40 Roadmap" 폴더, 00 Home/보류.md. */
fun shortcuts(entries: List<DocEntry>): Shortcuts {
    val notes = entries.filter { DocPaths.isNote(it.path) }.sortedBy { it.path }
    return Shortcuts(
        inProgress = notes.filter { "진행 중" in DocPaths.folders(it.path) },
        plans = notes.filter { p -> DocPaths.folders(p.path).any { it == "계획" || it == "40 Roadmap" } },
        hold = entries.firstOrNull { it.path == "00 Home/보류.md" },
    )
}

// ---- 그래프 설정과 스타일 ----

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

/** 설정 파일이 없거나 깨지면 모든 점이 회색인 설정을 돌려준다. */
fun parseGraphConfig(text: String?): GraphConfig {
    if (text == null) return GraphConfig()
    return runCatching { docJson.decodeFromString(GraphConfig.serializer(), text) }.getOrElse { GraphConfig() }
}

private fun validColor(c: String?): String? = c?.takeIf { colorPattern.matches(it) }?.uppercase()

/** 색: notes > folders(위에서부터, 경로의 폴더 이름과 일치) > default > 회색. 크기: notes.size > node_size > 15. */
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

// ---- 그래프 ----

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
 * 노트들로 그래프를 만든다. 점은 .md 노트, 선은 위키링크(중복과 방향 없이, 자기 자신 제외).
 * 위치는 결정적이다: 'Airis' 노트를 가운데 두고 BFS 방사형 트리, 연결 안 된 노트는 바깥 원.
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

/** 방사형 트리 배치. 반환은 노드 번호 순서의 (x, y). 루트가 없으면 모두 바깥 원에 놓는다. */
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
    // 잎의 수로 각도를 나눈다. 뒤에서부터 세면 자식이 먼저 계산된다.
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
        // 점이 많아도 겹치지 않도록 둘레에 맞춰 반지름을 키운다(점당 약 12단위).
        val ring = max((maxDepth + 1) * RING, rest.size * 12.0 / (2 * PI))
        rest.forEachIndexed { k, v ->
            val theta = 2 * PI * k / rest.size - PI / 2
            pos[v] = ring * cos(theta) to ring * sin(theta)
        }
    }
    return pos.toList()
}

// ---- 점의 이름표 ----

/** 이름표 높이와 점 가장자리와의 간격(dp, 화면 기준). 글씨는 UI가 9sp로 그린다. */
const val LABEL_HEIGHT = 12f
const val LABEL_GAP = 2f
/** 이름표 최대 너비(dp). 넘으면 말줄임표로 줄인다. */
const val LABEL_MAX_WIDTH = 96f
private const val LABEL_PAD = 6f
private const val LABEL_ASCII = 5.6f
private const val LABEL_WIDE = 10f

/** 이름표 위치 후보. 찾는 순서는 아래, 위, 오른쪽, 왼쪽이다. */
const val PLACE_BELOW = 0
const val PLACE_ABOVE = 1
const val PLACE_RIGHT = 2
const val PLACE_LEFT = 3

/** 확대 단계. 이름표는 처음 보일 단계가 정해지면 그 배율 이상에서 계속 보인다. */
val ZOOM_LEVELS: List<Float> = generateSequence(0.2f) { it * 1.15f }.takeWhile { it <= 8.01f }.toList()

/** 이름표 글자 하나의 너비(dp). 한글 같은 넓은 글자는 더 넓게 친다. */
private fun charWidth(c: Char): Float = if (c.code < 0x80) LABEL_ASCII else LABEL_WIDE

/** 이름표 글의 너비(dp), 양쪽 여백 포함. */
fun labelWidth(text: String): Float = text.sumOf { charWidth(it).toDouble() }.toFloat() + LABEL_PAD

/** 최대 너비에 맞게 줄인 이름표 글. 넘치면 끝을 … 로 줄인다. */
fun labelText(name: String): String {
    if (labelWidth(name) <= LABEL_MAX_WIDTH) return name
    var end = name.length
    while (end > 0 && labelWidth(name.substring(0, end) + "…") > LABEL_MAX_WIDTH) end--
    return name.substring(0, end) + "…"
}

/** 이름표를 그릴 점 하나의 정보. x, y, radius는 그래프 좌표(dp, 배율 1 기준). */
data class LabelSpec(val text: String, val x: Float, val y: Float, val radius: Float) {
    val width: Float get() = labelWidth(text)
}

/** 이름표 배치 결과. zoom은 처음 보이는 배율(+무한대면 어느 배율에서도 숨김), placement는 위치 후보. */
data class LabelPlan(val zoom: Float, val placement: Int)

fun labelSpecs(graph: DocGraph): List<LabelSpec> =
    graph.nodes.map { LabelSpec(labelText(it.name), it.x, it.y, it.radius) }

/**
 * 배율 scale에서 이름표의 중심(dp, 그래프 원점 기준). 화면에서 점 위치는 배율에 따라 벌어지고
 * 이름표 크기와 점에서의 간격은 그대로다.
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

/** 배율 scale에서 두 이름표가 겹치는가. */
fun labelsOverlap(a: LabelSpec, pa: Int, b: LabelSpec, pb: Int, scale: Float): Boolean {
    val (ax, ay) = labelCentre(a, pa, scale)
    val (bx, by) = labelCentre(b, pb, scale)
    return abs(ax - bx) < (a.width + b.width) / 2 && abs(ay - by) < LABEL_HEIGHT
}

/**
 * 점마다 이름표 위치와 처음 보이는 배율을 정한다.
 * 큰 점부터 차례로 맡기고, 네 후보 위치(아래, 위, 오른쪽, 왼쪽) 가운데 이미 자리 잡은 이름표와 겹치지 않고
 * 가장 낮은 배율에서 보이는 자리를 고른다. 그 배율 위의 모든 단계에서도 겹치지 않는다.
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
            // conflict[k]: 단계 k에서 이미 보이는 이름표와 이 후보가 겹치는가.
            val conflict = BooleanArray(top) { k ->
                placed.any { j -> shown[j] in 0..k && labelsOverlap(specs[i], p, specs[j], place[j], levels[k]) }
            }
            // 맨 위 단계부터 내려오며 겹치지 않는 구간의 가장 낮은 단계를 찾는다.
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

/** 배율 scale에서 보이는 이름표 수. */
fun visibleLabels(plans: List<LabelPlan>, scale: Float): Int = plans.count { it.zoom <= scale }

/**
 * 화면 비율에 맞춰 그래프를 세로로 늘린다(타원형 배치, 빈 곳을 쓴다). aspect는 화면의 높이/너비.
 * 가로로 늘리지는 않는다. 늘리는 비율은 1..3으로 제한한다.
 */
fun stretchToAspect(graph: DocGraph, aspect: Float): DocGraph {
    val k = aspect.coerceIn(1f, 3f)
    if (k == 1f) return graph
    return graph.copy(nodes = graph.nodes.map { it.copy(y = it.y * k) })
}

/** 처음 보기: 배율과 내용의 가운데(화면 dp 기준, 배율을 이미 곱한 좌표). */
data class ViewFit(val scale: Float, val centreX: Float, val centreY: Float)

/**
 * 처음 화면 맞춤. 점만 맞추지 않고 그 배율에서 보이는 이름표 사각형까지 화면 안에 들어오는 가장 큰 배율을 고른다.
 * 가장자리 이름이 잘리지 않게 하려는 것이다. widthDp, heightDp는 그리는 영역의 크기(dp).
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

