import Foundation

/// Printing or interpolating this never shows the token.
public struct ServerConfig: Sendable, CustomStringConvertible, CustomDebugStringConvertible, CustomReflectable {
    public let baseURL: URL
    let token: String

    public init(baseURL: URL, token: String) {
        self.baseURL = baseURL
        self.token = token
    }

    public var description: String { "ServerConfig(\(baseURL.absoluteString))" }
    public var debugDescription: String { description }
    public var customMirror: Mirror { Mirror(self, children: ["baseURL": baseURL]) }

    /// A token is one run of printable ASCII; anything else cannot go into a header.
    public static func isValidToken(_ token: String) -> Bool {
        !token.isEmpty && token.unicodeScalars.allSatisfy { (0x21...0x7E).contains($0.value) }
    }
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

public protocol RelayAPI: Sendable {
    func health() async throws -> String
    func list() async throws -> [Conversation]
    func models() async throws -> ModelCatalog
    func history(_ id: Int) async throws -> Snapshot
    func create(engine: Engine, model: String?, effort: String?) async throws -> Conversation
    func send(_ id: Int, text: String) async throws
    func interrupt(_ id: Int) async throws
    func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) async throws -> Conversation
    func delete(_ id: Int) async throws
    /// Ends or throws when the connection does; the caller reconnects.
    func events(ping: Int) -> AsyncThrowingStream<StreamItem, Error>
}

/// Turns any request error into a sentence for the user.
public func describe(_ error: Error) -> String {
    if let e = error as? APIError { return e.message }
    if let e = error as? URLError {
        switch e.code {
        case .appTransportSecurityRequiresSecureConnection:
            return "iOS가 암호화되지 않은 연결을 막았습니다. https를 쓰세요."
        case .secureConnectionFailed, .serverCertificateUntrusted, .serverCertificateHasBadDate,
             .serverCertificateNotYetValid, .serverCertificateHasUnknownRoot:
            return "https 연결에 실패했습니다. 서버 인증서를 확인하세요."
        default:
            return "서버에 연결할 수 없습니다. Tailscale과 주소를 확인하세요."
        }
    }
    return "서버 응답을 읽을 수 없습니다."
}

private func serverError(_ status: Int, _ body: Data) -> APIError {
    if status == 401 { return APIError(status: status, message: "토큰이 올바르지 않습니다.") }
    if (300..<400).contains(status) {
        return APIError(status: status, message: "서버가 다른 주소로 보내려 해서 막았습니다. 주소를 확인하세요.")
    }
    struct Body: Decodable { var message: String? }
    let message = (try? JSONDecoder().decode(Body.self, from: body))?.message
    return APIError(status: status, message: message ?? "서버 오류 (\(status))")
}

/// The bearer token must not follow a redirect.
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
    private static let shared = URLSession(configuration: configuration(timeout: 30), delegate: NoRedirect(), delegateQueue: nil)

    public init(_ config: ServerConfig) {
        self.config = config
    }

    private static func configuration(timeout: TimeInterval) -> URLSessionConfiguration {
        // Ephemeral: no cache or cookies on disk. No proxy may see the token.
        let c = URLSessionConfiguration.ephemeral
        c.timeoutIntervalForRequest = timeout
        c.connectionProxyDictionary = [:]
        c.urlCache = nil
        c.httpCookieStorage = nil
        c.urlCredentialStorage = nil
        return c
    }

    private func request(_ method: String, _ path: String, body: [String: String]? = nil, auth: Bool = true) throws -> URLRequest {
        guard let url = URL(string: config.baseURL.absoluteString + path) else { throw URLError(.badURL) }
        var r = URLRequest(url: url)
        r.httpMethod = method
        if auth { r.setValue("Bearer \(config.token)", forHTTPHeaderField: "Authorization") }
        if let body {
            r.setValue("application/json", forHTTPHeaderField: "Content-Type")
            r.httpBody = try JSONEncoder().encode(body)
        }
        return r
    }

    @discardableResult
    private func call(_ r: URLRequest) async throws -> Data {
        let (data, response) = try await Self.shared.data(for: r)
        let status = (response as? HTTPURLResponse)?.statusCode ?? 0
        guard (200..<300).contains(status) else { throw serverError(status, data) }
        return data
    }

    private func decode<T: Decodable>(_ type: T.Type, _ r: URLRequest) async throws -> T {
        try JSONDecoder().decode(type, from: try await call(r))
    }

    private func engineBody(_ engine: Engine, _ model: String?, _ effort: String?) -> [String: String] {
        var body = ["engine": engine.rawValue]
        if let model, !model.isEmpty { body["model"] = model }
        if let effort, !effort.isEmpty { body["effort"] = effort }
        return body
    }

    public func health() async throws -> String {
        struct Health: Decodable { var ok: Bool; var version: String }
        var r = try request("GET", "/v1/health", auth: false)
        // Used by the connection test: a wrong address should not keep the user waiting.
        r.timeoutInterval = 10
        return try await decode(Health.self, r).version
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

    public func history(_ id: Int) async throws -> Snapshot {
        try await decode(Snapshot.self, request("GET", "/v1/conversations/\(id)"))
    }

    public func create(engine: Engine, model: String?, effort: String?) async throws -> Conversation {
        try await decode(Conversation.self, request("POST", "/v1/conversations", body: engineBody(engine, model, effort)))
    }

    public func send(_ id: Int, text: String) async throws {
        try await call(request("POST", "/v1/conversations/\(id)/messages", body: ["text": text]))
    }

    public func interrupt(_ id: Int) async throws {
        try await call(request("POST", "/v1/conversations/\(id)/interrupt"))
    }

    public func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) async throws -> Conversation {
        try await decode(Conversation.self, request("POST", "/v1/conversations/\(id)/engine", body: engineBody(engine, model, effort)))
    }

    public func delete(_ id: Int) async throws {
        try await call(request("DELETE", "/v1/conversations/\(id)"))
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
