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

    func testModelsAndListsSkipUnknown() throws {
        let models = try parseModels(Data(#"{"claude":[{"id":"opus","label":"Opus","efforts":["low"]}],"codex":[],"new":[{"id":"x"}]}"#.utf8))
        XCTAssertEqual(models[.claude], [ModelOption(id: "opus", label: "Opus", efforts: ["low"])])
        XCTAssertEqual(models[.codex], [])
        XCTAssertNil(models[.grok])
        let list = try JSONDecoder().decode(Lossy<Conversation>.self, from: Data(
            #"[{"id":1,"engine":"claude","title":"a","model":null,"effort":null,"state":"running","updated":5},{"id":2,"engine":"other"},{"id":3,"engine":"grok","state":"odd"}]"#.utf8))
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
}
