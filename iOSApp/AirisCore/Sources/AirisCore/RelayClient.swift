import Foundation

public struct ServerConfig: Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public let baseURL: URL

    public init(baseURL: URL) {
        self.baseURL = baseURL
    }

    public var description: String { "ServerConfig(\(baseURL.absoluteString))" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["baseURL": baseURL]) }
}

public struct APIError: Error, Equatable, Sendable {
    public let status: Int
    public let message: String

    public init(status: Int, message: String) {
        self.status = status
        self.message = message
    }
}

public enum StreamItem: Sendable {
    case open
    case event(ServerEvent)
}

public protocol RelayAPI: PushAPI {
    /// GET /v1/health. A server without the route answers with no API version.
    func health() async throws -> Health
    func delegateJobs() async throws -> [DelegateJob]
    func list() async throws -> [Conversation]
    func models() async throws -> ModelCatalog
    func history(_ id: Int) async throws -> Snapshot
    func create(engine: Engine, model: String?, effort: String?) async throws -> Conversation
    /// `attachments` are ids from `upload`.
    /// `queue` holds the message until the running turn ends.
    func send(_ id: Int, text: String, attachments: [String], queue: Bool) async throws
    /// Sends a held message now, or removes it.
    func queueAction(_ id: Int, message: String, send: Bool) async throws
    func workDetail(_ id: Int, item: String) async throws -> WorkDetail
    func dashboards() async throws -> [DashboardSummary]
    func dashboard(_ id: String) async throws -> Dashboard
    func interrupt(_ id: Int) async throws
    /// Changes the title and/or archive flag. Answers with the conversation, as the server sees it now.
    func update(_ id: Int, title: String?, archived: Bool?) async throws -> Conversation
    /// Starts compacting. 409 while the conversation is working.
    func compact(_ id: Int) async throws
    /// Splits the conversation at its last finished turn. 400 `unsupported` for engines that cannot split.
    func fork(_ id: Int, title: String?) async throws -> Conversation
    /// One side question, answered without changing the conversation. 400 `unsupported` for codex.
    func btw(_ id: Int, text: String, history: [SideExchange]) async throws -> String
    func upload(name: String, data: Data) async throws -> UploadedAttachment
    /// The file as it was uploaded (`GET /v1/attachments/{id}`).
    func attachment(_ id: String) async throws -> Data
    func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) async throws -> Conversation
    func delete(_ id: Int) async throws
    /// Subscription usage. A 404 means an old server.
    func usage(refresh: Bool) async throws -> UsageResponse
    /// Ends or throws when the connection does; the caller reconnects.
    func events(ping: Int) -> AsyncThrowingStream<StreamItem, Error>
}

public extension RelayAPI {
    func delegateJobs() async throws -> [DelegateJob] { [] }
    func queueAction(_ id: Int, message: String, send: Bool) async throws {}
    func workDetail(_ id: Int, item: String) async throws -> WorkDetail { throw APIError(status: 404, message: "Detail unavailable") }
    func dashboards() async throws -> [DashboardSummary] { [] }
    func dashboard(_ id: String) async throws -> Dashboard { throw APIError(status: 404, message: "No dashboard") }
}

/// Turns any request error into a sentence for the user.
public func describe(_ error: Error) -> String {
    if let e = error as? APIError { return e.message }
    if let e = error as? URLError {
        switch e.code {
        case .appTransportSecurityRequiresSecureConnection:
            return "iOS blocked an unencrypted connection. Use https."
        case .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate,
             .serverCertificateNotYetValid, .serverCertificateHasUnknownRoot:
            return "The https connection failed. Check the server certificate."
        default:
            return "Cannot reach the server. Check Tailscale and the address."
        }
    }
    return "Cannot read the server response."
}

private func serverError(_ status: Int, _ body: Data) -> APIError {
    if status == 401 { return APIError(status: status, message: "The server rejected the request. Check the server address.") }
    if (300..<400).contains(status) {
        return APIError(status: status, message: "The server tried to redirect to another address, so it was blocked. Check the address.")
    }
    struct Body: Decodable { var message: String? }
    let message = (try? JSONDecoder().decode(Body.self, from: body))?.message
    return APIError(status: status, message: message ?? "Server error (\(status))")
}

/// Requests must not follow a redirect.
private final class NoRedirect: NSObject, URLSessionTaskDelegate, Sendable {
    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }
}

private final class StreamDelegate: NSObject, URLSessionDataDelegate, @unchecked Sendable {
    // Only touched on the session's serial delegate queue.
    private let continuation: AsyncThrowingStream<StreamItem, Error>.Continuation
    private var parser = SSEParser()
    private var status = 0
    private var errorBody = Data()

    init(_ continuation: AsyncThrowingStream<StreamItem, Error>.Continuation) {
        self.continuation = continuation
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, willPerformHTTPRedirection response: HTTPURLResponse,
                    newRequest request: URLRequest, completionHandler: @escaping (URLRequest?) -> Void) {
        completionHandler(nil)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive response: URLResponse,
                    completionHandler: @escaping (URLSession.ResponseDisposition) -> Void) {
        status = (response as? HTTPURLResponse)?.statusCode ?? 0
        if status == 200 { continuation.yield(.open) }
        completionHandler(.allow)
    }

    func urlSession(_ session: URLSession, dataTask: URLSessionDataTask, didReceive data: Data) {
        if status != 200 {
            if errorBody.count < 65536 { errorBody.append(data) }
            return
        }
        for payload in parser.feed(data) {
            if let event = parseEvent(payload) { continuation.yield(.event(event)) }
        }
    }

    func urlSession(_ session: URLSession, task: URLSessionTask, didCompleteWithError error: Error?) {
        if status != 0 && status != 200 {
            continuation.finish(throwing: serverError(status, errorBody))
        } else {
            continuation.finish(throwing: error)
        }
    }
}

public struct RelayClient: RelayAPI {
    private let config: ServerConfig
    static let shared = URLSession(configuration: configuration(timeout: 30), delegate: NoRedirect(), delegateQueue: nil)

    public init(_ config: ServerConfig) {
        self.config = config
    }

    private static func configuration(timeout: TimeInterval) -> URLSessionConfiguration {
        // Ephemeral: no cache or cookies on disk. No proxy may see the requests.
        let c = URLSessionConfiguration.ephemeral
        c.timeoutIntervalForRequest = timeout
        c.connectionProxyDictionary = [:]
        c.urlCache = nil
        c.httpCookieStorage = nil
        c.urlCredentialStorage = nil
        return c
    }

    func request(_ method: String, _ path: String, body: [String: String]? = nil) throws -> URLRequest {
        guard let url = URL(string: config.baseURL.absoluteString + path) else { throw URLError(.badURL) }
        var r = URLRequest(url: url)
        r.httpMethod = method
        if let body {
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            r.httpBody = try JSONEncoder().encode(body)
        }
        return r
    }

    @discardableResult
    func call(_ r: URLRequest) async throws -> Data {
        let (data, response) = try await Self.shared.data(for: r)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else { throw serverError(status, data) }
        return data
    }

    private func decode<T: Decodable>(_ type: T.Type, _ r: URLRequest) async throws -> T {
        try JSONDecoder().decode(type, from: try await call(r))
    }

    /// A JSON body from any encodable value; optional nil fields are left out.
    private func json<T: Encodable>(_ method: String, _ path: String, _ value: T) throws -> URLRequest {
        var r = try request(method, path)
        r.setValue("application/json", forHTTPHeaderField: "Content-Type")
        r.httpBody = try JSONEncoder().encode(value)
        return r
    }

    private struct SendBody: Encodable {
        var text: String
        var attachments: [String]?
        var queue: Bool?
    }

    private struct UpdateBody: Encodable {
        var title: String?
        var archived: Bool?
    }

    private struct ForkBody: Encodable {
        var title: String?
    }

    private struct BtwBody: Encodable {
        var text: String
        var history: [SideExchange]?
    }

    private struct BtwAnswer: Decodable {
        var answer: String
    }

    private func engineBody(_ engine: Engine, _ model: String?, _ effort: String?) -> [String: String] {
        var body = ["engine": engine.rawValue]
        if let model, !model.isEmpty { body["model"] = model }
        if let effort, !effort.isEmpty { body["effort"] = effort }
        return body
    }

    public func health() async throws -> Health {
        var r = try request("GET", "/v1/health")
        // Used by the connection test and the contract check: a wrong address should not keep the user waiting.
        r.timeoutInterval = 10
        do {
            let data = try await call(r)
            // A body that is not JSON counts as an old server, like a missing field. Network errors still throw.
            return (try? JSONDecoder().decode(Health.self, from: data)) ?? Health()
        } catch let e as APIError where e.status == 404 {
            return Health()
        }
    }

    public func delegateJobs() async throws -> [DelegateJob] {
        try await decode(DelegateResponse.self, request("GET", "/v1/agents")).active
    }

    public func list() async throws -> [Conversation] {
        try await decode(Lossy<Conversation>.self, request("GET", "/v1/conversations")).values
    }

    /// Empty on a server that does not offer the list yet.
    public func models() async throws -> ModelCatalog {
        do {
            return try parseModels(try await call(request("GET", "/v1/models")))
        } catch let e as APIError where e.status == 404 {
            return [:]
        }
    }

    public func usage(refresh: Bool) async throws -> UsageResponse {
        try await decode(UsageResponse.self, request("GET", refresh ? "/v1/usage?refresh=1" : "/v1/usage"))
    }

    public func history(_ id: Int) async throws -> Snapshot {
        try await decode(Snapshot.self, request("GET", "/v1/conversations/\(id)"))
    }

    public func create(engine: Engine, model: String?, effort: String?) async throws -> Conversation {
        try await decode(Conversation.self, request("POST", "/v1/conversations", body: engineBody(engine, model, effort)))
    }

    public func queueAction(_ id: Int, message: String, send: Bool) async throws {
        let path = "/v1/conversations/\(id)/queue/\(attachmentQueryName(message))"
        try await call(request(send ? "POST" : "DELETE", send ? path + "/send" : path))
    }

    public func workDetail(_ id: Int, item: String) async throws -> WorkDetail {
        try await decode(WorkDetail.self, request("GET", "/v1/conversations/\(id)/work/\(attachmentQueryName(item))"))
    }

    public func dashboards() async throws -> [DashboardSummary] {
        try await decode(Lossy<DashboardSummary>.self, request("GET", "/v1/dashboards")).values
    }

    public func dashboard(_ id: String) async throws -> Dashboard {
        try await decode(Dashboard.self, request("GET", "/v1/dashboards/\(attachmentQueryName(id))"))
    }

    public func send(_ id: Int, text: String, attachments: [String], queue: Bool) async throws {
        let body = SendBody(text: text, attachments: attachments.isEmpty ? nil : attachments, queue: queue ? true : nil)
        try await call(json("POST", "/v1/conversations/\(id)/messages", body))
    }

    public func interrupt(_ id: Int) async throws {
        try await call(request("POST", "/v1/conversations/\(id)/interrupt"))
    }

    public func update(_ id: Int, title: String?, archived: Bool?) async throws -> Conversation {
        try await decode(Conversation.self, json("PATCH", "/v1/conversations/\(id)", UpdateBody(title: title, archived: archived)))
    }

    public func compact(_ id: Int) async throws {
        try await call(request("POST", "/v1/conversations/\(id)/compact"))
    }

    public func fork(_ id: Int, title: String?) async throws -> Conversation {
        try await decode(Conversation.self, json("POST", "/v1/conversations/\(id)/fork", ForkBody(title: title)))
    }

    public func btw(_ id: Int, text: String, history: [SideExchange]) async throws -> String {
        // A side question can take minutes (the server allows five), so the request waits as long.
        var r = try json("POST", "/v1/conversations/\(id)/btw", BtwBody(text: text, history: history.isEmpty ? nil : history))
        r.timeoutInterval = 330
        return try await decode(BtwAnswer.self, r).answer
    }

    public func attachment(_ id: String) async throws -> Data {
        var r = try request("GET", "/v1/attachments/\(attachmentQueryName(id))")
        r.timeoutInterval = 120
        return try await call(r)
    }

    public func upload(name: String, data: Data) async throws -> UploadedAttachment {
        var r = try request("POST", "/v1/attachments?name=\(attachmentQueryName(name))")
        r.setValue("application/octet-stream", forHTTPHeaderField: "Content-Type")
        r.httpBody = data
        // Large files take longer than the other requests.
        r.timeoutInterval = 120
        return try await decode(UploadedAttachment.self, r)
    }

    public func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) async throws -> Conversation {
        try await decode(Conversation.self, request("POST", "/v1/conversations/\(id)/engine", body: engineBody(engine, model, effort)))
    }

    public func delete(_ id: Int) async throws {
        try await call(request("DELETE", "/v1/conversations/\(id)"))
    }

    public func registerPush(token: String, sandbox: Bool) async throws {
        try await call(json("POST", "/v1/push/devices", PushDevice(token: token, sandbox: sandbox)))
    }

    public func unregisterPush(token: String, sandbox: Bool) async throws {
        try await call(json("DELETE", "/v1/push/devices", PushDevice(token: token, sandbox: sandbox)))
    }

    /// A server without the route is treated as one without APNs.
    public func pushStatus() async throws -> PushStatus {
        do {
            return try await decode(PushStatus.self, request("GET", "/v1/push"))
        } catch let e as APIError where e.status == 404 {
            return PushStatus()
        }
    }

    public func events(ping: Int) -> AsyncThrowingStream<StreamItem, Error> {
        let seconds = min(max(ping, 20), 600)
        return AsyncThrowingStream { continuation in
            do {
                var r = try request("GET", "/v1/events?ping=\(seconds)")
                r.setValue("text/event-stream", forHTTPHeaderField: "Accept")
                let stream = URLSession(
                    configuration: Self.configuration(timeout: TimeInterval(seconds * 2 + 30)),
                    delegate: StreamDelegate(continuation), delegateQueue: nil
                )
                continuation.onTermination = { _ in stream.invalidateAndCancel() }
                stream.dataTask(with: r).resume()
            } catch {
                continuation.finish(throwing: error)
            }
        }
    }
}
