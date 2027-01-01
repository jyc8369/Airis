const { test } = require("node:test");
const assert = require("node:assert");
const G = require("../ui/graph.js");

const node = (name, x, y, radius = 4) => ({ name, path: name + ".md", x, y, radius, color: "#8E8E93" });

test("긴 이름은 96px 안으로 줄이고 …를 붙인다", () => {
  const long = "가".repeat(30);
  const t = G.labelText(long);
  assert.ok(t.endsWith("…"));
  assert.ok(G.labelWidth(t) <= 96);
  assert.strictEqual(G.labelText("짧음"), "짧음");
});

test("배치된 이름표는 자기 보이는 배율에서 서로 겹치지 않는다", () => {
  const graph = { nodes: [], edges: [] };
  for (let i = 0; i < 60; i++) {
    const a = (i / 60) * Math.PI * 2;
    graph.nodes.push(node("노드 이름 " + i, Math.cos(a) * (40 + i), Math.sin(a) * (40 + i), 3 + (i % 5)));
  }
  graph.nodes.push(node("Airis", 0, 0, 12));
  const specs = G.labelSpecs(graph);
  const plans = G.planLabels(specs);
  for (let i = 0; i < specs.length; i++) {
    for (let j = i + 1; j < specs.length; j++) {
      const shownI = plans[i].zoom;
      const shownJ = plans[j].zoom;
      if (!Number.isFinite(shownI) || !Number.isFinite(shownJ)) continue;
      const level = Math.max(shownI, shownJ);
      if (level > 8) continue;
      assert.ok(
        !G.labelsOverlap(specs[i], plans[i].placement, specs[j], plans[j].placement, level),
        `이름표 ${i}와 ${j}가 배율 ${level}에서 겹침`
      );
    }
  }
});

test("처음 화면 맞춤은 모든 점을 화면 안에 넣는다", () => {
  const graph = { nodes: [node("a", 0, 0, 10), node("b", 300, 0, 10), node("c", -200, 150, 5)], edges: [] };
  const specs = G.labelSpecs(graph);
  const plans = G.planLabels(specs);
  const fit = G.fitLabeledView(graph, specs, plans, 600, 400);
  assert.ok(fit.scale >= G.MIN_SCALE && fit.scale <= 2);
  for (const n of graph.nodes) {
    const sx = n.x * fit.scale - fit.centreX + 300;
    const sy = n.y * fit.scale - fit.centreY + 200;
    assert.ok(sx - n.radius >= 0 && sx + n.radius <= 600, `x ${sx}`);
    assert.ok(sy - n.radius >= 0 && sy + n.radius <= 400, `y ${sy}`);
  }
});

test("마우스 위치는 확대해도 같은 점을 가리킨다", () => {
  const view = { scale: 1, panX: 50, panY: 30 };
  const before = { x: (100 - view.panX) / view.scale, y: (80 - view.panY) / view.scale };
  const next = G.zoomAt(view, 100, 80, 3);
  const after = { x: (100 - next.panX) / next.scale, y: (80 - next.panY) / next.scale };
  assert.ok(Math.abs(before.x - after.x) < 1e-9 && Math.abs(before.y - after.y) < 1e-9);
  assert.strictEqual(G.zoomAt(view, 0, 0, 100).scale, G.MAX_SCALE);
});

test("점과 이름표를 찾는다", () => {
  const graph = { nodes: [node("가", 0, 0, 5), node("나", 200, 0, 5)], edges: [] };
  const specs = G.labelSpecs(graph);
  const plans = G.planLabels(specs);
  const view = { scale: 1, panX: 100, panY: 100 };
  assert.strictEqual(G.hitNode(graph, view, 102, 101), 0);
  assert.strictEqual(G.hitNode(graph, view, 500, 500), -1);
  const big = { scale: 8, panX: 0, panY: 0 };
  const [cx, cy] = G.labelCentre(specs[1], plans[1].placement, big.scale);
  assert.strictEqual(G.hitLabel(specs, plans, big, cx, cy), 1);
});

test("두 비율 맞춤은 세로로만 늘린다", () => {
  const graph = { nodes: [node("a", 10, 20)], edges: [] };
  assert.strictEqual(G.stretchToAspect(graph, 0.5), graph);
  assert.strictEqual(G.stretchToAspect(graph, 2).nodes[0].y, 40);
  assert.strictEqual(G.stretchToAspect(graph, 9).nodes[0].y, 60);
});
