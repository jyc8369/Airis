import AirisCore
import SwiftUI

enum Style {
    static let background = Color(red: 25.0 / 255, green: 25.0 / 255, blue: 25.0 / 255) // #191919
    static let primary = Color.white
    /// Body text in chat replies and docs: a step dimmer than primary so bold and headings stand out, even with Korean fonts.
    static let bodyText = Color(red: 201.0 / 255, green: 201.0 / 255, blue: 207.0 / 255) // #c9c9cf
    /// Bold text and headings.
    static let emphasis = Color.white
    static let secondary = Color.white.opacity(0.58)
    static let muted = Color.white.opacity(0.36)
    static let separator = Color.white.opacity(0.18)
    static let surface = Color.white.opacity(0.06)
    static let bubble = Color.white.opacity(0.13)
    static let error = Color(red: 1, green: 0.42, blue: 0.42)
    static let link = Color(red: 0.54, green: 0.71, blue: 1)

    /// Rounded for Latin titles; Korean keeps the default font so its spacing is not wide.
    static func titleDesign(_ title: String) -> Font.Design {
        title.allSatisfy(\.isASCII) ? .rounded : .default
    }
}

extension Engine {
    var color: Color {
        switch self {
        case .claude: .orange
        case .codex: .white
        }
    }
}

struct EngineDot: View {
    let engine: Engine

    var body: some View {
        Circle().fill(engine.color).frame(width: 8, height: 8)
    }
}

struct Hairline: View {
    var body: some View {
        Rectangle().fill(Style.separator).frame(height: 0.5)
    }
}

/// The app's own title bar, used instead of the system navigation bar.
struct TitleBar<Trailing: View>: View {
    let title: String
    var subtitle: String?
    var onBack: (() -> Void)?
    @ViewBuilder var trailing: Trailing

    var body: some View {
        HStack(spacing: 8) {
            if let onBack {
                Button(action: onBack) {
                    Image(systemName: "chevron.left")
                        .font(.system(size: 19, weight: .semibold))
                        .frame(width: 40, height: 44)
                }
                .accessibilityLabel("Back")
                .accessibilityIdentifier("back")
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                    .font(.system(.title3, design: Style.titleDesign(title)).weight(.semibold))
                    .lineLimit(1)
                if let subtitle {
                    Text(subtitle).font(.caption).foregroundStyle(Style.secondary).lineLimit(2)
                        .accessibilityIdentifier("link-state")
                }
            }
            Spacer(minLength: 8)
            trailing
        }
        .foregroundStyle(Style.primary)
        .padding(.leading, onBack == nil ? 24 : 12)
        .padding(.trailing, 16)
        .frame(minHeight: 60)
        .background(Style.background)
        .overlay(alignment: .bottom) { Hairline() }
    }
}

extension LinkState {
    var message: String? {
        switch self {
        case .connecting: "Connecting…"
        case .offline: "Disconnected · retrying"
        case .authFailed: "The server refused the connection. Check the server address."
        default: nil
        }
    }
}

struct PrimaryButtonStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .font(.body.weight(.semibold))
            .frame(maxWidth: .infinity)
            .padding(.vertical, 14)
            .foregroundStyle(.black)
            .background(Style.primary, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .opacity(!enabled ? 0.4 : configuration.isPressed ? 0.7 : 1)
    }
}
