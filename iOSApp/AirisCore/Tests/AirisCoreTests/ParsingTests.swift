import XCTest
@testable import AirisCore

final class ParsingTests: XCTestCase {
    func testSSESplitAnywhereKeepsKorean() {
        let wire = Array(": ping\n\ndata: {\"n\":1,\"id\":2,\"type\":\"text\",\"text\":\"한글 조각\"}\r\n\r\ndata:a\ndata: b\n\n".utf8)
        for cut in 0...wire.count {
            var parser = SSEParser()
            var out = parser.feed(wire[..<cut])
            out += parser.feed(wire[cut...])
            XCTAssertEqual(out.count, 2, "cut \(cut)")
            XCTAssertEqual(parseEvent(out[0]), ServerEvent(n: 1, id: 2, body: .text("한글 조각")))
            XCTAssertEqual(out[1], "a\nb")
        }
    }

    func testEvents() {
        XCTAssertEqual(parseEvent(#"{"n":0,"id":0,"type":"reset"}"#)?.body, .reset)
        XCTAssertNil(parseEvent(#"{"n":1,"id":1,"type":"something_new"}"#))
        XCTAssertNil(parseEvent("not json"))
        let done = parseEvent(#"{"n":5,"id":1,"type":"done","done":{"ok":false,"text":"","stopped":false,"error":"로그인이 필요합니다.","model":null,"effort":null,"thinking":null,"context":null}}"#)
        guard case .done(let d) = done?.body else { return XCTFail() }
        XCTAssertEqual(d.error, "로그인이 필요합니다.")
        XCTAssertEqual(d.ok, false)
    }

    func testAssistantAttachmentsInHistoryAndMessageEvent() throws {
        let entry = #"{"seq":2,"role":"assistant","engine":"codex","text":"","ok":false,"stopped":true,"attachments":[{"id":"a1","name":"reply.png","size":42},{"id":"a2","name":"report.pdf","size":123}]}"#
        let snapshot = #"{"info":{"id":1,"engine":"codex","state":"idle"},"entries":["# + entry + #"],"partial":"","cursor":1}"#
        let history = try JSONDecoder().decode(Snapshot.self, from: Data(snapshot.utf8))
        let expected = [
            Attachment(id: "a1", name: "reply.png", size: 42),
            Attachment(id: "a2", name: "report.pdf", size: 123),
        ]
        XCTAssertEqual(history.entries.first?.attachments, expected)
        var chat = ChatState(id: 1)
        chat.load(Snapshot(info: history.info), now: 0)
        let message = #"{"n":1,"id":1,"type":"message","entry":"# + entry + "}"
        let event = try XCTUnwrap(parseEvent(message))
        chat.apply(event, now: 0)
        XCTAssertEqual(chat.entries.first?.attachments, expected)
        XCTAssertEqual(chat.entries.first?.text, "")
        XCTAssertEqual(chat.entries.first?.stopped, true)
    }

    func testModelsAndListsSkipUnknown() throws {
        let models = try parseModels(Data(#"{"claude":[{"id":"opus","label":"Opus","efforts":["low"]}],"codex":[],"new":[{"id":"x"}]}"#.utf8))
        XCTAssertEqual(models[.claude], [ModelOption(id: "opus", label: "Opus", efforts: ["low"])])
        XCTAssertEqual(models[.codex], [])
        let list = try JSONDecoder().decode(Lossy<Conversation>.self, from: Data(
            #"[{"id":1,"engine":"claude","title":"a","model":null,"effort":null,"state":"running","updated":5},{"id":2,"engine":"other"},{"id":3,"engine":"codex","state":"odd"}]"#.utf8))
        XCTAssertEqual(list.values.map(\.id), [1, 3])
        XCTAssertEqual(list.values[1].state, .idle)
    }

    func testMarkdownBlocks() {
        let blocks = parseMarkdown("## 답 ##\n\n첫 줄\n둘째 줄\n- 하나\n  2. 둘\n\n> 인용\n> 계속\n---\n```sh\necho hi\n```\n| a | b |\n|---|--:|\n| 1 \\| 2 |\n\n```\n열린 코드")
        XCTAssertEqual(blocks, [
            .heading(level: 2, text: "답"), .paragraph("첫 줄\n둘째 줄"),
            .item(marker: "•", depth: 0, text: "하나"), .item(marker: "2.", depth: 1, text: "둘"),
            .quote("인용\n계속"), .rule, .code(language: "sh", code: "echo hi"),
            .table(header: ["a", "b"], rows: [["1 | 2", ""]]), .code(language: "", code: "열린 코드"),
        ])
    }

    func testMarkdownInline() {
        XCTAssertEqual(parseInline("**굵게** `a*b` a_b_c [x](https://example.com) [y](file:///etc) https://example.com."), [
            Span(text: "굵게", bold: true), Span(text: " "), Span(text: "a*b", code: true), Span(text: " a_b_c "),
            Span(text: "x", link: "https://example.com"), Span(text: " "), Span(text: "y"), Span(text: " "),
            Span(text: "https://example.com", link: "https://example.com"), Span(text: "."),
        ])
    }

    func testCJKEmphasisNextToHangul() {
        // CommonMark needs a space or punctuation beside the delimiter; Korean text usually has neither.
        XCTAssertEqual(parseInline("**고쳤습니다.**라고"), [Span(text: "고쳤습니다.", bold: true), Span(text: "라고")])
        XCTAssertEqual(parseInline("**\"인용\"**는"), [Span(text: "\"인용\"", bold: true), Span(text: "는")])
        XCTAssertEqual(parseInline("**값(3)**을"), [Span(text: "값(3)", bold: true), Span(text: "을")])
        XCTAssertEqual(parseInline("*강조*이다"), [Span(text: "강조", italic: true), Span(text: "이다")])
        XCTAssertEqual(parseInline("가*나*다"), [Span(text: "가"), Span(text: "나", italic: true), Span(text: "다")])
        XCTAssertEqual(parseInline("~~취소~~됨"), [Span(text: "취소", strike: true), Span(text: "됨")])
    }

    func testCJKUnderscoreBold() {
        XCTAssertEqual(parseInline("__고쳤습니다.__라고"), [Span(text: "고쳤습니다.", bold: true), Span(text: "라고")])
        XCTAssertEqual(parseInline("가__나__다"), [Span(text: "가"), Span(text: "나", bold: true), Span(text: "다")])
        XCTAssertEqual(parseInline("이것은 __굵게__ 입니다."), [Span(text: "이것은 "), Span(text: "굵게", bold: true), Span(text: " 입니다.")])
    }

    func testNonCJKUnderscoreAndAsteriskStayLiteral() {
        // Identifiers and arithmetic are not emphasis unless CJK text is inside the pair.
        for plain in ["__init__", "a__b__c", "__init__ 한글", "a_b_c", "2*3*4", "x*y"] {
            XCTAssertEqual(parseInline(plain), [Span(text: plain)], plain)
        }
    }
}
