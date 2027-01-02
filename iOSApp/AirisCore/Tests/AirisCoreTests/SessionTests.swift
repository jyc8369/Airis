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

    var healthAnswer = Health(ok: true, version: "t", api: apiVersion)
    var healthError: Error?
    func health() async throws -> Health {
        if let healthError { throw healthError }
        return healthAnswer
    }
    func list() async throws -> [Conversation] { conversations }
    func models() async throws -> ModelCatalog { [:] }
    func history(_ id: Int) async throws -> Snapshot { snapshot }
    func create(engine: Engine, model: String?, effort: String?) async throws -> Conversation { conversations[0] }
    var sentQueue: [Bool] = []
    func send(_ id: Int, text: String, attachments: [String], queue: Bool) async throws {
        sentQueue.append(queue)
        sentAttachments.append(attachments)
        if let sendError { throw sendError }
    }
    var sentAttachments: [[String]] = []
    var uploads: [String] = []
    func upload(name: String, data: Data) async throws -> UploadedAttachment {
        uploads.append(name)
        return UploadedAttachment(id: "a\(uploads.count)", name: name, size: Int64(data.count))
    }
    func update(_ id: Int, title: String?, archived: Bool?) async throws -> Conversation {
        var c = conversations[0]
        if let title { c.title = title }
        if let archived { c.archived = archived }
        return c
    }
    func attachment(_ id: String) async throws -> Data { Data(id.utf8) }
    var compactError: Error?
    func compact(_ id: Int) async throws { if let compactError { throw compactError } }
    func fork(_ id: Int, title: String?) async throws -> Conversation { conversations[0] }
    func btw(_ id: Int, text: String, history: [SideExchange]) async throws -> String { "answer" }
    func interrupt(_ id: Int) async throws {}
    func switchEngine(_ id: Int, engine: Engine, model: String?, effort: String?) async throws -> Conversation { conversations[0] }
    func delete(_ id: Int) async throws {}
    var usageError: Error?
    func usage(refresh: Bool) async throws -> UsageResponse {
        if let usageError { throw usageError }
        return UsageResponse(providers: [UsageProvider(engine: "claude", ok: true, limits: [UsageLimit(name: "5-hour", usedPercent: 94)])])
    }
    func events(ping: Int) -> AsyncThrowingStream<StreamItem, Error> {
        AsyncThrowingStream { c in lock.withLock { streams.append(c) } }
    }
    func registerPush(token: String, sandbox: Bool) async throws {}
    func unregisterPush(token: String, sandbox: Bool) async throws {}
    func pushStatus() async throws -> PushStatus { PushStatus(fcm: false, apns: true) }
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

    func testSendWhileRunningIsQueued() async throws {
        let api = FakeAPI()
        api.conversations = [Conversation(id: 1, engine: .claude, state: .running)]
        let session = try await start(api)
        session.send(1, "later")
        try await wait("sent") { api.sentQueue == [true] }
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

    func testUploadsFilesBeforeTheMessageNamesThem() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        var accepted: Bool?
        session.send(1, "", files: [OutgoingFile(name: "a b.png", data: Data([1, 2])),
                                    OutgoingFile(name: "c.pdf", data: Data([3]))]) { accepted = $0 }
        try await wait("result") { accepted == true }
        XCTAssertEqual(api.uploads, ["a b.png", "c.pdf"])
        XCTAssertEqual(api.sentAttachments, [["a1", "a2"]])
    }

    func testRenameArchiveAndCompactUpdateTheList() async throws {
        let api = FakeAPI()
        let session = try await start(api)
        session.rename(1, to: "  새 이름  ")
        try await wait("rename") { session.conversations.first?.title == "새 이름" }
        session.setArchived(1, true)
        try await wait("archive") { session.conversations.first?.archived == true }
        api.compactError = APIError(status: 409, message: "작업 중에는 압축할 수 없습니다.")
        session.compact(1)
        try await wait("notice") { session.notice == "작업 중에는 압축할 수 없습니다." }
    }
}

@MainActor
final class ApiContractSessionTests: XCTestCase {
    private func wait(_ what: String, _ condition: () -> Bool) async throws {
        for _ in 0..<300 {
            if condition() { return }
            try await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("timed out: \(what)")
    }

    func testMismatchBlocksAndReadsNothing() async throws {
        let api = FakeAPI()
        api.healthAnswer = Health(ok: true, version: "0.2", api: "0.2")
        let session = RelaySession(retryBase: 0.02)
        session.configure(api)
        session.setWanted(true)
        try await wait("blocked") { session.apiMismatch != nil }
        XCTAssertEqual(session.apiMismatch, ApiMismatch(serverApi: "0.2", side: .appOlder))
        XCTAssertEqual(api.streamCount, 0)
        XCTAssertTrue(session.conversations.isEmpty)
        var accepted: Bool?
        session.send(1, "막힘") { accepted = $0 }
        XCTAssertEqual(accepted, false)
        session.loadModels()
        session.loadUsage(refresh: false)
        try await Task.sleep(for: .milliseconds(100))
        XCTAssertFalse(session.listLoaded)
    }

    func testMissingFieldBlocksWithoutDirection() async throws {
        let api = FakeAPI()
        api.healthAnswer = Health(ok: true, version: "old")
        let session = RelaySession(retryBase: 0.02)
        session.configure(api)
        session.setWanted(true)
        try await wait("blocked") { session.apiMismatch != nil }
        XCTAssertEqual(session.apiMismatch, ApiMismatch(serverApi: nil, side: .unknown))
    }

    func testNetworkErrorIsNotAMismatchAndRecheckUnblocks() async throws {
        let api = FakeAPI()
        api.healthError = URLError(.cannotConnectToHost)
        let session = RelaySession(retryBase: 0.02)
        session.configure(api)
        session.setWanted(true)
        try await wait("offline") { session.link == .offline }
        XCTAssertEqual(session.apiStatus, .unchecked)

        api.healthAnswer = Health(ok: true, version: "0.2", api: "0.2")
        api.healthError = nil
        try await wait("blocked") { session.apiMismatch != nil }
        api.healthAnswer = Health(ok: true, version: "0.1", api: apiVersion)
        session.reconnect()
        try await wait("stream after the check") { api.streamCount == 1 }
        XCTAssertEqual(session.apiStatus, .ok)
        api.emit(.open)
        try await wait("list") { session.listLoaded }
        XCTAssertNil(session.apiMismatch)
    }
}
