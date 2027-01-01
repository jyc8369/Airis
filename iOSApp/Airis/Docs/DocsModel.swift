import AirisCore
import Foundation
import Observation

/// 문서 화면의 상태. 저장본은 항상 먼저 보여 주고, 서버와 맞추는 일은 뒤에서 한다.
@MainActor
@Observable
final class DocsModel {
    enum Status: Equatable {
        case idle
        case syncing
        case synced
        /// 연결 실패. 저장본을 보여 준다.
        case offline(String)
        /// 서버가 /v1/docs를 모른다(예전 서버).
        case unsupported
        case noServer
    }

    private(set) var status: Status = .idle
    private(set) var entries: [DocEntry] = []
    private(set) var fetchedAt: Date?
    private(set) var graph: DocGraph?
    /// airis-graph.json. 없거나 깨졌으면 nil.
    private(set) var graphConfig: GraphConfig?
    /// 문서를 읽는 동안 앞에 둔 노트 경로 스택은 화면(NavigationStack)이 가진다. 여기는 그래프 다시 만들기 신호만 둔다.
    private(set) var graphRevision = 0

    let store: DocsStore
    private let config: ServerConfig?
    private var running = false

    init(config: ServerConfig?) {
        self.config = config
        let base = (try? FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                 appropriateFor: nil, create: true)) ?? FileManager.default.temporaryDirectory
        store = DocsStore(root: base.appendingPathComponent("docs", isDirectory: true))
        if config == nil { status = .noServer }
        reloadLocal()
    }

    /// 저장본에서 목록과 시각을 읽는다. 동기화 중에도 읽을 수 있다.
    func reloadLocal() {
        let saved = store.saved()
        entries = (saved?.manifest.files ?? []).filter(DocsModel.wanted)
        fetchedAt = saved?.fetchedAt
        graphConfig = saved == nil ? nil : GraphConfig.parse(store.read("airis-graph.json"))
        rebuildGraph()
    }

    /// 화면이 쓰는 파일: 노트, 그림, 그래프 설정.
    static func wanted(_ e: DocEntry) -> Bool {
        if DocPath.isNote(e.path) || e.path == "airis-graph.json" { return true }
        return DocPath.imageExtensions.contains((e.path as NSString).pathExtension.lowercased())
    }

    var notes: [DocEntry] { entries.filter { DocPath.isNote($0.path) } }

    /// 바로가기 점 색. 그래프 설정의 폴더 색을 따르고, 설정이 없으면 `fallback`.
    func shortcutColor(_ folders: [String], fallback: String) -> String {
        GraphConfig.shortcutColor(graphConfig, folders: folders, fallback: fallback)
    }

    /// 서버와 맞춘다. 같은 시점에 한 번만 돈다.
    func sync() async {
        guard let config, !running else { return }
        running = true
        status = .syncing
        defer { running = false }
        do {
            try await store.sync(RelayClient(config))
            status = .synced
        } catch let error as DocsError where error == .notSupported {
            status = .unsupported
        } catch {
            status = .offline(describe(error))
        }
        reloadLocal()
    }

    /// 노트 이름(파일 이름에서 .md를 뺀 것)으로 찾는다. 같은 이름이면 경로 순서의 첫 노트.
    func note(named name: String) -> DocEntry? {
        notes.first { DocPath.noteName($0.path) == name }
    }

    func entry(_ path: String) -> DocEntry? {
        entries.first { $0.path == path }
    }

    /// 본문 Markdown. 없으면 nil.
    func body(_ path: String) -> String? {
        store.read(path).flatMap { String(data: $0, encoding: .utf8) }
    }

    /// 그림 파일 위치. 이름만 적힌 그림 삽입은 같은 이름의 첫 파일로 찾는다.
    func imageURL(named name: String) -> URL? {
        let match = entries.first { $0.path == name || DocPath.name($0.path) == name }
        return match.flatMap { store.fileURL($0.path) }
    }

    func rebuildGraph() {
        let paths = notes.map(\.path)
        let hasConfig = entries.contains { $0.path == "airis-graph.json" }
        let store = self.store
        Task.detached(priority: .userInitiated) {
            let sources: [(path: String, source: String)] = paths.map { path in
                (path, store.read(path).flatMap { String(data: $0, encoding: .utf8) } ?? "")
            }
            let config = hasConfig ? GraphConfig.parse(store.read("airis-graph.json")) : nil
            let graph = DocGraph.build(notes: sources, config: config)
            await MainActor.run {
                self.graph = graph
                self.graphRevision += 1
            }
        }
    }
}

/// 폴더 화면과 바로가기가 쓰는 계산. UI와 떼어 둔다.
enum DocsListing {
    /// 경로의 폴더 `prefix` 바로 아래 하위 폴더 이름들.
    static func subfolders(_ entries: [DocEntry], in prefix: [String]) -> [String] {
        var seen = Set<String>()
        var out: [String] = []
        for e in entries where DocPath.isNote(e.path) {
            let parts = DocPath.folders(e.path)
            guard parts.count > prefix.count, Array(parts.prefix(prefix.count)) == prefix else { continue }
            let next = parts[prefix.count]
            if seen.insert(next).inserted { out.append(next) }
        }
        return out.sorted()
    }

    /// 폴더 아래(하위 폴더 포함) 노트 수.
    static func noteCount(_ entries: [DocEntry], in prefix: [String]) -> Int {
        entries.filter { e in
            guard DocPath.isNote(e.path) else { return false }
            let parts = DocPath.folders(e.path)
            return parts.count >= prefix.count && Array(parts.prefix(prefix.count)) == prefix
        }.count
    }

    /// `prefix` 폴더 바로 안의 노트.
    static func notesDirectly(_ entries: [DocEntry], in prefix: [String]) -> [DocEntry] {
        entries.filter { e in
            DocPath.isNote(e.path) && DocPath.folders(e.path) == prefix
        }.sorted { $0.path < $1.path }
    }

    /// 경로 어디든 '진행 중' 폴더가 있는 노트.
    static func inProgress(_ entries: [DocEntry]) -> [DocEntry] {
        entries.filter { DocPath.isNote($0.path) && DocPath.folders($0.path).contains("진행 중") }
            .sorted { $0.path < $1.path }
    }

    /// '계획' 폴더 또는 '40 Roadmap' 아래 노트.
    static func plans(_ entries: [DocEntry]) -> [DocEntry] {
        entries.filter { e in
            let f = DocPath.folders(e.path)
            return DocPath.isNote(e.path) && (f.contains("계획") || f.contains("40 Roadmap"))
        }.sorted { $0.path < $1.path }
    }
}
