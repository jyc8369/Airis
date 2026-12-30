import Foundation

/// The sub-agents of one conversation arranged as a tree under the main conversation (the root).
///
/// Rules, so that a malformed list never crashes or loops:
/// - An agent whose `parent` is nil, unknown, or itself goes under the root.
/// - An agent whose parent chain never reaches the root (a cycle) goes under the root.
/// - A repeated id keeps its first occurrence.
/// - Depth is unlimited in the data, but drawing indents at most `maxIndent` levels.
public struct AgentTree: Equatable, Sendable {
    /// Cards are indented at most this many levels; deeper cards keep the last indent.
    public static let maxIndent = 3

    /// The indent column for a node at `level` (0 = root, 1 = a child of the root, ...).
    public static func column(_ level: Int) -> Int { min(max(level, 0), maxIndent) }

    /// A vertical line that runs past a row: an ancestor's branch that still has siblings below.
    public struct Guide: Equatable, Sendable {
        /// Level of the node that owns the children this line belongs to (0 = the root).
        public let owner: Int
        /// Whether the branch this line leads to is running.
        public let running: Bool

        public init(owner: Int, running: Bool) {
            self.owner = owner
            self.running = running
        }
    }

    public struct Row: Identifiable, Equatable, Sendable {
        public var id: String { agent.id }
        public let agent: Agent
        /// 1 for a child of the root, 2 for a grandchild, and so on.
        public let level: Int
        /// The parent agent's id, or nil when the agent hangs directly under the root.
        public let parentID: String?
        /// True when this is the last child of its parent. The elbow stops here.
        public let isLast: Bool
        /// Vertical lines passing this row, one per ancestor branch that has siblings below.
        public let guides: [Guide]

        /// The indent column of this row's card.
        public var column: Int { AgentTree.column(level) }
    }

    public let rows: [Row]
    /// Agents by id, for looking up a parent or a child from a row.
    public let byID: [String: Agent]
    /// Child ids of each agent in list order. The root's children are `rootIDs`.
    public let childIDs: [String: [String]]
    public let rootIDs: [String]

    public static let empty = AgentTree(rows: [], byID: [:], childIDs: [:], rootIDs: [])

    init(rows: [Row], byID: [String: Agent], childIDs: [String: [String]], rootIDs: [String]) {
        self.rows = rows
        self.byID = byID
        self.childIDs = childIDs
        self.rootIDs = rootIDs
    }

    public var total: Int { rows.count }
    public var running: Int { rows.filter { $0.agent.state == .running }.count }
    public var done: Int { rows.filter { $0.agent.state == .done }.count }
    public var failed: Int { rows.filter { $0.agent.state == .failed }.count }

    /// The agents that were handed work by `id`, in list order.
    public func children(of id: String) -> [Agent] {
        (childIDs[id] ?? []).compactMap { byID[$0] }
    }

    /// The agent named by `parentID` of a row, or nil when the row hangs under the root.
    public func parent(of row: Row) -> Agent? {
        row.parentID.flatMap { byID[$0] }
    }

    public static func build(_ agents: [Agent]) -> AgentTree {
        var seen = Set<String>()
        var unique: [Agent] = []
        for agent in agents where seen.insert(agent.id).inserted {
            unique.append(agent)
        }
        var byID: [String: Agent] = [:]
        for agent in unique { byID[agent.id] = agent }

        // The parent this agent really has: a known id other than itself, or nil for the root.
        func knownParent(_ agent: Agent) -> String? {
            guard let parent = agent.parent, parent != agent.id, byID[parent] != nil else { return nil }
            return parent
        }

        // Keep a parent only if walking up from the agent reaches the root without repeating an id.
        var parentOf: [String: String] = [:]
        for agent in unique {
            guard let first = knownParent(agent) else { continue }
            var visited: Set<String> = [agent.id]
            var current: String? = first
            var reaches = true
            while let id = current {
                guard visited.insert(id).inserted, let node = byID[id] else {
                    reaches = false
                    break
                }
                current = knownParent(node)
            }
            if reaches { parentOf[agent.id] = first }
        }

        var childIDs: [String: [String]] = [:]
        var rootIDs: [String] = []
        for agent in unique {
            if let parent = parentOf[agent.id] {
                childIDs[parent, default: []].append(agent.id)
            } else {
                rootIDs.append(agent.id)
            }
        }

        // Depth-first, parents before children, without recursion.
        struct Frame {
            let id: String
            let level: Int
            let guides: [AgentTree.Guide]
            let isLast: Bool
        }
        var stack: [Frame] = []
        func push(_ ids: [String], level: Int, guides: [AgentTree.Guide]) {
            for (index, id) in ids.enumerated().reversed() {
                stack.append(Frame(id: id, level: level, guides: guides, isLast: index == ids.count - 1))
            }
        }

        var rows: [Row] = []
        push(rootIDs, level: 1, guides: [])
        while let frame = stack.popLast() {
            guard let agent = byID[frame.id] else { continue }
            rows.append(Row(agent: agent, level: frame.level, parentID: parentOf[frame.id],
                            isLast: frame.isLast, guides: frame.guides))
            let kids = childIDs[frame.id] ?? []
            if !kids.isEmpty {
                // The children's rows sit under this agent's branch. The branch line stays only if it has siblings below.
                let guides = frame.isLast ? frame.guides
                    : frame.guides + [AgentTree.Guide(owner: frame.level - 1, running: agent.state == .running)]
                push(kids, level: frame.level + 1, guides: guides)
            }
        }

        return AgentTree(rows: rows, byID: byID, childIDs: childIDs, rootIDs: rootIDs)
    }
}
