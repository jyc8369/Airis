import Foundation

/// The API contract version this app speaks. The server reports its own in GET /v1/health.
public let apiVersion = "0.1"

/// Server's answer to GET /v1/health. `api` is nil when the server does not send the field (an old server).
public struct Health: Equatable, Sendable, Decodable {
    public var ok: Bool?
    public var version: String?
    public var api: String?

    public init(ok: Bool? = nil, version: String? = nil, api: String? = nil) {
        self.ok = ok
        self.version = version
        self.api = api
    }
}

/// Which side should be updated, when the two API versions say so.
public enum ApiSide: Equatable, Sendable {
    case serverOlder, appOlder, unknown
}

/// A server whose API version differs from the app's. `serverApi` is nil when the server did not send it.
public struct ApiMismatch: Equatable, Sendable {
    public let serverApi: String?
    public let side: ApiSide

    public init(serverApi: String?, side: ApiSide) {
        self.serverApi = serverApi
        self.side = side
    }
}

/// nil when the server speaks this app's API contract. Any difference blocks, including a missing field.
/// The side is given only when both values are numeric versions such as "0.1" or "1.2.3".
public func judgeApi(_ serverApi: String?, app: String = apiVersion) -> ApiMismatch? {
    let server = serverApi?.trimmingCharacters(in: .whitespaces).nilIfEmpty
    if server == app.trimmingCharacters(in: .whitespaces) { return nil }
    let order = server.flatMap { compareApiVersions($0, app) }
    let side: ApiSide
    switch order {
    case .some(.orderedAscending): side = .serverOlder
    case .some(.orderedDescending): side = .appOlder
    default: side = .unknown
    }
    return ApiMismatch(serverApi: server, side: side)
}

/// Numeric comparison of dotted versions, part by part; nil when either side is not a version.
/// Missing parts count as 0, so "0.1" and "0.1.0" are equal.
public func compareApiVersions(_ a: String, _ b: String) -> ComparisonResult? {
    guard let x = versionNumbers(a), let y = versionNumbers(b) else { return nil }
    for i in 0..<max(x.count, y.count) {
        let p = i < x.count ? x[i] : 0
        let q = i < y.count ? y[i] : 0
        if p != q { return p < q ? .orderedAscending : .orderedDescending }
    }
    return .orderedSame
}

private func versionNumbers(_ version: String) -> [Int]? {
    let text = version.trimmingCharacters(in: .whitespaces)
    if text.isEmpty { return nil }
    var parts: [Int] = []
    for piece in text.split(separator: ".", omittingEmptySubsequences: false) {
        guard let n = Int(piece) else { return nil }
        parts.append(n)
    }
    return parts
}

/// The popup text: both API versions, and which side to update when the numbers say so.
public func apiBlockText(_ mismatch: ApiMismatch, app: String = apiVersion) -> String {
    let hint: String
    switch mismatch.side {
    case .serverOlder: hint = "Update the server."
    case .appOlder: hint = "Update the app."
    case .unknown: hint = mismatch.serverApi == nil ? "The server may be an older version." : ""
    }
    return [
        "The app and server API versions do not match, so this app cannot be used.",
        "",
        "App API version: \(app)",
        "Server API version: \(mismatch.serverApi ?? "unknown")",
        "",
        hint,
    ].joined(separator: "\n").trimmingTrailingWhitespace()
}

private extension String {
    var nilIfEmpty: String? { isEmpty ? nil : self }

    func trimmingTrailingWhitespace() -> String {
        var s = self
        while let last = s.last, last.isWhitespace { s.removeLast() }
        return s
    }
}
