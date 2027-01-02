import AirisCore
import SwiftUI

extension ContextLevel {
    /// Same colours as the desktop meter: blue normally, amber from 80%, red from 95%.
    var tint: Color {
        switch self {
        case .normal: Color(red: 0.04, green: 0.52, blue: 1)
        case .warn: Color(red: 1, green: 0.72, blue: 0.1)
        case .danger: .red
        }
    }
}

/// A small rounded bar under the composer showing the context window use. Empty when the value is unknown.
/// Tapping it opens the context details (`ContextReport`).
struct ContextMeter: View {
    let usage: ContextUsage?
    let onTap: () -> Void

    var body: some View {
        let percent = usage?.percent
        let tint = ContextLevel(percent: percent).tint
        Button(action: onTap) {
            ZStack(alignment: .leading) {
                Capsule().fill(Color.white.opacity(0.12))
                Capsule().fill(tint)
                    .frame(width: 96 * CGFloat((percent ?? 0) / 100))
            }
            .frame(width: 96, height: 8)
            .padding(.vertical, 12)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Context usage")
        .accessibilityValue(percent.map { "\(Int($0.rounded())) percent" } ?? "No value")
        .accessibilityIdentifier("context-meter")
    }
}

/// Details of the context window, opened from the meter.
struct ContextReport: View {
    let conversation: Conversation
    let running: Bool
    let compact: () -> Void

    @Environment(AppModel.self) private var model

    var body: some View {
        let usage = conversation.context
        let percent = usage?.percent
        let tint = ContextLevel(percent: percent).tint
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Text("Context usage").font(.title3.weight(.semibold))

                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(percent.map { "\(Int($0.rounded()))%" } ?? "–")
                            .font(.system(size: 34, weight: .bold, design: .rounded))
                            .monospacedDigit()
                            .foregroundStyle(tint)
                        Spacer(minLength: 8)
                        Text("Used \(count(usage?.used)) of \(count(usage?.window))")
                            .font(.footnote.monospacedDigit())
                            .foregroundStyle(Style.secondary)
                    }
                    GeometryReader { geo in
                        ZStack(alignment: .leading) {
                            Capsule().fill(Color.white.opacity(0.12))
                            Capsule().fill(tint)
                                .frame(width: geo.size.width * CGFloat((percent ?? 0) / 100))
                        }
                    }
                    .frame(height: 8)
                    .accessibilityIdentifier("context-bar")
                    Text("Tokens left \(count(usage?.remaining))")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(Style.secondary)
                }
                .padding(16)
                .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                VStack(alignment: .leading, spacing: 12) {
                    info("AI", conversation.engine.label)
                    info("Model", modelName)
                    info("Compactions", "\(usage?.compactions ?? 0)")
                    info("Last updated", updatedText(usage?.updated))
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                if conversation.engine == .claude {
                    VStack(alignment: .leading, spacing: 8) {
                        Button(action: compact) {
                            Text("Compact context")
                        }
                        .buttonStyle(PrimaryButtonStyle())
                        .disabled(running)
                        .accessibilityIdentifier("compact")
                        if running {
                            Text("You can compact after the task finishes.")
                                .font(.footnote)
                                .foregroundStyle(Style.secondary)
                                .frame(maxWidth: .infinity)
                        }
                    }
                    .padding(.top, 4)
                }
            }
            .foregroundStyle(Style.primary)
            .padding(20)
        }
        .presentationDetents([.large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color(white: 0.135))
    }

    private func info(_ name: String, _ value: String) -> some View {
        HStack {
            Text(name).font(.subheadline).foregroundStyle(Style.secondary)
            Spacer(minLength: 8)
            Text(value).font(.subheadline.weight(.medium)).lineLimit(1)
        }
    }

    private var modelName: String {
        let id = conversation.context?.model ?? conversation.model
        guard let id else { return "Default" }
        let options = model.session.models[conversation.engine] ?? []
        return options.first { $0.id == id }?.label ?? id
    }

    private func count(_ value: Int64?) -> String {
        value.map { $0.formatted(.number.locale(Locale(identifier: "en_US"))) } ?? "–"
    }

    private func updatedText(_ ms: Int64?) -> String {
        guard let ms, ms > 0 else { return "–" }
        return Date(timeIntervalSince1970: Double(ms) / 1000)
            .formatted(.dateTime.year().month().day().hour().minute().locale(Locale(identifier: "en_US")))
    }
}
