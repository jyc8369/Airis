import XCTest
@testable import AirisCore

private final class FakeAPI: RelayAPI, @unchecked Sendable {
    private let lock = NSLock()
    private var streams: [AsyncThrowingStream<StreamItem, Error>.Continuation] = []
    var conversations = [Conversation(id: 1, engine: .claude, state: .idle)]
    var snapshot = Snapshot(info: Conversation(id: 1, engine: .claude))
    var sendError: Error?
    var streamCount: Int { lock.withLock { streams.count } }

    func emit(_ item: StreamItem) { lock.withLock { _ = streams.last?.yield(item) } }
    func drop(_ error: Error?) { lock.withLock { streams.last?.finish(throwing: error) } }

    func health() async throws -> String { "t" }
    func list() async throws -> [Conversation] { conversations }
    func models() async throws -> ModelCatalog { [:] }
    func history(_ id: Int) async throws -> Snapshot { snapshot }
    func create(engine: Engine, model: String?, effort: String?) async throws -> Conversation { conversations[0] }
    func send(_ id: Int, text: String) async throws { if let sendError { throw sendError } }
    func interrupt(_ id: Int) async throws {}
    func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) async throws -> Conversation { conversations[0] }
    func delete(_ id: Int) async throws {}
    var usageError: Error?
    func usage(refresh: Bool) async throws -> UsageResponse {
        if let usageError { throw usageError }
        return UsageResponse(providers: [UsageProvider(engine: "claude", ok: true, limits: [UsageLimit(name: "5시간", usedPercent: 94)])])
    }
    func events(ping: Int) -> AsyncThrowingStream<StreamItem, Error> {
        AsyncThrowingStream { c in lock.withLock { streams.append(c) } }
    }
}

@MainActor
final class SessionTests: XCTestCase {
    private func wait(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<300 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("timed out: \(what)")
    }

    private func start(_ api: FakeAPI) async throws -> RelaySession {
        let session = RelaySession(retryBase: 0.02)
        session.configure(api)
        session.setWanted(true)
        try await wait("stream") { api.streamCount == 1 }
        api.emit(.open)
        try await wait("list") { session.listLoaded }
        return session
    }

    func testReconnectsAndReportsTurnsThatEndedMeanwhile() async throws {
        let api = FakeAPI()
        api.conversations[0].state = .running
        let session = try await start(api)
        var ended: [Int] = []
        session.onTurnFinished = { c, _ in ended.append(c.id) }
        api.drop(URLError(.networkConnectionLost))
        try await wait("second stream") { api.streamCount == 2 }
        api.conversations[0].state = .idle
        api.emit(.open)
        try await wait("finished") { ended == [1] }
        XCTAssertEqual(session.link, .online)
    }

    func testResetReloadsTheOpenChat() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        session.open(1)
        try await wait("chat") { session.chat?.loaded == true }
        api.snapshot.entries = [Entry(seq: 1, role: .user, engine: .claude, text: "x")]
        api.emit(.event(ServerEvent(n: 0, id: 0, body: .reset)))
        try await wait("reloaded") { session.chat?.entries.count == 1 }
    }

    func testFailedSendRestoresState() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        api.sendError = APIError(status: 429, message: "가득")
        var accepted: Bool?
        session.send(1, "hi") { accepted = $0 }
        XCTAssertEqual(session.conversations[0].state, .queued)
        try await wait("result") { accepted == false }
        XCTAssertEqual(session.conversations[0].state, .idle)
        XCTAssertEqual(session.notice, "가득")
    }

    func testSendWithTheChatOpen() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        session.open(1)
        try await wait("chat") { session.chat?.loaded == true }
        var accepted: Bool?
        session.send(1, "hi") { accepted = $0 }
        XCTAssertTrue(session.chat?.running == true)
        XCTAssertNotNil(session.chat?.runningSince)
        try await wait("result") { accepted == true }
    }

    func testRefusedClientStopsRetrying() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        api.drop(APIError(status: 401, message: "서버가 요청을 거부했습니다."))
        try await wait("auth") { session.link == .authFailed }
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertEqual(api.streamCount, 1)
    }

    func testBackoff() {
        XCTAssertEqual(nextBackoff(1), 2)
        XCTAssertEqual(nextBackoff(200), 300)
    }

    func testUsageLoadsAndReportsOldServer() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        session.loadUsage(refresh: false)
        try await wait("usage") { if case .ready = session.usage { return true }; return false }
        api.usageError = APIError(status: 404, message: "없음")
        session.loadUsage(refresh: true)
        try await wait("old") { session.usage == .old }
    }
}
