import AirisCore
import SwiftUI
import WidgetKit

struct UsageEntry: TimelineEntry, Codable {
    var date: Date
    var codex: Double?
    var claude: Double?
    var updated: Date?

    static var empty: Self { Self(date: .now) }
}

struct UsageProvider: TimelineProvider {
    private let defaults = UserDefaults(suiteName: "group.jyc8369.airis")
    private let cacheKey = "widget-usage"

    func placeholder(in context: Context) -> UsageEntry {
        UsageEntry(date: .now, codex: 40, claude: 60, updated: .now)
    }

    private func cached() -> UsageEntry {
        guard let data = defaults?.data(forKey: cacheKey),
              let entry = try? JSONDecoder().decode(UsageEntry.self, from: data)
        else { return .empty }
        return entry
    }

    func getSnapshot(in context: Context, completion: @escaping (UsageEntry) -> Void) {
        completion(context.isPreview ? placeholder(in: context) : cached())
    }

    func getTimeline(in context: Context, completion: @escaping (Timeline<UsageEntry>) -> Void) {
        Task {
            var entry = cached()
            if let address = defaults?.string(forKey: "server-address"),
               case .success(let url) = ServerAddress.parse(address),
               let response = try? await RelayClient(ServerConfig(baseURL: url)).usage(refresh: false),
               let codex = usageBars(response).first(where: { $0.engine == .codex })?.percent,
               let claude = usageBars(response).first(where: { $0.engine == .claude })?.percent,
               defaults?.string(forKey: "server-address") == address {
                entry = UsageEntry(date: .now, codex: codex, claude: 100 - claude, updated: .now)
                if let data = try? JSONEncoder().encode(entry) {
                    defaults?.set(data, forKey: cacheKey)
                }
            }
            entry.date = .now
            completion(Timeline(entries: [entry], policy: .after(.now.addingTimeInterval(15 * 60))))
        }
    }
}
