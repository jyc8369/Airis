import Foundation

/// \`GET /v1/usage\`: subscription usage. All three engines always arrive in the same order.
public struct UsageResponse: Decodable, Equatable, Sendable {
    public var providers: [UsageProvider]

    public init(providers: [UsageProvider]) {
        self.providers = providers
    }

    private enum CodingKeys: String, CodingKey { case providers }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        providers = try c.decodeIfPresent([UsageProvider].self, forKey: .providers) ?? []
    }
}

public struct UsageProvider: Decodable, Equatable, Sendable {
    public var engine: String
    public var ok: Bool
    public var error: String?
    public var plan: String?
    public var limits: [UsageLimit]

    public init(engine: String, ok: Bool = false, error: String? = nil, plan: String? = nil, limits: [UsageLimit] = []) {
        self.engine = engine
        self.ok = ok
        self.error = error
        self.plan = plan
        self.limits = limits
    }

    private enum CodingKeys: String, CodingKey { case engine, ok, error, plan, limits }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        engine = try c.decode(String.self, forKey: .engine)
        ok = try c.decodeIfPresent(Bool.self, forKey: .ok) ?? false
        error = try c.decodeIfPresent(String.self, forKey: .error)
        plan = try c.decodeIfPresent(String.self, forKey: .plan)
        limits = try c.decodeIfPresent([UsageLimit].self, forKey: .limits) ?? []
    }
}

public struct UsageLimit: Decodable, Equatable, Sendable {
    public var name: String
    public var usedPercent: Double
    /// Unix milliseconds, or nil when the CLI does not say.
    public var resetsAt: Int64?

    public init(name: String, usedPercent: Double, resetsAt: Int64? = nil) {
        self.name = name
        self.usedPercent = usedPercent
        self.resetsAt = resetsAt
    }

    private enum CodingKeys: String, CodingKey {
        case name
        case usedPercent = "used_percent"
        case resetsAt = "resets_at"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        name = try c.decode(String.self, forKey: .name)
        usedPercent = try c.decodeIfPresent(Double.self, forKey: .usedPercent) ?? 0
        resetsAt = try c.decodeIfPresent(Int64.self, forKey: .resetsAt)
    }
}

public enum UsageLevel: Equatable, Sendable {
    case normal, warn, danger

    /// 80% or more is a warning; 95% or more is danger.
    public init(percent: Double) {
        if percent >= 95 { self = .danger } else if percent >= 80 { self = .warn } else { self = .normal }
    }
}

public func clampPercent(_ value: Double) -> Double {
    value.isNaN ? 0 : min(max(value, 0), 100)
}

public func usagePercentText(_ percent: Double) -> String {
    "\(Int(clampPercent(percent).rounded()))% used"
}

/// Based on Korea time (UTC+9). Within one day it shows a relative time (e.g. "Resets in 3 h 12 min"); otherwise the date and time.
public func resetText(now: Int64, at: Int64) -> String {
    let left = at - now
    let minute: Int64 = 60_000, day: Int64 = 86_400_000
    if left <= minute { return "Resets soon" }
    if left < day {
        let minutes = left / minute
        let hours = minutes / 60, rest = minutes % 60
        if hours == 0 { return "Resets in \(rest) min" }
        if rest == 0 { return "Resets in \(hours) h" }
        return "Resets in \(hours) h \(rest) min"
    }
    let t = civil(at + 9 * 3_600_000)
    let year = t.year == civil(now + 9 * 3_600_000).year ? "" : "/\(t.year)"
    return "Resets \(t.month)/\(t.day)\(year) \(pad(t.hour)):\(pad(t.minute))"
}

private func pad(_ n: Int64) -> String { n < 10 ? "0\(n)" : "\(n)" }

private func floorDiv(_ a: Int64, _ b: Int64) -> Int64 {
    let q = a / b
    return (a % b != 0 && (a < 0) != (b < 0)) ? q - 1 : q
}

/// Milliseconds to calendar values. The date is computed by inverting days-from-civil (Howard Hinnant).
private func civil(_ ms: Int64) -> (year: Int64, month: Int64, day: Int64, hour: Int64, minute: Int64) {
    let secs = floorDiv(ms, 1000)
    let days = floorDiv(secs, 86_400)
    let rem = secs - days * 86_400
    let z = days + 719_468
    let era = floorDiv(z, 146_097)
    let doe = z - era * 146_097
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100)
    let mp = (5 * doy + 2) / 153
    let day = doy - (153 * mp + 2) / 5 + 1
    let month = mp < 10 ? mp + 3 : mp - 9
    let year = yoe + era * 400 + (month <= 2 ? 1 : 0)
    return (year, month, day, rem / 3600, rem % 3600 / 60)
}

public struct UsageRow: Equatable, Sendable {
    public var name: String
    public var percent: Double
    public var percentText: String
    public var level: UsageLevel
    public var reset: String?
}

/// One card to draw on screen. If the request failed, only \`error\` is filled.
public struct UsageCard: Equatable, Sendable {
    public var engine: Engine?
    public var name: String
    public var plan: String?
    public var error: String?
    public var rows: [UsageRow]
}

public func usageCards(_ response: UsageResponse, now: Int64) -> [UsageCard] {
    response.providers.map { p in
        let engine = Engine(rawValue: p.engine)
        let rows: [UsageRow] = p.ok ? p.limits.map { l in
            let percent = clampPercent(l.usedPercent)
            return UsageRow(
                name: l.name,
                percent: percent,
                percentText: usagePercentText(percent),
                level: UsageLevel(percent: percent),
                reset: l.resetsAt.map { resetText(now: now, at: $0) }
            )
        } : []
        let error: String? = p.ok ? nil : ((p.error?.isEmpty == false) ? p.error : "Could not load usage.")
        let plan = (p.plan?.isEmpty == false) ? p.plan : nil
        return UsageCard(engine: engine, name: engine?.label ?? p.engine, plan: plan, error: error, rows: rows)
    }
}

/// Screen state.
public enum UsageState: Equatable, Sendable {
    case loading
    case ready([UsageCard])
    /// The server does not know /v1/usage (404).
    case old
    case offline
    case failed(String)
}

/// Converts the reason a request failed into a screen state.
public func usageFailure(_ error: Error) -> UsageState {
    if let e = error as? APIError {
        return e.status == 404 ? .old : .failed(e.message)
    }
    if let e = error as? URLError {
        switch e.code {
        case .cannotConnectToHost, .cannotFindHost, .timedOut, .networkConnectionLost, .notConnectedToInternet:
            return .offline
        default:
            return .failed(describe(error))
        }
    }
    return .failed("Cannot read the usage response.")
}

/// One-line summary for the conversation screen: the highest usage rate among each provider's limits. nil on failure (the screen shows "–").
public struct UsageBar: Equatable, Sendable {
    public var engine: Engine
    public var percent: Double?
}

public func usageBars(_ response: UsageResponse) -> [UsageBar] {
    Engine.allCases.map { engine in
        let provider = response.providers.first { $0.engine == engine.rawValue }
        guard let provider, provider.ok else { return UsageBar(engine: engine, percent: nil) }
        let top = provider.limits.map { clampPercent($0.usedPercent) }.max()
        return UsageBar(engine: engine, percent: top)
    }
}
