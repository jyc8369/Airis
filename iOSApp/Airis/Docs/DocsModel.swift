import AirisCore
import Foundation
import Observation

/// State of the docs screen. Always shows the saved copy first; syncing with the server happens afterward.
@MainActor
@Observable
final class DocsModel {
    enum Status: Equatable {
        case idle
        case syncing
        case synced
        /// Connection failed. Shows the saved copy.
        case offline(String)
        /// The server does not know /v1/docs (old server).
        case unsupported
        case noServer
    }

    private(set) var status: Status = .idle
    private(set) var entries: [DocEntry] = []
    private(set) var fetchedAt: Date?
    private(set) var graph: DocGraph?
    /// airis-graph.json. nil if missing or broken.
    private(set) var graphConfig: GraphConfig?
    /// The stack of note paths opened while reading is kept by the screen (NavigationStack). Here we only hold the signal to rebuild the graph.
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

    /// Reads the list and timestamps from the saved copy. Can be read during sync.
    func reloadLocal() {
        let saved = store.saved()
        entries = (saved?.manifest.files ?? []).filter(DocsModel.wanted)
        fetchedAt = saved?.fetchedAt
        graphConfig = saved == nil ? nil : GraphConfig.parse(store.read("airis-graph.json"))
        rebuildGraph()
    }

    /// Files the screen uses: notes, images, graph config.
    static func wanted(_ e: DocEntry) -> Bool {
        if DocPath.isNote(e.path) || e.path == "airis-graph.json" { return true }
        return DocPath.imageExtensions.contains((e.path as NSString).pathExtension.lowercased())
    }

    var notes: [DocEntry] { entries.filter { DocPath.isNote($0.path) } }

    /// Shortcut dot color. Follows the folder colors in the graph config; uses \`fallback\` when there is no config.
    func shortcutColor(_ folders: [String], fallback: String) -> String {
        GraphConfig.shortcutColor(graphConfig, folders: folders, fallback: fallback)
    }

    /// Syncs with the server. Only one sync runs at a time.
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

    /// Finds by note name (file name without .md). On duplicate names, the first note in path order.
    func note(named name: String) -> DocEntry? {
        notes.first { DocPath.noteName($0.path) == name }
    }

    func entry(_ path: String) -> DocEntry? {
        entries.first { $0.path == path }
    }

    /// Body Markdown. nil if missing.
    func body(_ path: String) -> String? {
        store.read(path).flatMap { String(data: $0, encoding: .utf8) }
    }

    /// Image file location. An image embedded by name alone is found as the first file with that name.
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

/// Calculations for the folder screen and shortcuts. Kept separate from the UI.
enum DocsListing {
    /// Names of the subfolders directly under folder \`prefix\` in the path.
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

    /// Number of notes under the folder (including subfolders).
    static func noteCount(_ entries: [DocEntry], in prefix: [String]) -> Int {
        entries.filter { e in
            guard DocPath.isNote(e.path) else { return false }
            let parts = DocPath.folders(e.path)
            return parts.count >= prefix.count && Array(parts.prefix(prefix.count)) == prefix
        }.count
    }

    /// Notes directly inside folder \`prefix\`.
    static func notesDirectly(_ entries: [DocEntry], in prefix: [String]) -> [DocEntry] {
        entries.filter { e in
            DocPath.isNote(e.path) && DocPath.folders(e.path) == prefix
        }.sorted { $0.path < $1.path }
    }

    /// Notes with an in-progress folder anywhere in the path.
    static func inProgress(_ entries: [DocEntry]) -> [DocEntry] {
        entries.filter { DocPath.isNote($0.path) && DocPath.folders($0.path).contains("진행 중") }
            .sorted { $0.path < $1.path }
    }

    /// Notes under the "계획" (plan) folder or "40 Roadmap".
    static func plans(_ entries: [DocEntry]) -> [DocEntry] {
        entries.filter { e in
            let f = DocPath.folders(e.path)
            return DocPath.isNote(e.path) && (f.contains("계획") || f.contains("40 Roadmap"))
        }.sorted { $0.path < $1.path }
    }
}
