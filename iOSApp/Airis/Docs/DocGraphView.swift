import AirisCore
import SwiftUI

extension Color {
    /// "#RRGGBB". 맞지 않으면 회색.
    init(hex: String) {
        let digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        var value: UInt64 = 0
        guard digits.count == 6, Scanner(string: digits).scanHexInt64(&value) else {
            self = Color(red: 0.56, green: 0.56, blue: 0.58)
            return
        }
        self = Color(red: Double((value >> 16) & 0xFF) / 255,
                     green: Double((value >> 8) & 0xFF) / 255,
                     blue: Double(value & 0xFF) / 255)
    }
}

/// 그래프: 점 = 노트, 선 = 위키링크. 두 손가락으로 확대, 끌어서 이동, 점을 누르면 이름표, 이름표를 누르면 문서.
struct DocGraphView: View {
    let model: DocsModel
    let open: (String) -> Void

    @State private var zoom: CGFloat = 1
    @State private var lastZoom: CGFloat = 1
    @State private var pan: CGSize = .zero
    @State private var lastPan: CGSize = .zero
    @State private var selected: Int?

    var body: some View {
        GeometryReader { geo in
            let graph = model.graph ?? DocGraph(nodes: [], edges: [])
            let fit = fitScale(graph, in: geo.size)
            ZStack {
                if graph.nodes.isEmpty {
                    Text("그릴 노트가 없습니다.").foregroundStyle(Style.secondary)
                } else {
                    Canvas { ctx, size in
                        draw(graph, fit: fit, size: size, in: &ctx)
                    }
                    .contentShape(Rectangle())
                    .gesture(SpatialTapGesture().onEnded { value in
                        selected = hitNode(at: value.location, graph: graph, fit: fit, size: geo.size)
                    })
                    .gesture(DragGesture(minimumDistance: 4)
                        .onChanged { value in
                            pan = CGSize(width: lastPan.width + value.translation.width,
                                         height: lastPan.height + value.translation.height)
                        }
                        .onEnded { _ in lastPan = pan })
                    .simultaneousGesture(MagnificationGesture()
                        .onChanged { value in zoom = min(max(lastZoom * value, 0.3), 6) }
                        .onEnded { _ in lastZoom = zoom })

                    if let i = selected, graph.nodes.indices.contains(i) {
                        label(for: graph.nodes[i], graph: graph, fit: fit, size: geo.size)
                    }
                }
                VStack {
                    Spacer()
                    Text("두 손가락으로 확대 · 점을 누르면 이름 · 이름을 누르면 문서")
                        .font(.caption).foregroundStyle(Style.secondary)
                        .padding(10)
                        .background(Style.surface, in: Capsule())
                        .padding(.bottom, 12)
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
        .background(Style.background.ignoresSafeArea())
        .navigationTitle("그래프")
        .navigationBarTitleDisplayMode(.inline)
        .toolbarColorScheme(.dark, for: .navigationBar)
    }

    /// 보이는 영역에 맞추는 기본 배율. 최대 1.2배.
    private func fitScale(_ g: DocGraph, in size: CGSize) -> CGFloat {
        guard let box = bounds(g) else { return 1 }
        let w = max(box.width, 1), h = max(box.height, 1)
        let s = min(size.width * 0.9 / w, size.height * 0.75 / h)
        return min(max(s, 0.05), 1.2)
    }

    private func bounds(_ g: DocGraph) -> CGRect? {
        guard let first = g.nodes.first else { return nil }
        var minX = first.position.x - first.radius, maxX = first.position.x + first.radius
        var minY = first.position.y - first.radius, maxY = first.position.y + first.radius
        for n in g.nodes {
            minX = min(minX, n.position.x - n.radius); maxX = max(maxX, n.position.x + n.radius)
            minY = min(minY, n.position.y - n.radius); maxY = max(maxY, n.position.y + n.radius)
        }
        return CGRect(x: minX, y: minY, width: maxX - minX, height: maxY - minY)
    }

    /// 세계 좌표 → 화면 좌표. 중심은 경계 상자의 가운데.
    private func screen(_ p: CGPoint, graph: DocGraph, fit: CGFloat, size: CGSize) -> CGPoint {
        let c = bounds(graph).map { CGPoint(x: $0.midX, y: $0.midY) } ?? .zero
        let k = fit * zoom
        return CGPoint(x: size.width / 2 + pan.width + (p.x - c.x) * k,
                       y: size.height / 2 + pan.height + (p.y - c.y) * k)
    }

    private func draw(_ g: DocGraph, fit: CGFloat, size: CGSize, in ctx: inout GraphicsContext) {
        for e in g.edges {
            var line = Path()
            line.move(to: screen(g.nodes[e.a].position, graph: g, fit: fit, size: size))
            line.addLine(to: screen(g.nodes[e.b].position, graph: g, fit: fit, size: size))
            ctx.stroke(line, with: .color(.white.opacity(0.22)), lineWidth: 1)
        }
        for (i, n) in g.nodes.enumerated() {
            let p = screen(n.position, graph: g, fit: fit, size: size)
            let r = n.radius
            let rect = CGRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2)
            ctx.fill(Path(ellipseIn: rect), with: .color(Color(hex: n.color)))
            if selected == i {
                ctx.stroke(Path(ellipseIn: rect.insetBy(dx: -4, dy: -4)), with: .color(.white), lineWidth: 1.5)
            }
        }
    }

    /// 점 반지름에 여유(14pt)를 더한 범위 안에서 가장 가까운 노트.
    private func hitNode(at point: CGPoint, graph g: DocGraph, fit: CGFloat, size: CGSize) -> Int? {
        var best: (index: Int, distance: CGFloat)?
        for (i, n) in g.nodes.enumerated() {
            let p = screen(n.position, graph: g, fit: fit, size: size)
            let d = hypot(p.x - point.x, p.y - point.y)
            guard d <= n.radius + 14 else { continue }
            if best == nil || d < best!.distance { best = (i, d) }
        }
        return best?.index
    }

    private func label(for n: DocGraphNode, graph g: DocGraph, fit: CGFloat, size: CGSize) -> some View {
        let p = screen(n.position, graph: g, fit: fit, size: size)
        return Button {
            open(n.path)
        } label: {
            Text(n.name)
                .font(.callout.weight(.semibold))
                .foregroundStyle(.black)
                .padding(.horizontal, 12)
                .padding(.vertical, 6)
                .background(.white, in: Capsule())
        }
        .position(x: p.x, y: p.y - n.radius - 22)
        .accessibilityIdentifier("graph-label")
    }
}
