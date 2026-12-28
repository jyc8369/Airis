import SwiftUI

// Static mockup only: fake data, no networking.
enum AirisMockEngine {
    case claude, codex, grok

    var name: String {
        switch self {
        case .claude: "Claude"
        case .codex: "Codex"
        case .grok: "Grok"
        }
    }

    var color: Color {
        switch self {
        case .claude: .orange
        case .codex: .white
        case .grok: .purple
        }
    }
}

struct AirisMockDot: View {
    let engine: AirisMockEngine

    var body: some View {
        Circle().fill(engine.color).frame(width: 8, height: 8)
    }
}

struct AirisMockHairline: View {
    var body: some View {
        Rectangle().fill(AirisStyle.separator).frame(height: 0.5)
    }
}

enum AirisMockStatus {
    case working, needsCheck, done

    var label: String {
        switch self {
        case .working: "작업 중"
        case .needsCheck: "확인 필요"
        case .done: "완료"
        }
    }
}

struct AirisMockConversation: Identifiable {
    let id = UUID()
    let title: String
    let engine: AirisMockEngine
    let status: AirisMockStatus
    let time: String

    static let active: [AirisMockConversation] = [
        .init(title: "의존성 업데이트", engine: .codex, status: .working, time: "방금"),
        .init(title: "디스크 용량 경고", engine: .claude, status: .needsCheck, time: "12분"),
    ]

    static let recent: [AirisMockConversation] = [
        .init(title: "백업 상태 점검", engine: .claude, status: .done, time: "1시간"),
        .init(title: "주간 일정 정리", engine: .grok, status: .done, time: "어제"),
        .init(title: "테스트 실패 원인", engine: .codex, status: .done, time: "어제"),
        .init(title: "문서 번역", engine: .grok, status: .done, time: "12/24"),
        .init(title: "회의록 요약", engine: .claude, status: .done, time: "12/22"),
    ]
}

/// Same layout as the app's navigation chrome, but Korean titles use the default font.
private struct AirisMockNavigation<Trailing: View>: ViewModifier {
    let title: String
    let design: Font.Design
    @ViewBuilder let trailing: Trailing
    @Environment(\.dismiss) private var dismiss

    func body(content: Content) -> some View {
        content
            .toolbar(.hidden, for: .navigationBar)
            .safeAreaInset(edge: .top, spacing: 0) {
                HStack(spacing: 16) {
                    Button { dismiss() } label: {
                        Image(systemName: "chevron.left")
                            .font(.system(size: 19, weight: .semibold))
                            .frame(width: 40, height: 40)
                    }
                    .buttonStyle(.plain)
                    Text(title)
                        .font(.system(.title3, design: design).weight(.semibold))
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    trailing
                }
                .foregroundStyle(AirisStyle.primary)
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
                .frame(minHeight: 64)
                .background(AirisStyle.background)
                .overlay(alignment: .bottom) { AirisMockHairline() }
            }
    }
}

extension View {
    func airisMockNavigation<Trailing: View>(_ title: String, design: Font.Design = .default, @ViewBuilder trailing: () -> Trailing = { EmptyView() }) -> some View {
        modifier(AirisMockNavigation(title: title, design: design, trailing: trailing))
    }
}
