import AirisCore
import SwiftUI

/// "1분 35초" or "35초".
func durationText(_ seconds: Int64) -> String {
    seconds >= 60 ? "\(seconds / 60)분 \(seconds % 60)초" : "\(seconds)초"
}

/// The thin line above the input bar while sub-agents work. Tapping it opens the list.
struct AgentsLine: View {
    let count: Int
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: 8) {
                Image(systemName: "person.2.fill")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(.orange)
                Text("하위 에이전트 \(count)개 작업 중")
                    .font(.footnote.weight(.medium))
                Spacer(minLength: 0)
                Image(systemName: "chevron.right")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(Style.muted)
            }
            .foregroundStyle(Style.secondary)
            .padding(.horizontal, 14)
            .frame(height: 32)
            .background(Style.surface, in: Capsule())
            .contentShape(Capsule())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("하위 에이전트 \(count)개 작업 중. 자세히 보기")
        .accessibilityIdentifier("agents-line")
    }
}

/// Each sub-agent of the open conversation: name, state, time and what it does now.
struct AgentsSheet: View {
    @Environment(AppModel.self) private var model

    var body: some View {
        let agents = model.session.chat?.info?.agents ?? []
        ScrollView {
            VStack(alignment: .leading, spacing: 12) {
                Text("하위 에이전트").font(.title3.weight(.semibold))
                if agents.isEmpty {
                    Text("진행 중인 하위 에이전트가 없습니다.").font(.subheadline).foregroundStyle(Style.muted)
                }
                // Elapsed times move every second while anything runs.
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    let now = Int64(context.date.timeIntervalSince1970 * 1000)
                    ForEach(agents) { agent in
                        AgentRow(agent: agent, now: now)
                    }
                }
            }
            .foregroundStyle(Style.primary)
            .padding(20)
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color(white: 0.08))
    }
}

private struct AgentRow: View {
    let agent: Agent
    let now: Int64

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                Text(agent.title).font(.body.weight(.semibold)).lineLimit(1)
                Spacer(minLength: 8)
                Text(label)
                    .font(.caption.weight(.semibold))
                    .foregroundStyle(tint)
                    .padding(.horizontal, 9)
                    .padding(.vertical, 4)
                    .background(tint.opacity(0.15), in: Capsule())
            }
            HStack(spacing: 8) {
                Text(durationText(agent.elapsed(now: now)))
                    .font(.caption.monospacedDigit())
                    .foregroundStyle(Style.secondary)
                if let status = agent.status, !status.isEmpty {
                    Text(status).font(.footnote).foregroundStyle(Style.secondary).lineLimit(2)
                }
            }
        }
        .padding(16)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 16, style: .continuous))
        .accessibilityIdentifier("agent-row")
    }

    private var label: String {
        switch agent.state {
        case .running: "작업 중"
        case .done: "완료"
        case .failed: "실패"
        }
    }

    private var tint: Color {
        switch agent.state {
        case .running: .orange
        case .done: Style.secondary
        case .failed: Style.error
        }
    }
}
