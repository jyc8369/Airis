import AirisCore
import SwiftUI

@main
struct AirisApp: App {
    @State private var model = AppModel()
    @Environment(\.scenePhase) private var phase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(model)
                .preferredColorScheme(.dark)
                .tint(.white)
        }
        .onChange(of: phase) { _, phase in
            switch phase {
            case .active: model.enteredForeground()
            case .background: model.enteredBackground()
            default: break
            }
        }
        .backgroundTask(.appRefresh(BackgroundRefresh.identifier)) {
            await BackgroundRefresh.run()
        }
    }
}
