import AirisCore
import SwiftUI

struct ConversationListView: View {
    @Environment(AppModel.self) private var model
    @State private var creating = false
    @State private var deleting: Conversation?
    @State private var renaming: Conversation?
    @State private var usageOpen = false
    @State private var archivedOpen = false
    @State private var docsOpen = false

    var body: some View {
        let session = model.session
        let open = session.conversations.filter { !$0.archived }
        let active = open.filter { $0.state.isActive }
        let recent = open.filter { !$0.state.isActive }
        let archived = session.conversations.filter { $0.archived }

        VStack(spacing: 0) {
            TitleBar(title: "Airis") {
                Button {
                    docsOpen = true
                } label: {
                    Image(systemName: "doc.text").font(.system(size: 19)).frame(width: 44, height: 44)
                }
                .accessibilityLabel("문서")
                .accessibilityIdentifier("docs")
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
                if !archived.isEmpty {
                    archiveHeader(archived.count)
                    if archivedOpen { rows(archived) }
                }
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
        .fullScreenCover(isPresented: $docsOpen) {
            DocsScreen(config: model.settings.config())
        }
        .onAppear {
            #if DEBUG
            if ProcessInfo.processInfo.environment["AIRIS_TEST_DOCS"] != nil { docsOpen = true }
            #endif
        }
        .sheet(isPresented: $creating) {
            EngineSheet(title: "새 대화", confirm: "시작", engine: .claude) { engine, chosen, effort in
                session.create(engine: engine, model: chosen, effort: effort)
            }
        }
        .modifier(ConversationDialogs(renaming: $renaming, deleting: $deleting))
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
            rows(items)
        }
    }

    /// Folds the archive. Closed by default, with the count in its title.
    private func archiveHeader(_ count: Int) -> some View {
        Button {
            withAnimation { archivedOpen.toggle() }
        } label: {
            HStack(spacing: 8) {
                Image(systemName: archivedOpen ? "chevron.down" : "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                Text("아카이브 · \(count)")
                    .font(.footnote.weight(.semibold))
                Spacer(minLength: 0)
            }
            .foregroundStyle(Style.secondary)
            .padding(.top, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .listRowBackground(Style.background)
        .listRowSeparator(.hidden)
        .listRowInsets(EdgeInsets(top: 0, leading: 24, bottom: 0, trailing: 24))
        .accessibilityIdentifier("archive-section")
    }

    @ViewBuilder private func rows(_ items: [Conversation]) -> some View {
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
            // Long press: the same actions as the swipe and the chat menu.
            .contextMenu {
                Button("이름 바꾸기", systemImage: "pencil") { renaming = c }
                Button(c.archived ? "꺼내기" : "아카이브", systemImage: "archivebox") {
                    model.session.setArchived(c.id, !c.archived)
                }
                Button("삭제", systemImage: "trash", role: .destructive) { deleting = c }
            }
            // Not destructive: the row must stay until the deletion is confirmed.
            .swipeActions(edge: .trailing, allowsFullSwipe: false) {
                Button("삭제") { deleting = c }.tint(.red)
                Button(c.archived ? "꺼내기" : "아카이브") { model.session.setArchived(c.id, !c.archived) }
                    .tint(.gray)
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
                Text("\(conversation.engine.label) · \(status)\(agentText)")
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

    /// " · sub N" (Korean UI text) while sub-agents of this conversation are working.
    private var agentText: String {
        let n = conversation.runningAgents
        return n > 0 ? " · 하위 \(n)" : ""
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
