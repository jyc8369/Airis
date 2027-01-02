import Foundation

/// Returns nil for anything malformed or of an unknown type, so a newer server does not break us.
public func parseEvent(_ data: String) -> ServerEvent? {
    struct Wire: Decodable {
        var n: Int64?
        var id: Int?
        var type: String
        var text: String?
        var done: Done?
        var info: Conversation?
        var entry: Entry?
        var index: Int?
        var item: WorkItem?
    }
    guard let w = try? JSONDecoder().decode(Wire.self, from: Data(data.utf8)) else { return nil }
    let body: ServerEvent.Body?
    switch w.type {
    case "turn_started": body = .turnStarted
    case "text": body = w.text.map { .text($0) }
    case "status": body = w.text.map { .status($0) }
    case "work": body = w.item.flatMap { item in w.index.map { .work(index: $0, item: item) } }
    case "done": body = w.done.map { .done($0) }
    case "changed": body = w.info.map { .changed($0) }
    case "message": body = w.entry.map { .message($0) }
    case "deleted": body = .deleted
    case "reset": body = .reset
    default: body = nil
    }
    return body.map { ServerEvent(n: w.n ?? 0, id: w.id ?? 0, body: $0) }
}

/// Engines this app does not know are skipped.
public func parseModels(_ data: Data) throws -> ModelCatalog {
    let raw = try JSONDecoder().decode([String: Lossy<ModelOption>].self, from: data)
    var out: ModelCatalog = [:]
    for engine in Engine.allCases {
        if let list = raw[engine.rawValue] { out[engine] = list.values }
    }
    return out
}

/// An array that drops the elements it cannot read instead of failing as a whole.
public struct Lossy<Element: Decodable>: Decodable {
    public let values: [Element]

    private struct Skip: Decodable {}

    public init(from decoder: Decoder) throws {
        var list = try decoder.unkeyedContainer()
        var out: [Element] = []
        while !list.isAtEnd {
            if let value = try? list.decode(Element.self) {
                out.append(value)
            } else {
                _ = try list.decode(Skip.self)
            }
        }
        values = out
    }
}

/// SSE decoder fed with raw bytes. Splitting happens on bytes, so a Korean character cut in two by
/// the network is put back together before it is decoded.
public struct SSEParser {
    private var line: [UInt8] = []
    private var data: [String] = []

    public init() {}

    /// Returns the joined `data` payload of every message completed by this chunk.
    public mutating func feed<S: Sequence>(_ bytes: S) -> [String] where S.Element == UInt8 {
        var out: [String] = []
        for byte in bytes {
            if byte != 0x0A {
                line.append(byte)
                continue
            }
            if line.last == 0x0D { line.removeLast() }
            if line.isEmpty {
                if !data.isEmpty {
                    out.append(data.joined(separator: "\n"))
                    data.removeAll()
                }
            } else if line.starts(with: Array("data:".utf8)) {
                var rest = line.dropFirst(5)
                if rest.first == 0x20 { rest = rest.dropFirst() }
                data.append(String(decoding: rest, as: UTF8.self))
            }
            line.removeAll(keepingCapacity: true)
        }
        return out
    }
}
