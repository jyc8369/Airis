const test = require("node:test");
const assert = require("node:assert");
require("../ui/state.js");
const A = require("../ui/work_model.js");

const item = (id, kind, text_offset, more) => ({ id, kind, title: id, text_offset, ...more });

test("text is cut at character offsets, with items between the parts", () => {
  const text = "Hi 🙂 there\n\nNext";
  const parts = A.workParts(text, [item("a", "command", 10), item("b", "command", 10), item("c", "edit", 12)]);
  assert.deepStrictEqual(parts.map((p) => p.type), ["text", "work", "text"]);
  assert.strictEqual(parts[0].text, "Hi 🙂 there");
  // only the blank gap lies between b and c, so they share one block
  assert.deepStrictEqual(parts[1].items.map((i) => i.id), ["a", "b", "c"]);
  assert.strictEqual(parts[2].text, "Next");
});

test("offsets outside the text and malformed items are harmless", () => {
  assert.deepStrictEqual(A.workParts("ab", [item("x", "read", 99), null, {}]).map((p) => p.type), ["text", "work"]);
  assert.deepStrictEqual(A.workParts("", [item("x", "read", -3)]).map((p) => p.type), ["work"]);
  assert.deepStrictEqual(A.workParts("ab", undefined).map((p) => p.type), ["text"]);
});

test("adjacent items group, edits and reports keep their own rows", () => {
  const groups = A.workGroups([item("1", "command"), item("2", "command"), item("3", "edit"), item("4", "edit"),
    item("5", "mcp"), item("6", "web"), item("7", "agent"), item("8", "command")]);
  assert.deepStrictEqual(groups.map(A.workGroupLabel), ["Ran 2 commands", "3", "4", "Used 2 tools", "Report from subagent · 7", "8"]);
  assert.strictEqual(A.workItemLabel(item("t", "read", 0, { path: "/a/b/c.rs" })), "Read c.rs");
});

test("counts only for edits that are not hidden", () => {
  assert.deepStrictEqual(A.workCounts(item("e", "edit", 0, { added: 70, removed: 2 })), { added: 70, removed: 2 });
  assert.strictEqual(A.workCounts(item("e", "edit", 0, { hidden: true, added: 1 })), null);
  assert.strictEqual(A.workCounts(item("c", "command", 0)), null);
});

test("the store keeps a running reply's items until the reply is recorded", () => {
  const store = A.createStore();
  const work = (index, id) => store.apply({ n: index + 1, id: 1, type: "work", index, item: { id, kind: "command" } });
  work(1, "b");
  work(0, "a");
  work(0, "a");
  assert.deepStrictEqual(store.liveWork(1).map((i) => i.id), ["a", "b"]);
  store.apply({ n: 9, id: 1, type: "message", entry: { seq: 2, role: "user" } });
  assert.strictEqual(store.liveWork(1).length, 2);
  store.apply({ n: 10, id: 1, type: "message", entry: { seq: 3, role: "assistant" } });
  assert.strictEqual(store.liveWork(1).length, 0);
  work(0, "c");
  store.forgetWork();
  assert.strictEqual(store.liveWork(1).length, 0);
});
