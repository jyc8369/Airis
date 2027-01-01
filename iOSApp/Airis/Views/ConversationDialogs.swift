import AirisCore
import SwiftUI

/// The rename and delete dialogs, shared by the list and the chat title menu.
/// Setting `renaming` or `deleting` opens the dialog for that conversation.
struct ConversationDialogs: ViewModifier {
    @Binding var renaming: Conversation?
    @Binding var deleting: Conversation?

    @Environment(AppModel.self) private var model
    @State private var title = ""

    func body(content: Content) -> some View {
        content
            .onChange(of: renaming) { _, now in title = now?.title ?? "" }
            .alert("Rename", isPresented: Binding(
                get: { renaming != nil },
                set: { if !$0 { renaming = nil } }
            )) {
                TextField("Conversation name", text: $title)
                    .accessibilityIdentifier("rename-field")
                Button("Save") {
                    if let c = renaming { model.session.rename(c.id, to: title) }
                    renaming = nil
                }
                Button("Cancel", role: .cancel) { renaming = nil }
            } message: {
                Text("Leave blank to keep the current name.")
            }
            .alert("Delete conversation?", isPresented: Binding(
                get: { deleting != nil },
                set: { if !$0 { deleting = nil } }
            ), presenting: deleting) { c in
                Button("Delete", role: .destructive) { model.session.delete(c.id) }
                Button("Cancel", role: .cancel) {}
            } message: { c in
                Text(c.displayTitle)
            }
    }
}
