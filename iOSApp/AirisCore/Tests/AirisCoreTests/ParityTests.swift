import XCTest
@testable import AirisCore

final class ParityTests: XCTestCase {
    func testQuoteMessage() {
        let quotes = [ChatQuote(text: "one\n\ntwo", source: "Note", comment: " why? ")]
        XCTAssertEqual(composeMessage(quotes, "go"), "> one\n>\n> two\n>\n> — Note\n\nwhy?\n\ngo")
        XCTAssertEqual(composeMessage([ChatQuote(text: "a")], ""), "> a")
    }

    func testSlashSuggestions() {
        XCTAssertEqual(slashSuggestions("/", engine: .claude, running: false), ["btw", "fork", "compact"])
        XCTAssertEqual(slashSuggestions("/f", engine: .codex, running: false), ["fork"])
        XCTAssertEqual(slashSuggestions("/c", engine: .claude, running: true), [])
        XCTAssertEqual(slashSuggestions("/btw x", engine: .claude, running: false), [])
        XCTAssertEqual(slashSuggestions("hi", engine: .claude, running: false), [])
    }

    func testQueueAndWorkFields() throws {
        let c = try JSONDecoder().decode(Conversation.self, from: Data(
            #"{"id":1,"engine":"claude","queued":[{"id":"q","text":"later","attachments":[],"created":1}],"queue_paused":true}"#.utf8))
        XCTAssertEqual(c.queued.map(\.text), ["later"])
        XCTAssertTrue(c.queuePaused)
        let e = try JSONDecoder().decode(Entry.self, from: Data(
            #"{"seq":1,"role":"assistant","engine":"claude","work":[{"id":"w","kind":"command","title":"ls","at":1,"text_offset":0}],"work_dropped":2}"#.utf8))
        XCTAssertEqual(workSummary(e.work, dropped: e.workDropped), "Ran 1 command · 3 activities")
    }

    func testWorkEventsFollowTheReply() throws {
        let event = try XCTUnwrap(parseEvent(#"{"n":2,"id":1,"type":"work","index":0,"item":{"id":"w","kind":"edit","title":"a.swift","added":2,"removed":1}}"#))
        var chat = ChatState(id: 1)
        chat.load(Snapshot(info: Conversation(id: 1, engine: .claude, state: .running), cursor: 1), now: 5)
        chat.apply(event, now: 5)
        XCTAssertEqual(chat.work[0]?.line, "a.swift +2 −1")
        chat.apply(ServerEvent(n: 3, id: 1, body: .done(Done())), now: 6)
        XCTAssertTrue(chat.work.isEmpty)
    }

    func testDashboard() throws {
        let board = try JSONDecoder().decode(Dashboard.self, from: Data(#"""
        {"id":"d","title":"D","rev":2,"blocks":{
          "b":{"title":"Speed","kind":"line","x":0,"y":2,"w":6,"h":2,"stale_after_ms":1000,"value":[[1,2],[2,3.5]],"updated_at":100,"error":null,"stale":false},
          "a":{"title":"Rows","kind":"table","x":0,"y":0,"w":6,"h":2,"value":[["x",1,true]],"updated_at":null,"error":"bad","stale":true}}}
        """#.utf8))
        XCTAssertEqual(board.ordered.map(\.id), ["a", "b"])
        XCTAssertEqual(board.blocks["a"]?.table, [["x", "1", "true"]])
        XCTAssertEqual(board.blocks["b"]?.points, [2, 3.5])
        XCTAssertEqual(board.blocks["b"]?.isStale(now: 500), false)
        XCTAssertEqual(board.blocks["b"]?.isStale(now: 1100), true)
    }
}
