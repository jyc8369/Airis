import CoreGraphics
import Foundation
import XCTest
@testable import AirisCore

/// 서버 대신 메모리의 파일을 준다. 요청 횟수를 세어 다시 받지 않았는지 본다.
private final class FakeDocsAPI: DocsAPI, @unchecked Sendable {
    var manifest: DocsManifest
    var files: [String: Data]
    var fetched: [String] = []
    var failOn: String?

    init(_ files: [String: Data]) {
        self.files = files
        self.manifest = DocsManifest(revision: "", files: files.map { path, data in
            DocEntry(path: path, hash: sha256Hex(data), size: data.count, modified: 1)
        }.sorted { $0.path < $1.path })
    }

    func docsManifest() async throws -> DocsManifest { manifest }

    func docsFile(_ path: String) async throws -> Data {
        fetched.append(path)
        if path == failOn { throw URLError(.networkConnectionLost) }
        guard let data = files[path] else { throw DocsError.notFound }
        return data
    }
}

private func tempDir() -> URL {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent("docs-\(UUID().uuidString)")
    try? FileManager.default.createDirectory(at: url, withIntermediateDirectories: true)
    return url
}

final class DocsTests: XCTestCase {
    // MARK: 경로

    func testUnsafePathsAreRejected() {
        for bad in ["", "/etc/passwd", "../x.md", "a/../b.md", "a//b.md", "a/./b.md", ".obsidian/x.json",
                    "a/.hidden.md", "a\\b.md", "a/\0b.md"] {
            XCTAssertFalse(DocPath.isSafe(bad), bad)
        }
        XCTAssertTrue(DocPath.isSafe("00 Home/Airis.md"))
        XCTAssertTrue(DocPath.isSafe("진입점/그림 1.png"))
    }

    func testNoteNameAndFolders() {
        XCTAssertEqual(DocPath.noteName("40 Roadmap/진행 중/Airis 앱.md"), "Airis 앱")
        XCTAssertEqual(DocPath.folders("40 Roadmap/진행 중/Airis 앱.md"), ["40 Roadmap", "진행 중"])
        XCTAssertEqual(DocPath.folders("root.md"), [])
    }

    // MARK: 차이 계산

    func testDiffFetchesOnlyChangedAndRemovesMissing() {
        let local = [
            DocEntry(path: "a.md", hash: "1", size: 1, modified: 1),
            DocEntry(path: "b.md", hash: "2", size: 1, modified: 1),
            DocEntry(path: "gone.md", hash: "3", size: 1, modified: 1),
        ]
        let remote = [
            DocEntry(path: "a.md", hash: "1", size: 1, modified: 2),
            DocEntry(path: "b.md", hash: "9", size: 1, modified: 2),
            DocEntry(path: "new.md", hash: "4", size: 1, modified: 2),
            DocEntry(path: "../evil.md", hash: "5", size: 1, modified: 2),
        ]
        let diff = DocsDiff.compute(local: local, remote: remote)
        XCTAssertEqual(diff.fetch.map(\.path), ["b.md", "new.md"])
        XCTAssertEqual(diff.remove, ["gone.md"])
    }

    // MARK: 동기화 저장소

    func testSyncDownloadsOnceAndSkipsUnchanged() async throws {
        let dir = tempDir()
        let store = DocsStore(root: dir)
        let api = FakeDocsAPI(["00 Home/Airis.md": Data("# Airis".utf8), "그림.png": Data([1, 2, 3])])
        try await store.sync(api)
        XCTAssertEqual(api.fetched.count, 2)
        XCTAssertEqual(store.read("00 Home/Airis.md"), Data("# Airis".utf8))
        XCTAssertNotNil(store.saved())

        api.fetched = []
        try await store.sync(api)
        XCTAssertEqual(api.fetched, [], "hash가 같으면 다시 받지 않는다")
    }

    func testSyncReplacesChangedAndDeletesRemoved() async throws {
        let dir = tempDir()
        let store = DocsStore(root: dir)
        let api = FakeDocsAPI(["a.md": Data("one".utf8), "b.md": Data("bee".utf8)])
        try await store.sync(api)

        api.files = ["a.md": Data("two".utf8)]
        api.manifest = DocsManifest(revision: "r2", files: [DocEntry(path: "a.md", hash: sha256Hex(Data("two".utf8)), size: 3, modified: 2)])
        try await store.sync(api)
        XCTAssertEqual(store.read("a.md"), Data("two".utf8))
        XCTAssertNil(store.read("b.md"), "없어진 파일은 지운다")
        XCTAssertEqual(store.saved()?.manifest.revision, "r2")
    }

    func testFailedSyncKeepsOldCopyReadable() async throws {
        let dir = tempDir()
        let store = DocsStore(root: dir)
        let api = FakeDocsAPI(["a.md": Data("one".utf8)])
        try await store.sync(api)
        let before = store.saved()

        api.files = ["a.md": Data("two".utf8), "b.md": Data("bee".utf8)]
        api.manifest = DocsManifest(revision: "r2", files: [
            DocEntry(path: "a.md", hash: sha256Hex(Data("two".utf8)), size: 3, modified: 2),
            DocEntry(path: "b.md", hash: sha256Hex(Data("bee".utf8)), size: 3, modified: 2),
        ])
        api.failOn = "b.md"
        do {
            try await store.sync(api)
            XCTFail("실패해야 한다")
        } catch {}
        XCTAssertEqual(store.saved(), before, "manifest는 이전 것이 남는다")
        XCTAssertNotNil(store.read("a.md"), "이전 저장본을 계속 읽을 수 있다")
    }

    func testHashMismatchIsRejected() async throws {
        let dir = tempDir()
        let store = DocsStore(root: dir)
        let api = FakeDocsAPI(["a.md": Data("one".utf8)])
        api.manifest = DocsManifest(revision: "", files: [DocEntry(path: "a.md", hash: "0000", size: 3, modified: 1)])
        do {
            try await store.sync(api)
            XCTFail("해시가 다르면 실패해야 한다")
        } catch let e as DocsError {
            XCTAssertEqual(e, .hashMismatch("a.md"))
        }
        XCTAssertNil(store.saved())
    }

    func testUnsafeRemotePathStopsSync() async {
        let store = DocsStore(root: tempDir())
        let api = FakeDocsAPI([:])
        api.manifest = DocsManifest(revision: "", files: [DocEntry(path: "../x.md", hash: "0", size: 0, modified: 0)])
        do {
            try await store.sync(api)
            XCTFail()
        } catch {}
        XCTAssertNil(store.fileURL("../x.md"))
    }

    // MARK: 머리말과 노트 크기

    func testFrontmatterIsSplitAndNodeSizeClamped() {
        let src = "---\ntitle: \"Airis\"\nnode_size: 250\n---\n본문\n"
        let fm = DocFrontmatter.split(src)
        XCTAssertEqual(fm.fields["title"], "Airis")
        XCTAssertEqual(fm.body, "본문\n")
        XCTAssertEqual(nodeSize(fromFields: fm.fields), 100)
        XCTAssertEqual(nodeSize(fromFields: ["node_size": "0"]), 1)
        XCTAssertEqual(nodeSize(fromFields: ["node_size": "abc"]), 15)
        XCTAssertEqual(nodeSize(fromFields: [:]), 15)
        XCTAssertEqual(DocFrontmatter.split("# 제목\n").body, "# 제목\n", "머리말이 없으면 그대로")
        XCTAssertEqual(DocFrontmatter.split("---\nnot closed").body, "---\nnot closed")
    }

    // MARK: 위키링크와 본문

    func testWikiTargetNames() {
        XCTAssertEqual(wikiTargetName("Airis 앱|표시"), "Airis 앱")
        XCTAssertEqual(wikiTargetName("00 Home/Airis#연결"), "Airis")
        XCTAssertEqual(wikiTargetName("  노트.md "), "노트")
    }

    func testWikiLinksBecomeLinksAndImagesStay() {
        let blocks = parseDocMarkdown("보기: [[Airis 앱|앱]] 그리고 [[MCP]].\n\n![[그림.png|300]]")
        XCTAssertEqual(blocks.count, 2)
        guard case .paragraph(let p) = blocks[0] else { return XCTFail() }
        XCTAssertTrue(p.contains("[앱](airis-wiki:Airis%20%EC%95%B1)"), p)
        XCTAssertTrue(p.contains("[MCP](airis-wiki:MCP)"), p)
        XCTAssertEqual(blocks[1], .image(DocImageRef(name: "그림.png", width: 300)))
    }

    func testMarkdownBlocks() {
        let src = """
        # 제목
        ## 소제목
        문단 하나
        둘째 줄

        - 항목
          - 중첩
        - [ ] 할 일
        - [x] 한 일
        1. 첫째

        > 인용
        > 둘째

        | 항목 | 값 |
        |---|---|
        | a | 1 |

        ```mermaid
        graph TD
        ```

        ---
        """
        let b = parseDocMarkdown(src)
        XCTAssertEqual(b[0], .heading(level: 1, text: "제목"))
        XCTAssertEqual(b[1], .heading(level: 2, text: "소제목"))
        XCTAssertEqual(b[2], .paragraph("문단 하나 둘째 줄"))
        XCTAssertEqual(b[3], .item(marker: "•", depth: 0, text: "항목"))
        XCTAssertEqual(b[4], .item(marker: "•", depth: 1, text: "중첩"))
        XCTAssertEqual(b[5], .item(marker: "☐", depth: 0, text: "할 일"))
        XCTAssertEqual(b[6], .item(marker: "☑", depth: 0, text: "한 일"))
        XCTAssertEqual(b[7], .item(marker: "1.", depth: 0, text: "첫째"))
        XCTAssertEqual(b[8], .quote("인용\n둘째"))
        XCTAssertEqual(b[9], .table(header: ["항목", "값"], rows: [["a", "1"]]))
        XCTAssertEqual(b[10], .code(language: "mermaid", code: "graph TD"))
        XCTAssertEqual(b[11], .rule)
    }

    func testTildeFenceIsCode() {
        let b = parseDocMarkdown("~~~mermaid\ngraph TD\n~~~\n문장 ~~취소~~")
        XCTAssertEqual(b[0], .code(language: "mermaid", code: "graph TD"))
        XCTAssertEqual(b[1], .paragraph("문장 ~~취소~~"))
    }

    // MARK: 그래프 설정

    func testGraphConfigParsesAndDropsBrokenEntries() {
        let json = """
        {"default":"#112233","folders":[{"match":"MCP","color":"#AABBCC"},{"match":"x","color":"red"}],
         "notes":{"Airis":{"color":"#ffffff","size":500},"bad":{"color":"nope"}}}
        """
        let c = GraphConfig.parse(Data(json.utf8))
        XCTAssertEqual(c?.defaultColor, "#112233")
        XCTAssertEqual(c?.folders, [GraphConfig.FolderRule(match: "MCP", color: "#AABBCC")])
        XCTAssertEqual(c?.notes["Airis"], GraphConfig.NoteRule(color: "#FFFFFF", size: 100))
        XCTAssertNil(c?.notes["bad"])
        XCTAssertNil(GraphConfig.parse(Data("{broken".utf8)))
        XCTAssertNil(GraphConfig.parse(nil))
    }

    func testColorAndSizePriority() {
        let config = GraphConfig.parse(Data("""
        {"default":"#000001","folders":[{"match":"MCP","color":"#000002"}],
         "notes":{"A":{"color":"#000003","size":40}}}
        """.utf8))
        let graph = DocGraph.build(notes: [
            (path: "MCP/A.md", source: "---\nnode_size: 90\n---\n"),
            (path: "MCP/B.md", source: "---\nnode_size: 90\n---\n"),
            (path: "C.md", source: "plain"),
        ], config: config)
        let byName = Dictionary(uniqueKeysWithValues: graph.nodes.map { ($0.name, $0) })
        XCTAssertEqual(byName["A"]?.color, "#000003", "notes가 가장 우선")
        XCTAssertEqual(byName["A"]?.size, 40, "notes.size가 node_size보다 우선")
        XCTAssertEqual(byName["B"]?.color, "#000002")
        XCTAssertEqual(byName["B"]?.size, 90)
        XCTAssertEqual(byName["C"]?.color, "#000001")
        XCTAssertEqual(byName["C"]?.size, 15)
        XCTAssertEqual(byName["C"]?.radius ?? 0, 3 + 15 * 0.09, accuracy: 0.0001)
    }

    func testMissingConfigMakesEveryNodeGray() {
        let graph = DocGraph.build(notes: [(path: "a.md", source: "")], config: nil)
        XCTAssertEqual(graph.nodes.first?.color, "#8E8E93")
    }

    // MARK: 그래프 연결과 배치

    func testGraphEdgesAreUndirectedDeduplicatedAndSkipEmbeds() {
        let graph = DocGraph.build(notes: [
            (path: "00 Home/Airis.md", source: "[[MCP]] [[MCP]] [[Airis]] ![[MCP]] [[없는 노트]]"),
            (path: "MCP.md", source: "[[Airis|앱]]"),
            (path: "고립.md", source: ""),
        ], config: nil)
        XCTAssertEqual(graph.edges, [DocGraphEdge(a: 0, b: 1)], "중복, 자기 자신, 그림, 없는 대상은 뺀다")
        XCTAssertEqual(graph.nodes.filter(\.linked).count, 2)
    }

    func testLayoutIsDeterministicCentersAirisAndPutsLooseNodesOutside() {
        let notes: [(path: String, source: String)] = [
            (path: "00 Home/Airis.md", source: "[[A]] [[B]]"),
            (path: "A.md", source: "[[C]]"),
            (path: "B.md", source: ""),
            (path: "C.md", source: ""),
            (path: "고립.md", source: ""),
        ]
        let g1 = DocGraph.build(notes: notes, config: nil)
        let g2 = DocGraph.build(notes: notes, config: nil)
        XCTAssertEqual(g1, g2)

        let airis = g1.nodes.first { $0.name == "Airis" }!
        XCTAssertEqual(airis.position, .zero)
        let c = g1.nodes.first { $0.name == "C" }!
        XCTAssertEqual(hypot(c.position.x, c.position.y), DocGraph.ringStep * 2, accuracy: 0.01)
        let loose = g1.nodes.first { $0.name == "고립" }!
        XCTAssertFalse(loose.linked)
        XCTAssertGreaterThan(hypot(loose.position.x, loose.position.y), DocGraph.ringStep * 2)
    }

    func testEmptyVaultGivesEmptyGraph() {
        let g = DocGraph.build(notes: [], config: nil)
        XCTAssertTrue(g.nodes.isEmpty)
        XCTAssertTrue(g.edges.isEmpty)
    }
}
