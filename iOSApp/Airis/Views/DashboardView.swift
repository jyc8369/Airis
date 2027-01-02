import AirisCore
import SwiftUI

/// The Dashboard tab. Read every 3 seconds while it is on screen. Blocks are stacked in grid order.
struct DashboardView: View {
    @Environment(AppModel.self) private var model
    @Environment(\.scenePhase) private var scenePhase
    @State private var boards: [Dashboard] = []
    @State private var status = "Loading…"

    var body: some View {
        VStack(spacing: 0) {
            TitleBar(title: "Dashboard") { EmptyView() }
            HStack { MainTabs(); Spacer() }
                .padding(.horizontal, 12)
                .padding(.vertical, 4)
            ScrollView {
                VStack(alignment: .leading, spacing: 10) {
                    if !status.isEmpty { Text(status).foregroundStyle(Style.secondary) }
                    TimelineView(.periodic(from: .now, by: 1)) { context in
                        let now = Int64(context.date.timeIntervalSince1970 * 1000)
                        VStack(alignment: .leading, spacing: 10) {
                            ForEach(boards) { board in
                                Text(board.title).font(.title3.weight(.semibold)).padding(.top, 6)
                                ForEach(board.ordered, id: \.id) { DashboardCard(block: $0.block, now: now) }
                            }
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(16)
            }
        }
        .foregroundStyle(Style.primary)
        .background(Style.background.ignoresSafeArea())
        .task(id: model.tab == .dashboard && scenePhase == .active) {
            guard model.tab == .dashboard && scenePhase == .active else { return }
            while !Task.isCancelled {
                do {
                    let next = try await model.session.dashboards(previous: boards)
                    guard !Task.isCancelled else { return }
                    boards = next
                    status = next.isEmpty ? "No dashboards" : ""
                } catch {
                    guard !Task.isCancelled else { return }
                    boards = []
                    status = "Dashboards unavailable"
                }
                try? await Task.sleep(for: .seconds(3))
            }
        }
    }
}

private struct DashboardCard: View {
    let block: DashboardBlock
    let now: Int64

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(block.title).font(.subheadline.weight(.semibold))
            content
            if block.isStale(now: now) { Text("Stale").font(.caption).foregroundStyle(Style.secondary) }
            if let error = block.error { Text(error).font(.caption).foregroundStyle(Style.error) }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(14)
        .background(Style.surface, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
    }

    @ViewBuilder private var content: some View {
        switch block.kind {
        case "progress":
            let percent = min(max(block.number ?? 0, 0), 100)
            Text(block.number == nil ? "—" : "\(block.text)%").monospacedDigit()
            ProgressView(value: percent, total: 100).tint(Style.link)
        case "line":
            LineChart(points: block.points)
                .frame(height: 100)
            if let last = block.points.last {
                Text(DashboardValue.number(last).text).font(.caption).monospacedDigit()
            }
        case "table":
            ScrollView(.horizontal, showsIndicators: false) {
                Grid(alignment: .leading, horizontalSpacing: 16, verticalSpacing: 6) {
                    ForEach(Array(block.table.enumerated()), id: \.offset) { _, row in
                        GridRow {
                            ForEach(Array(row.enumerated()), id: \.offset) { _, cell in Text(cell) }
                        }
                    }
                }
                .font(.footnote)
            }
        default:
            Text(block.text.isEmpty ? "—" : block.text)
                .font(block.kind == "number" ? .title2.monospacedDigit() : .callout)
        }
    }
}

private struct LineChart: View {
    let points: [Double]

    var body: some View {
        Canvas { context, size in
            guard points.count > 1, let low = points.min(), let high = points.max() else { return }
            let span = high > low ? high - low : 1
            let step = size.width / CGFloat(points.count - 1)
            var path = Path()
            for (i, value) in points.enumerated() {
                let point = CGPoint(x: CGFloat(i) * step,
                                    y: 1 + (size.height - 2) * CGFloat(1 - (value - low) / span))
                if i == 0 { path.move(to: point) } else { path.addLine(to: point) }
            }
            context.stroke(path, with: .color(Style.link), lineWidth: 2)
        }
    }
}
