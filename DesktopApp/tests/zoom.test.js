const test = require("node:test");
const assert = require("node:assert/strict");
const Z = require("../ui/zoom");
const view = { w: 400, h: 300 };
const image = { w: 800, h: 400 };

test("fit respects both axes and never enlarges small images", () => {
  assert.equal(Z.fitScale(view, image), 0.5);
  assert.equal(Z.fitScale(view, { w: 100, h: 100 }), 1);
  assert.equal(Z.fitScale(view, { w: 100, h: 1200 }), 0.25);
});

test("zoom anchors a point and clamps to fit and maximum", () => {
  const state = { scale: 0.5, x: 0, y: 0 };
  assert.deepEqual(Z.zoom(view, image, state, 1, { x: 50, y: 20 }), { scale: 1, x: -50, y: -20 });
  assert.deepEqual(Z.zoom(view, image, state, 0.1), state);
  assert.equal(Z.zoom(view, image, state, 100).scale, 8);
});

test("pan cannot expose empty space beyond the image edges", () => {
  assert.deepEqual(Z.constrain(view, image, { scale: 1, x: 900, y: -900 }), { scale: 1, x: 200, y: -50 });
  assert.deepEqual(Z.constrain(view, image, { scale: 0.5, x: 90, y: -90 }), { scale: 0.5, x: 0, y: 0 });
});
