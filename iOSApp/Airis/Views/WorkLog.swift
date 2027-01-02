import AirisCore
import SwiftUI

/// What the agent did during one reply: a summary line that opens into the items, and each item into its detail.
struct WorkLogView: View {
    let conversation: Int
    let items: [WorkItem]
    var dropped = 0

    @State private var expanded = false
    @State private var selected: WorkItem?

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Button {
                expanded.toggle()
            } label: {
                HStack(spacing: 6) {
                    Image(systemName: expanded ? "chevron.down" : "chevron.right").font(.system(size: 10, weight: .semibold))
                    Text(workSummary(items, dropped: dropped))
                }
                .frame(minHeight: 32)
                .contentShape(Rectangle())
            }
            .accessibilityIdentifier("work-summary")
            if expanded {
                if dropped > 0 {
                    Text("\(dropped) older activities omitted").foregroundStyle(Style.muted)
                }
                ForEach(items) { item in
                    Button {
                        selected = item
                    } label: {
                        Text(item.line)
                            .lineLimit(2)
                            .multilineTextAlignment(.leading)
                            .foregroundStyle(item.ok == false ? Style.error : Style.secondary)
                            .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                            .contentShape(Rectangle())
                    }
                    .disabled(item.hidden)
                    .padding(.leading, 16)
                }
            }
        }
        .buttonStyle(.plain)
        .font(.footnote)
        .foregroundStyle(Style.secondary)
        .sheet(item: $selected) { WorkDetailSheet(conversation: conversation, item: $0) }
    }
}

private struct WorkDetailSheet: View {
    let conversation: Int
    let item: WorkItem

    @Environment(AppModel.self) private var model
    @Environment(\.dismiss) private var dismiss
    @State private var detail: WorkDetail?
    @State private var failed = false

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    if failed {
                        Text("Detail unavailable").foregroundStyle(Style.secondary)
                    } else if let detail {
                        if let command = detail.command { mono(command.text) }
                        if let output = detail.output { mono(output.text) }
                        if let diff = detail.diff {
                            VStack(alignment: .leading, spacing: 0) {
                                ForEach(Array(diff.lines.enumerated()), id: \.offset) { _, line in
                                    Text("\(line.op) \(line.text)")
                                        .font(.system(.caption, design: .monospaced))
                                        .foregroundStyle(line.op == "+" ? .green : line.op == "-" ? Style.error : Style.secondary)
                                }
                            }
                        }
                        if let report = detail.report { MarkdownView(source: report.text) }
                    } else {
                        ProgressView()
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
            }
            .navigationTitle(item.title)
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { Button("Done") { dismiss() } }
        }
        .task {
            do {
                detail = try await model.session.workDetail(conversation, item: item.id)
            } catch {
                failed = true
            }
        }
    }

    private func mono(_ text: String) -> some View {
        Text(text)
            .font(.system(.footnote, design: .monospaced))
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(10)
            .background(Style.surface, in: RoundedRectangle(cornerRadius: 10, style: .continuous))
    }
}
