import AirisCore
import SwiftUI

extension ContextLevel {
    var tint: Color {
        switch self {
        case .normal: Style.primary
        case .warn: .orange
        case .danger: .red
        }
    }
}

/// Context window use as a ring with the percent in the middle. Without a value it shows "–".
/// The round ring is the context meter; the usage strip below uses bars, so the two do not look alike.
struct ContextRing: View {
    let usage: ContextUsage?

    var body: some View {
        let percent = usage?.percent
        let tint = ContextLevel(percent: percent).tint
        ZStack {
            Circle().stroke(Color.white.opacity(0.14), lineWidth: 3.5)
            Circle()
                .trim(from: 0, to: CGFloat((percent ?? 0) / 100))
                .stroke(tint, style: StrokeStyle(lineWidth: 3.5, lineCap: .round))
                .rotationEffect(.degrees(-90))
            Text(percent.map { "\(Int($0.rounded()))" } ?? "–")
                .font(.system(size: 12, weight: .bold, design: .rounded))
                .monospacedDigit()
                .foregroundStyle(percent == nil ? Style.muted : tint)
        }
        .frame(width: 34, height: 34)
        .frame(width: 44, height: 44)
        .accessibilityLabel("컨텍스트 사용량")
        .accessibilityValue(percent.map { "\(Int($0.rounded()))퍼센트" } ?? "값 없음")
    }
}

/// Details of the context window, opened from the ring.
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
                Text("컨텍스트 사용량").font(.title3.weight(.semibold))

                VStack(alignment: .leading, spacing: 10) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(percent.map { "\(Int($0.rounded()))%" } ?? "–")
                            .font(.system(size: 34, weight: .bold, design: .rounded))
                            .monospacedDigit()
                            .foregroundStyle(tint)
                        Spacer(minLength: 8)
                        Text("사용 \(count(usage?.used)) / 전체 \(count(usage?.window))")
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
                    Text("남은 토큰 \(count(usage?.remaining))")
                        .font(.subheadline.monospacedDigit())
                        .foregroundStyle(Style.secondary)
                }
                .padding(16)
                .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                VStack(alignment: .leading, spacing: 10) {
                    Text("항목별 토큰").font(.footnote.weight(.semibold)).foregroundStyle(Style.secondary)
                    if let parts = usage?.parts, !parts.isEmpty {
                        ForEach(Array(parts.enumerated()), id: \.offset) { _, part in
                            HStack {
                                Text(part.name)
                                Spacer(minLength: 8)
                                Text(count(part.tokens)).monospacedDigit().foregroundStyle(Style.secondary)
                            }
                            .font(.subheadline)
                        }
                    } else {
                        Text("항목 정보가 없습니다.").font(.subheadline).foregroundStyle(Style.muted)
                    }
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                VStack(alignment: .leading, spacing: 12) {
                    info("AI", conversation.engine.label)
                    info("모델", modelName)
                    info("압축 횟수", "\(usage?.compactions ?? 0)번")
                    info("마지막 갱신", updatedText(usage?.updated))
                }
                .padding(16)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))

                VStack(alignment: .leading, spacing: 8) {
                    Button(action: compact) {
                        Text("컨텍스트 압축")
                    }
                    .buttonStyle(PrimaryButtonStyle())
                    .disabled(running)
                    .accessibilityIdentifier("compact")
                    if running {
                        Text("작업이 끝난 뒤에 압축할 수 있습니다.")
                            .font(.footnote)
                            .foregroundStyle(Style.secondary)
                            .frame(maxWidth: .infinity)
                    }
                }
                .padding(.top, 4)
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
        guard let id else { return "기본값" }
        let options = model.session.models[conversation.engine] ?? []
        return options.first { $0.id == id }?.label ?? id
    }

    private func count(_ value: Int64?) -> String {
        value.map { $0.formatted(.number) } ?? "–"
    }

    private func updatedText(_ ms: Int64?) -> String {
        guard let ms, ms > 0 else { return "–" }
        return Date(timeIntervalSince1970: Double(ms) / 1000)
            .formatted(.dateTime.year().month().day().hour().minute().locale(Locale(identifier: "ko_KR")))
    }
}
