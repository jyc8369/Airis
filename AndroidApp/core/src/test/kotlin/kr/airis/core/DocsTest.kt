package kr.airis.core

import java.io.File
import kotlinx.coroutines.runBlocking
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder

class DocsTest {
    @get:Rule val tmp = TemporaryFolder()

    private fun entry(path: String) = DocEntry(path, "h-$path")

    @Test fun pathRulesMatchTheServer() {
        assertTrue(DocPaths.isSafe("00 Home/Airis.md"))
        assertTrue(DocPaths.isSafe("10 System/그림.PNG"))
        assertTrue(DocPaths.isSafe(GRAPH_FILE))
        assertFalse(DocPaths.isSafe("../x.md"))
        assertFalse(DocPaths.isSafe("/etc/x.md"))
        assertFalse(DocPaths.isSafe("a//b.md"))
        assertFalse(DocPaths.isSafe(".obsidian/x.md"))
        assertFalse(DocPaths.isSafe("a/.hidden.md"))
        assertFalse(DocPaths.isSafe("a\\b.md"))
        assertFalse(DocPaths.isSafe("notes.txt"))
        assertFalse(DocPaths.isSafe("sub/airis-graph.json"))
        assertFalse(DocPaths.isSafe(".md"))
    }

    @Test fun frontmatterIsSplitAndNodeSizeIsClamped() {
        val split = splitFrontmatter("---\ntitle: \"Airis 앱\"\nnode_size: 250\n---\n# 본문\n")
        assertEquals("Airis 앱", split.meta["title"])
        assertEquals("# 본문\n", split.body)
        assertEquals(100, nodeSizeOf(split.meta))
        assertNull(nodeSizeOf(mapOf("node_size" to "크게")))
        assertEquals(1, nodeSizeOf(mapOf("node_size" to "-5")))
        // A note without a closing fence keeps all its text.
        assertEquals("---\nx", splitFrontmatter("---\nx").body)
        assertEquals(3f + 50 * 0.09f, nodeRadius(50), 0.0001f)
    }

    @Test fun bodyBlocksKeepImagesAndCodeFencesLiteral() {
        val body = """
            # 제목

            앞 문단
            ![[그림.png|300]]

            ```
            ![[안에서는 글자]]
            ```
        """.trimIndent()
        val blocks = parseDocBody(body)
        val image = blocks.filterIsInstance<DocBlock.Image>()
        assertEquals(listOf(DocBlock.Image("그림.png", 300)), image)
        val code = blocks.filterIsInstance<DocBlock.Text>().map { it.block }.filterIsInstance<Block.Code>()
        assertEquals("![[안에서는 글자]]", code.single().code)
    }

    @Test fun wikiLinksBecomeTappableSpans() {
        val spans = parseDocInline("보기 [[Airis 앱]] 그리고 [[Relay|중계]]")
        val wiki = spans.filter { it.link?.startsWith(WIKI_PREFIX) == true }
        assertEquals(listOf("Airis 앱", "중계"), wiki.map { it.text })
        assertEquals(listOf(WIKI_PREFIX + "Airis 앱", WIKI_PREFIX + "Relay"), wiki.map { it.link })
    }

    @Test fun graphLinksAreUndirectedDedupedAndSkipImagesAndSelf() {
        val notes = listOf(
            NoteSource("00 Home/Airis.md", "[[MCP]] [[MCP]] ![[MCP.png]] [[Airis]] ```[[코드]]```"),
            NoteSource("10 System/MCP.md", "[[Airis]]"),
            NoteSource("20 Other/Lone.md", "[[없는 노트]]"),
        )
        val graph = buildGraph(notes, GraphConfig())
        assertEquals(listOf("Airis", "MCP", "Lone"), graph.nodes.map { it.name })
        assertEquals(listOf(GraphEdge(0, 1)), graph.edges)
    }

    @Test fun styleFollowsNotesThenFoldersThenDefault() {
        val config = parseGraphConfig(
            """{"default":"#112233","folders":[{"match":"MCP","color":"#AAAAAA"},{"match":"10 System","color":"#BBBBBB"}],
               "notes":{"Airis":{"color":"#ff0000","size":50}}}""",
        )
        assertEquals("#FF0000" to 50, resolveStyle("Airis", "00 Home/Airis.md", 20, config))
        assertEquals("#AAAAAA" to 20, resolveStyle("X", "10 System/MCP/X.md", 20, config))
        assertEquals("#BBBBBB" to DEFAULT_NODE_SIZE, resolveStyle("Y", "10 System/Y.md", null, config))
        assertEquals("#112233" to DEFAULT_NODE_SIZE, resolveStyle("Z", "40 Roadmap/Z.md", null, config))
    }

    @Test fun brokenOrMissingGraphConfigIsGray() {
        assertEquals(GRAPH_GRAY, resolveStyle("A", "A.md", null, parseGraphConfig("{broken")).first)
        assertEquals(GRAPH_GRAY, resolveStyle("A", "A.md", null, parseGraphConfig(null)).first)
        assertEquals(GRAPH_GRAY, resolveStyle("A", "A.md", null, parseGraphConfig("""{"default":"red"}""")).first)
    }

    @Test fun radialLayoutPutsRootInTheMiddleAndLoneNotesOutside() {
        val edges = listOf(GraphEdge(0, 1), GraphEdge(0, 2), GraphEdge(1, 3))
        val pos = layoutRadial(5, edges, root = 0)
        assertTrue(Math.hypot(pos[0].first, pos[0].second) < 1e-9)
        // Node 4 has no link and sits outside the deepest ring.
        val outside = Math.hypot(pos[4].first, pos[4].second)
        val deepest = pos.take(4).maxOf { Math.hypot(it.first, it.second) }
        assertTrue(outside > deepest)
        // Layout is deterministic.
        assertEquals(pos, layoutRadial(5, edges, root = 0))
    }

    @Test fun listingAndShortcuts() {
        val entries = listOf(
            entry("00 Home/Airis.md"), entry("00 Home/보류.md"), entry("10 System/진행 중/a.md"),
            entry("10 System/진행 중/deep/b.md"), entry("40 Roadmap/c.md"), entry("img/그림.png"),
        )
        val root = listFolder(entries, "")
        assertEquals(listOf("00 Home", "10 System", "40 Roadmap"), root.folders.map { it.name })
        assertEquals(2, root.folders.single { it.name == "10 System" }.count)
        assertEquals(listOf("10 System/진행 중"), listFolder(entries, "10 System").folders.map { it.path })
        val s = shortcuts(entries)
        assertEquals(listOf("10 System/진행 중/a.md", "10 System/진행 중/deep/b.md"), s.inProgress.map { it.path })
        assertEquals(listOf("40 Roadmap/c.md"), s.plans.map { it.path })
        assertNotNull(s.hold)
    }

    @Test fun findsNotesAndImagesByName() {
        val entries = listOf(entry("a/Airis 앱.md"), entry("b/그림.png"))
        assertEquals("a/Airis 앱.md", findNote("airis 앱", entries)?.path)
        assertEquals("b/그림.png", findImage("그림.png", entries)?.path)
        assertNull(findNote("없음", entries))
    }

    // ---- Sync ----

    private class FakeRemote(var files: Map<String, ByteArray>, var manifestOverride: DocManifest? = null) : DocsRemote {
        val fetched = mutableListOf<String>()
        var failOn: String? = null
        override suspend fun manifest(): DocManifest = manifestOverride ?: DocManifest(
            revision = "r",
            files = files.map { (p, b) -> DocEntry(p, sha256Hex(b), b.size.toLong(), 1L) },
        )
        override suspend fun file(path: String): ByteArray {
            fetched += path
            if (path == failOn) throw java.io.IOException("연결 끊김")
            return files.getValue(path)
        }
    }

    @Test fun syncDownloadsOnlyChangedFilesAndRemovesGone() = runBlocking {
        val store = DocsStore(File(tmp.root, "docs"))
        val remote = FakeRemote(mapOf("a.md" to "one".toByteArray(), "b/c.md" to "two".toByteArray()))
        val first = DocsSync(store, remote, clock = { 100L }).sync()
        assertEquals(2, first.downloaded)
        assertEquals("two", store.readText("b/c.md"))
        assertEquals(100L, store.load()?.syncedAt)

        remote.fetched.clear()
        remote.files = mapOf("a.md" to "one".toByteArray(), "b/c.md" to "changed".toByteArray())
        val second = DocsSync(store, remote, clock = { 200L }).sync()
        assertEquals(listOf("b/c.md"), remote.fetched)
        assertEquals(1, second.downloaded)
        assertEquals(1, second.unchanged)
        assertEquals("changed", store.readText("b/c.md"))

        remote.files = mapOf("a.md" to "one".toByteArray())
        val third = DocsSync(store, remote, clock = { 300L }).sync()
        assertEquals(1, third.removed)
        assertNull(store.readText("b/c.md"))
        assertFalse(File(store.root, "b").exists())
    }

    @Test fun badHashOrUnsafePathIsRefusedAndOldCopyStays() = runBlocking {
        val store = DocsStore(File(tmp.root, "docs"))
        DocsSync(store, FakeRemote(mapOf("a.md" to "old".toByteArray()))).sync()

        val bad = FakeRemote(
            files = mapOf("a.md" to "new".toByteArray()),
            manifestOverride = DocManifest("r", listOf(DocEntry("a.md", sha256Hex("other".toByteArray()), 3, 1))),
        )
        val failed = runCatching { DocsSync(store, bad).sync() }
        assertTrue(failed.isFailure)
        assertEquals("old", store.readText("a.md"))

        val unsafe = FakeRemote(
            files = mapOf("ok.md" to "fine".toByteArray()),
            manifestOverride = DocManifest("r", listOf(
                DocEntry("../evil.md", "x"), DocEntry("ok.md", sha256Hex("fine".toByteArray())),
            )),
        )
        val result = DocsSync(store, unsafe).sync()
        assertEquals(1, result.skipped)
        assertEquals("fine", store.readText("ok.md"))
        assertNull(store.readText("../evil.md"))
    }

    @Test fun interruptedSyncKeepsPreviousManifest() = runBlocking {
        val store = DocsStore(File(tmp.root, "docs"))
        DocsSync(store, FakeRemote(mapOf("a.md" to "old".toByteArray())), clock = { 1L }).sync()
        val remote = FakeRemote(mapOf("a.md" to "new".toByteArray(), "b.md" to "b".toByteArray()))
        remote.failOn = "b.md"
        assertTrue(runCatching { DocsSync(store, remote, clock = { 5L }).sync() }.isFailure)
        assertEquals(1L, store.load()?.syncedAt)
        assertEquals(listOf("a.md"), store.load()?.files?.map { it.path })
    }

    // ---- Labels ----

    @Test fun longLabelsAreCutWithAnEllipsis() {
        assertEquals("짧은 이름", labelText("짧은 이름"))
        val cut = labelText("가".repeat(40))
        assertTrue(cut.endsWith("…"))
        assertTrue(labelWidth(cut) <= LABEL_MAX_WIDTH)
    }

    @Test fun farApartLabelsShowAtTheLowestZoomBelowTheDot() {
        val plans = planLabels(listOf(LabelSpec("A", 0f, 0f, 4f), LabelSpec("B", 500f, 0f, 4f)))
        assertEquals(ZOOM_LEVELS.first(), plans[0].zoom)
        assertEquals(PLACE_BELOW, plans[0].placement)
        assertEquals(ZOOM_LEVELS.first(), plans[1].zoom)
    }

    @Test fun placementFallsBackToAnotherSideWhenBelowIsTaken() {
        // B's bottom slot overlaps A's label, so choose another non-overlapping slot or a larger scale.
        val specs = listOf(LabelSpec("큰", 0f, 0f, 10f), LabelSpec("작은", 0f, 12f, 4f))
        val plans = planLabels(specs)
        assertEquals(PLACE_BELOW, plans[0].placement)
        assertTrue(plans[1].zoom.isFinite())
        assertFalse(labelsOverlap(specs[0], plans[0].placement, specs[1], plans[1].placement, plans[1].zoom))
    }

    @Test fun labelsAtTheSamePlaceNeverSeparateSoTheSmallerStaysHidden() {
        // Two dots in the same slot stay apart even when the scale increases. The smaller one is placed beside it, avoiding the other's label slot.
        val specs = listOf(LabelSpec("A", 3f, 3f, 8f), LabelSpec("B", 3f, 3f, 4f))
        val plans = planLabels(specs)
        assertEquals(ZOOM_LEVELS.first(), plans[0].zoom)
        assertTrue(plans[1].zoom.isFinite())
        assertTrue(plans[1].placement != PLACE_BELOW)
        assertFalse(labelsOverlap(specs[0], plans[0].placement, specs[1], plans[1].placement, plans[1].zoom))
    }

    @Test fun planNeverLeavesTwoVisibleLabelsOverlappingAtAShownZoom() {
        val specs = (0 until 60).map { i ->
            LabelSpec("노트 $i 이름", (i % 8) * 30f, (i / 8) * 22f, 3f + (i % 5))
        }
        val plans = planLabels(specs)
        for (i in specs.indices) for (j in specs.indices) {
            if (i >= j || plans[i].zoom.isInfinite() || plans[j].zoom.isInfinite()) continue
            val zoom = maxOf(plans[i].zoom, plans[j].zoom)
            assertFalse(
                "$i 과 $j 가 $zoom 배율에서 겹침",
                labelsOverlap(specs[i], plans[i].placement, specs[j], plans[j].placement, zoom),
            )
        }
    }

    @Test fun visibleCountGrowsWithZoom() {
        val specs = (0 until 60).map { i -> LabelSpec("노트 $i", (i % 8) * 30f, (i / 8) * 22f, 4f) }
        val plans = planLabels(specs)
        assertTrue(visibleLabels(plans, 8f) >= visibleLabels(plans, 0.2f))
        assertEquals(60, visibleLabels(plans, 8f))
    }

    @Test fun stretchKeepsTheRootAndOnlyGrowsVertically() {
        val graph = DocGraph(
            listOf(GraphNode("A", "A.md", 0f, 0f, 4f, "#FFFFFF"), GraphNode("B", "B.md", 50f, 40f, 4f, "#FFFFFF")),
            emptyList(),
        )
        val tall = stretchToAspect(graph, 2f)
        assertEquals(0f, tall.nodes[0].y, 0f)
        assertEquals(50f, tall.nodes[1].x, 0f)
        assertEquals(80f, tall.nodes[1].y, 0f)
        assertEquals(graph, stretchToAspect(graph, 0.5f))
    }

    @Test fun initialFitKeepsEdgeLabelsInsideTheScreen() {
        // So that long names at both ends do not go off screen, fit including the labels.
        val nodes = listOf(
            GraphNode("왼쪽에 있는 아주 긴 노트 이름", "a.md", -120f, 0f, 4f, "#FFFFFF"),
            GraphNode("B", "b.md", 0f, 0f, 6f, "#FFFFFF"),
            GraphNode("오른쪽에 있는 아주 긴 노트 이름", "c.md", 120f, 0f, 4f, "#FFFFFF"),
        )
        val graph = DocGraph(nodes, emptyList())
        val specs = labelSpecs(graph)
        val plans = planLabels(specs)
        val width = 300f
        val fit = fitLabeledView(graph, specs, plans, width, 400f)
        val half = width / 2
        for (i in specs.indices) {
            if (plans[i].zoom > fit.scale) continue
            val (cx, _) = labelCentre(specs[i], plans[i].placement, fit.scale)
            val left = cx - specs[i].width / 2 - fit.centreX
            val right = cx + specs[i].width / 2 - fit.centreX
            assertTrue("$i 이름표가 왼쪽으로 잘림", left >= -half)
            assertTrue("$i 이름표가 오른쪽으로 잘림", right <= half)
        }
        assertTrue(fit.scale > 0.2f)
    }
}
