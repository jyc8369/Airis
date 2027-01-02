import XCTest
@testable import AirisCore

final class ReducerTests: XCTestCase {
    private func info(_ state: RunState = .running, engine: Engine = .claude) -> Conversation {
        Conversation(id: 1, engine: engine, state: state)
    }

    func testEventsAreHeldUntilTheSnapshotAndDeduplicated() {
        var chat = ChatState(id: 1)
        chat.apply(ServerEvent(n: 5, id: 1, body: .text("old")), now: 0)
        chat.apply(ServerEvent(n: 11, id: 1, body: .text("new")), now: 0)
        chat.apply(ServerEvent(n: 12, id: 2, body: .text("other")), now: 0)
        chat.load(Snapshot(info: info(), partial: "base-", cursor: 10), now: 0)
        XCTAssertEqual(chat.partial, "base-new")
        chat.apply(ServerEvent(n: 10, id: 1, body: .text("dup")), now: 0)
        XCTAssertEqual(chat.partial, "base-new")
    }

    func testCursorIsReplacedAfterServerRestart() {
        var chat = ChatState(id: 1)
        chat.load(Snapshot(info: info(), cursor: 100), now: 0)
        chat.startLoading()
        chat.load(Snapshot(info: info(), cursor: 2), now: 0)
        chat.apply(ServerEvent(n: 3, id: 1, body: .text("a")), now: 0)
        XCTAssertEqual(chat.partial, "a")
    }

    func testAnswerReplacesStreamAndDoneEndsTheTurn() {
        var chat = ChatState(id: 1)
        chat.load(Snapshot(info: info(), entries: [Entry(seq: 1, role: .user, engine: .claude, time: 50)]), now: 100)
        XCTAssertEqual(chat.runningSince, 50)
        chat.apply(ServerEvent(n: 1, id: 1, body: .status("생각 중")), now: 100)
        chat.apply(ServerEvent(n: 2, id: 1, body: .text("답")), now: 100)
        chat.apply(ServerEvent(n: 3, id: 1, body: .message(Entry(seq: 2, role: .assistant, engine: .claude, text: "답"))), now: 100)
        chat.apply(ServerEvent(n: 4, id: 1, body: .done(Done(model: "m", context: 10))), now: 100)
        XCTAssertEqual(chat.entries.map(\.seq), [1, 2])
        XCTAssertEqual(chat.partial, "")
        XCTAssertEqual(chat.statuses, [])
        XCTAssertNil(chat.runningSince)
        XCTAssertEqual(chat.context, 10)
        chat.apply(ServerEvent(n: 5, id: 1, body: .changed(info(.idle, engine: .codex))), now: 100)
        XCTAssertNil(chat.model)
        XCTAssertNil(chat.context)
        XCTAssertFalse(chat.running)
    }

    func testList() {
        var list = [Conversation(id: 1, engine: .claude, updated: 1)]
        list.apply(ServerEvent(n: 1, id: 2, body: .changed(Conversation(id: 2, engine: .codex, state: .running, updated: 2))))
        XCTAssertEqual(list.map(\.id), [2, 1])
        XCTAssertEqual(list.activeIDs, [2])
        list.apply(ServerEvent(n: 2, id: 2, body: .done(Done())))
        XCTAssertEqual(finished([2, 9], in: list).map(\.id), [2])
        list.apply(ServerEvent(n: 3, id: 2, body: .deleted))
        XCTAssertEqual(list.map(\.id), [1])
    }

    func testNotice() {
        let c = Conversation(id: 1, title: "제목", engine: .claude)
        XCTAssertEqual(finishedNotice(c, Done(ok: false, error: "한도")).title, "Task failed")
        XCTAssertEqual(finishedNotice(c, Done(ok: false, error: "한도")).body, "제목\n한도")
        XCTAssertEqual(finishedNotice(c, nil).body, "제목")
    }
}
