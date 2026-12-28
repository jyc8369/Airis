import SwiftUI

enum AirisStyle {
    static let background = Color.black
    static let primary = Color.white
    static let secondary = Color.white.opacity(0.58)
    static let muted = Color.white.opacity(0.36)
    static let separator = Color.white.opacity(0.18)
    static let surface = Color.white.opacity(0.06)
}

struct AirisNavigationChrome: ViewModifier {
    let title: String
    let trailing: AnyView
    @Environment(\.dismiss) private var dismiss

    init(title: String, trailing: AnyView = AnyView(EmptyView())) {
        self.title = title
        self.trailing = trailing
    }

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
                    .foregroundStyle(AirisStyle.primary)

                    Text(title)
                        .font(.system(.title3, design: .monospaced).weight(.medium))
                        .foregroundStyle(AirisStyle.primary)
                        .lineLimit(1)
                    Spacer(minLength: 8)
                    trailing
                }
                .padding(.horizontal, 20)
                .padding(.vertical, 8)
                .frame(minHeight: 64)
                .background(AirisStyle.background)
                .overlay(alignment: .bottom) {
                    Rectangle().fill(AirisStyle.separator).frame(height: 0.5)
                }
            }
    }
}

extension View {
    func airisNavigation(_ title: String) -> some View {
        modifier(AirisNavigationChrome(title: title))
    }

    func airisNavigation<Trailing: View>(_ title: String, @ViewBuilder trailing: () -> Trailing) -> some View {
        modifier(AirisNavigationChrome(title: title, trailing: AnyView(trailing())))
    }
}

