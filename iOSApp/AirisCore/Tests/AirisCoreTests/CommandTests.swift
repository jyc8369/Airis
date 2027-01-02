import XCTest
@testable import AirisCore

final class CommandTests: XCTestCase {
    func testSlashCommands() {
        XCTAssertEqual(parseSlash("/btw"), .btw(""))
        XCTAssertEqual(parseSlash("/btw 이거 뭐야?"), .btw("이거 뭐야?"))
        XCTAssertEqual(parseSlash("/btw\n두 줄\n질문"), .btw("두 줄\n질문"))
        XCTAssertEqual(parseSlash("/fork"), .fork(""))
        XCTAssertEqual(parseSlash("/fork  다음 단계"), .fork("다음 단계"))
    }

    func testOtherTextIsNotACommand() {
        XCTAssertNil(parseSlash("/compact"))
        XCTAssertNil(parseSlash("/btwx hi"))
        XCTAssertNil(parseSlash("/BTW hi"))
        XCTAssertNil(parseSlash("/btw!hi"))
        XCTAssertNil(parseSlash("btw hi"))
        XCTAssertNil(parseSlash("/"))
        XCTAssertNil(parseSlash(""))
    }

    func testCompactOnlyForClaudeWhenIdle() {
        XCTAssertTrue(canCompact(.claude, running: false))
        XCTAssertFalse(canCompact(.claude, running: true))
        XCTAssertFalse(canCompact(.codex, running: false))
        XCTAssertFalse(canCompact(.grok, running: false))
    }

    func testTabTitleIsCutAtSixteenCharacters() {
        var chats = SideChats()
        let tab = chats.newTab()
        XCTAssertEqual(chats.active?.title, "New side chat")
        _ = chats.ask("  a   b\n c  ")
        XCTAssertEqual(chats.tabs.first { $0.id == tab }?.title, "a b c")
        XCTAssertEqual(chats.tabs.first { $0.id == tab }?.title, "a b c")
        var long = SideChats()
        _ = long.ask("0123456789abcdefXYZ")
        XCTAssertEqual(long.active?.title, "0123456789abcdef…")
    }

    func testAskSettleAndHistory() {
        var chats = SideChats()
        let (tab, first) = chats.ask("첫 질문")
        chats.settle(tab: tab, turn: first, answer: "첫 답", error: nil)
        let (_, failed) = chats.ask("실패")
        chats.settle(tab: tab, turn: failed, answer: nil, error: "busy")
        _ = chats.ask("대기 중")
        XCTAssertEqual(chats.history(tab: tab), [SideExchange(question: "첫 질문", answer: "첫 답")])
        XCTAssertEqual(chats.tabs.first?.turns.count, 3)
        XCTAssertEqual(chats.tabs.first?.turns[1].error, "busy")
    }

    func testCloseSelectsNextThenPrevious() {
        var chats = SideChats()
        let a = chats.newTab()
        let b = chats.newTab()
        let c = chats.newTab()
        chats.select(a)
        chats.close(a)
        XCTAssertEqual(chats.activeID, b)
        chats.select(c)
        chats.close(c)
        XCTAssertEqual(chats.activeID, b)
        chats.close(b)
        XCTAssertNil(chats.activeID)
        XCTAssertTrue(chats.tabs.isEmpty)
    }

    func testHistoryOfUnknownTabIsEmpty() {
        XCTAssertEqual(SideChats().history(tab: 9), [])
    }
}
