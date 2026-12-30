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
            .alert("이름 바꾸기", isPresented: Binding(
                get: { renaming != nil },
                set: { if !$0 { renaming = nil } }
            )) {
                TextField("대화 이름", text: $title)
                    .accessibilityIdentifier("rename-field")
                Button("저장") {
                    if let c = renaming { model.session.rename(c.id, to: title) }
                    renaming = nil
                }
                Button("취소", role: .cancel) { renaming = nil }
            } message: {
                Text("비워 두면 이름을 바꾸지 않습니다.")
            }
            .alert("대화를 삭제할까요?", isPresented: Binding(
                get: { deleting != nil },
                set: { if !$0 { deleting = nil } }
            ), presenting: deleting) { c in
                Button("삭제", role: .destructive) { model.session.delete(c.id) }
                Button("취소", role: .cancel) {}
            } message: { c in
                Text(c.displayTitle)
            }
    }
}
