import SwiftUI

struct AirisMockListView: View {
    var body: some View {
        ScrollView(showsIndicators: false) {
            VStack(alignment: .leading, spacing: 0) {
                section("진행 중", AirisMockConversation.active)
                section("최근", AirisMockConversation.recent)
            }
            .padding(.horizontal, 24)
        }
        .background(AirisStyle.background.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Button {} label: {
                Label("새 대화", systemImage: "plus")
                    .font(.body.weight(.semibold))
                    .frame(maxWidth: .infinity)
                    .padding(.vertical, 14)
                    .foregroundStyle(.black)
                    .background(AirisStyle.primary, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            }
            .buttonStyle(.plain)
            .padding(.horizontal, 24)
            .padding(.vertical, 12)
            .background(AirisStyle.background)
        }
        .airisMockNavigation("Airis", design: .monospaced)
    }

    @ViewBuilder private func section(_ title: String, _ items: [AirisMockConversation]) -> some View {
        Text(title)
            .font(.footnote.weight(.semibold))
            .foregroundStyle(AirisStyle.secondary)
            .padding(.top, 22)
            .padding(.bottom, 4)
        ForEach(items) { AirisMockRow(conversation: $0) }
    }
}

private struct AirisMockRow: View {
    let conversation: AirisMockConversation

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 10) {
                AirisMockDot(engine: conversation.engine)
                Text(conversation.title)
                    .font(.body.weight(.semibold))
                    .lineLimit(1)
                Spacer(minLength: 8)
                Text(conversation.time)
                    .font(.caption2)
                    .monospacedDigit()
                    .foregroundStyle(AirisStyle.muted)
            }
            HStack(spacing: 6) {
                switch conversation.status {
                case .working: ProgressView().controlSize(.mini)
                case .needsCheck: Image(systemName: "exclamationmark.circle")
                case .done: Image(systemName: "checkmark")
                }
                Text(conversation.status.label)
            }
            .font(.caption)
            .foregroundStyle(statusColor)
            .padding(.leading, 18)
        }
        .foregroundStyle(AirisStyle.primary)
        .padding(.vertical, 14)
        .overlay(alignment: .bottom) { AirisMockHairline() }
    }

    private var statusColor: Color {
        switch conversation.status {
        case .working: AirisStyle.primary
        case .needsCheck: .yellow
        case .done: AirisStyle.muted
        }
    }
}

#Preview {
    NavigationStack { AirisMockListView() }.preferredColorScheme(.dark)
}
