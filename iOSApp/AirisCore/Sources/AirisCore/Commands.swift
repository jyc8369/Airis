import Foundation

// "/" commands and the side chat state. Same rules as the desktop app (DesktopApp/ui/state.js).

/// A "/" command typed in the composer. Any other "/..." text is a plain message.
public enum SlashCommand: Equatable, Sendable {
    /// A side question. An empty text opens an empty side chat.
    case btw(String)
    /// Fork the conversation. The text, if any, is sent as the first message of the fork.
    case fork(String)
}

/// Returns the command for "/btw ..." or "/fork ...", or nil for anything else.
/// The name must be lower-case letters followed by the end of the text or whitespace.
public func parseSlash(_ text: String) -> SlashCommand? {
    guard text.hasPrefix("/") else { return nil }
    let body = text.dropFirst()
    let name = String(body.prefix { $0.isASCII && $0.isLowercase })
    let rest = body.dropFirst(name.count)
    guard rest.isEmpty || rest.first?.isWhitespace == true else { return nil }
    let arg = rest.trimmingCharacters(in: .whitespacesAndNewlines)
    switch name {
    case "btw": return .btw(arg)
    case "fork": return .fork(arg)
    default: return nil
    }
}

/// Names to suggest while a "/name" is being typed at the start of an otherwise empty message.
public func slashSuggestions(_ draft: String, engine: Engine?, running: Bool) -> [String] {
    guard draft.hasPrefix("/") else { return [] }
    let typed = draft.dropFirst()
    guard typed.allSatisfy({ $0.isASCII && $0.isLowercase }) else { return [] }
    var names = ["btw", "fork"]
    if let engine, canCompact(engine, running: running) { names.append("compact") }
    return names.filter { $0.hasPrefix(typed) }
}

/// Compacting is offered only for Claude, and not while the conversation is working.
public func canCompact(_ engine: Engine, running: Bool) -> Bool {
    engine == .claude && !running
}

/// One finished question and answer, sent back with a follow-up side question. Same JSON as the server's `history`.
public struct SideExchange: Codable, Equatable, Sendable {
    public var question: String
    public var answer: String

    public init(question: String, answer: String) {
        self.question = question
        self.answer = answer
    }
}

public struct SideTurn: Equatable, Identifiable, Sendable {
    public let id: Int
    public let question: String
    public var answer: String?
    public var error: String?
    public var pending: Bool

    public init(id: Int, question: String, answer: String? = nil, error: String? = nil, pending: Bool = true) {
        self.id = id
        self.question = question
        self.answer = answer
        self.error = error
        self.pending = pending
    }
}

public struct SideTab: Equatable, Identifiable, Sendable {
    public let id: Int
    public var turns: [SideTurn] = []

    public init(id: Int) {
        self.id = id
    }

    /// The first question on one line, cut at 16 characters with "…" when longer. "New side chat" when empty.
    public var title: String {
        guard let first = turns.first else { return "New side chat" }
        let text = first.question.split(whereSeparator: { $0.isWhitespace }).joined(separator: " ")
        return text.count > 16 ? String(text.prefix(16)) + "…" : text
    }
}

/// The side chat tabs of one conversation. Kept in memory only.
public struct SideChats: Equatable, Sendable {
    public private(set) var tabs: [SideTab] = []
    public private(set) var activeID: Int?
    private var sequence = 0

    public init() {}

    public var active: SideTab? { tabs.first { $0.id == activeID } }

    @discardableResult
    public mutating func newTab() -> Int {
        sequence += 1
        tabs.append(SideTab(id: sequence))
        activeID = sequence
        return sequence
    }

    public mutating func select(_ id: Int) {
        if tabs.contains(where: { $0.id == id }) { activeID = id }
    }

    /// After a tab is closed, the next tab is selected, or the previous one when it was the last.
    public mutating func close(_ id: Int) {
        guard let i = tabs.firstIndex(where: { $0.id == id }) else { return }
        tabs.remove(at: i)
        if activeID == id {
            activeID = tabs.indices.contains(i) ? tabs[i].id : tabs.last?.id
        }
    }

    /// Adds a question to the active tab (a new tab when there is none). Returns the ids to settle later.
    public mutating func ask(_ question: String) -> (tab: Int, turn: Int) {
        var tabID = activeID ?? 0
        if !tabs.contains(where: { $0.id == tabID }) { tabID = newTab() }
        sequence += 1
        let turn = SideTurn(id: sequence, question: question)
        if let i = tabs.firstIndex(where: { $0.id == tabID }) { tabs[i].turns.append(turn) }
        return (tabID, turn.id)
    }

    public mutating func settle(tab: Int, turn: Int, answer: String?, error: String?) {
        guard let t = tabs.firstIndex(where: { $0.id == tab }),
              let u = tabs[t].turns.firstIndex(where: { $0.id == turn }) else { return }
        tabs[t].turns[u].pending = false
        if let error {
            tabs[t].turns[u].error = error
        } else {
            tabs[t].turns[u].answer = answer
        }
    }

    /// Earlier answers of one tab to send with a follow-up. Only finished answers without errors.
    public func history(tab: Int) -> [SideExchange] {
        guard let t = tabs.first(where: { $0.id == tab }) else { return [] }
        return t.turns.compactMap { turn in
            guard !turn.pending, turn.error == nil, let answer = turn.answer else { return nil }
            return SideExchange(question: turn.question, answer: answer)
        }
    }
}
