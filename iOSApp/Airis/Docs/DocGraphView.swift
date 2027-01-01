import AirisCore
import Foundation
import SwiftUI

extension Color {
    /// "#RRGGBB". Gray if it does not match.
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

/// Coordinate transform that fits the graph to the screen. Centers the bounding box on the screen center.
private struct Viewport {
    static let maxFit: CGFloat = 1.6

    let graph: DocGraph
    let size: CGSize
    let zoom: CGFloat
    let pan: CGSize
    let fit: CGFloat
    let center: CGPoint

    private init(graph: DocGraph, size: CGSize, zoom: CGFloat, pan: CGSize, fit: CGFloat, center: CGPoint) {
        self.graph = graph
        self.size = size
        self.zoom = zoom
        self.pan = pan
        self.fit = fit
        self.center = center
    }

    /// Scale and center so the dots fit the bounds. Then lowers the scale so the name labels also fit on screen (computed twice).
    init(graph: DocGraph, size: CGSize, zoom: CGFloat, pan: CGSize) {
        var fit: CGFloat = 1
        var center = CGPoint.zero
        if let first = graph.nodes.first {
            var minX = first.position.x - first.radius, maxX = first.position.x + first.radius
            var minY = first.position.y - first.radius, maxY = first.position.y + first.radius
            for n in graph.nodes {
                minX = min(minX, n.position.x - n.radius)
                maxX = max(maxX, n.position.x + n.radius)
                minY = min(minY, n.position.y - n.radius)
                maxY = max(maxY, n.position.y + n.radius)
            }
            let w = max(maxX - minX, 1), h = max(maxY - minY, 1)
            fit = min(max(min(size.width * 0.92 / w, size.height * 0.9 / h), 0.05), Self.maxFit)
            center = CGPoint(x: (minX + maxX) / 2, y: (minY + maxY) / 2)
            for _ in 0..<2 {
                let probe = Viewport(graph: graph, size: size, zoom: 1, pan: .zero, fit: fit, center: center)
                guard let box = DocLabels.extent(graph.nodes, screen: probe.screen) else { break }
                let halfW = max(abs(box.minX - size.width / 2), abs(box.maxX - size.width / 2))
                let halfH = max(abs(box.minY - size.height / 2), abs(box.maxY - size.height / 2))
                let shrink = min(1, size.width * 0.46 / max(halfW, 1), size.height * 0.45 / max(halfH, 1))
                fit *= shrink
            }
        }
        self.init(graph: graph, size: size, zoom: zoom, pan: pan, fit: fit, center: center)
    }

    func point(_ p: CGPoint) -> CGPoint {
        let k = fit * zoom
        return CGPoint(x: size.width / 2 + pan.width + (p.x - center.x) * k,
                       y: size.height / 2 + pan.height + (p.y - center.y) * k)
    }

    var screen: [CGPoint] { graph.nodes.map { point($0.position) } }
}

/// Graph: dots are notes, lines are wikilinks. Names sit under the dots (on overlap the larger dot wins; the rest appear when zoomed in).
/// Pinch to zoom, drag to pan, tap a dot to highlight it, tap a name to open the document.
struct DocGraphView: View {
    let model: DocsModel
    let open: (String) -> Void

    /// For testing: AIRIS_TEST_ZOOM=2 sets the initial zoom (DEBUG builds only).
    private static var startZoom: CGFloat {
        #if DEBUG
        if let v = ProcessInfo.processInfo.environment["AIRIS_TEST_ZOOM"], let z = Double(v) { return CGFloat(z) }
        #endif
        return 1
    }

    @State private var zoom: CGFloat = DocGraphView.startZoom
    @State private var lastZoom: CGFloat = DocGraphView.startZoom
    @State private var pan: CGSize = .zero
    @State private var lastPan: CGSize = .zero
    @State private var selected: Int?

    var body: some View {
        GeometryReader { geo in
            let graph = model.graph ?? DocGraph(nodes: [], edges: [])
            let view = Viewport(graph: graph, size: geo.size, zoom: zoom, pan: pan)
            ZStack {
                if graph.nodes.isEmpty {
                    Text("No notes to graph.").foregroundStyle(Style.secondary)
                } else {
                    Canvas { ctx, _ in
                        draw(view, in: &ctx)
                    }
                    .contentShape(Rectangle())
                    .gesture(SpatialTapGesture().onEnded { value in
                        handleTap(value.location, view)
                    })
                    .gesture(DragGesture(minimumDistance: 4)
                        .onChanged { value in
                            pan = CGSize(width: lastPan.width + value.translation.width,
                                         height: lastPan.height + value.translation.height)
                        }
                        .onEnded { _ in lastPan = pan })
                    .simultaneousGesture(MagnificationGesture()
                        .onChanged { value in zoom = min(max(lastZoom * value, 0.3), 8) }
                        .onEnded { _ in lastZoom = zoom })
                }
            }
            .frame(width: geo.size.width, height: geo.size.height)
        }
        .background(Style.background.ignoresSafeArea())
        .navigationTitle("Graph")
        .navigationBarTitleDisplayMode(.inline)
        .toolbarColorScheme(.dark, for: .navigationBar)
    }

    private func draw(_ v: Viewport, in ctx: inout GraphicsContext) {
        let g = v.graph
        let screen = v.screen
        for e in g.edges {
            var line = Path()
            line.move(to: screen[e.a])
            line.addLine(to: screen[e.b])
            ctx.stroke(line, with: .color(.white.opacity(0.22)), lineWidth: 1)
        }
        for (i, n) in g.nodes.enumerated() {
            let p = screen[i]
            let r = n.radius
            let rect = CGRect(x: p.x - r, y: p.y - r, width: r * 2, height: r * 2)
            ctx.fill(Path(ellipseIn: rect), with: .color(Color(hex: n.color)))
            if selected == i {
                ctx.stroke(Path(ellipseIn: rect.insetBy(dx: -4, dy: -4)), with: .color(.white), lineWidth: 1.5)
            }
        }
        for (i, side) in DocLabels.placements(g.nodes, screen: screen, selected: selected).sorted(by: { $0.key < $1.key }) {
            let n = g.nodes[i]
            let rect = DocLabels.rect(name: n.name, center: screen[i], radius: n.radius, side: side)
            let isSelected = selected == i
            let text = Text(DocLabels.display(n.name))
                .font(.system(size: DocLabels.fontSize, weight: isSelected ? .semibold : .regular))
                .foregroundColor(.white.opacity(isSelected ? 1 : 0.8))
            ctx.draw(text, at: CGPoint(x: rect.midX, y: rect.midY), anchor: .center)
        }
    }

    /// Checks the name label first (opens the document). If none, finds the dot and highlights it. Tapping empty space clears the highlight.
    private func handleTap(_ at: CGPoint, _ v: Viewport) {
        let screen = v.screen
        let nodes = v.graph.nodes
        for (i, side) in DocLabels.placements(nodes, screen: screen, selected: selected) {
            let rect = DocLabels.rect(name: nodes[i].name, center: screen[i], radius: nodes[i].radius, side: side)
            if rect.insetBy(dx: -4, dy: -4).contains(at) {
                open(nodes[i].path)
                return
            }
        }
        var best: (index: Int, distance: CGFloat)?
        for (i, n) in nodes.enumerated() {
            let d = hypot(screen[i].x - at.x, screen[i].y - at.y)
            guard d <= n.radius + 14 else { continue }
            if best == nil || d < best!.distance { best = (i, d) }
        }
        selected = best?.index
    }
}
