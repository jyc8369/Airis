import XCTest
@testable import AirisCore

final class UsageTests: XCTestCase {
    // 2026-12-27 09:00 KST
    private let now: Int64 = 1_798_329_600_000

    func testLevelsSwitchAt80And95() {
        XCTAssertEqual(UsageLevel(percent: 79.9), .normal)
        XCTAssertEqual(UsageLevel(percent: 80), .warn)
        XCTAssertEqual(UsageLevel(percent: 94.9), .warn)
        XCTAssertEqual(UsageLevel(percent: 95), .danger)
        XCTAssertEqual(usagePercentText(61.8), "62% used")
        XCTAssertEqual(usagePercentText(150), "100% used")
        XCTAssertEqual(usagePercentText(.nan), "0% used")
    }

    func testResetTextIsPlainKorean() {
        XCTAssertEqual(resetText(now: now, at: now + 3 * 3_600_000 + 12 * 60_000), "Resets in 3 h 12 min")
        XCTAssertEqual(resetText(now: now, at: now + 3 * 3_600_000), "Resets in 3 h")
        XCTAssertEqual(resetText(now: now, at: now + 45 * 60_000), "Resets in 45 min")
        XCTAssertEqual(resetText(now: now, at: now + 10_000), "Resets soon")
        XCTAssertEqual(resetText(now: now, at: now + 3 * 86_400_000 + 5 * 3_600_000), "Resets 12/30 14:00")
        XCTAssertEqual(resetText(now: now, at: now + 7 * 86_400_000), "Resets 1/3/2027 09:00")
    }

    func testDecodesWireShapeAndBuildsCards() throws {
        let body = """
        {"time":1,"providers":[
          {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":1,
           "limits":[{"name":"5-hour","used_percent":96.0,"resets_at":\(now + 3_600_000)},{"name":"Weekly","used_percent":23.4,"resets_at":null}]},
          {"engine":"codex","ok":false,"error":"로그인이 필요합니다.","plan":null,"fetched":1,"limits":[]},
          {"engine":"grok","ok":true,"error":null,"plan":"Premium","fetched":1,"limits":[{"name":"주간 · Opus","used_percent":150,"resets_at":null}]}
        ]}
        """
        let response = try JSONDecoder().decode(UsageResponse.self, from: Data(body.utf8))
        let cards = usageCards(response, now: now)
        XCTAssertEqual(cards.map(\.engine), [.claude, .codex, .grok])
        XCTAssertEqual(cards[0].rows[0].percentText, "96% used")
        XCTAssertEqual(cards[0].rows[0].level, .danger)
        XCTAssertEqual(cards[0].rows[0].reset, "Resets in 1 h")
        XCTAssertNil(cards[0].rows[1].reset)
        XCTAssertEqual(cards[1].error, "로그인이 필요합니다.")
        XCTAssertTrue(cards[1].rows.isEmpty)
        XCTAssertEqual(cards[2].plan, "Premium")
        XCTAssertEqual(cards[2].rows[0].percent, 100)
    }

    func testFailuresBecomeStates() {
        XCTAssertEqual(usageFailure(APIError(status: 404, message: "없음")), .old)
        XCTAssertEqual(usageFailure(URLError(.cannotConnectToHost)), .offline)
        XCTAssertEqual(usageFailure(APIError(status: 401, message: "거부")), .failed("거부"))
    }
}
