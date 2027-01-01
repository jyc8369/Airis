import AirisCore
import SwiftUI

/// Formats as "N min N sec" or "N sec" (the UI strings are in Korean).
func durationText(_ seconds: Int64) -> String {
    seconds >= 60 ? "\(seconds / 60)m \(seconds % 60)s" : "\(seconds)s"
}

/// Horizontal distance between two indent levels of the tree, in points.
private let indentStep: CGFloat = 28
/// Vertical gap between two cards. The connectors run through this gap, so the elbows touch both cards.
private let cardGap: CGFloat = 12
/// Where a parent's trunk leaves its card: this far in from the card's left edge.
private let trunkInset: CGFloat = 16
/// Anchor key for the main conversation card.
private let treeRootKey = "__root__"

/// The bounds of every tree card by id, so the connectors can be drawn from the real card edges.
private struct CardBounds: PreferenceKey {
    static let defaultValue: [String: Anchor<CGRect>] = [:]

    static func reduce(value: inout [String: Anchor<CGRect>], nextValue: () -> [String: Anchor<CGRect>]) {
        value.merge(nextValue()) { _, new in new }
    }
}

/// The connectors of the tree. Each child gets a vertical segment that starts at its parent's bottom edge (or at the
/// previous sibling's centre) and ends at its own vertical centre, then a short elbow into its left edge.
private struct TreeLines: View {
    let tree: AgentTree
    let rects: [String: CGRect]

    var body: some View {
        Canvas { context, _ in
            for row in tree.rows {
                guard let card = rects[row.id] else { continue }
                let parentKey = row.parentID ?? treeRootKey
                guard let parent = rects[parentKey] else { continue }
                let siblings = row.parentID.map { tree.childIDs[$0] ?? [] } ?? tree.rootIDs
                let index = siblings.firstIndex(of: row.id) ?? 0
                let trunk = parent.minX + trunkInset
                let start = index == 0 ? parent.maxY : (rects[siblings[index - 1]]?.midY ?? parent.maxY)
                let color: Color = row.agent.state == .running ? .orange : Style.separator

                var path = Path()
                path.move(to: CGPoint(x: trunk, y: start))
                path.addLine(to: CGPoint(x: trunk, y: card.midY))
                if trunk < card.minX {
                    path.addLine(to: CGPoint(x: card.minX, y: card.midY))
                }
                context.stroke(path, with: .color(color), lineWidth: 1.5)
            }
        }
        .allowsHitTesting(false)
    }
}

/// The thin line above the input bar while the conversation has sub-agents. Tapping it opens the tree.
struct AgentsLine: View {
    let running: Int
    let total: Int
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            HStack(spacing: 8) {
                Image(systemName: "person.2.fill")
                    .font(.system(size: 11, weight: .semibold))
                    .foregroundStyle(running > 0 ? .orange : Style.muted)
                Text(running > 0 ? "\(running) sub-agents running" : "\(total) sub-agents")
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
        .accessibilityLabel(running > 0 ? "\(running) sub-agents running. Show details" : "\(total) sub-agents. Show details")
        .accessibilityIdentifier("agents-line")
    }
}

/// The sub-agents of the open conversation as a tree under the main conversation.
struct AgentsSheet: View {
    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var picked: PickedAgent?

    var body: some View {
        let info = model.session.chat?.info
        let tree = AgentTree.build(info?.agents ?? [])
        let rootName = "\(info?.engine.label ?? "Claude") (main chat)"
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack {
                    Text("Sub-agents").font(.title3.weight(.semibold))
                    Spacer(minLength: 8)
                    Button { dismiss() } label: {
                        Image(systemName: "xmark")
                            .font(.system(size: 14, weight: .semibold))
                            .foregroundStyle(Style.secondary)
                            .frame(width: 36, height: 36)
                            .contentShape(Rectangle())
                    }
                    .accessibilityLabel("Close")
                    .accessibilityIdentifier("agents-close")
                }
                SummaryChips(tree: tree)
                if tree.rows.isEmpty {
                    Text("No sub-agents.").font(.subheadline).foregroundStyle(Style.muted)
                } else {
                    // Elapsed times move every second while anything runs.
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        let now = Int64(context.date.timeIntervalSince1970 * 1000)
                        VStack(alignment: .leading, spacing: cardGap) {
                            RootCard(title: rootName, subtitle: info?.displayTitle ?? "", running: tree.running > 0)
                                .anchorPreference(key: CardBounds.self, value: .bounds) { [treeRootKey: $0] }
                            ForEach(tree.rows) { row in
                                TreeRow(row: row, now: now) { picked = PickedAgent(id: row.id) }
                            }
                        }
                        .backgroundPreferenceValue(CardBounds.self) { anchors in
                            GeometryReader { proxy in
                                TreeLines(tree: tree, rects: anchors.mapValues { proxy[$0] })
                            }
                        }
                    }
                }
            }
            .foregroundStyle(Style.primary)
            .padding(20)
        }
        .accessibilityIdentifier("agents-sheet")
        .sheet(item: $picked) { pick in
            AgentDetailSheet(agentID: pick.id, tree: tree, rootName: rootName)
                .presentationDetents([.medium, .large])
                .presentationDragIndicator(.visible)
                .presentationBackground(Color(white: 0.135))
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .presentationBackground(Color(white: 0.135))
    }
}

private struct PickedAgent: Identifiable {
    let id: String
}

/// "Total N" chip (Korean UI text) and counts by state. The failed count shows only when something failed.
private struct SummaryChips: View {
    let tree: AgentTree

    var body: some View {
        HStack(spacing: 8) {
            chip("All \(tree.total)", dot: nil)
            chip("Running \(tree.running)", dot: .orange)
            chip("Done \(tree.done)", dot: .green)
            if tree.failed > 0 {
                chip("Failed \(tree.failed)", dot: Style.error)
            }
            Spacer(minLength: 0)
        }
    }

    private func chip(_ text: String, dot: Color?) -> some View {
        HStack(spacing: 6) {
            if let dot { Circle().fill(dot).frame(width: 7, height: 7) }
            Text(text).font(.footnote.weight(.medium))
        }
        .foregroundStyle(Style.secondary)
        .padding(.horizontal, 12)
        .frame(height: 30)
        .background(Style.surface, in: Capsule())
    }
}

/// The main conversation at the top of the tree.
private struct RootCard: View {
    let title: String
    let subtitle: String
    let running: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Circle().fill(.white).frame(width: 9, height: 9)
                Text(title).font(.body.weight(.semibold)).lineLimit(1)
            }
            if !subtitle.isEmpty {
                Text(subtitle).font(.footnote).foregroundStyle(Style.secondary).lineLimit(1)
            }
        }
        .padding(14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .stroke(running ? Color.orange.opacity(0.8) : Style.separator, lineWidth: 1)
        )
        .accessibilityIdentifier("agent-root")
    }
}

/// One agent card, indented to its tree column. The connectors are drawn by `TreeLines`.
private struct TreeRow: View {
    let row: AgentTree.Row
    let now: Int64
    let open: () -> Void

    var body: some View {
        HStack(spacing: 0) {
            Color.clear.frame(width: CGFloat(row.column) * indentStep)
            Button(action: open) {
                AgentCard(agent: row.agent, now: now)
            }
            .buttonStyle(.plain)
            .anchorPreference(key: CardBounds.self, value: .bounds) { [row.id: $0] }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

private struct AgentCard: View {
    let agent: Agent
    let now: Int64

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(spacing: 10) {
                Circle().fill(dot).frame(width: 9, height: 9)
                Text(agent.title.isEmpty ? "Untitled" : agent.title)
                    .font(.body.weight(.semibold))
                    .lineLimit(1)
                Spacer(minLength: 0)
            }
            Text(subtitle)
                .font(.footnote)
                .foregroundStyle(Style.secondary)
                .lineLimit(2)
        }
        .padding(.horizontal, 14)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
        .overlay(
            RoundedRectangle(cornerRadius: 14, style: .continuous)
                .stroke(agent.state == .running ? Color.orange.opacity(0.8) : Style.separator, lineWidth: 1)
        )
        .accessibilityIdentifier("agent-row")
    }

    /// "status · elapsed", with the state word standing in for a missing status.
    private var subtitle: String {
        let text = agent.status.flatMap { $0.isEmpty ? nil : $0 } ?? stateLabel
        return "\(text) · \(durationText(agent.elapsed(now: now)))"
    }

    private var stateLabel: String {
        switch agent.state {
        case .running: "Running"
        case .done: "Done"
        case .failed: "Failed"
        }
    }

    private var dot: Color {
        switch agent.state {
        case .running: .orange
        case .done: .green
        case .failed: Style.error
        }
    }
}

/// The bottom detail of one agent. Only the fields the agent actually has are shown.
struct AgentDetailSheet: View {
    let agentID: String
    let tree: AgentTree
    let rootName: String

    var body: some View {
        ScrollView {
            if let row = tree.rows.first(where: { $0.id == agentID }) {
                TimelineView(.periodic(from: .now, by: 1)) { context in
                    let now = Int64(context.date.timeIntervalSince1970 * 1000)
                    let agent = row.agent
                    let children = tree.children(of: agent.id)
                    VStack(alignment: .leading, spacing: 14) {
                        HStack(spacing: 10) {
                            Circle().fill(dot(agent.state)).frame(width: 9, height: 9)
                            Text(agent.title.isEmpty ? "Untitled" : agent.title)
                                .font(.title3.weight(.semibold))
                                .lineLimit(2)
                        }
                        VStack(spacing: 0) {
                            field("Assigned by", tree.parent(of: row)?.title ?? rootName)
                            if let model = agent.model, !model.isEmpty {
                                field("Model", model)
                            }
                            if let status = agent.status, !status.isEmpty {
                                field("Current step", status)
                            }
                            field("Elapsed", durationText(agent.elapsed(now: now)))
                            if !children.isEmpty {
                                field("Delegated below", "\(children.count) (\(children.map(\.title).joined(separator: ", ")))")
                            }
                        }
                    }
                    .padding(20)
                }
                .foregroundStyle(Style.primary)
            }
        }
        .accessibilityIdentifier("agent-detail")
    }

    private func field(_ label: String, _ value: String) -> some View {
        VStack(spacing: 0) {
            HStack(alignment: .firstTextBaseline, spacing: 12) {
                Text(label).font(.subheadline).foregroundStyle(Style.muted)
                Spacer(minLength: 8)
                Text(value).font(.subheadline).foregroundStyle(Style.primary)
                    .multilineTextAlignment(.trailing)
            }
            .padding(.vertical, 12)
            Divider().overlay(Style.separator)
        }
    }

    private func dot(_ state: Agent.State) -> Color {
        switch state {
        case .running: .orange
        case .done: .green
        case .failed: Style.error
        }
    }
}
