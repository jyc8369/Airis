import AirisCore
import SwiftUI

/// Subscription usage. Read only when opened, when refresh is pressed, and when the app returns to the foreground.
struct UsageView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var phase
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let session = model.session
        VStack(spacing: 0) {
            TitleBar(title: "Usage", onBack: { dismiss() }) {
                Button {
                    session.loadUsage(refresh: true)
                } label: {
                    Image(systemName: "arrow.clockwise").font(.system(size: 17, weight: .semibold)).frame(width: 44, height: 44)
                }
                .accessibilityLabel("Refresh")
                .accessibilityIdentifier("usage-refresh")
            }
            ScrollView {
                content(session.usage)
                    .padding(16)
                    .frame(maxWidth: .infinity)
            }
            .scrollContentBackground(.hidden)
        }
        .background(Style.background.ignoresSafeArea())
        .onAppear { session.loadUsage(refresh: false) }
        .onChange(of: phase) { _, now in
            if now == .active { session.loadUsage(refresh: false) }
        }
    }

    @ViewBuilder private func content(_ state: UsageState) -> some View {
        switch state {
        case .loading:
            message("Loading…", Style.secondary)
        case .old:
            message("This server does not support usage. Update the server.", Style.error)
        case .offline:
            message("Cannot reach the server. Check Tailscale and the address, then tap Refresh.", Style.error)
        case .failed(let text):
            message(text, Style.error)
        case .ready(let cards):
            VStack(spacing: 14) {
                ForEach(cards, id: \.name) { card in
                    UsageCardView(card: card)
                }
            }
            .accessibilityIdentifier("usage-cards")
        }
    }

    private func message(_ text: String, _ color: Color) -> some View {
        Text(text)
            .font(.body)
            .foregroundStyle(color)
            .multilineTextAlignment(.center)
            .frame(maxWidth: .infinity)
            .padding(.top, 120)
    }
}

private struct UsageCardView: View {
    let card: UsageCard

    var body: some View {
        let base = card.engine?.color ?? Style.muted
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 10) {
                Circle().fill(base).frame(width: 9, height: 9)
                Text(card.name).font(.headline)
                if let plan = card.plan {
                    Text(plan).font(.caption).foregroundStyle(Style.secondary)
                }
                Spacer(minLength: 0)
            }
            if let error = card.error {
                Text(error).font(.footnote).foregroundStyle(Style.error)
            }
            ForEach(Array(card.rows.enumerated()), id: \.offset) { _, row in
                UsageRowView(row: row, base: base)
            }
        }
        .foregroundStyle(Style.primary)
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
    }
}

private struct UsageRowView: View {
    let row: UsageRow
    let base: Color

    var body: some View {
        let tint = tintColor
        VStack(alignment: .leading, spacing: 6) {
            HStack {
                Text(row.name).font(.subheadline)
                Spacer(minLength: 8)
                Text(row.percentText).font(.subheadline.monospacedDigit()).foregroundStyle(tint)
            }
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.white.opacity(0.1))
                    Capsule().fill(tint)
                        .frame(width: geo.size.width * CGFloat(min(max(row.percent, 0), 100) / 100))
                }
            }
            .frame(height: 8)
            if let resetsAt = row.resetsAt {
                // Re-read the clock every 10 seconds so the remaining time counts down while the screen is open.
                TimelineView(.periodic(from: .now, by: 10)) { context in
                    Text(resetLabel(now: Int64(context.date.timeIntervalSince1970 * 1000), at: resetsAt))
                        .font(.caption)
                        .foregroundStyle(Style.secondary)
                }
            }
        }
    }

    private var tintColor: Color {
        switch row.level {
        case .normal: base
        case .warn: Color(red: 0.98, green: 0.75, blue: 0.14)
        case .danger: Style.error
        }
    }
}
