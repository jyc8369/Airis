import Foundation

/// The server routes this app uses for APNs. `RelayClient` implements them; tests use a fake.
public protocol PushAPI: Sendable {
    /// POST /v1/push/devices. Registers this device's APNs token with the server.
    func registerPush(token: String, sandbox: Bool) async throws
    /// DELETE /v1/push/devices with the same body as the registration.
    func unregisterPush(token: String, sandbox: Bool) async throws
    /// GET /v1/push. A server without the route answers `apns: false`.
    func pushStatus() async throws -> PushStatus
}

/// Body of POST and DELETE /v1/push/devices.
public struct PushDevice: Encodable, Equatable, Sendable {
    public var platform = "apns"
    public var token: String
    /// true for development builds (APNs sandbox); false for TestFlight and the App Store.
    public var sandbox: Bool

    public init(token: String, sandbox: Bool) {
        self.token = token
        self.sandbox = sandbox
    }
}

/// Answer to GET /v1/push.
public struct PushStatus: Decodable, Equatable, Sendable {
    public var fcm: Bool
    public var apns: Bool

    public init(fcm: Bool = false, apns: Bool = false) {
        self.fcm = fcm
        self.apns = apns
    }
}

/// What the server holds for this device: the server it was registered with, the token, and the environment.
public struct PushRegistration: Codable, Equatable, Sendable {
    /// The server's base URL as text. Another server means another registration.
    public var server: String
    /// Lowercase hex, as the server expects.
    public var token: String
    public var sandbox: Bool

    public init(server: String, token: String, sandbox: Bool) {
        self.server = server
        self.token = token
        self.sandbox = sandbox
    }
}

public enum PushAction: Equatable, Sendable {
    case unregister(PushRegistration)
    case register(PushRegistration)
}

/// Lowercase hex of an APNs device token.
public func pushTokenHex(_ token: Data) -> String {
    token.map { String(format: "%02x", $0) }.joined()
}

/// The steps that take the stored registration to the wanted one. Empty when they already match.
/// `wanted` is nil when there is no server, or when the server does not offer push.
public func pushPlan(wanted: PushRegistration?, stored: PushRegistration?) -> [PushAction] {
    if wanted == stored { return [] }
    var actions: [PushAction] = []
    if let stored { actions.append(.unregister(stored)) }
    if let wanted { actions.append(.register(wanted)) }
    return actions
}

/// Carries out the plan and returns the registration to keep.
/// `api` gives a client for a server URL, or nil when the URL cannot be used.
/// Removing the old registration is best effort, since the old server may be gone.
/// A failed registration leaves nothing stored, so the next sync tries again.
public func syncPush(wanted: PushRegistration?, stored: PushRegistration?,
                     api: (String) -> PushAPI?) async -> PushRegistration? {
    var current = stored
    for action in pushPlan(wanted: wanted, stored: stored) {
        switch action {
        case .unregister(let old):
            try? await api(old.server)?.unregisterPush(token: old.token, sandbox: old.sandbox)
            if current == old { current = nil }
        case .register(let new):
            guard let client = api(new.server) else { continue }
            do {
                try await client.registerPush(token: new.token, sandbox: new.sandbox)
                current = new
            } catch {
                current = nil
            }
        }
    }
    return current
}

/// The conversation a push or a local notice is about. The server sends the id as a string; Int is accepted too.
public func conversationID(in userInfo: [AnyHashable: Any]) -> Int? {
    if let text = userInfo["conversation"] as? String { return Int(text) }
    return userInfo["conversation"] as? Int
}

public enum PushPermission: Equatable, Sendable {
    case notAsked, denied, allowed
}

/// What Settings says about push. Shown as one line.
public enum PushState: Equatable, Sendable {
    case noServer
    case notAsked
    case denied
    case serverUnsupported
    case waiting
    case registered(sandbox: Bool)
    case failed(String)
}

/// The state from the facts the app knows. Order matters: the first matching fact wins.
public func pushState(hasServer: Bool, permission: PushPermission, serverApns: Bool?, hasToken: Bool,
                      registered: Bool, sandbox: Bool, error: String?) -> PushState {
    if !hasServer { return .noServer }
    switch permission {
    case .notAsked: return .notAsked
    case .denied: return .denied
    case .allowed: break
    }
    if serverApns == false { return .serverUnsupported }
    if let error { return .failed(error) }
    if !hasToken { return .waiting }
    return registered ? .registered(sandbox: sandbox) : .waiting
}

/// The one Korean line Settings shows for push.
public func pushStatusLine(_ state: PushState) -> String {
    switch state {
    case .noServer: return "서버를 연결하면 푸시 알림을 켭니다."
    case .notAsked: return "메시지를 보내면 알림 허용을 묻습니다."
    case .denied: return "알림이 꺼져 있습니다. iOS 설정에서 허용하세요."
    case .serverUnsupported: return "서버가 iOS 푸시 알림을 지원하지 않습니다."
    case .waiting: return "푸시 알림을 등록하는 중입니다."
    case .registered(let sandbox): return sandbox ? "푸시 알림 등록됨 (개발 빌드)" : "푸시 알림 등록됨"
    case .failed(let reason): return "푸시 알림 등록 실패: \(reason)"
    }
}
