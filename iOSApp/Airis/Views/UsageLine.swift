import AirisCore
import SwiftUI

/// The subscription usage strip under the chat title: one small horizontal gauge per engine.
/// It is deliberately a bar, not the ring of the context meter. Tapping opens the full usage screen.
struct UsageLine: View {
    let bars: [UsageBar]?
    let open: () -> Void

    var body: some View {
        let shown = bars ?? placeholderBars()
        Button(action: open) {
            HStack(spacing: 16) {
                ForEach(shown, id: \.engine) { bar in
                    UsageGauge(engine: bar.engine, percent: bar.percent)
                }
                Spacer(minLength: 0)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Style.muted)
            }
            .padding(.horizontal, 20)
            .frame(height: 34)
            .frame(maxWidth: .infinity)
            .overlay(alignment: .bottom) { Hairline() }
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Show subscription usage details")
        .accessibilityValue(shown.map { bar in
            "\(bar.engine.label) \(bar.percent.map { "\(Int($0.rounded()))%" } ?? "–")"
        }.joined(separator: ", "))
        .accessibilityIdentifier("usage-line")
    }
}

private struct UsageGauge: View {
    let engine: Engine
    let percent: Double?

    var body: some View {
        HStack(spacing: 6) {
            Text(engine.label)
                .font(.system(.caption2, design: .rounded).weight(.semibold))
                .foregroundStyle(Style.secondary)
                .lineLimit(1)
                .fixedSize()
            GeometryReader { geo in
                ZStack(alignment: .leading) {
                    Capsule().fill(Color.white.opacity(0.12))
                    Capsule().fill(fill)
                        .frame(width: geo.size.width * CGFloat((percent ?? 0) / 100))
                }
            }
            .frame(width: 40, height: 4)
            Text(percent.map { "\(Int($0.rounded()))" } ?? "–")
                .font(.caption2.monospacedDigit().weight(.semibold))
                .foregroundStyle(Style.primary.opacity(percent == nil ? 0.4 : 0.85))
                .frame(minWidth: 18, alignment: .leading)
        }
    }

    private var fill: Color {
        switch UsageLevel(percent: min(max(percent ?? 0, 0), 100)) {
        case .normal: engine.color
        case .warn: Color(red: 0.98, green: 0.75, blue: 0.14)
        case .danger: Style.error
        }
    }
}
