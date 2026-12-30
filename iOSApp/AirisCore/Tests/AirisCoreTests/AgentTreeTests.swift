import XCTest
@testable import AirisCore

final class AgentTreeTests: XCTestCase {
    private func agent(_ id: String, parent: String?, state: Agent.State = .running) -> Agent {
        Agent(id: id, title: id, state: state, started: 0, ended: nil, status: nil, parent: parent)
    }

    func testOldServerWithoutParentsIsFlatUnderRoot() throws {
        let body = #"{"id":1,"engine":"claude","agents":[{"id":"a","title":"A","state":"running","started":0},{"id":"b","title":"B","state":"done","started":0,"ended":5}]}"#
        let c = try JSONDecoder().decode(Conversation.self, from: Data(body.utf8))
        XCTAssertNil(c.agents[0].parent)
        XCTAssertNil(c.agents[0].model)
        let tree = AgentTree.build(c.agents)
        XCTAssertEqual(tree.rows.map(\.agent.id), ["a", "b"])
        XCTAssertEqual(tree.rows.map(\.level), [1, 1])
        XCTAssertEqual(tree.rows.map(\.isLast), [false, true])
        XCTAssertEqual(tree.rows.map(\.column), [1, 1])
        XCTAssertEqual(tree.total, 2)
        XCTAssertEqual(tree.running, 1)
        XCTAssertEqual(tree.done, 1)
        XCTAssertEqual(tree.failed, 0)
        XCTAssertTrue(tree.rows[0].guides.isEmpty)
    }

    func testNestedTreeOrderAndGuides() throws {
        // root -> a -> (a1, a2); root -> b
        let agents = [
            agent("a", parent: nil),
            agent("a1", parent: "a"),
            agent("a2", parent: "a", state: .done),
            agent("b", parent: nil, state: .failed),
        ]
        let tree = AgentTree.build(agents)
        XCTAssertEqual(tree.rows.map(\.agent.id), ["a", "a1", "a2", "b"])
        XCTAssertEqual(tree.rows.map(\.level), [1, 2, 2, 1])
        XCTAssertEqual(tree.rows.map(\.parentID), [nil, "a", "a", nil])
        XCTAssertEqual(tree.rows.map(\.isLast), [false, false, true, true])
        // a1 sits under a, which has a sibling (b) below: one guide owned by the root.
        XCTAssertEqual(tree.rows[1].guides, [AgentTree.Guide(owner: 0, running: true)])
        // a2 is the last child of a, and a is not the last root child, so the guide is still there.
        XCTAssertEqual(tree.rows[2].guides, [AgentTree.Guide(owner: 0, running: true)])
        XCTAssertTrue(tree.rows[3].guides.isEmpty)
        XCTAssertEqual(tree.children(of: "a").map(\.id), ["a1", "a2"])
        XCTAssertEqual(tree.parent(of: tree.rows[1])?.id, "a")
        XCTAssertNil(tree.parent(of: tree.rows[0]))
        XCTAssertEqual(tree.failed, 1)
        XCTAssertEqual(tree.done, 1)
    }

    func testUnknownAndSelfParentsGoUnderRoot() {
        let tree = AgentTree.build([
            agent("x", parent: "missing"),
            agent("y", parent: "y"),
            agent("z", parent: ""),
        ])
        XCTAssertEqual(tree.rows.map(\.level), [1, 1, 1])
        XCTAssertEqual(tree.rootIDs, ["x", "y", "z"])
    }

    func testCycleIsAttachedToRootAndTerminates() {
        // p -> q -> p is a cycle; c hangs under q but its chain never reaches the root.
        let tree = AgentTree.build([
            agent("p", parent: "q"),
            agent("q", parent: "p"),
            agent("c", parent: "q"),
            agent("ok", parent: nil),
            agent("kid", parent: "ok"),
        ])
        XCTAssertEqual(tree.rows.count, 5)
        XCTAssertEqual(Set(tree.rows.map(\.agent.id)), ["p", "q", "c", "ok", "kid"])
        XCTAssertNil(tree.rows.first { $0.agent.id == "p" }?.parentID)
        XCTAssertEqual(tree.rows.first { $0.agent.id == "kid" }?.level, 2)
    }

    func testLongCycleDoesNotHang() {
        var agents: [Agent] = []
        for i in 0..<50 {
            agents.append(agent("n\(i)", parent: "n\((i + 1) % 50)"))
        }
        let tree = AgentTree.build(agents)
        XCTAssertEqual(tree.rows.count, 50)
    }

    func testDuplicateIdsKeepFirst() {
        let tree = AgentTree.build([
            Agent(id: "d", title: "first", state: .running),
            Agent(id: "d", title: "second", state: .done),
        ])
        XCTAssertEqual(tree.rows.count, 1)
        XCTAssertEqual(tree.rows[0].agent.title, "first")
    }

    func testDeepNestingCapsColumnButKeepsRows() {
        var agents: [Agent] = []
        var parent: String? = nil
        for i in 0..<8 {
            agents.append(agent("l\(i)", parent: parent))
            parent = "l\(i)"
        }
        let tree = AgentTree.build(agents)
        XCTAssertEqual(tree.rows.map(\.level), Array(1...8))
        XCTAssertEqual(tree.rows.map(\.column), [1, 2, 3, 3, 3, 3, 3, 3])
        XCTAssertEqual(tree.rows.last?.guides.count, 0)
        XCTAssertEqual(tree.rows[7].guides.count, 0)
    }

    func testEmptyList() {
        let tree = AgentTree.build([])
        XCTAssertTrue(tree.rows.isEmpty)
        XCTAssertEqual(tree.total, 0)
    }

    func testModelAndParentDecode() throws {
        let body = #"{"id":"a1","title":"조사","state":"running","started":1000,"parent":"root2","model":"haiku"}"#
        let a = try JSONDecoder().decode(Agent.self, from: Data(body.utf8))
        XCTAssertEqual(a.parent, "root2")
        XCTAssertEqual(a.model, "haiku")
    }
}
