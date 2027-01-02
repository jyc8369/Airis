import Foundation

public let maxStatuses = 6

/// The open conversation.
public struct ChatState: Equatable, Sendable {
    public let id: Int
    public var info: Conversation?
    public var entries: [Entry] = []
    public var partial = ""
    /// Activities of the current turn, oldest first.
    public var statuses: [String] = []
    public var cursor: Int64 = 0
    /// False while a snapshot is being fetched; events are held in `pending` meanwhile.
    public var loaded = false
    public var pending: [ServerEvent] = []
    public var runningSince: Int64?
    public var model: String?
    public var effort: String?
    public var context: Int64?
    /// Work items of the running reply by position. The saved entry carries them once the reply ends.
    public var work: [Int: WorkItem] = [:]

    public init(id: Int, info: Conversation? = nil) {
        self.id = id
        self.info = info
    }

    public var running: Bool { info?.state.isActive == true }

    public mutating func startLoading() {
        loaded = false
    }

    public mutating func load(_ s: Snapshot, now: Int64) {
        guard s.info.id == id else { return }
        runningSince = !s.info.state.isActive ? nil
            : runningSince ?? s.entries.last { $0.role == .user }.map { min($0.time, now) } ?? now
        info = s.info
        entries = s.entries.sorted { $0.seq < $1.seq }
        partial = s.partial
        if let status = s.status {
            if statuses.last != status { statuses = [status] }
        } else {
            statuses = []
        }
        // Always replaced, even by a smaller one: the numbers restart with the server.
        cursor = s.cursor
        if !s.info.state.isActive { work = [:] }
        loaded = true
        model = s.info.model ?? model
        effort = s.info.effort ?? effort
        let held = pending
        pending = []
        for event in held { apply(event, now: now) }
    }

    public mutating func apply(_ e: ServerEvent, now: Int64) {
        if e.id != id || e.body == .reset { return }
        if !loaded {
            pending.append(e)
            return
        }
        if e.n <= cursor { return }
        switch e.body {
        case .turnStarted:
            partial = ""
            statuses = []
            work = [:]
            runningSince = runningSince ?? now
        case .work(let index, let item):
            work[index] = item
        case .text(let text):
            partial += text
        case .status(let text):
            if statuses.last != text { statuses = Array((statuses + [text]).suffix(maxStatuses)) }
        case .message(let entry):
            entries.removeAll { $0.seq == entry.seq }
            entries.append(entry)
            entries.sort { $0.seq < $1.seq }
            // The saved answer replaces the streamed one.
            if entry.role == .assistant {
                partial = ""
                statuses = []
                work = [:]
            }
        case .done(let done):
            partial = ""
            statuses = []
            work = [:]
            runningSince = nil
            model = done.model ?? model
            effort = done.effort ?? effort
            context = done.context ?? context
        case .changed(let new):
            let switched = info != nil && info?.engine != new.engine
            info = new
            runningSince = new.state.isActive ? runningSince ?? now : nil
            model = new.model ?? (switched ? nil : model)
            effort = new.effort ?? (switched ? nil : effort)
            if switched { context = nil }
        case .deleted, .reset:
            break
        }
    }
}

extension Array where Element == Conversation {
    public mutating func upsert(_ c: Conversation) {
        removeAll { $0.id == c.id }
        append(c)
        sort { $0.updated != $1.updated ? $0.updated > $1.updated : $0.id > $1.id }
    }

    public mutating func setState(_ id: Int, _ state: RunState) {
        for i in indices where self[i].id == id { self[i].state = state }
    }

    public mutating func apply(_ e: ServerEvent) {
        switch e.body {
        case .changed(let info): upsert(info)
        case .deleted: removeAll { $0.id == e.id }
        case .turnStarted: setState(e.id, .running)
        // A following turn, if any, is announced by `changed` or `turn_started`.
        case .done: setState(e.id, .idle)
        default: break
        }
    }

    public var activeIDs: Set<Int> { Set(filter { $0.state.isActive }.map(\.id)) }
}

/// Conversations among `watched` that have stopped working (turns that ended while disconnected).
public func finished(_ watched: Set<Int>, in list: [Conversation]) -> [Conversation] {
    list.filter { watched.contains($0.id) && !$0.state.isActive }
}

/// Title and text of the notification for a finished turn.
public func finishedNotice(_ c: Conversation, _ done: Done?) -> (title: String, body: String) {
    let title: String
    if done?.stopped == true {
        title = "Task stopped"
    } else if done?.ok == false {
        title = "Task failed"
    } else if done == nil && c.state == .interrupted {
        title = "Task interrupted"
    } else {
        title = "Task finished"
    }
    let detail = String((done?.error ?? done?.text ?? "").prefix(200))
    let blank = detail.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    return (title, blank ? c.displayTitle : c.displayTitle + "\n" + detail)
}
