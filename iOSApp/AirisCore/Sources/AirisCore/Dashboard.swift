import Foundation

/// Relay dashboards (Relay/API.md "Dashboards").
public struct DashboardSummary: Codable, Equatable, Sendable {
    public var id: String
    public var title: String
    public var rev: Int64
}

public struct Dashboard: Decodable, Equatable, Identifiable, Sendable {
    public var id: String
    public var title: String
    public var rev: Int64
    public var blocks: [String: DashboardBlock]

    /// Reading order of the 12-column grid: top to bottom, then left to right.
    public var ordered: [(id: String, block: DashboardBlock)] {
        blocks.map { (id: $0.key, block: $0.value) }
            .sorted { ($0.block.y, $0.block.x, $0.id) < ($1.block.y, $1.block.x, $1.id) }
    }
}

/// One table cell or value, whatever JSON scalar or array it is.
public enum DashboardValue: Decodable, Equatable, Sendable {
    case null
    case bool(Bool)
    case number(Double)
    case string(String)
    case array([DashboardValue])

    public init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() {
            self = .null
        } else if let v = try? c.decode(Bool.self) {
            self = .bool(v)
        } else if let v = try? c.decode(Double.self) {
            self = .number(v)
        } else if let v = try? c.decode(String.self) {
            self = .string(v)
        } else if let v = try? c.decode([DashboardValue].self) {
            self = .array(v)
        } else {
            self = .null
        }
    }

    public var text: String {
        switch self {
        case .null, .array: ""
        case .bool(let v): v ? "true" : "false"
        case .number(let v): v == v.rounded() && abs(v) < 1e15 ? String(Int64(v)) : String(v)
        case .string(let v): v
        }
    }
}

public struct DashboardBlock: Decodable, Equatable, Sendable {
    public var title: String
    public var kind: String
    public var x: Int
    public var y: Int
    public var staleAfter: Int64?
    public var updatedAt: Int64?
    public var error: String?
    public var stale: Bool?
    public var value: DashboardValue?

    private enum CodingKeys: String, CodingKey {
        case title, kind, x, y, error, stale, value
        case staleAfter = "stale_after_ms"
        case updatedAt = "updated_at"
    }

    public func isStale(now: Int64) -> Bool {
        guard stale != true, let updatedAt else { return true }
        guard let staleAfter, staleAfter > 0 else { return false }
        return now - updatedAt >= staleAfter
    }

    public var text: String { value?.text ?? "" }

    public var number: Double? {
        if case .number(let v) = value { return v }
        return nil
    }

    public var table: [[String]] {
        guard case .array(let rows) = value else { return [] }
        return rows.map { row in
            if case .array(let cells) = row { return cells.map(\.text) }
            return []
        }
    }

    /// The values of a line chart, oldest first.
    public var points: [Double] {
        guard case .array(let rows) = value else { return [] }
        return rows.compactMap { row in
            if case .array(let pair) = row, pair.count == 2, case .number(let v) = pair[1] { return v }
            return nil
        }
    }
}
