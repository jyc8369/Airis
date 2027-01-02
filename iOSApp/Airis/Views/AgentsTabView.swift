import AirisCore
import SwiftUI

/// The Agents tab: conversations that are working or have sub-agents.
struct AgentsTabView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let shown = model.session.conversations.filter { !$0.agents.isEmpty || $0.state.isActive }
        VStack(spacing: 0) {
            TitleBar(title: "Agents") { EmptyView() }
            HStack { MainTabs(); Spacer() }
                .padding(.horizontal, 12)
                .padding(.top, 4)
            List {
                ForEach(shown) { chat in
                    Button {
                        model.path = [chat.id]
                        model.tab = .chat
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            HStack(spacing: 8) {
                                EngineDot(engine: chat.engine)
                                Text(chat.displayTitle).lineLimit(1)
                            }
                            Text("\(chat.runningAgents) running · \(chat.agents.count) agents")
                                .font(.caption)
                                .foregroundStyle(Style.secondary)
                        }
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .listRowBackground(Style.background)
                }
                if shown.isEmpty {
                    Text("No agents working.")
                        .foregroundStyle(Style.secondary)
                        .listRowBackground(Style.background)
                        .listRowSeparator(.hidden)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
        }
        .foregroundStyle(Style.primary)
        .background(Style.background.ignoresSafeArea())
    }
}
