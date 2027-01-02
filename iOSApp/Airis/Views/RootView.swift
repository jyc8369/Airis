import AirisCore
import SwiftUI

struct RootView: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        @Bindable var model = model
        let session = model.session
        Group {
            if session.link == .notConfigured {
                SettingsView(onClose: nil)
            } else {
                // Keep both navigation stacks alive, with the app-owned switcher in their headers.
                TabView(selection: $model.tab) {
                    Tab("Chat", systemImage: "bubble.left.and.bubble.right", value: AppTab.chat) {
                        NavigationStack(path: $model.path) {
                            ConversationListView()
                                .toolbar(.hidden, for: .navigationBar)
                                .toolbar(.hidden, for: .tabBar)
                                .navigationDestination(for: Int.self) { id in
                                    ChatView(id: id)
                                        .toolbar(.hidden, for: .navigationBar)
                                        .toolbar(.hidden, for: .tabBar)
                                }
                        }
                    }
                    Tab("Docs", systemImage: "doc.text", value: AppTab.docs) {
                        DocsScreen(config: model.settings.config(), showTabs: true)
                            .toolbar(.hidden, for: .tabBar)
                    }
                    Tab(AppTab.agents.title, systemImage: AppTab.agents.icon, value: AppTab.agents) {
                        AgentsTabView().toolbar(.hidden, for: .tabBar)
                    }
                    Tab(AppTab.dashboard.title, systemImage: AppTab.dashboard.icon, value: AppTab.dashboard) {
                        DashboardView().toolbar(.hidden, for: .tabBar)
                    }
                }
                .toolbar(.hidden, for: .tabBar)
            }
        }
        .onAppear {
            #if DEBUG
            // Screenshot hook for the UI tests: start on the Docs tab.
            if ProcessInfo.processInfo.environment["AIRIS_TEST_DOCS"] != nil { model.tab = .docs }
            #endif
        }
        .background(Style.background)
        .fullScreenCover(isPresented: $model.settingsOpen) {
            SettingsView { model.settingsOpen = false }
        }
        // The server speaks another API version: nothing works until a re-check matches or the address changes.
        // Hidden while settings are open, so the address can be changed; it returns when settings close.
        .background {
            Color.clear.alert("Unavailable", isPresented: Binding(
                get: { session.apiMismatch != nil && !model.settingsOpen },
                set: { _ in }
            )) {
                Button("Open Settings") { model.settingsOpen = true }
                Button("Check again") { session.reconnect() }
            } message: {
                Text(session.apiMismatch.map { apiBlockText($0) } ?? "")
            }
        }
        .alert("Notice", isPresented: Binding(
            get: { session.notice != nil },
            set: { if !$0 { session.notice = nil } }
        )) {
            Button("OK") { session.notice = nil }
        } message: {
            Text(session.notice ?? "")
        }
        // A conversation created, deleted elsewhere or gone moves the screen with it.
        .onChange(of: session.chat?.id) { _, id in
            if let id {
                if model.path != [id] { model.path = [id] }
            } else if !model.path.isEmpty {
                model.path = []
            }
        }
    }
}
