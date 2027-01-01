import XCTest
@testable import AirisCore

/// Records what the server was asked to do. `failing` makes registration calls throw.
private final class FakePush: PushAPI, @unchecked Sendable {
    private let lock = NSLock()
    private(set) var calls: [String] = []
    var failing = false
    var apns = true

    func registerPush(token: String, sandbox: Bool) async throws {
        try lock.withLock {
            calls.append("POST \(token) \(sandbox)")
            if failing { throw APIError(status: 500, message: "x") }
        }
    }
    func unregisterPush(token: String, sandbox: Bool) async throws {
        lock.withLock { calls.append("DELETE \(token) \(sandbox)") }
    }
    func pushStatus() async throws -> PushStatus { PushStatus(fcm: false, apns: apns) }
}

final class PushTests: XCTestCase {
    private func reg(_ server: String, _ token: String, sandbox: Bool = true) -> PushRegistration {
        PushRegistration(server: server, token: token, sandbox: sandbox)
    }

    func testTokenHex() {
        XCTAssertEqual(pushTokenHex(Data([0x00, 0x0a, 0xff, 0x10])), "000aff10")
        XCTAssertEqual(pushTokenHex(Data()), "")
    }

    func testDeviceBodyEncodesTheContract() throws {
        let data = try JSONEncoder().encode(PushDevice(token: "ab", sandbox: false))
        let object = try XCTUnwrap(JSONSerialization.jsonObject(with: data) as? [String: Any])
        XCTAssertEqual(object["platform"] as? String, "apns")
        XCTAssertEqual(object["token"] as? String, "ab")
        XCTAssertEqual(object["sandbox"] as? Bool, false)
        XCTAssertEqual(object.count, 3)
    }

    func testStatusDecodes() throws {
        let status = try JSONDecoder().decode(PushStatus.self, from: Data(#"{"fcm":false,"apns":true}"#.utf8))
        XCTAssertEqual(status, PushStatus(fcm: false, apns: true))
    }

    func testPlanIsEmptyWhenAlreadyRegistered() {
        let a = reg("https://a", "t1")
        XCTAssertEqual(pushPlan(wanted: a, stored: a), [])
        XCTAssertEqual(pushPlan(wanted: nil, stored: nil), [])
    }

    func testPlanRegistersFirstTime() {
        let a = reg("https://a", "t1")
        XCTAssertEqual(pushPlan(wanted: a, stored: nil), [.register(a)])
    }

    func testPlanUnregistersOldTokenBeforeNewOne() {
        let old = reg("https://a", "t1")
        let new = reg("https://a", "t2")
        XCTAssertEqual(pushPlan(wanted: new, stored: old), [.unregister(old), .register(new)])
    }

    func testPlanMovesToAnotherServer() {
        let old = reg("https://a", "t1")
        let new = reg("https://b", "t1")
        XCTAssertEqual(pushPlan(wanted: new, stored: old), [.unregister(old), .register(new)])
    }

    func testPlanChangedEnvironmentCountsAsChange() {
        let old = reg("https://a", "t1", sandbox: true)
        let new = reg("https://a", "t1", sandbox: false)
        XCTAssertEqual(pushPlan(wanted: new, stored: old), [.unregister(old), .register(new)])
    }

    func testPlanWithoutServerUnregistersStored() {
        let a = reg("https://a", "t1")
        XCTAssertEqual(pushPlan(wanted: nil, stored: a), [.unregister(a)])
    }

    func testSyncRegistersAndReturnsIt() async {
        let fake = FakePush()
        let a = reg("https://a", "t1", sandbox: false)
        let kept = await syncPush(wanted: a, stored: nil) { _ in fake }
        XCTAssertEqual(kept, a)
        XCTAssertEqual(fake.calls, ["POST t1 false"])
    }

    func testSyncMovesAddressByUnregisteringOnTheOldServer() async {
        let old = FakePush()
        let new = FakePush()
        let a = reg("https://a", "t1")
        let b = reg("https://b", "t1")
        let kept = await syncPush(wanted: b, stored: a) { $0 == "https://a" ? old : new }
        XCTAssertEqual(kept, b)
        XCTAssertEqual(old.calls, ["DELETE t1 true"])
        XCTAssertEqual(new.calls, ["POST t1 true"])
    }

    func testFailedRegistrationStoresNothingSoNextSyncRetries() async {
        let fake = FakePush()
        fake.failing = true
        let a = reg("https://a", "t1")
        let kept = await syncPush(wanted: a, stored: nil) { _ in fake }
        XCTAssertNil(kept)
        fake.failing = false
        let retried = await syncPush(wanted: a, stored: kept) { _ in fake }
        XCTAssertEqual(retried, a)
    }

    func testUnusableServerAddressIsSkipped() async {
        let a = reg("not a url", "t1")
        let kept = await syncPush(wanted: a, stored: nil) { _ in nil }
        XCTAssertNil(kept)
    }

    func testSyncWithoutServerForgetsStoredRegistration() async {
        let fake = FakePush()
        let a = reg("https://a", "t1")
        let kept = await syncPush(wanted: nil, stored: a) { _ in fake }
        XCTAssertNil(kept)
        XCTAssertEqual(fake.calls, ["DELETE t1 true"])
    }

    func testConversationIDAcceptsStringAndInt() {
        XCTAssertEqual(conversationID(in: ["conversation": "42"]), 42)
        XCTAssertEqual(conversationID(in: ["conversation": 7]), 7)
        XCTAssertNil(conversationID(in: ["conversation": "x"]))
        XCTAssertNil(conversationID(in: ["aps": [:]]))
    }

    func testStateOrder() {
        func state(server: Bool = true, permission: PushPermission = .allowed, apns: Bool? = true,
                   token: Bool = true, registered: Bool = true, error: String? = nil) -> PushState {
            pushState(hasServer: server, permission: permission, serverApns: apns, hasToken: token,
                      registered: registered, sandbox: true, error: error)
        }
        XCTAssertEqual(state(server: false), .noServer)
        XCTAssertEqual(state(permission: .notAsked), .notAsked)
        XCTAssertEqual(state(permission: .denied), .denied)
        XCTAssertEqual(state(apns: false), .serverUnsupported)
        XCTAssertEqual(state(token: false), .waiting)
        XCTAssertEqual(state(error: "x"), .failed("x"))
        XCTAssertEqual(state(registered: false), .waiting)
        XCTAssertEqual(state(), .registered(sandbox: true))
        XCTAssertEqual(state(apns: nil), .registered(sandbox: true))
    }

    func testStatusLineIsOneKoreanLine() {
        XCTAssertEqual(pushStatusLine(.registered(sandbox: true)), "Push notifications registered (development build)")
        XCTAssertEqual(pushStatusLine(.registered(sandbox: false)), "Push notifications registered")
        XCTAssertEqual(pushStatusLine(.failed("서버 오류")), "Push notification registration failed: 서버 오류")
    }
}
