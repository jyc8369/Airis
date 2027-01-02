import Foundation

public struct DelegateJob: Decodable, Sendable, Identifiable {
    public let id: String
    public let task_id: String
    public let agent: String
    public let state: String
    public let created: Int64

    public func elapsed(now: Date) -> String {
        let seconds = max(0, Int(now.timeIntervalSince1970 - Double(created) / 1000))
        return seconds < 60 ? "\(seconds)s" : "\(seconds / 60)m \(seconds % 60)s"
    }
}

public struct DelegateResponse: Decodable, Sendable {
    public let available: Bool
    public let jobs: [DelegateJob]

    public var active: [DelegateJob] {
        available ? jobs.filter { $0.state == "running" || $0.state == "queued" } : []
    }
}

public func delegateSummary(_ jobs: [DelegateJob]) -> String {
    let running = jobs.filter { $0.state == "running" }.count
    let queued = jobs.filter { $0.state == "queued" }.count
    return [running > 0 ? (running == 1 ? "1 agent running" : "\(running) agents running") : nil,
            queued > 0 ? "\(queued) queued" : nil].compactMap { $0 }.joined(separator: " · ")
}
