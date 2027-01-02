import XCTest
@testable import AirisCore

final class EngineOfferTests: XCTestCase {

    func testBeforeTheModelsListOnlyClaudeAndCodexAreOffered() {
        XCTAssertEqual(offeredEngines([:]), [.claude, .codex])
    }

    func testGrokIsOfferedOnlyWhenTheServerListsIt() throws {
        let without = try parseModels(Data(#"{"claude":[{"id":"opus","label":"Opus"}],"codex":[]}"#.utf8))
        XCTAssertEqual(offeredEngines(without), [.claude, .codex])
        let with = try parseModels(Data(#"{"claude":[],"codex":[],"grok":[{"id":"g1","label":"G1"}]}"#.utf8))
        XCTAssertEqual(offeredEngines(with), [.claude, .codex, .grok])
    }

    func testDefaultEngineFallsBackFromGrokToClaude() {
        XCTAssertEqual(defaultEngine(saved: .grok, offered: [.claude, .codex, .grok]), .grok)
        XCTAssertEqual(defaultEngine(saved: .grok, offered: [.claude, .codex]), .claude)
        XCTAssertEqual(defaultEngine(saved: .grok, offered: [.codex]), .codex)
        XCTAssertEqual(defaultEngine(saved: .claude, offered: [.claude, .codex]), .claude)
    }

    func testUsageBarsFollowTheEnginesTheServerReports() throws {
        let withoutGrok = try JSONDecoder().decode(UsageResponse.self, from: Data(#"""
        {"providers":[{"engine":"claude","ok":true,"limits":[{"name":"Weekly","used_percent":10}]},
                      {"engine":"codex","ok":false,"error":"x","limits":[]}]}
        """#.utf8))
        XCTAssertEqual(usageBars(withoutGrok), [UsageBar(engine: .claude, percent: 10), UsageBar(engine: .codex, percent: nil)])
        XCTAssertEqual(placeholderBars(), [UsageBar(engine: .claude, percent: nil), UsageBar(engine: .codex, percent: nil)])
    }
}
