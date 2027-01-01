import CoreGraphics
import Foundation

/// airis-graph.json. If missing or broken, returns \`nil\` and all dots are gray.
public struct GraphConfig: Equatable, Sendable {
    public struct FolderRule: Equatable, Sendable {
        public var match: String
        public var color: String
    }
    public struct NoteRule: Equatable, Sendable {
        public var color: String?
        public var size: Int?
    }

    public var defaultColor: String?
    public var folders: [FolderRule]
    public var notes: [String: NoteRule]

    public static let gray = "#8E8E93"

    private struct Raw: Decodable {
        struct Folder: Decodable { var match: String?; var color: String? }
        struct Note: Decodable { var color: String?; var size: Int? }
        var `default`: String?
        var folders: [Folder]?
        var notes: [String: Note]?
    }

    /// A broken entry is dropped on its own. nil if the whole file is broken JSON.
    /// Shortcut dot color: the first folder rule that matches a \`folders\` name. Uses \`fallback\` when there is no config or no match.
    public static func shortcutColor(_ config: GraphConfig?, folders: [String], fallback: String) -> String {
        guard let config else { return fallback }
        return config.folders.first(where: { folders.contains($0.match) })?.color ?? fallback
    }

    public static func parse(_ data: Data?) -> GraphConfig? {
        guard let data, let raw = try? JSONDecoder().decode(Raw.self, from: data) else { return nil }
        let folders = (raw.folders ?? []).compactMap { f -> FolderRule? in
            guard let match = f.match, !match.isEmpty, let color = f.color, isHexColor(color) else { return nil }
            return FolderRule(match: match, color: color.uppercased())
        }
        var notes: [String: NoteRule] = [:]
        for (name, n) in raw.notes ?? [:] {
            let color = n.color.flatMap { isHexColor($0) ? $0.uppercased() : nil }
            let size = n.size.map { min(max($0, 1), 100) }
            if color != nil || size != nil { notes[name] = NoteRule(color: color, size: size) }
        }
        let def = raw.default.flatMap { isHexColor($0) ? $0.uppercased() : nil }
        return GraphConfig(defaultColor: def, folders: folders, notes: notes)
    }

    public static func isHexColor(_ s: String) -> Bool {
        s.count == 7 && s.hasPrefix("#") && s.dropFirst().allSatisfy { $0.isHexDigit }
    }
}

public struct DocGraphNode: Equatable, Sendable {
    public var name: String
    public var path: String
    public var color: String
    public var size: Int
    /// Radius (pt) = 3 + size * 0.09
    public var radius: CGFloat
    public var position: CGPoint
    /// Whether the note is linked by wikilinks. If not, it is placed on the outer ring.
    public var linked: Bool

    public init(name: String, path: String, color: String, size: Int, radius: CGFloat, position: CGPoint, linked: Bool) {
        self.name = name
        self.path = path
        self.color = color
        self.size = size
        self.radius = radius
        self.position = position
        self.linked = linked
    }
}

public struct DocGraphEdge: Equatable, Sendable, Hashable {
    public var a: Int
    public var b: Int

    public init(a: Int, b: Int) {
        self.a = a
        self.b = b
    }
}

/// Dots are notes, lines are wikilinks (image embeds excluded, duplicates removed, undirected).
public struct DocGraph: Equatable, Sendable {
    public var nodes: [DocGraphNode]
    public var edges: [DocGraphEdge]

    public init(nodes: [DocGraphNode], edges: [DocGraphEdge]) {
        self.nodes = nodes
        self.edges = edges
    }

    public static let ringStep: CGFloat = 70
    /// Elliptical layout stretched vertically. Fits the screen for tall dots.
    public static let ellipseY: CGFloat = 1.6

    /// notes: vault path and full body (including frontmatter)
    public static func build(notes: [(path: String, source: String)], config: GraphConfig?) -> DocGraph {
        let sorted = notes.sorted { $0.path < $1.path }
        var nodes: [DocGraphNode] = []
        var indexByName: [String: Int] = [:]
        var bodies: [String] = []
        for note in sorted {
            let name = DocPath.noteName(note.path)
            let fm = DocFrontmatter.split(note.source)
            let rule = config?.notes[name]
            var color = GraphConfig.gray
            if let config {
                if let c = rule?.color {
                    color = c
                } else if let f = config.folders.first(where: { DocPath.folders(note.path).contains($0.match) }) {
                    color = f.color
                } else if let d = config.defaultColor {
                    color = d
                }
            }
            let size = rule?.size ?? nodeSize(fromFields: fm.fields)
            if indexByName[name] == nil { indexByName[name] = nodes.count }
            nodes.append(DocGraphNode(name: name, path: note.path, color: color, size: size,
                                      radius: 3 + CGFloat(size) * 0.09, position: .zero, linked: false))
            bodies.append(fm.body)
        }

        var pairs = Set<DocGraphEdge>()
        for (i, body) in bodies.enumerated() {
            for target in wikiLinkTargets(body) {
                guard let j = indexByName[target], j != i else { continue }
                pairs.insert(DocGraphEdge(a: min(i, j), b: max(i, j)))
            }
        }
        let edges = pairs.sorted { ($0.a, $0.b) < ($1.a, $1.b) }
        var graph = DocGraph(nodes: nodes, edges: edges)
        graph.layout()
        return graph
    }

    /// Link target names from [[links]] in the body. Image embeds (![[..]]) are excluded.
    static func wikiLinkTargets(_ body: String) -> [String] {
        guard let regex = try? NSRegularExpression(pattern: #"(?<!!)\[\[([^\[\]\n]+)\]\]"#) else { return [] }
        let ns = body as NSString
        return regex.matches(in: body, range: NSRange(location: 0, length: ns.length)).map {
            wikiTargetName(ns.substring(with: $0.range(at: 1)))
        }
    }

    /// Radial tree centered on the 'Airis' note (BFS; angles split in proportion to leaf count). Unconnected notes go on the outer ring.
    /// No physics simulation, so the layout is always the same.
    mutating func layout() {
        guard !nodes.isEmpty else { return }
        var adjacency = Array(repeating: [Int](), count: nodes.count)
        for e in edges {
            adjacency[e.a].append(e.b)
            adjacency[e.b].append(e.a)
        }
        for i in adjacency.indices {
            adjacency[i].sort { nodes[$0].name < nodes[$1].name }
        }
        let root = nodes.firstIndex { $0.name == "Airis" } ?? 0

        var depth = Array(repeating: -1, count: nodes.count)
        var children = Array(repeating: [Int](), count: nodes.count)
        depth[root] = 0
        var queue = [root]
        var head = 0
        while head < queue.count {
            let u = queue[head]
            head += 1
            for v in adjacency[u] where depth[v] < 0 {
                depth[v] = depth[u] + 1
                children[u].append(v)
                queue.append(v)
            }
        }

        var leaves = Array(repeating: 1, count: nodes.count)
        for u in queue.reversed() {
            leaves[u] = children[u].isEmpty ? 1 : children[u].reduce(0) { $0 + leaves[$1] }
        }

        func place(_ u: Int, _ a0: CGFloat, _ a1: CGFloat) {
            let mid = (a0 + a1) / 2
            let r = CGFloat(depth[u]) * Self.ringStep
            nodes[u].position = CGPoint(x: cos(mid) * r, y: sin(mid) * r * Self.ellipseY)
            nodes[u].linked = true
            var start = a0
            let total = CGFloat(max(leaves[u], 1))
            for c in children[u] {
                let span = (a1 - a0) * CGFloat(leaves[c]) / total
                place(c, start, start + span)
                start += span
            }
        }
        place(root, 0, 2 * .pi)
        nodes[root].position = .zero

        let loose = nodes.indices.filter { depth[$0] < 0 }
        let maxDepth = queue.map { depth[$0] }.max() ?? 0
        let outer = CGFloat(maxDepth + 1) * Self.ringStep + 40
        for (k, i) in loose.enumerated() {
            let angle = 2 * CGFloat.pi * CGFloat(k) / CGFloat(max(loose.count, 1))
            nodes[i].position = CGPoint(x: cos(angle) * outer, y: sin(angle) * outer * Self.ellipseY)
        }
    }
}
