// 문서 그래프의 순수 계산: 이름표 배치, 처음 화면 맞춤, 확대 단계. DOM을 만지지 않으므로 node로 시험한다.
// 점의 위치와 색은 core(Rust)가 정한다. 여기서는 배율에 따라 무엇을 어디에 그릴지만 정한다.
(function (root) {
  "use strict";

  const LABEL_HEIGHT = 12;
  const LABEL_GAP = 2;
  const LABEL_MAX_WIDTH = 96;
  const LABEL_PAD = 6;
  const LABEL_ASCII = 5.6;
  const LABEL_WIDE = 10;
  const PLACE_BELOW = 0;
  const PLACE_ABOVE = 1;
  const PLACE_RIGHT = 2;
  const PLACE_LEFT = 3;
  const MIN_SCALE = 0.2;
  const MAX_SCALE = 8;

  // 확대 단계. 이름표는 처음 보일 단계 이상의 배율에서 계속 보인다.
  const ZOOM_LEVELS = [];
  for (let z = MIN_SCALE; z <= MAX_SCALE + 0.01; z *= 1.15) ZOOM_LEVELS.push(z);

  function charWidth(ch) {
    return ch.charCodeAt(0) < 0x80 ? LABEL_ASCII : LABEL_WIDE;
  }

  // 이름표 글의 너비(px), 양쪽 여백 포함.
  function labelWidth(text) {
    let w = LABEL_PAD;
    for (const ch of text) w += charWidth(ch);
    return w;
  }

  // 최대 너비에 맞춰 줄인 글. 넘치면 끝을 …로 줄인다.
  function labelText(name) {
    if (labelWidth(name) <= LABEL_MAX_WIDTH) return name;
    const chars = Array.from(name);
    let end = chars.length;
    while (end > 0 && labelWidth(chars.slice(0, end).join("") + "…") > LABEL_MAX_WIDTH) end--;
    return chars.slice(0, end).join("") + "…";
  }

  // 그래프 노드에서 이름표 명세를 만든다.
  function labelSpecs(graph) {
    return graph.nodes.map((n) => {
      const text = labelText(n.name);
      return { text, x: n.x, y: n.y, radius: n.radius, width: labelWidth(text) };
    });
  }

  // 배율 scale에서 이름표의 중심(화면 px, 점의 위치 기준). 점 위치만 배율을 따르고 이름표 크기는 그대로다.
  function labelCentre(spec, placement, scale) {
    const ax = spec.x * scale;
    const ay = spec.y * scale;
    const gap = spec.radius + LABEL_GAP;
    const halfW = spec.width / 2;
    const halfH = LABEL_HEIGHT / 2;
    switch (placement) {
      case PLACE_BELOW: return [ax, ay + gap + halfH];
      case PLACE_ABOVE: return [ax, ay - gap - halfH];
      case PLACE_RIGHT: return [ax + gap + halfW, ay];
      default: return [ax - gap - halfW, ay];
    }
  }

  function labelsOverlap(a, pa, b, pb, scale) {
    const [ax, ay] = labelCentre(a, pa, scale);
    const [bx, by] = labelCentre(b, pb, scale);
    return Math.abs(ax - bx) < (a.width + b.width) / 2 && Math.abs(ay - by) < LABEL_HEIGHT;
  }

  // 점마다 이름표 위치와 처음 보이는 배율을 정한다.
  // 큰 점부터 맡기고, 네 후보 위치 가운데 이미 자리 잡은 이름표와 겹치지 않고 가장 낮은 배율에서 보이는 곳을 고른다.
  // 그 배율 위의 모든 단계에서도 겹치지 않는다. 자리가 없으면 zoom은 Infinity(어느 배율에서도 숨김).
  function planLabels(specs, levels = ZOOM_LEVELS) {
    const n = specs.length;
    const top = levels.length;
    const shown = new Array(n).fill(-1);
    const place = new Array(n).fill(PLACE_BELOW);
    const placed = [];
    const order = specs.map((_, i) => i).sort((a, b) => specs[b].radius - specs[a].radius || a - b);
    for (const i of order) {
      let bestFrom = top;
      let bestPlace = PLACE_BELOW;
      for (let p = PLACE_BELOW; p <= PLACE_LEFT; p++) {
        // conflict[k]: 단계 k에서 이미 보이는 이름표와 이 후보가 겹치는가.
        const conflict = new Array(top);
        for (let k = 0; k < top; k++) {
          conflict[k] = placed.some((j) => shown[j] >= 0 && shown[j] <= k && labelsOverlap(specs[i], p, specs[j], place[j], levels[k]));
        }
        let from = top;
        for (let k = top - 1; k >= 0; k--) {
          if (conflict[k]) break;
          from = k;
        }
        if (from < bestFrom) {
          bestFrom = from;
          bestPlace = p;
        }
      }
      place[i] = bestPlace;
      if (bestFrom < top) {
        shown[i] = bestFrom;
        placed.push(i);
      }
    }
    return specs.map((_, i) => ({ zoom: shown[i] >= 0 ? levels[shown[i]] : Infinity, placement: place[i] }));
  }

  // 화면 비율에 맞춰 그래프를 세로로 늘린다(가로로는 늘리지 않는다). aspect는 높이/너비, 늘리는 비율은 1..3.
  function stretchToAspect(graph, aspect) {
    const k = Math.min(3, Math.max(1, aspect));
    if (k === 1) return graph;
    return { ...graph, nodes: graph.nodes.map((n) => ({ ...n, y: n.y * k })) };
  }

  // 처음 화면 맞춤. 점만이 아니라 그 배율에서 보이는 이름표까지 화면 안에 들어오는 가장 큰 배율을 고른다.
  // 반환의 centreX, centreY는 배율을 곱한 좌표(점 기준)의 가운데다.
  function fitLabeledView(graph, specs, plans, widthPx, heightPx, margin = 6) {
    if (!graph.nodes.length || widthPx <= 0 || heightPx <= 0) return { scale: 1, centreX: 0, centreY: 0 };
    const availW = widthPx - 2 * margin;
    const availH = heightPx - 2 * margin;
    for (let s = 2; s >= MIN_SCALE - 1e-4; s = Math.round((s - 0.01) * 100) / 100) {
      let minX = Infinity, maxX = -Infinity, minY = Infinity, maxY = -Infinity;
      const include = (l, t, r, b) => {
        minX = Math.min(minX, l); maxX = Math.max(maxX, r);
        minY = Math.min(minY, t); maxY = Math.max(maxY, b);
      };
      for (const n of graph.nodes) {
        const cx = n.x * s, cy = n.y * s;
        include(cx - n.radius, cy - n.radius, cx + n.radius, cy + n.radius);
      }
      specs.forEach((spec, i) => {
        const plan = plans[i];
        if (plan.zoom > s) return;
        const [cx, cy] = labelCentre(spec, plan.placement, s);
        include(cx - spec.width / 2, cy - LABEL_HEIGHT / 2, cx + spec.width / 2, cy + LABEL_HEIGHT / 2);
      });
      if (maxX - minX <= availW && maxY - minY <= availH) {
        return { scale: s, centreX: (minX + maxX) / 2, centreY: (minY + maxY) / 2 };
      }
    }
    return { scale: MIN_SCALE, centreX: 0, centreY: 0 };
  }

  // 화면 좌표 pan과 배율 scale에서 마우스 위치 p를 고정한 채 배율을 바꾼 새 pan.
  function zoomAt(view, px, py, nextScale) {
    const s = Math.min(MAX_SCALE, Math.max(MIN_SCALE, nextScale));
    const k = s / view.scale;
    return { scale: s, panX: px - (px - view.panX) * k, panY: py - (py - view.panY) * k };
  }

  // 배율 scale에서 점 n의 화면 좌표.
  function nodeScreen(n, view) {
    return [n.x * view.scale + view.panX, n.y * view.scale + view.panY];
  }

  // 화면 좌표 (px, py)에 있는 점의 번호, 없으면 -1. 점 반지름에 여유 4px를 더해 찾는다.
  function hitNode(graph, view, px, py) {
    let best = -1;
    let bestD = Infinity;
    graph.nodes.forEach((n, i) => {
      const [sx, sy] = nodeScreen(n, view);
      const d = Math.hypot(sx - px, sy - py);
      if (d <= Math.max(n.radius, 4) + 4 && d < bestD) {
        best = i;
        bestD = d;
      }
    });
    return best;
  }

  // 화면 좌표 (px, py)에 있는 보이는 이름표의 번호, 없으면 -1. 이름표는 고정 크기다.
  function hitLabel(specs, plans, view, px, py) {
    for (let i = specs.length - 1; i >= 0; i--) {
      const plan = plans[i];
      if (plan.zoom > view.scale) continue;
      const [cx, cy] = labelCentre(specs[i], plan.placement, view.scale);
      const sx = cx + view.panX, sy = cy + view.panY;
      const halfW = specs[i].width / 2;
      if (Math.abs(px - sx) <= halfW && Math.abs(py - sy) <= LABEL_HEIGHT / 2) return i;
    }
    return -1;
  }

  const api = {
    ZOOM_LEVELS, LABEL_HEIGHT, MIN_SCALE, MAX_SCALE,
    labelWidth, labelText, labelSpecs, labelCentre, labelsOverlap, planLabels,
    stretchToAspect, fitLabeledView, zoomAt, nodeScreen, hitNode, hitLabel,
  };
  root.AirisGraph = api;
  if (typeof module !== "undefined") module.exports = api;
})(typeof window !== "undefined" ? window : globalThis);
