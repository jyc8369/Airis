import CoreGraphics
import Foundation

/// Dot labels: text width estimation, truncation, placement search, overlap cleanup. Decided in AirisCore before drawing on screen.
public enum DocLabels {
    public static let fontSize: CGFloat = 9
    public static let maxWidth: CGFloat = 90
    public static let height: CGFloat = 12
    public static let gap: CGFloat = 2
    static let padding: CGFloat = 6

    /// Positions to try for a label, in order: below, above, right, left.
    public enum Side: CaseIterable, Sendable {
        case below, above, right, left
    }

    /// Text width estimate: ASCII 0.6em, everything else 1em. Includes the ellipsis; at most \`maxWidth\`.
    public static func width(_ text: String) -> CGFloat {
        min(rawWidth(text) + padding, maxWidth)
    }

    private static func rawWidth(_ text: String) -> CGFloat {
        text.unicodeScalars.reduce(CGFloat(0)) { $0 + ($1.isASCII ? 0.6 : 1.0) * fontSize }
    }

    /// Names wider than the width are shortened with "…".
    public static func display(_ name: String) -> String {
        if rawWidth(name) + padding <= maxWidth { return name }
        var out = ""
        for ch in name {
            if rawWidth(out + String(ch) + "…") + padding > maxWidth { break }
            out.append(ch)
        }
        return out + "…"
    }

    /// One position around a dot (screen coordinates).
    public static func rect(name: String, center: CGPoint, radius: CGFloat, side: Side) -> CGRect {
        let w = width(name)
        let h = height
        switch side {
        case .below:
            return CGRect(x: center.x - w / 2, y: center.y + radius + gap, width: w, height: h)
        case .above:
            return CGRect(x: center.x - w / 2, y: center.y - radius - gap - h, width: w, height: h)
        case .right:
            return CGRect(x: center.x + radius + gap, y: center.y - h / 2, width: w, height: h)
        case .left:
            return CGRect(x: center.x - radius - gap - w, y: center.y - h / 2, width: w, height: h)
        }
    }

    /// Draw order: the highlighted dot, then larger dots, then by name.
    public static func order(_ nodes: [DocGraphNode], selected: Int?) -> [Int] {
        nodes.indices.sorted { a, b in
            if (a == selected) != (b == selected) { return a == selected }
            if nodes[a].size != nodes[b].size { return nodes[a].size > nodes[b].size }
            if nodes[a].name != nodes[b].name { return nodes[a].name < nodes[b].name }
            return a < b
        }
    }

    /// Picks non-overlapping rectangles from the front. Returns the chosen indices (input order).
    public static func pick(_ rects: [CGRect]) -> Set<Int> {
        var placed: [CGRect] = []
        var out = Set<Int>()
        for (i, r) in rects.enumerated() where !placed.contains(where: { $0.intersects(r) }) {
            placed.append(r)
            out.insert(i)
        }
        return out
    }

    /// Nodes whose names are shown at the current scale and position, and their label placement.
    /// For the largest dots first, tries four positions in turn (below, above, right, left) and uses the first one that does not overlap an already placed label or another dot's circle.
    /// The highlighted dot's label is always shown below.
    public static func placements(_ nodes: [DocGraphNode], screen: [CGPoint], selected: Int?) -> [Int: Side] {
        let discs = nodes.indices.map { i -> CGRect in
            let r = nodes[i].radius
            return CGRect(x: screen[i].x - r, y: screen[i].y - r, width: r * 2, height: r * 2)
        }
        var placed: [CGRect] = []
        var out: [Int: Side] = [:]
        for i in order(nodes, selected: selected) {
            if i == selected {
                let r = rect(name: nodes[i].name, center: screen[i], radius: nodes[i].radius, side: .below)
                placed.append(r)
                out[i] = .below
                continue
            }
            for side in Side.allCases {
                let r = rect(name: nodes[i].name, center: screen[i], radius: nodes[i].radius, side: side)
                if placed.contains(where: { $0.intersects(r) }) { continue }
                if discs.indices.contains(where: { $0 != i && discs[$0].intersects(r) }) { continue }
                placed.append(r)
                out[i] = side
                break
            }
        }
        return out
    }

    /// Only the visible nodes in \`placements\`.
    public static func visible(_ nodes: [DocGraphNode], screen: [CGPoint], selected: Int?) -> Set<Int> {
        Set(placements(nodes, screen: screen, selected: selected).keys)
    }

    /// Rectangle covering all dots and placed labels together (screen coordinates). Used when choosing the fit scale.
    public static func extent(_ nodes: [DocGraphNode], screen: [CGPoint]) -> CGRect? {
        var box = CGRect.null
        for i in nodes.indices {
            let r = nodes[i].radius
            box = box.union(CGRect(x: screen[i].x - r, y: screen[i].y - r, width: r * 2, height: r * 2))
        }
        for (i, side) in placements(nodes, screen: screen, selected: nil) {
            box = box.union(rect(name: nodes[i].name, center: screen[i], radius: nodes[i].radius, side: side))
        }
        return box.isNull ? nil : box
    }
}
