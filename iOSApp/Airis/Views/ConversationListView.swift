import AirisCore
import SwiftUI

struct ConversationListView: View {
    @Environment(AppModel.self) private var model
    @State private var creating = false
    @State private var deleting: Conversation?
    @State private var usageOpen = false

    var body: some View {
        let session = model.session
        let active = session.conversations.filter { $0.state.isActive }
        let recent = session.conversations.filter { !$0.state.isActive }

        VStack(spacing: 0) {
            TitleBar(title: "Airis") {
                Button {
                    usageOpen = true
                } label: {
                    Image(systemName: "gauge.with.dots.needle.50percent").font(.system(size: 19)).frame(width: 44, height: 44)
                }
                .accessibilityLabel("사용량")
                .accessibilityIdentifier("usage")
                Button {
                    model.settingsOpen = true
                } label: {
                    Image(systemName: "gearshape").font(.system(size: 19)).frame(width: 44, height: 44)
                }
                .accessibilityLabel("설정")
                .accessibilityIdentifier("settings")
            }
            if let message = session.link.message {
                Button {
                    session.reconnect()
                } label: {
                    Text(message)
                        .font(.footnote)
                        .foregroundStyle(Style.secondary)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(12)
                        .background(Style.surface, in: RoundedRectangle(cornerRadius: 12, style: .continuous))
                }
                .padding(.horizontal, 16)
                .padding(.top, 8)
                .accessibilityIdentifier("link-banner")
            }
            List {
                section("진행 중", active)
                section("최근", recent)
                if session.listLoaded && session.conversations.isEmpty {
                    Text("아직 대화가 없습니다.")
                        .foregroundStyle(Style.secondary)
                        .listRowBackground(Style.background)
                        .listRowSeparator(.hidden)
                }
            }
            .listStyle(.plain)
            .scrollContentBackground(.hidden)
            .refreshable { session.reconnect() }
        }
        .background(Style.background.ignoresSafeArea())
        .safeAreaInset(edge: .bottom, spacing: 0) {
            Button {
                session.loadModels()
                creating = true
            } label: {
                Label("새 대화", systemImage: "plus")
            }
            .buttonStyle(PrimaryButtonStyle())
            .accessibilityIdentifier("new-conversation")
            .padding(.horizontal, 24)
            .padding(.vertical, 12)
            .background(Style.background)
        }
        .fullScreenCover(isPresented: $usageOpen) {
            UsageView()
        }
        .sheet(isPresented: $creating) {
            EngineSheet(title: "새 대화", confirm: "시작", engine: .claude) { engine, chosen, effort in
                session.create(engine: engine, model: chosen, effort: effort)
            }
        }
        .alert("대화를 삭제할까요?", isPresented: Binding(
            get: { deleting != nil },
            set: { if !$0 { deleting = nil } }
        ), presenting: deleting) { c in
            Button("삭제", role: .destructive) { session.delete(c.id) }
            Button("취소", role: .cancel) {}
        } message: { c in
            Text(c.displayTitle)
        }
    }

    @ViewBuilder private func section(_ title: String, _ items: [Conversation]) -> some View {
        if !items.isEmpty {
            Text(title)
                .font(.footnote.weight(.semibold))
                .foregroundStyle(Style.secondary)
                .padding(.top, 12)
                .listRowBackground(Style.background)
                .listRowSeparator(.hidden)
                .listRowInsets(EdgeInsets(top: 0, leading: 24, bottom: 0, trailing: 24))
            ForEach(items) { c in
                Button {
                    model.path = [c.id]
                } label: {
                    ConversationRow(conversation: c)
                }
                .buttonStyle(.plain)
                .accessibilityIdentifier("conversation")
                .listRowBackground(Style.background)
                .listRowSeparatorTint(Style.separator)
                .listRowInsets(EdgeInsets(top: 0, leading: 24, bottom: 0, trailing: 24))
                // Not destructive: the row must stay until the deletion is confirmed.
                .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                    Button("삭제") { deleting = c }.tint(.red)
                }
            }
        }
    }
}

private struct ConversationRow: View {
    let conversation: Conversation

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 10) {
                EngineDot(engine: conversation.engine)
                Text(conversation.displayTitle)
                    .font(.system(.body, design: Style.titleDesign(conversation.displayTitle)).weight(.semibold))
                    .lineLimit(1)
                Spacer(minLength: 8)
            }
            HStack(spacing: 6) {
                if conversation.state.isActive { ProgressView().controlSize(.mini) }
                Text("\(conversation.engine.label) · \(status)")
            }
            .font(.caption)
            .foregroundStyle(conversation.state == .interrupted ? .yellow : Style.secondary)
            .padding(.leading, 18)
        }
        .foregroundStyle(Style.primary)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .contentShape(Rectangle())
    }

    private var status: String {
        switch conversation.state {
        case .running: return "작업 중"
        case .queued: return "대기 중"
        case .interrupted: return "중단됨"
        case .idle:
            let date = Date(timeIntervalSince1970: Double(conversation.updated) / 1000)
            if Date().timeIntervalSince(date) < 60 { return "방금" }
            let formatter = RelativeDateTimeFormatter()
            formatter.locale = Locale(identifier: "ko_KR")
            return formatter.localizedString(for: date, relativeTo: Date())
        }
    }
}
