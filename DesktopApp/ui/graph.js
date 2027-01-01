// Pure calculation for the docs graph: label placement, first-view fit, zoom steps. It does not touch the DOM, so it is tested with node.
// Point positions and colors are decided by core (Rust). Here we only decide what is drawn where at each scale.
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

  // Zoom steps. A label keeps showing at every scale at or above the step where it first appears.
  const ZOOM_LEVELS = [];
  for (let z = MIN_SCALE; z <= MAX_SCALE + 0.01; z *= 1.15) ZOOM_LEVELS.push(z);

  function charWidth(ch) {
    return ch.charCodeAt(0) < 0x80 ? LABEL_ASCII : LABEL_WIDE;
  }

  // Label text width (px), including margins on both sides.
  function labelWidth(text) {
    let w = LABEL_PAD;
    for (const ch of text) w += charWidth(ch);
    return w;
  }

  // Text shrunk to fit the maximum width. If it overflows, the end is cut with an ellipsis (…).
  function labelText(name) {
    if (labelWidth(name) <= LABEL_MAX_WIDTH) return name;
    const chars = Array.from(name);
    let end = chars.length;
    while (end > 0 && labelWidth(chars.slice(0, end).join("") + "…") > LABEL_MAX_WIDTH) end--;
    return chars.slice(0, end).join("") + "…";
  }

  // Builds the label spec from a graph node.
  function labelSpecs(graph) {
    return graph.nodes.map((n) => {
      const text = labelText(n.name);
      return { text, x: n.x, y: n.y, radius: n.radius, width: labelWidth(text) };
    });
  }

  // Label center at scale (screen px, based on the point position). Only the point position follows the scale; the label size stays the same.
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

  // Decides the label position and the scale where it first shows, for each point.
  // Larger points go first. Among four candidate positions, picks the one that does not overlap labels already placed and is visible at the lowest scale.
  // It also must not overlap at any step above that scale. If there is no room, zoom is Infinity (hidden at every scale).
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
        // conflict[k]: whether this candidate overlaps a label already visible at step k.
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

  // Stretches the graph vertically to fit the screen's ratio (never horizontally). aspect is height/width; the stretch ratio is 1..3.
  function stretchToAspect(graph, aspect) {
    const k = Math.min(3, Math.max(1, aspect));
    if (k === 1) return graph;
    return { ...graph, nodes: graph.nodes.map((n) => ({ ...n, y: n.y * k })) };
  }

  // First-view fit. Picks the largest scale at which not only the points but also the labels visible at that scale fit on screen.
  // The returned centreX and centreY are the center in coordinates multiplied by the scale (relative to the points).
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

  // New pan that keeps the mouse position p fixed while changing the scale, given screen-coordinate pan and scale.
  function zoomAt(view, px, py, nextScale) {
    const s = Math.min(MAX_SCALE, Math.max(MIN_SCALE, nextScale));
    const k = s / view.scale;
    return { scale: s, panX: px - (px - view.panX) * k, panY: py - (py - view.panY) * k };
  }

  // Screen coordinates of point n at scale.
  function nodeScreen(n, view) {
    return [n.x * view.scale + view.panX, n.y * view.scale + view.panY];
  }

  // Number of the point at screen coordinates (px, py), or -1 if none. Searches with 4px added to the point radius as slack.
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

  // Number of the visible label at screen coordinates (px, py), or -1 if none. Labels have a fixed size.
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
