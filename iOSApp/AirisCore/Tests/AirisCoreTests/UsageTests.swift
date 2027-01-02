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

    private let seoul = TimeZone(identifier: "Asia/Seoul")!

    private func at(_ year: Int, _ month: Int, _ day: Int, _ hour: Int, _ minute: Int, in zone: TimeZone? = nil) -> Int64 {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone ?? seoul
        let date = calendar.date(from: DateComponents(year: year, month: month, day: day, hour: hour, minute: minute))!
        return Int64(date.timeIntervalSince1970 * 1000)
    }

    func testResetLabelShowsClockAndRemainingTime() {
        let now = at(2027, 1, 1, 20, 31)
        XCTAssertEqual(resetLabel(now: now, at: at(2027, 1, 1, 22, 0), timeZone: seoul), "Resets 22:00 · in 1h 29m")
        XCTAssertEqual(resetLabel(now: now, at: now + 30_000, timeZone: seoul), "Resets 20:31 · in <1m")
        XCTAssertEqual(resetLabel(now: now, at: now + 60_000, timeZone: seoul), "Resets 20:32 · in 1m")
        XCTAssertEqual(resetLabel(now: now, at: now + 3 * 3_600_000, timeZone: seoul), "Resets 23:31 · in 3h")
        XCTAssertEqual(resetLabel(now: now, at: now + 45 * 60_000, timeZone: seoul), "Resets 21:16 · in 45m")
    }

    func testResetLabelAddsDateWhenNotToday() {
        let now = at(2027, 1, 1, 22, 14)
        XCTAssertEqual(resetLabel(now: now, at: at(2027, 1, 8, 10, 14), timeZone: seoul), "Resets Jan 8 at 10:14 · in 6d 12h")
        XCTAssertEqual(resetLabel(now: now, at: at(2027, 1, 2, 20, 31), timeZone: seoul), "Resets Jan 2 at 20:31 · in 22h 17m")
        XCTAssertEqual(resetLabel(now: at(2027, 1, 1, 20, 31), at: at(2027, 1, 2, 20, 31), timeZone: seoul), "Resets Jan 2 at 20:31 · in 1d")
        // Dec 30 2026 to Jan 2 2027 crosses a year, so the year is shown.
        XCTAssertEqual(resetLabel(now: at(2026, 12, 30, 10, 0), at: at(2027, 1, 2, 9, 0), timeZone: seoul), "Resets Jan 2, 2027 at 09:00 · in 2d 23h")
        XCTAssertEqual(resetLabel(now: at(2027, 12, 31, 9, 0), at: at(2028, 1, 1, 9, 0), timeZone: seoul), "Resets Jan 1, 2028 at 09:00 · in 1d")
    }

    func testResetLabelPastTimeSaysResetting() {
        let now = at(2027, 1, 1, 20, 31)
        XCTAssertEqual(resetLabel(now: now, at: now - 60_000, timeZone: seoul), "Resets 20:30 · Resetting…")
        XCTAssertEqual(resetLabel(now: now, at: now, timeZone: seoul), "Resets 20:31 · Resetting…")
    }

    func testResetLabelUsesTheGivenTimeZone() {
        let utc = TimeZone(identifier: "UTC")!
        // 22:00 in Seoul is 13:00 UTC on the same day.
        XCTAssertEqual(resetLabel(now: at(2027, 1, 1, 20, 31), at: at(2027, 1, 1, 22, 0), timeZone: utc), "Resets 13:00 · in 1h 29m")
    }

    func testDecodesWireShapeAndBuildsCards() throws {
        let body = """
        {"time":1,"providers":[
          {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":1,
           "limits":[{"name":"5-hour","used_percent":96.0,"resets_at":\(now + 3_600_000)},{"name":"Weekly","used_percent":23.4,"resets_at":null}]},
          {"engine":"codex","ok":false,"error":"로그인이 필요합니다.","plan":null,"fetched":1,"limits":[]},
          {"engine":"other","ok":true,"error":null,"plan":"Premium","fetched":1,"limits":[{"name":"주간 · Opus","used_percent":150,"resets_at":null}]}
        ]}
        """
        let response = try JSONDecoder().decode(UsageResponse.self, from: Data(body.utf8))
        let cards = usageCards(response)
        // An engine this app does not know keeps its wire name and gets no engine colour or bar.
        XCTAssertEqual(cards.map(\.engine), [.claude, .codex, nil])
        XCTAssertEqual(cards[2].name, "other")
        XCTAssertEqual(cards[0].rows[0].percentText, "96% used")
        XCTAssertEqual(cards[0].rows[0].level, .danger)
        XCTAssertEqual(cards[0].rows[0].resetsAt, now + 3_600_000)
        XCTAssertNil(cards[0].rows[1].resetsAt)
        XCTAssertEqual(cards[0].rows[0].name, "5-hour")
        XCTAssertEqual(cards[2].rows[0].name, "Weekly · Opus")
        XCTAssertEqual(cards[1].error, "Login required.")
        XCTAssertTrue(cards[1].rows.isEmpty)
        XCTAssertEqual(cards[2].plan, "Premium")
        XCTAssertEqual(cards[2].rows[0].percent, 100)
    }

    func testUsageBarsHaveOneEntryPerEngine() throws {
        let response = try JSONDecoder().decode(UsageResponse.self, from: Data(#"""
        {"providers":[{"engine":"claude","ok":true,"limits":[{"name":"Weekly","used_percent":10}]},
                      {"engine":"codex","ok":false,"error":"x","limits":[]},
                      {"engine":"other","ok":true,"limits":[{"name":"Weekly","used_percent":61}]}]}
        """#.utf8))
        XCTAssertEqual(usageBars(response), [UsageBar(engine: .claude, percent: 10), UsageBar(engine: .codex, percent: nil)])
        XCTAssertEqual(placeholderBars(), [UsageBar(engine: .claude, percent: nil), UsageBar(engine: .codex, percent: nil)])
    }

    func testFailuresBecomeStates() {
        XCTAssertEqual(usageFailure(APIError(status: 404, message: "없음")), .old)
        XCTAssertEqual(usageFailure(URLError(.cannotConnectToHost)), .offline)
        XCTAssertEqual(usageFailure(APIError(status: 401, message: "거부")), .failed("거부"))
    }
}
