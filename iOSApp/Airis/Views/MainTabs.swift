import SwiftUI

/// The same text-only segmented switch as Android.
struct MainTabs: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        HStack(spacing: 0) {
            ForEach(AppTab.allCases, id: \.self) { tab in
                let selected = model.tab == tab
                Button {
                    model.tab = tab
                } label: {
                    Text(tab == .chat ? "Chat" : "Docs")
                        .font(.subheadline.weight(.medium))
                        .foregroundStyle(selected ? Color(white: 0.93) : Color(white: 0.56))
                        .padding(.horizontal, 14)
                        .padding(.vertical, 7)
                        .background(selected ? Color(red: 43/255, green: 43/255, blue: 46/255) : .clear, in: Capsule())
                        .frame(minHeight: 44)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityAddTraits(selected ? [.isSelected] : [])
            }
        }
        .padding(3)
        .background(Color(red: 34/255, green: 34/255, blue: 36/255), in: Capsule())
        .fixedSize(horizontal: true, vertical: false)
    }
}
