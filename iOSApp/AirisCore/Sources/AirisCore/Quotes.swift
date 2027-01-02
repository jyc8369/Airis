import Foundation

/// A passage the user picked with "Add to chat", with an optional comment. Same message form as Android.
public struct ChatQuote: Equatable, Identifiable, Sendable {
    public let id: UUID
    public var text: String
    /// The document it came from. Empty for a chat reply.
    public var source: String
    public var comment: String

    public init(text: String, source: String = "", comment: String = "") {
        id = UUID()
        self.text = text
        self.source = source
        self.comment = comment
    }

    public var message: String {
        let body = source.isEmpty ? text : text + "\n\n— " + source
        let quoted = body.trimmingCharacters(in: .whitespacesAndNewlines)
            .components(separatedBy: .newlines)
            .map { $0.isEmpty ? ">" : "> " + $0 }
            .joined(separator: "\n")
        let note = comment.trimmingCharacters(in: .whitespacesAndNewlines)
        return note.isEmpty ? quoted : quoted + "\n\n" + note
    }
}

/// The quotes first, then the typed text.
public func composeMessage(_ quotes: [ChatQuote], _ text: String) -> String {
    (quotes.map(\.message) + [text]).filter { !$0.isEmpty }.joined(separator: "\n\n")
}
