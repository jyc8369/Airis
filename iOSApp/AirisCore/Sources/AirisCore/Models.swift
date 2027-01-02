import Foundation

public enum Engine: String, Codable, CaseIterable, Sendable, Identifiable {
    case claude, codex

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .claude: "Claude"
        case .codex: "Codex"
        }
    }
}

public enum RunState: String, Codable, Sendable {
    case idle, queued, running, interrupted

    public var isActive: Bool { self == .queued || self == .running }

    public init(from decoder: Decoder) throws {
        let value = try decoder.singleValueContainer().decode(String.self)
        self = RunState(rawValue: value) ?? .idle
    }
}

/// A message waiting in the queue until the running turn ends.
public struct HeldMessage: Codable, Equatable, Identifiable, Sendable {
    public var id: String
    public var text: String
    public var attachments: [Attachment]

    public init(id: String, text: String = "", attachments: [Attachment] = []) {
        self.id = id
        self.text = text
        self.attachments = attachments
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        attachments = try c.decodeIfPresent([Attachment].self, forKey: .attachments) ?? []
    }
}

public struct Conversation: Codable, Equatable, Identifiable, Sendable {
    public var id: Int
    public var title: String
    public var engine: Engine
    public var model: String?
    public var effort: String?
    public var state: RunState
    /// Unix milliseconds.
    public var updated: Int64
    public var archived: Bool
    /// Context window use. Nil on servers that do not report it.
    public var context: ContextUsage?
    /// Sub-agents of this conversation. Empty on servers that do not report them.
    public var agents: [Agent]
    /// Held messages, in delivery order.
    public var queued: [HeldMessage]
    public var queuePaused: Bool

    private enum CodingKeys: String, CodingKey {
        case id, title, engine, model, effort, state, updated, archived, context, agents, queued
        case queuePaused = "queue_paused"
    }

    public init(id: Int, title: String = "", engine: Engine, model: String? = nil, effort: String? = nil,
                state: RunState = .idle, updated: Int64 = 0, archived: Bool = false, context: ContextUsage? = nil,
                agents: [Agent] = [], queued: [HeldMessage] = [], queuePaused: Bool = false) {
        self.id = id
        self.title = title
        self.engine = engine
        self.model = model
        self.effort = effort
        self.state = state
        self.updated = updated
        self.archived = archived
        self.context = context
        self.agents = agents
        self.queued = queued
        self.queuePaused = queuePaused
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(Int.self, forKey: .id)
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        engine = try c.decode(Engine.self, forKey: .engine)
        model = try c.decodeIfPresent(String.self, forKey: .model)
        effort = try c.decodeIfPresent(String.self, forKey: .effort)
        state = try c.decodeIfPresent(RunState.self, forKey: .state) ?? .idle
        updated = try c.decodeIfPresent(Int64.self, forKey: .updated) ?? 0
        archived = try c.decodeIfPresent(Bool.self, forKey: .archived) ?? false
        context = try c.decodeIfPresent(ContextUsage.self, forKey: .context)
        agents = try c.decodeIfPresent([Agent].self, forKey: .agents) ?? []
        queued = try c.decodeIfPresent(Lossy<HeldMessage>.self, forKey: .queued)?.values ?? []
        queuePaused = try c.decodeIfPresent(Bool.self, forKey: .queuePaused) ?? false
    }

    /// How many sub-agents are working now.
    public var runningAgents: Int { agents.filter { $0.state == .running }.count }

    public var displayTitle: String {
        title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "New chat" : title
    }
}

/// A model offered by `GET /v1/models`, with the reasoning efforts it accepts.
public struct ModelOption: Codable, Equatable, Identifiable, Sendable {
    public var id: String
    public var label: String
    public var efforts: [String]

    public init(id: String, label: String? = nil, efforts: [String] = []) {
        self.id = id
        self.label = label ?? id
        self.efforts = efforts
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        label = try c.decodeIfPresent(String.self, forKey: .label) ?? id
        efforts = try c.decodeIfPresent([String].self, forKey: .efforts) ?? []
    }
}

public typealias ModelCatalog = [Engine: [ModelOption]]

public enum Role: String, Codable, Sendable {
    case user, assistant
}

/// A sub-agent of a conversation: a piece of work handed to another agent. Times are Unix milliseconds.
public struct Agent: Codable, Equatable, Identifiable, Sendable {
    public enum State: String, Codable, Sendable {
        case running, done, failed

        /// Unknown values count as finished, never as still working.
        public init(from decoder: Decoder) throws {
            let value = try decoder.singleValueContainer().decode(String.self)
            self = State(rawValue: value) ?? .done
        }
    }

    public var id: String
    public var title: String
    public var state: State
    public var started: Int64
    public var ended: Int64?
    /// What the agent is doing now, in a short Korean sentence.
    public var status: String?
    /// The id of the agent that handed this work over. Nil or unknown means the main conversation.
    public var parent: String?
    /// The model the agent runs on, when the server reports it.
    public var model: String?

    public init(id: String, title: String, state: State = .running, started: Int64 = 0, ended: Int64? = nil, status: String? = nil,
                parent: String? = nil, model: String? = nil) {
        self.id = id
        self.title = title
        self.state = state
        self.started = started
        self.ended = ended
        self.status = status
        self.parent = parent
        self.model = model
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id) ?? ""
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        state = try c.decodeIfPresent(State.self, forKey: .state) ?? .done
        started = try c.decodeIfPresent(Int64.self, forKey: .started) ?? 0
        ended = try c.decodeIfPresent(Int64.self, forKey: .ended)
        status = try c.decodeIfPresent(String.self, forKey: .status)
        parent = try c.decodeIfPresent(String.self, forKey: .parent)
        model = try c.decodeIfPresent(String.self, forKey: .model)
    }

    /// Seconds from start to now, or to the end once it has ended.
    public func elapsed(now: Int64) -> Int64 {
        max(((ended ?? now) - started) / 1000, 0)
    }
}

/// A file sent with a message, as the server describes it. `id` names the file for `GET /v1/attachments/{id}`;
/// older servers do not send it, so the file cannot be fetched again.
public struct Attachment: Codable, Equatable, Sendable {
    public var id: String?
    public var name: String
    public var size: Int64

    public init(id: String? = nil, name: String, size: Int64) {
        self.id = id
        self.name = name
        self.size = size
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decodeIfPresent(String.self, forKey: .id)
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        size = try c.decodeIfPresent(Int64.self, forKey: .size) ?? 0
    }
}

/// Context window use of a conversation. `window` is nil when the server does not know it.
public struct ContextUsage: Codable, Equatable, Sendable {
    public var used: Int64
    public var window: Int64?
    public var model: String?
    public var compactions: Int
    /// Unix milliseconds of the last refresh.
    public var updated: Int64

    public init(used: Int64, window: Int64? = nil, model: String? = nil, compactions: Int = 0, updated: Int64 = 0) {
        self.used = used
        self.window = window
        self.model = model
        self.compactions = compactions
        self.updated = updated
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        used = try c.decodeIfPresent(Int64.self, forKey: .used) ?? 0
        window = try c.decodeIfPresent(Int64.self, forKey: .window)
        model = try c.decodeIfPresent(String.self, forKey: .model)
        compactions = try c.decodeIfPresent(Int.self, forKey: .compactions) ?? 0
        updated = try c.decodeIfPresent(Int64.self, forKey: .updated) ?? 0
    }

    /// 0...100, or nil without a window size.
    public var percent: Double? {
        guard let window, window > 0 else { return nil }
        return clampPercent(Double(used) / Double(window) * 100)
    }

    /// Tokens left in the window, or nil without a window size.
    public var remaining: Int64? {
        window.map { max($0 - used, 0) }
    }
}

/// Same thresholds as the desktop app: 80% or more is a warning (amber); 95% or more is danger (red).
/// Without a percentage the level is normal.
public enum ContextLevel: Equatable, Sendable {
    case normal, warn, danger

    public init(percent: Double?) {
        guard let percent else { self = .normal; return }
        if percent >= 95 { self = .danger } else if percent >= 80 { self = .warn } else { self = .normal }
    }
}

/// One thing the agent did during a reply (Relay/API.md "Work log").
public struct WorkItem: Codable, Equatable, Identifiable, Sendable {
    public var id: String
    public var kind: String
    public var title: String
    public var added: Int?
    public var removed: Int?
    public var hidden: Bool
    public var ok: Bool?

    public init(id: String, kind: String, title: String, added: Int? = nil, removed: Int? = nil,
                hidden: Bool = false, ok: Bool? = nil) {
        self.id = id
        self.kind = kind
        self.title = title
        self.added = added
        self.removed = removed
        self.hidden = hidden
        self.ok = ok
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        kind = try c.decodeIfPresent(String.self, forKey: .kind) ?? "other"
        title = try c.decodeIfPresent(String.self, forKey: .title) ?? ""
        added = try c.decodeIfPresent(Int.self, forKey: .added)
        removed = try c.decodeIfPresent(Int.self, forKey: .removed)
        hidden = try c.decodeIfPresent(Bool.self, forKey: .hidden) ?? false
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok)
    }

    /// The line shown for this item.
    public var line: String {
        switch kind {
        case "agent": "Report from subagent: \(title)"
        case "edit": added == nil && removed == nil ? title : "\(title) +\(added ?? 0) −\(removed ?? 0)"
        default: title
        }
    }
}

/// "Ran 3 commands · 5 activities".
public func workSummary(_ items: [WorkItem], dropped: Int = 0) -> String {
    let commands = items.filter { $0.kind == "command" }.count
    let total = items.count + dropped
    let activities = total == 1 ? "1 activity" : "\(total) activities"
    if commands == 0 { return activities }
    return (commands == 1 ? "Ran 1 command" : "Ran \(commands) commands") + " · " + activities
}

public struct WorkDetail: Codable, Equatable, Sendable {
    public struct Text: Codable, Equatable, Sendable {
        public var text: String
        public var truncated: Bool?
    }
    public struct Line: Codable, Equatable, Sendable {
        public var op: String
        public var text: String
    }
    public struct Diff: Codable, Equatable, Sendable {
        public var lines: [Line]
        public var truncated: Bool?
    }
    public var command: Text?
    public var output: Text?
    public var diff: Diff?
    public var report: Text?

    public init(command: Text? = nil, output: Text? = nil, diff: Diff? = nil, report: Text? = nil) {
        self.command = command
        self.output = output
        self.diff = diff
        self.report = report
    }
}

public struct Entry: Codable, Equatable, Identifiable, Sendable {
    public var seq: Int
    public var role: Role
    public var engine: Engine
    public var text: String
    public var ok: Bool
    public var stopped: Bool
    public var error: String?
    public var time: Int64
    public var attachments: [Attachment]
    public var work: [WorkItem]
    public var workDropped: Int

    public var id: Int { seq }

    private enum CodingKeys: String, CodingKey {
        case seq, role, engine, text, ok, stopped, error, time, attachments, work
        case workDropped = "work_dropped"
    }

    public init(seq: Int, role: Role, engine: Engine, text: String = "", ok: Bool = true,
                stopped: Bool = false, error: String? = nil, time: Int64 = 0, attachments: [Attachment] = [],
                work: [WorkItem] = [], workDropped: Int = 0) {
        self.seq = seq
        self.role = role
        self.engine = engine
        self.text = text
        self.ok = ok
        self.stopped = stopped
        self.error = error
        self.time = time
        self.attachments = attachments
        self.work = work
        self.workDropped = workDropped
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        seq = try c.decode(Int.self, forKey: .seq)
        role = try c.decode(Role.self, forKey: .role)
        engine = try c.decode(Engine.self, forKey: .engine)
        text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok) ?? true
        stopped = try c.decodeIfPresent(Bool.self, forKey: .stopped) ?? false
        error = try c.decodeIfPresent(String.self, forKey: .error)
        time = try c.decodeIfPresent(Int64.self, forKey: .time) ?? 0
        attachments = try c.decodeIfPresent([Attachment].self, forKey: .attachments) ?? []
        work = try c.decodeIfPresent(Lossy<WorkItem>.self, forKey: .work)?.values ?? []
        workDropped = try c.decodeIfPresent(Int.self, forKey: .workDropped) ?? 0
    }
}

public struct Done: Codable, Equatable, Sendable {
    public var ok: Bool?
    public var text: String?
    public var stopped: Bool?
    public var error: String?
    public var model: String?
    public var effort: String?
    public var thinking: Int64?
    public var context: Int64?

    public init(ok: Bool = true, text: String = "", stopped: Bool = false, error: String? = nil,
                model: String? = nil, effort: String? = nil, context: Int64? = nil) {
        self.ok = ok
        self.text = text
        self.stopped = stopped
        self.error = error
        self.model = model
        self.effort = effort
        self.context = context
    }
}

public struct Snapshot: Codable, Sendable {
    public var info: Conversation
    public var entries: [Entry]
    public var partial: String
    public var status: String?
    public var cursor: Int64

    public init(info: Conversation, entries: [Entry] = [], partial: String = "", status: String? = nil, cursor: Int64 = 0) {
        self.info = info
        self.entries = entries
        self.partial = partial
        self.status = status
        self.cursor = cursor
    }
}

/// One SSE notice. `n` is the server-wide sequence number.
public struct ServerEvent: Equatable, Sendable {
    public enum Body: Equatable, Sendable {
        case turnStarted
        case text(String)
        case status(String)
        case work(index: Int, item: WorkItem)
        case done(Done)
        case changed(Conversation)
        case message(Entry)
        case deleted
        case reset
    }

    public var n: Int64
    public var id: Int
    public var body: Body

    public init(n: Int64, id: Int, body: Body) {
        self.n = n
        self.id = id
        self.body = body
    }
}
