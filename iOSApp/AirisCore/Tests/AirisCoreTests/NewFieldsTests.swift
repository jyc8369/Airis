import XCTest
@testable import AirisCore

final class NewFieldsTests: XCTestCase {
    func testOldServerConversationStillDecodes() throws {
        let old = #"{"id":3,"title":"옛날","engine":"codex","state":"idle","updated":5}"#
        let c = try JSONDecoder().decode(Conversation.self, from: Data(old.utf8))
        XCTAssertFalse(c.archived)
        XCTAssertNil(c.context)
    }

    func testNewFieldsDecode() throws {
        let body = #"""
        {"id":1,"title":"디자인","engine":"claude","state":"idle","updated":9,"archived":true,
         "context":{"used":84000,"window":200000,"model":"opus","compactions":2,"updated":7,
                    "parts":[{"name":"Conversation","tokens":48000},{"name":"File","tokens":24000}]}}
        """#
        let c = try JSONDecoder().decode(Conversation.self, from: Data(body.utf8))
        XCTAssertTrue(c.archived)
        XCTAssertEqual(c.context?.percent, 42)
        XCTAssertEqual(c.context?.remaining, 116_000)
        XCTAssertEqual(c.context?.parts.map(\.name), ["Conversation", "File"])
        XCTAssertEqual(c.context?.compactions, 2)
    }

    func testContextWithoutWindowHasNoPercent() throws {
        let body = #"{"used":500,"window":null,"model":null,"compactions":0,"updated":1,"parts":[]}"#
        let u = try JSONDecoder().decode(ContextUsage.self, from: Data(body.utf8))
        XCTAssertNil(u.percent)
        XCTAssertNil(u.remaining)
    }

    func testContextLevels() {
        XCTAssertEqual(ContextLevel(percent: 69.9), .normal)
        XCTAssertEqual(ContextLevel(percent: 70), .warn)
        XCTAssertEqual(ContextLevel(percent: 89.9), .warn)
        XCTAssertEqual(ContextLevel(percent: 90), .danger)
        XCTAssertEqual(ContextLevel(percent: nil), .normal)
    }

    func testEntryAttachments() throws {
        let with = #"{"seq":2,"role":"user","engine":"claude","text":"봐 줘","attachments":[{"name":"캡처.png","size":1024}]}"#
        let e = try JSONDecoder().decode(Entry.self, from: Data(with.utf8))
        XCTAssertEqual(e.attachments, [Attachment(name: "캡처.png", size: 1024)])
        let without = #"{"seq":1,"role":"user","engine":"claude","text":"hi"}"#
        XCTAssertEqual(try JSONDecoder().decode(Entry.self, from: Data(without.utf8)).attachments, [])
    }

    func testAttachmentLimits() {
        XCTAssertNil(attachmentProblem(count: 10, bytes: [1, maxAttachmentBytes]))
        XCTAssertNotNil(attachmentProblem(count: 11, bytes: []))
        XCTAssertNotNil(attachmentProblem(count: 1, bytes: [maxAttachmentBytes + 1]))
    }

    func testQueryNameIsPercentEncoded() {
        XCTAssertEqual(attachmentQueryName("a b&c.png"), "a%20b%26c.png")
        XCTAssertEqual(attachmentQueryName("사진.jpg"), "%EC%82%AC%EC%A7%84.jpg")
    }

    func testUsageBarsTakeTheLargestLimit() throws {
        let body = """
        {"providers":[
          {"engine":"claude","ok":true,"limits":[{"name":"5-hour","used_percent":94},{"name":"Weekly","used_percent":23}]},
          {"engine":"codex","ok":false,"error":"로그인이 필요합니다.","limits":[]},
          {"engine":"grok","ok":true,"limits":[{"name":"Weekly","used_percent":61.3}]}
        ]}
        """
        let bars = usageBars(try JSONDecoder().decode(UsageResponse.self, from: Data(body.utf8)))
        XCTAssertEqual(bars, [UsageBar(engine: .claude, percent: 94), UsageBar(engine: .codex, percent: nil),
                              UsageBar(engine: .grok, percent: 61.3)])
    }

    func testAttachmentIdDecodesAndOldEntriesStillWork() throws {
        let body = #"{"seq":3,"role":"user","engine":"claude","text":"","attachments":[{"id":"f7","name":"회의록.pdf","size":2310}]}"#
        let e = try JSONDecoder().decode(Entry.self, from: Data(body.utf8))
        XCTAssertEqual(e.attachments, [Attachment(id: "f7", name: "회의록.pdf", size: 2310)])
        XCTAssertNil(Attachment(name: "a.png", size: 1).id)
    }

    func testAttachmentKindAndExtension() {
        XCTAssertEqual(attachmentKind("사진.JPG"), .image)
        XCTAssertEqual(attachmentKind("scan.heic"), .image)
        XCTAssertEqual(attachmentKind("회의록.pdf"), .pdf)
        XCTAssertEqual(attachmentKind("data.csv"), .other)
        XCTAssertEqual(attachmentKind("README"), .other)
        XCTAssertEqual(attachmentExtension("회의록.pdf"), "PDF")
        XCTAssertEqual(attachmentExtension("README"), "File")
    }

    func testAgentsDecodeAndCount() throws {
        let body = #"{"id":1,"title":"조사","engine":"claude","state":"running","updated":1,"agents":[{"id":"a1","title":"자료 조사","state":"running","started":1000,"ended":null,"status":"문서 3개 읽는 중"},{"id":"a2","title":"요약","state":"done","started":1000,"ended":4000},{"id":"a3","title":"새 상태","state":"paused","started":0}]}"#
        let c = try JSONDecoder().decode(Conversation.self, from: Data(body.utf8))
        XCTAssertEqual(c.agents.count, 3)
        XCTAssertEqual(c.runningAgents, 1)
        XCTAssertEqual(c.agents[0].status, "문서 3개 읽는 중")
        XCTAssertEqual(c.agents[2].state, .done)
        XCTAssertEqual(c.agents[0].elapsed(now: 61_000), 60)
        XCTAssertEqual(c.agents[1].elapsed(now: 99_000), 3)
        let old = try JSONDecoder().decode(Conversation.self, from: Data(#"{"id":2,"engine":"codex"}"#.utf8))
        XCTAssertEqual(old.agents, [])
        XCTAssertEqual(old.runningAgents, 0)
    }
}
