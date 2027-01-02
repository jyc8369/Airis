import SwiftUI
import WidgetKit

struct UsageWidgetView: View {
    let entry: UsageEntry

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text("Codex used: \(percent(entry.codex))")
            Text("Claude remaining: \(percent(entry.claude))")
            if let updated = entry.updated {
                Text("Updated \(updated.formatted(date: .abbreviated, time: .shortened))")
                    .font(.caption2)
            } else {
                Text("Not updated").font(.caption2)
            }
        }
        .font(.caption.weight(.semibold))
        .minimumScaleFactor(0.65)
        .lineLimit(1)
        .frame(maxWidth: .infinity, alignment: .leading)
        .containerBackground(.fill.tertiary, for: .widget)
    }

    private func percent(_ value: Double?) -> String {
        value.map { "\(Int($0.rounded()))%" } ?? "—"
    }
}

@main
struct AirisUsageWidget: Widget {
    var body: some WidgetConfiguration {
        StaticConfiguration(kind: "AirisUsage", provider: UsageProvider()) { entry in
            UsageWidgetView(entry: entry)
        }
        .configurationDisplayName("Airis usage")
        .description("Codex used and Claude remaining usage.")
        .supportedFamilies([.accessoryRectangular, .systemSmall])
    }
}
