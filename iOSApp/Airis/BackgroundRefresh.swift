import AirisCore
import BackgroundTasks
import Foundation

/// A later look for turns that outlived the background time. iOS decides if and when this runs.
@MainActor
enum BackgroundRefresh {
    nonisolated static let identifier = "jyc8369.airis.app.refresh"
    private static let key = "watched-conversations"

    /// Ids of conversations that were working when last seen. Ids only; no content is stored.
    static var watched: Set<Int> {
        get { Set(UserDefaults.standard.array(forKey: key) as? [Int] ?? []) }
        set { UserDefaults.standard.set(Array(newValue), forKey: key) }
    }

    static func schedule() {
        let request = BGAppRefreshTaskRequest(identifier: identifier)
        request.earliestBeginDate = Date(timeIntervalSinceNow: 60)
        // Fails in the simulator and when background refresh is off; there is nothing to do then.
        try? BGTaskScheduler.shared.submit(request)
    }

    static func cancel() {
        BGTaskScheduler.shared.cancel(taskRequestWithIdentifier: identifier)
    }

    static func run() async {
        let ids = watched
        guard !ids.isEmpty, let config = Settings().config() else { return }
        if let list = try? await RelayClient(config).list() {
            for conversation in finished(ids, in: list) { Notifications.finished(conversation, nil) }
            watched = ids.intersection(list.activeIDs)
        }
        if !watched.isEmpty { schedule() }
    }
}
