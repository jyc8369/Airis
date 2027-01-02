const { test } = require("node:test");
const assert = require("node:assert");
const fs = require("node:fs");
const path = require("node:path");
const Approval = require("../ui/approval.js");

const UI = path.join(__dirname, "..", "ui");
const card = (extra) => ({ kind: "worker", caption: "Claude", name: "api", task: "Reading", tone: "running", stateLine: "Running · 02:10", level: 0, ...extra });

test("a waiting card takes the approval tone and label, and keeps its clock", () => {
  const c = Approval.approvalCard(card(), true);
  assert.equal(c.tone, "approval");
  assert.equal(c.stateLine, "Waiting for approval · 02:10");
  assert.equal(c.name, "api", "the rest of the card is kept");
});

test("a card that is not waiting comes back unchanged", () => {
  const c = card();
  assert.equal(Approval.approvalCard(c, false), c);
  assert.equal(Approval.approvalCard(c, undefined), c);
});

test("a finished or failed card is never shown as waiting", () => {
  for (const tone of ["done", "failed"]) {
    const c = card({ tone, stateLine: "Done · 00:40" });
    assert.equal(Approval.approvalCard(c, true), c, tone);
  }
});

test("a queued card can wait for approval too, and a missing card is passed through", () => {
  assert.equal(Approval.approvalCard(card({ tone: "queued", stateLine: "Queued · 00:05" }), true).stateLine, "Waiting for approval · 00:05");
  assert.equal(Approval.approvalCard(null, true), null);
});

test("styling hooks are the tone and the kind, and orange is the approval colour", () => {
  const c = Approval.approvalCard(card({ kind: "worker" }), true);
  assert.deepEqual(Approval.hooks(c), { "data-tone": "approval", "data-kind": "worker" });
  assert.equal(Approval.COLOR, "#f59e0b");
  const css = fs.readFileSync(path.join(UI, "style.css"), "utf8");
  assert.match(css, /\.ag-card\[data-tone="approval"\][^}]*--stripe: #f59e0b/, "the stylesheet colours the approval tone orange");
});

test("approval.js is not loaded or connected: no page script, and the app does not call it", () => {
  const html = fs.readFileSync(path.join(UI, "index.html"), "utf8");
  assert.doesNotMatch(html, /approval\.js/);
  for (const file of ["app.js", "state.js", "titlebar.js", "docs.js", "graph.js", "diagrams.js"]) {
    assert.doesNotMatch(fs.readFileSync(path.join(UI, file), "utf8"), /approval\.js|AirisApproval|approvalCard/, file);
  }
});
