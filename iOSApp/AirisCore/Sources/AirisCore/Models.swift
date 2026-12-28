import Foundation

public enum Engine: String, Codable, CaseIterable, Sendable, Identifiable {
    case claude, codex, grok

    public var id: String { rawValue }

    public var label: String {
        switch self {
        case .claude: "Claude"
        case .codex: "Codex"
        case .grok: "Grok"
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

public struct Conversation: Codable, Equatable, Identifiable, Sendable {
    public var id: Int
    public var title: String
    public var engine: Engine
    public var model: String?
    public var effort: String?
    public var state: RunState
    /// Unix milliseconds.
    public var updated: Int64

    public init(id: Int, title: String = "", engine: Engine, model: String? = nil, effort: String? = nil,
                state: RunState = .idle, updated: Int64 = 0) {
        self.id = id
        self.title = title
        self.engine = engine
        self.model = model
        self.effort = effort
        self.state = state
        self.updated = updated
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
    }

    public var displayTitle: String {
        title.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty ? "새 대화" : title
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

public struct Entry: Codable, Equatable, Identifiable, Sendable {
    public var seq: Int
    public var role: Role
    public var engine: Engine
    public var text: String
    public var ok: Bool
    public var stopped: Bool
    public var error: String?
    public var time: Int64

    public var id: Int { seq }

    public init(seq: Int, role: Role, engine: Engine, text: String = "", ok: Bool = true,
                stopped: Bool = false, error: String? = nil, time: Int64 = 0) {
        self.seq = seq
        self.role = role
        self.engine = engine
        self.text = text
        self.ok = ok
        self.stopped = stopped
        self.error = error
        self.time = time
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
