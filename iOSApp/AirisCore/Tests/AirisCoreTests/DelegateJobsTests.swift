import Foundation
import XCTest
@testable import AirisCore

final class DelegateJobsTests: XCTestCase {
    func testActiveJobs() throws {
        let wire = """
        {"available":true,"jobs":[
          {"id":"1","task_id":"build","agent":"codex","state":"running","created":1000,"updated":2000},
          {"id":"2","task_id":"review","agent":"claude","state":"queued","created":2000},
          {"id":"3","task_id":"done","agent":"codex","state":"succeeded","created":0}]}
        """
        let decoder = JSONDecoder()
        let jobs = try decoder.decode(DelegateResponse.self, from: Data(wire.utf8)).active
        XCTAssertEqual(jobs.map(\.task_id), ["build", "review"])
        XCTAssertEqual(delegateSummary(jobs), "1 agent running · 1 queued")
        XCTAssertEqual(jobs[0].elapsed(now: Date(timeIntervalSince1970: 66)), "1m 5s")
        let unavailable = wire.replacingOccurrences(of: "true", with: "false")
        XCTAssertTrue(try decoder.decode(DelegateResponse.self, from: Data(unavailable.utf8)).active.isEmpty)
        XCTAssertEqual(delegateSummary([]), "")
    }
}
