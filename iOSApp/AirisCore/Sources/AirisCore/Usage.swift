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

private let monthNames = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"]

/// "Resets 22:00 · in 1h 29m" in the device's time zone. The date comes first when the reset is not today
/// ("Resets Jan 8 at 10:14 · in 6d 12h"), and with the year when it is another year.
public func resetLabel(now: Int64, at: Int64, timeZone: TimeZone = .current) -> String {
    var calendar = Calendar(identifier: .gregorian)
    calendar.timeZone = timeZone
    let reset = calendar.dateComponents([.year, .month, .day, .hour, .minute], from: Date(timeIntervalSince1970: Double(at) / 1000))
    let today = calendar.dateComponents([.year, .month, .day], from: Date(timeIntervalSince1970: Double(now) / 1000))
    let year = reset.year ?? 0, month = reset.month ?? 1, day = reset.day ?? 1
    let time = "\(pad2(reset.hour ?? 0)):\(pad2(reset.minute ?? 0))"
    let whenText: String
    if year == today.year && month == today.month && day == today.day {
        whenText = time
    } else {
        let date = "\(monthNames[month - 1]) \(day)"
        whenText = (year == today.year ? date : "\(date), \(year)") + " at \(time)"
    }
    return "Resets \(whenText) · \(remainingLabel(left: at - now))"
}

/// "in 1h 29m", "in 6d 12h", "in <1m"; "Resetting…" once the time has passed.
public func remainingLabel(left: Int64) -> String {
    if left <= 0 { return "Resetting…" }
    let minute: Int64 = 60_000
    if left < minute { return "in <1m" }
    let minutes = left / minute
    let days = minutes / (24 * 60), hours = minutes % (24 * 60) / 60, rest = minutes % 60
    if days > 0 { return hours == 0 ? "in \(days)d" : "in \(days)d \(hours)h" }
    if hours > 0 { return rest == 0 ? "in \(hours)h" : "in \(hours)h \(rest)m" }
    return "in \(rest)m"
}

private func pad2(_ n: Int) -> String { n < 10 ? "0\(n)" : "\(n)" }

/// The server sends limit names in Korean; show them in English. Suffixes such as " · Opus" are kept.
public func englishLimitName(_ name: String) -> String {
    name.replacingOccurrences(of: "5시간", with: "5-hour").replacingOccurrences(of: "주간", with: "Weekly")
}

public func englishServerText(_ text: String) -> String {
    text.replacingOccurrences(of: "로그인이 필요합니다.", with: "Login required.")
}

public struct UsageRow: Equatable, Sendable {
    public var name: String
    public var percent: Double
    public var percentText: String
    public var level: UsageLevel
    /// Unix milliseconds; the view formats it against the current time so it keeps counting down.
    public var resetsAt: Int64?
}

/// One card to draw on screen. If the request failed, only \`error\` is filled.
public struct UsageCard: Equatable, Sendable {
    public var engine: Engine?
    public var name: String
    public var plan: String?
    public var error: String?
    public var rows: [UsageRow]
}

public func usageCards(_ response: UsageResponse) -> [UsageCard] {
    response.providers.map { p in
        let engine = Engine(rawValue: p.engine)
        let rows: [UsageRow] = p.ok ? p.limits.map { l in
            let percent = clampPercent(l.usedPercent)
            return UsageRow(
                name: englishLimitName(l.name),
                percent: percent,
                percentText: usagePercentText(percent),
                level: UsageLevel(percent: percent),
                resetsAt: l.resetsAt
            )
        } : []
        let error: String? = p.ok ? nil : (p.error.flatMap { $0.isEmpty ? nil : englishServerText($0) } ?? "Could not load usage.")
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

/// Bars for the engines the server reports in its usage, in engine order. Grok has a bar only when the server reports it.
public func usageBars(_ response: UsageResponse) -> [UsageBar] {
    Engine.allCases.compactMap { engine in
        guard let provider = response.providers.first(where: { $0.engine == engine.rawValue }) else { return nil }
        let top = provider.ok ? provider.limits.map { clampPercent($0.usedPercent) }.max() : nil
        return UsageBar(engine: engine, percent: top)
    }
}

/// Bars shown before the usage loads, or when it fails: Claude and Codex without a percent.
public func placeholderBars() -> [UsageBar] {
    [Engine.claude, Engine.codex].map { UsageBar(engine: $0, percent: nil) }
}
