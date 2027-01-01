import CoreGraphics
import Foundation

/// 점 이름표: 글자 폭 추정, 말줄임, 자리 찾기, 겹침 정리. 화면에 그리기 전에 AirisCore에서 정한다.
public enum DocLabels {
    public static let fontSize: CGFloat = 9
    public static let maxWidth: CGFloat = 90
    public static let height: CGFloat = 12
    public static let gap: CGFloat = 2
    static let padding: CGFloat = 6

    /// 이름표를 놓아 볼 자리. 순서대로 아래, 위, 오른쪽, 왼쪽.
    public enum Side: CaseIterable, Sendable {
        case below, above, right, left
    }

    /// 글자 폭 근사: ASCII 0.6em, 그 밖 1em. 말줄임을 포함해 최대 `maxWidth`.
    public static func width(_ text: String) -> CGFloat {
        min(rawWidth(text) + padding, maxWidth)
    }

    private static func rawWidth(_ text: String) -> CGFloat {
        text.unicodeScalars.reduce(CGFloat(0)) { $0 + ($1.isASCII ? 0.6 : 1.0) * fontSize }
    }

    /// 폭을 넘는 이름은 "…"으로 줄인다.
    public static func display(_ name: String) -> String {
        if rawWidth(name) + padding <= maxWidth { return name }
        var out = ""
        for ch in name {
            if rawWidth(out + String(ch) + "…") + padding > maxWidth { break }
            out.append(ch)
        }
        return out + "…"
    }

    /// 점 둘레의 한 자리(화면 좌표).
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

    /// 그리는 순서: 강조한 점, 점 크기 큰 것, 이름순.
    public static func order(_ nodes: [DocGraphNode], selected: Int?) -> [Int] {
        nodes.indices.sorted { a, b in
            if (a == selected) != (b == selected) { return a == selected }
            if nodes[a].size != nodes[b].size { return nodes[a].size > nodes[b].size }
            if nodes[a].name != nodes[b].name { return nodes[a].name < nodes[b].name }
            return a < b
        }
    }

    /// 앞에서부터 겹치지 않는 사각형만 고른다. 반환: 고른 인덱스(입력 순서).
    public static func pick(_ rects: [CGRect]) -> Set<Int> {
        var placed: [CGRect] = []
        var out = Set<Int>()
        for (i, r) in rects.enumerated() where !placed.contains(where: { $0.intersects(r) }) {
            placed.append(r)
            out.insert(i)
        }
        return out
    }

    /// 지금 배율과 위치에서 이름을 보여 줄 노드와 그 자리.
    /// 큰 점부터 네 자리(아래, 위, 오른쪽, 왼쪽)를 차례로 보고, 이미 정한 이름표나 다른 점의 원과 겹치지 않는 첫 자리를 쓴다.
    /// 강조한 점은 항상 아래에 보인다.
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

    /// `placements`에서 보이는 노드만.
    public static func visible(_ nodes: [DocGraphNode], screen: [CGPoint], selected: Int?) -> Set<Int> {
        Set(placements(nodes, screen: screen, selected: selected).keys)
    }

    /// 점과 배치된 이름표 전체가 차지하는 사각형(화면 좌표). 맞춤 배율을 정할 때 쓴다.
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
