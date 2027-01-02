const { test } = require("node:test");
const assert = require("node:assert");
const { createStore, isSendKey, choices, apiBlockText } = require("../ui/state.js");

const info = (id, extra) => ({ id, title: "t", engine: "claude", state: "idle", updated: 1, ...extra });
const snap = (over) => ({ info: info(1), entries: [], partial: "", status: null, cursor: 10, ...over });
const entry = (seq, role) => ({ seq, role, text: "x", ok: true, time: seq });

test("읽는 동안 온 알림은 cursor 다음 것만 붙인다", () => {
  const s = createStore();
  const ticket = s.beginLoad(1);
  s.apply({ n: 10, id: 1, type: "text", text: "이미" });
  s.apply({ n: 11, id: 1, type: "text", text: "새것" });
  s.apply({ n: 12, id: 2, type: "text", text: "남의 것" });
  s.finishLoad(ticket, snap({ partial: "이미" }));
  assert.equal(s.open.partial, "이미새것");
});

test("다시 연결한 뒤에는 새 cursor를 따른다 (서버가 다시 시작해 번호가 줄어도)", () => {
  const s = createStore();
  s.finishLoad(s.beginLoad(1), snap({ cursor: 500 }));
  s.finishLoad(s.beginLoad(1), snap({ cursor: 2 }));
  s.apply({ n: 3, id: 1, type: "text", text: "a" });
  assert.equal(s.open.partial, "a");
});

test("늦게 끝난 옛 읽기는 버린다", () => {
  const s = createStore();
  const old = s.beginLoad(1);
  const now = s.beginLoad(2);
  assert.equal(s.finishLoad(old, snap()), false);
  assert.equal(s.finishLoad(now, snap({ info: info(2) })), true);
  assert.equal(s.open.id, 2);
});

test("답 기록이 오면 흘러온 글을 지우고 중복 기록은 넣지 않는다", () => {
  const s = createStore();
  s.finishLoad(s.beginLoad(1), snap({ entries: [entry(1, "user")], partial: "abc", status: "Thinking" }));
  s.apply({ n: 11, id: 1, type: "message", entry: entry(2, "assistant") });
  s.apply({ n: 12, id: 1, type: "message", entry: entry(2, "assistant") });
  assert.deepEqual([s.open.entries.length, s.open.partial, s.open.status], [2, "", null]);
});

test("assistant attachments survive live messages and history, including file-only replies", () => {
  const s = createStore();
  const attachments = [{ id: "a", name: "reply.png", size: 74 }, { id: "b", name: "reply.txt", size: 20 }];
  const replies = [
    { ...entry(2, "assistant"), attachments },
    { ...entry(3, "assistant"), text: "", attachments },
  ];
  s.finishLoad(s.beginLoad(1), snap({ partial: "stream", status: "Thinking" }));
  for (const reply of replies) s.apply({ n: 10 + reply.seq, id: 1, type: "message", entry: reply });
  assert.deepEqual(s.open.entries, replies);
  assert.equal(s.open.partial, "");
  assert.equal(s.open.status, null);
  s.close();
  s.finishLoad(s.beginLoad(1), snap({ entries: replies, cursor: 13 }));
  assert.deepEqual(s.open.entries, replies);
});

test("목록: 진행 중과 최근, 지운 대화는 되살아나지 않는다", () => {
  const s = createStore();
  s.setList([info(1, { state: "queued" }), info(2), info(3)]);
  s.apply({ n: 1, id: 2, type: "deleted" });
  s.setList([info(1, { state: "queued" }), info(2), info(3)]);
  const g = s.grouped();
  assert.deepEqual([g.running.map((c) => c.id), g.recent.map((c) => c.id)], [[1], [3]]);
  assert.equal(s.isRunning(1), true);
});

test("done의 모델, 추론, 컨텍스트를 기억한다", () => {
  const s = createStore();
  s.apply({ n: 1, id: 1, type: "done", done: { model: "m", effort: null, context: 5 } });
  assert.deepEqual(s.meta.get(1), { model: "m", effort: undefined, context: 5 });
});

test("한글 조합 중의 Enter는 보내지 않는다", () => {
  const key = (over) => ({ key: "Enter", shiftKey: false, isComposing: false, keyCode: 13, ...over });
  assert.equal(isSendKey(key()), true);
  assert.equal(isSendKey(key({ isComposing: true, keyCode: 229 })), false);
  assert.equal(isSendKey(key({ keyCode: 229 })), false);
  assert.equal(isSendKey(key({ shiftKey: true })), false);
});

test("모델과 추론은 목록에서만 고른다", () => {
  const catalog = { claude: [{ id: "a", label: "A", efforts: ["low"] }] };
  const values = (list) => list.map((o) => o.value);
  const none = choices({}, "claude", "a", "low");
  assert.deepEqual([values(none.models), values(none.efforts), none.model, none.effort], [[""], [""], "", ""]);
  const base = choices(catalog, "claude", "", "low");
  assert.deepEqual([values(base.models), values(base.efforts), base.effort], [["", "a"], [""], ""]);
  const picked = choices(catalog, "claude", "a", "low");
  assert.deepEqual([values(picked.efforts), picked.model, picked.effort], [["", "low"], "a", "low"]);
  assert.equal(choices(catalog, "claude", "a", "max").effort, "");
  assert.deepEqual(values(choices(catalog, "legacy", "a", "low").models), [""]);
});

test("API 버전이 맞지 않으면 어느 쪽을 고칠지 말한다", () => {
  const info = (over) => ({ app: "0.1", server: "0.2", side: "app_older", ...over });
  assert.match(apiBlockText(info()), /App API version: 0\.1\nServer API version: 0\.2\n\nUpdate the app\.$/);
  assert.match(apiBlockText(info({ server: "0.0", side: "server_older" })), /Update the server\./);
  assert.doesNotMatch(apiBlockText(info({ server: "beta", side: "unknown" })), /[Uu]pdate/);
});

test("서버가 api 값을 보내지 않으면 알 수 없음이라고 쓴다", () => {
  const text = apiBlockText({ app: "0.1", server: null, side: "unknown" });
  assert.match(text, /Server API version: unknown/);
  assert.match(text, /may be an older server\./);
});

const S = require("../ui/state.js");

test("보관한 대화는 아카이브 구역에만 보인다", () => {
  const s = createStore();
  s.setList([info(1), info(2, { archived: true }), info(3, { archived: true, state: "running" })]);
  const g = s.grouped();
  assert.deepEqual([g.recent.map((c) => c.id), g.running.map((c) => c.id), g.archived.map((c) => c.id)], [[1], [3], [2]]);
});

test("컨텍스트 비율은 창 크기가 있을 때만 있고 70%와 90%에서 바뀐다", () => {
  assert.equal(S.contextPercent({ used: 10, window: null }), null);
  assert.equal(S.contextPercent(null), null);
  assert.equal(S.contextPercent({ used: 50, window: 200 }), 25);
  assert.equal(S.contextLevel(null), "normal");
  assert.equal(S.contextLevel(79.9), "normal");
  assert.equal(S.contextLevel(80), "warn");
  assert.equal(S.contextLevel(94.9), "warn");
  assert.equal(S.contextLevel(95), "danger");
});

test("컨텍스트 상세는 서버가 준 값만 보인다", () => {
  const withWindow = S.contextRows({ engine: "claude", context: { used: 84000, window: 200000, compactions: 1, updated: 0 } }, {});
  assert.deepEqual(withWindow.map((r) => r[0]), ["Tokens used", "Context window", "Tokens left", "Engine", "Model", "Compactions"]);
  assert.equal(withWindow.find((r) => r[0] === "Tokens left")[1], "116,000");
  const bare = S.contextRows({ engine: "legacy", context: { used: 5, window: null, compactions: 0, updated: 0 } }, {});
  assert.deepEqual(bare.map((r) => r[0]), ["Tokens used", "Engine", "Model", "Compactions"]);
  assert.deepEqual(S.contextRows({ engine: "claude", context: null }, {}), []);
});

test("하위 에이전트 시간과 상태 글", () => {
  assert.equal(S.agentElapsed({ started: 0, ended: 288000 }, 999999), "4m 48s");
  assert.equal(S.agentElapsed({ started: 0, ended: null }, 30000), "30s");
  assert.equal(S.agentElapsed({ started: 0, ended: null }, 3_900_000), "1h 5m");
  assert.equal(S.agentStateLabel("running"), "Running");
  assert.equal(S.agentStateLabel("weird"), "Done");
  assert.equal(S.runningAgentCount({ agents: [{ state: "running" }, { state: "done" }] }), 1);
});

test("첨부 한도와 종류와 이름", () => {
  assert.equal(S.attachmentProblem(10, [1]), null);
  assert.match(S.attachmentProblem(11, []), /10 files/);
  assert.match(S.attachmentProblem(1, [20 * 1024 * 1024 + 1]), /20 MB/);
  assert.equal(S.attachmentKind("a.PNG"), "image");
  assert.equal(S.attachmentKind("회의록.pdf"), "pdf");
  assert.equal(S.attachmentKind("run.sh"), "other");
  assert.equal(S.attachmentExtension("C:\\x\\메모.txt"), "TXT");
  assert.equal(S.attachmentExtension("README"), "FILE");
  assert.equal(S.formatBytes(587), "587 B");
  assert.equal(S.formatBytes(2 * 1024 * 1024), "2.0MB");
});

test("모델 설명은 서버가 준 것만 옮긴다", () => {
  const catalog = { claude: [{ id: "a", label: "A", description: "빠름", efforts: [] }, { id: "b", label: "B" }] };
  const [, a, b] = choices(catalog, "claude", "", "").models;
  assert.deepEqual([a.description, b.description], ["빠름", ""]);
});

test("입력창 / 명령은 이름이 맞을 때만 명령이다", () => {
  assert.deepEqual(S.parseSlash("/btw 이건 무슨 뜻?"), { name: "btw", arg: "이건 무슨 뜻?" });
  assert.deepEqual(S.parseSlash("/btw"), { name: "btw", arg: "" });
  assert.deepEqual(S.parseSlash("/fork  첫 메시지 \n둘째"), { name: "fork", arg: "첫 메시지 \n둘째" });
  assert.equal(S.parseSlash("/btwx 질문"), null);
  assert.equal(S.parseSlash("/unknown"), null);
  assert.equal(S.parseSlash("안녕 /btw"), null);
});


test("slash suggestions match only a single command prefix", () => {
  assert.deepEqual(S.slashMatches("/", false, false), ["btw", "fork"]);
  assert.deepEqual(S.slashMatches("/", true, false), ["btw", "fork", "compact"]);
  assert.deepEqual(S.slashMatches("/f", true, false), ["fork"]);
  assert.deepEqual(S.slashMatches("/btw", false, false), ["btw"]);
  for (const text of [" /", "/unknown", "/btw ", "/btw arg", "/b\n", "hello /"]) {
    assert.deepEqual(S.slashMatches(text, true, false), []);
  }
  assert.deepEqual(S.slashMatches("/", true, true), []);
  assert.equal(S.parseSlash("/compact"), null);
  assert.deepEqual(S.parseSlash("/compact ", true), { name: "compact", arg: "" });
  assert.equal(S.parseSlash("/compact arg", true), null);
});

test("곁대화 탭은 원본 대화별로 나뉘고 이어 묻기 문답은 끝난 것만 든다", () => {
  const side = S.createSide();
  assert.deepEqual(side.tabsFor(1), []);
  const a = side.newTab(1);
  assert.equal(side.activeTab(1), a);
  assert.equal(side.title(a), "New side chat");
  const t1 = side.ask(a, "이건   무슨 뜻이고 정말 긴 질문일까요?");
  assert.equal(side.title(a), "이건 무슨 뜻이고 정말 긴 질문일까요?".slice(0, 16) + "…");
  assert.deepEqual(side.history(a), []);
  side.settle(t1, "답1", null);
  const t2 = side.ask(a, "둘째");
  assert.deepEqual(side.history(a), [{ question: "이건   무슨 뜻이고 정말 긴 질문일까요?", answer: "답1" }]);
  side.settle(t2, null, "실패");
  assert.equal(side.history(a).length, 1);
  assert.deepEqual(side.tabsFor(2), []);
  assert.equal(side.activeTab(2), null);
});

test("곁대화 탭을 닫으면 다음 탭이 고른 탭이 된다", () => {
  const side = S.createSide();
  const a = side.newTab(1), b = side.newTab(1), c = side.newTab(1);
  side.select(1, b.id);
  side.closeTab(1, b.id);
  assert.equal(side.activeTab(1), c);
  side.closeTab(1, c.id);
  assert.equal(side.activeTab(1), a);
  side.closeTab(1, a.id);
  assert.equal(side.activeTab(1), null);
  assert.deepEqual(side.tabsFor(1), []);
});

test("곁대화 칸 너비는 본 대화 최소 너비를 남기고 정해진 범위 안에서 정한다", () => {
  assert.equal(S.defaultSideWidth(1100), 425);
  assert.equal(S.clampSideWidth(100, 1100), 320);
  assert.equal(S.clampSideWidth(2000, 1100), 490);
  assert.equal(S.clampSideWidth(400, 1500), 400);
  assert.equal(S.SIDE_NARROW, 900);
});

const D = require("../ui/state.js");

test("오른쪽 자리: 문서와 곁대화는 하나만 보이고, 나중에 연 쪽이 보인다", () => {
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: true, side: true, top: "docs" }), { docs: true, side: false });
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: true, side: true, top: "side" }), { docs: false, side: true });
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: false, side: true, top: "side" }), { docs: false, side: true });
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: true, side: false, top: "side" }), { docs: true, side: false });
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: false, side: false, top: "docs" }), { docs: false, side: false });
});

test("사용량 화면에서는 둘 다 숨기고, 상태는 그대로 둔다", () => {
  assert.deepStrictEqual(D.rightSlot({ usage: true, docs: true, side: true, top: "docs" }), { docs: false, side: false });
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: true, side: true, top: "docs" }), { docs: true, side: false });
});

test("문서 칸 너비: 최소 320, 채팅은 420 이상 남긴다", () => {
  assert.strictEqual(D.clampDocsWidth(100, 1200), 320);
  assert.strictEqual(D.clampDocsWidth(2000, 1200), 1200 - 250 - 420);
  assert.strictEqual(D.clampDocsWidth(400.4, 1200), 400);
  assert.strictEqual(D.defaultDocsWidth(1200), Math.floor((1200 - 250) * 0.5));
  assert.strictEqual(D.defaultDocsWidth(800), 320);
});

test("문서 탭: 같은 문서는 그 탭을 고르고, 닫으면 옆 탭을 고른다", () => {
  const s = D.docTabsFrom(null);
  assert.strictEqual(s.active, null);
  D.docTabOpen(s, "00 Home/Airis.md", "a");
  D.docTabOpen(s, "10 System/진입점.md", "b");
  assert.strictEqual(s.active, "b");
  assert.strictEqual(D.docTabOpen(s, "00 Home/Airis.md", "c").id, "a");
  assert.strictEqual(s.active, "a");
  assert.strictEqual(s.tabs.length, 2);
  D.docTabClose(s, "a");
  assert.deepStrictEqual(s.tabs.map((t) => t.id), ["b"]);
  assert.strictEqual(s.active, "b");
  D.docTabClose(s, "b");
  assert.strictEqual(s.active, null);
});

test("문서 탭: 위키링크는 같은 탭에서 옮기고 뒤로 가면 돌아온다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a");
  D.docTabNavigate(s, "a", "B.md");
  assert.strictEqual(s.tabs[0].path, "B.md");
  assert.strictEqual(s.tabs.length, 1);
  assert.strictEqual(D.docTabBack(s, "a"), true);
  assert.strictEqual(s.tabs[0].path, "A.md");
  assert.strictEqual(D.docTabBack(s, "a"), false);
});

test("문서 탭: 저장본은 다시 읽을 수 있고, 잘못된 항목은 버린다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a");
  D.docTabOpen(s, "B.md", "b");
  const saved = JSON.parse(JSON.stringify(D.docTabsSaved(s)));
  const back = D.docTabsFrom(saved);
  assert.deepStrictEqual(back.tabs.map((t) => [t.id, t.path]), [["a", "A.md"], ["b", "B.md"]]);
  assert.strictEqual(back.active, "b");
  const broken = D.docTabsFrom({ tabs: [{ id: "x", path: "" }, null, { id: "y", path: "C.md" }, { id: "y", path: "D.md" }], active: "zzz" });
  assert.deepStrictEqual(broken.tabs.map((t) => t.path), ["C.md"]);
  assert.strictEqual(broken.active, "y");
});

test("저장된 문서 칸 상태: 깨진 값은 기본값으로 읽는다", () => {
  const d = D.parseDocsSaved("{not json");
  assert.strictEqual(d.open, false);
  assert.strictEqual(d.sectionOpen, true);
  assert.deepStrictEqual(d.folders, []);
  const e = D.parseDocsSaved(JSON.stringify({ open: true, width: 500, tabs: [], active: "a", folders: ["10 System", 3], groups: "x" }));
  assert.strictEqual(e.open, true);
  assert.strictEqual(e.width, 500);
  assert.deepStrictEqual(e.folders, ["10 System"]);
  assert.deepStrictEqual(e.groups, []);
  assert.strictEqual(D.parseDocsSaved(null).width, 0);
});

test("위 탭: 저장된 값이 없거나 모르는 값이면 채팅", () => {
  assert.equal(D.parseView("docs"), "docs");
  assert.equal(D.parseView("chat"), "chat");
  assert.equal(D.parseView(null), "chat");
  assert.equal(D.parseView(""), "chat");
  assert.equal(D.parseView("usage"), "chat");
});

test("문서 탭에서는 문서 칸이 채우고, 곁대화는 숨기며, 채팅 쪽 상태는 바꾸지 않는다", () => {
  // Docs tab: the docs pane is on screen even if the chat-side pane was closed, and the side chat is hidden
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: false, side: true, top: "side", full: true }), { docs: true, side: false });
  // The usage screen state does not hide the pane in the Docs tab
  assert.deepStrictEqual(D.rightSlot({ usage: true, docs: true, side: true, top: "docs", full: true }), { docs: true, side: false });
  // Back in Chat the same inputs give the chat-side layout again
  assert.deepStrictEqual(D.rightSlot({ usage: false, docs: false, side: true, top: "side", full: false }), { docs: false, side: true });
});

// ---- Sub-agent tree (ui/state.js buildAgentTree) ----
const ag = (id, parent, state = "running", extra) => ({ id, title: id, state, started: 0, ended: null, status: null, parent, model: null, ...extra });
const ids = (tree) => tree.rows.map((r) => r.id);
const byRowId = (tree, id) => tree.rows.find((r) => r.id === id);

test("하위 에이전트 나무: 깊이와 부모를 그대로 잇는다 (2단계 이상)", () => {
  const tree = S.buildAgentTree([ag("a", null), ag("b", "a"), ag("c", "b"), ag("d", "c")]);
  assert.deepEqual(ids(tree), ["a", "b", "c", "d"]);
  assert.deepEqual(tree.rows.map((r) => r.level), [1, 2, 3, 4]);
  assert.deepEqual(tree.rows.map((r) => r.parentId), [null, "a", "b", "c"]);
  assert.equal(byRowId(tree, "d").column, 3, "indent is capped");
  assert.equal(S.agentCardLeft(byRowId(tree, "b").level), 56);
});

test("형제 순서, 첫째와 막내 표시, 가지 선은 뒤에 형제가 있을 때만 이어진다", () => {
  // a (running) has children b, c; d is a second root after a
  const tree = S.buildAgentTree([ag("a", null), ag("b", "a", "done"), ag("c", "a"), ag("d", null, "done")]);
  assert.deepEqual(ids(tree), ["a", "b", "c", "d"]);
  const [a, b, c, d] = tree.rows;
  assert.equal(a.isFirst && !a.isLast, true);
  assert.equal(b.isFirst && !b.isLast, true);
  assert.equal(c.isLast && !c.isFirst, true);
  assert.equal(d.isLast, true);
  // b and c sit under a, which has a sibling (d) below: the trunk at level 0 runs past them
  assert.deepEqual(b.guides, [{ owner: 0, running: true }]);
  assert.deepEqual(c.guides, [{ owner: 0, running: true }]);
  assert.deepEqual(d.guides, []);
});

test("branch guides: a nested node keeps its ancestors' lines only while siblings follow", () => {
  // root -> a (has sibling x below) -> a1 -> a1x ; root -> x
  const tree = S.buildAgentTree([ag("a", null, "done"), ag("a1", "a", "done"), ag("a1x", "a1", "running"), ag("x", null, "done")]);
  const row = byRowId(tree, "a1x");
  // a1 is a's only child, so the only line is the root-level one (a has x below it)
  assert.deepEqual(row.guides, [{ owner: 0, running: false }]);
  assert.deepEqual(byRowId(tree, "a1").guides, [{ owner: 0, running: false }]);
});

test("알 수 없는 부모, 자기 자신을 부모로 둔 것은 루트 아래로 간다", () => {
  const tree = S.buildAgentTree([ag("a", "missing"), ag("b", "b"), ag("c", "a")]);
  // depth-first: a, then its child c, then the orphan-turned-root b
  assert.deepEqual(tree.rows.map((r) => [r.id, r.level, r.parentId]), [["a", 1, null], ["c", 2, "a"], ["b", 1, null]]);
});

test("순환은 무한 반복 없이 끊는다 (순환에 닿는 것도 루트 아래로)", () => {
  const tree = S.buildAgentTree([ag("a", "b"), ag("b", "c"), ag("c", "a"), ag("x", "a"), ag("ok", null), ag("ok2", "ok")]);
  assert.equal(tree.total, 6, "every agent is still listed once");
  assert.equal(byRowId(tree, "a").parentId, null);
  assert.equal(byRowId(tree, "b").parentId, null);
  assert.equal(byRowId(tree, "c").parentId, null);
  assert.equal(byRowId(tree, "x").parentId, null, "a child of a cycle also goes to the root");
  assert.equal(byRowId(tree, "ok2").level, 2);
});

test("같은 id는 처음 것만 쓰고, 이상한 항목은 건너뛴다", () => {
  const tree = S.buildAgentTree([null, 5, ag("a", null, "done"), ag("a", null, "failed"), ag("b", "a")]);
  assert.equal(tree.total, 2);
  assert.equal(byRowId(tree, "a").agent.state, "done");
  assert.equal(S.buildAgentTree(undefined).total, 0);
  assert.equal(S.buildAgentTree([]).total, 0);
});

test("아주 깊은 중첩도 스택 오류 없이 만든다", () => {
  const list = [ag("n0", null)];
  for (let i = 1; i < 2000; i++) list.push(ag("n" + i, "n" + (i - 1)));
  const tree = S.buildAgentTree(list);
  assert.equal(tree.total, 2000);
  assert.equal(tree.rows[1999].level, 2000);
  assert.equal(tree.rows[1999].column, 3);
});

test("칸 위치와 세로선 x 값", () => {
  assert.deepEqual([0, 1, 2, 3, 4, 9].map(S.agentColumn), [0, 1, 2, 3, 3, 3]);
  assert.deepEqual([0, 1, 2, 3, 9].map(S.agentTrunk), [16, 44, 72, 76, 76]);
  assert.equal(S.agentCardLeft(2), 56);
});

test("나무의 개수와 요약 수", () => {
  const tree = S.buildAgentTree([ag("a", null, "running"), ag("b", "a", "done"), ag("c", "zz", "failed"), ag("d", null, "running")]);
  assert.deepEqual([tree.total, tree.running, tree.done, tree.failed], [4, 2, 1, 1]);
});

test("목록 줄 글: 빈 목록이면 숨김, 돌고 있는 것이 있으면 그 수", () => {
  assert.equal(S.agentsLineText([]), null);
  assert.equal(S.agentsLineText([ag("a", null, "done")]), "1 sub-agents");
  assert.equal(S.agentsLineText([ag("a", null, "running"), ag("b", null, "done")]), "1 sub-agents running");
});

test("시작 시각이 없는 하위 에이전트는 시간을 비운다", () => {
  assert.equal(S.agentElapsed({ started: undefined, ended: null }, 5000), "");
});

test("시간 글: 초, 분과 초, 시간과 분", () => {
  assert.equal(S.formatDuration(0), "0s");
  assert.equal(S.formatDuration(42.9), "42s");
  assert.equal(S.formatDuration(288), "4m 48s");
  assert.equal(S.formatDuration(3720), "1h 2m");
  assert.equal(S.formatDuration(7200), "2h");
  assert.equal(S.formatDuration(-5), "0s");
  assert.equal(S.formatDuration(NaN), "0s");
});

test("돌고 있는 답의 시계: 시작 시각이 없으면 비운다", () => {
  assert.equal(S.runningText(null, 9000), "");
  assert.equal(S.runningText(1000, 43000), "Running 42s");
  assert.equal(S.runningText(1000, 1000 + 288000), "Running 4m 48s");
});

test("지난 시간 글: 1분 안은 Just now, 그 뒤는 분, 시간, 일, 그 뒤는 날짜", () => {
  const now = Date.UTC(2027, 0, 10, 12);
  assert.equal(S.relativeTime(now - 30000, now), "Just now");
  assert.equal(S.relativeTime(now + 5000, now), "Just now"); // a clock a little behind does not go negative
  assert.equal(S.relativeTime(now - 5 * 60000, now), "5 min ago");
  assert.equal(S.relativeTime(now - 2 * 3600000, now), "2 h ago");
  assert.equal(S.relativeTime(now - 3 * 86400000, now), "3 d ago");
  assert.match(S.relativeTime(now - 30 * 86400000, now), /^[A-Z][a-z]{2} \d{1,2}$/);
});

test("목록 줄: 엔진, 돌기와 대기 중이면 경과 시간, 끝났으면 지난 시간, 돌고 있는 하위 에이전트 수", () => {
  const now = 1000000;
  const running = { engine: "claude", state: "running", updated: 0, agents: [{ state: "running" }, { state: "done" }] };
  assert.equal(S.sessionLine(running, now, now - 42000), "Claude · Running 42s · 1 sub-agents");
  assert.equal(S.sessionLine({ engine: "codex", state: "queued", updated: 0, agents: [] }, now, now - 5000), "Codex · Queued 5s");
  assert.equal(S.sessionLine({ engine: "legacy", state: "queued", updated: 0, agents: [] }, now, null), "legacy · Queued");
  assert.equal(S.sessionLine({ engine: "claude", state: "interrupted", updated: 0, agents: [] }, now, null), "Claude · Interrupted");
  const idle = { engine: "claude", state: "idle", updated: now - 7 * 60000, agents: [] };
  assert.equal(S.sessionLine(idle, now, null), "Claude · 7 min ago");
  assert.equal(S.sessionLine({ ...idle, agents: [{ state: "running" }, { state: "running" }] }, now, null), "Claude · 7 min ago · 2 sub-agents");
});

test("돌기 시작 시각: 돌기 시작하면 기록하고 끝나면 지운다", () => {
  const s = createStore();
  s.putInfo(info(1, { state: "idle" }));
  assert.equal(s.runningSince(1), null);
  const before = Date.now();
  s.putInfo(info(1, { state: "running", updated: 2 }));
  const since = s.runningSince(1);
  assert.ok(since >= before && since <= Date.now());
  // A later update in the same run keeps the first time
  s.putInfo(info(1, { state: "running", updated: 3 }));
  assert.equal(s.runningSince(1), since);
  s.setList([info(1, { state: "queued", updated: 4 })]);
  assert.equal(s.runningSince(1), since);
  s.putInfo(info(1, { state: "idle", updated: 5 }));
  assert.equal(s.runningSince(1), null);
});

test("목록에서 사라지거나 지운 대화의 시작 시각은 남지 않는다", () => {
  const s = createStore();
  s.setList([info(1, { state: "running" }), info(2, { state: "running" })]);
  assert.notEqual(s.runningSince(2), null);
  s.setList([info(1, { state: "running" })]);
  assert.equal(s.runningSince(2), null);
  s.apply({ n: 7, id: 1, type: "deleted" });
  assert.equal(s.runningSince(1), null);
});

test("work 이벤트는 화면 상태를 바꾸지 않는다", () => {
  const s = createStore();
  s.putInfo(info(1, { state: "running", updated: 1 }));
  const ticket = s.beginLoad(1);
  s.finishLoad(ticket, snap({ info: info(1, { state: "running", updated: 1 }), partial: "글", cursor: 0 }));
  s.apply({ n: 1, id: 1, type: "work", index: 0, item: { id: "a", kind: "command", title: "ls", at: 1, text_offset: 0, hidden: false } });
  assert.equal(s.open.partial, "글");
  assert.equal(s.open.entries.length, 0);
  assert.equal(s.open.cursor, 0);
});

test("문서 미리보기 탭: 한 번 누르면 미리보기 탭 하나를 바꾸고, 두 번 누르거나 고정하면 고정한다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a", "preview");
  assert.deepStrictEqual(s.tabs.map((t) => [t.id, t.path, t.preview]), [["a", "A.md", true]]);
  // another single click replaces the preview tab's note and keeps the one tab
  D.docTabOpen(s, "B.md", "b", "preview");
  assert.deepStrictEqual(s.tabs.map((t) => [t.id, t.path, t.preview]), [["a", "B.md", true]]);
  assert.strictEqual(s.active, "a");
  // a double click pins it; the next single click opens a new preview tab
  assert.strictEqual(D.docTabPin(s, "a"), true);
  D.docTabOpen(s, "C.md", "c", "preview");
  assert.deepStrictEqual(s.tabs.map((t) => [t.id, t.path, t.preview]), [["a", "B.md", false], ["c", "C.md", true]]);
  assert.strictEqual(D.docTabPin(s, "zzz"), false);
});

test("문서 미리보기 탭: 이미 열린 문서는 고르기만 하고, 고정 방식으로 열면 미리보기를 고정한다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a");
  D.docTabOpen(s, "B.md", "b", "preview");
  // opening the pinned A.md in preview mode selects it and keeps it pinned; B stays the preview
  D.docTabOpen(s, "A.md", "x", "preview");
  assert.strictEqual(s.active, "a");
  assert.deepStrictEqual(s.tabs.map((t) => t.preview), [false, true]);
  // Ctrl+click on the preview note pins it
  D.docTabOpen(s, "B.md", "y", "pin");
  assert.deepStrictEqual(s.tabs.map((t) => [t.id, t.preview]), [["a", false], ["b", false]]);
  assert.strictEqual(s.active, "b");
});

test("문서 미리보기 탭: 미리보기 탭을 닫으면 다음 문서는 새 미리보기 탭이 된다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a", "preview");
  D.docTabClose(s, "a");
  assert.strictEqual(s.tabs.length, 0);
  D.docTabOpen(s, "B.md", "b", "preview");
  assert.deepStrictEqual(s.tabs.map((t) => [t.path, t.preview]), [["B.md", true]]);
});

test("문서 미리보기 탭: 위키링크로 옮긴 미리보기 탭은 그대로 미리보기이고 뒤로 간다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a", "preview");
  D.docTabNavigate(s, "a", "B.md");
  assert.deepStrictEqual(s.tabs.map((t) => [t.path, t.preview]), [["B.md", true]]);
  assert.strictEqual(D.docTabBack(s, "a"), true);
  assert.strictEqual(s.tabs[0].path, "A.md");
});

test("문서 미리보기 탭: 저장본에 미리보기 표시를 남기고, 표시가 없던 옛 탭은 고정으로 읽는다", () => {
  const s = D.docTabsFrom(null);
  D.docTabOpen(s, "A.md", "a");
  D.docTabOpen(s, "B.md", "b", "preview");
  const saved = JSON.parse(JSON.stringify(D.docTabsSaved(s)));
  assert.deepStrictEqual(saved.tabs, [{ id: "a", path: "A.md", preview: false }, { id: "b", path: "B.md", preview: true }]);
  const back = D.docTabsFrom(saved);
  assert.deepStrictEqual(back.tabs.map((t) => t.preview), [false, true]);
  const old = D.docTabsFrom({ tabs: [{ id: "a", path: "A.md" }, { id: "b", path: "B.md" }], active: "b" });
  assert.deepStrictEqual(old.tabs.map((t) => t.preview), [false, false]);
  // two saved previews: only the first stays a preview
  const two = D.docTabsFrom({ tabs: [{ id: "a", path: "A.md", preview: true }, { id: "b", path: "B.md", preview: true }] });
  assert.deepStrictEqual(two.tabs.map((t) => t.preview), [true, false]);
});

test("문서 칸: 목록 화면 설정에 따라 트리 선택 창을 띄운다", () => {
  assert.strictEqual(D.docsPickerShown({ full: false, graph: false, picking: false, hasDoc: false }), true);
  assert.strictEqual(D.docsPickerShown({ full: false, graph: false, picking: false, hasDoc: true }), false);
  assert.strictEqual(D.docsPickerShown({ full: false, graph: false, picking: true, hasDoc: true }), true);
  assert.strictEqual(D.docsPickerShown({ full: false, graph: true, picking: true, hasDoc: true }), false);
  assert.strictEqual(D.docsPickerShown({ full: true, graph: false, picking: true, hasDoc: false }), false);
});

test("선택한 글 인용: 문서 제목은 인용 블록 안 마지막 줄로 보낸다", () => {
  const list = [];
  D.quoteAdd(list, { quote: "첫 줄\n둘째 줄", source: "진입점" });
  D.quoteAdd(list, { quote: "그냥 글", seq: null });
  assert.strictEqual(list[0].seq, null);
  assert.strictEqual(list[0].start, -1);
  assert.strictEqual(D.composeMessage(list, "질문"), "> 첫 줄\n> 둘째 줄\n>\n> \u2014 진입점\n\n> 그냥 글\n\n질문");
  assert.strictEqual(D.composeMessage(list.slice(1), ""), "> 그냥 글");
});

test("사용량 초기화 시각: 시계 시간과 남은 시간을 함께 보여 준다", () => {
  const now = new Date(2027, 0, 1, 20, 31).getTime();
  const at = (y, mo, d, h, mi) => new Date(y, mo, d, h, mi).getTime();
  assert.strictEqual(D.usageResetText(at(2027, 0, 1, 22, 0), now), "Resets 22:00 \u00B7 in 1h 29m");
  assert.strictEqual(D.usageResetText(at(2027, 0, 8, 10, 14), now), "Resets Jan 8 at 10:14 \u00B7 in 6d 13h");
  assert.strictEqual(D.usageResetText(at(2028, 0, 2, 9, 5), now), "Resets Jan 2, 2028 at 09:05 \u00B7 in 365d 12h");
  assert.strictEqual(D.usageResetText(now + 30000, now), "Resets 20:31 \u00B7 in <1m");
  assert.strictEqual(D.usageResetText(now - 1, now), "Resetting\u2026");
  assert.strictEqual(D.usageResetText(undefined, now), "");
  assert.strictEqual(D.usageResetText(null, now), "");
});

test("사용량 남은 시간: 가장 큰 두 단위만 보인다", () => {
  assert.strictEqual(D.usageRemaining(59 * 1000), "<1m");
  assert.strictEqual(D.usageRemaining(45 * 60000), "45m");
  assert.strictEqual(D.usageRemaining(3600000), "1h 0m");
  assert.strictEqual(D.usageRemaining((6 * 24 + 12) * 3600000 + 5 * 60000), "6d 12h");
  assert.strictEqual(D.usageRemaining(2 * 86400000), "2d");
});

test("사용량 한도 이름: 한국어 이름을 영어로 보이고 뒤의 글은 그대로 둔다", () => {
  assert.strictEqual(D.limitName("5시간"), "5-hour");
  assert.strictEqual(D.limitName("주간"), "Weekly");
  assert.strictEqual(D.limitName("주간 \u00B7 Opus"), "Weekly \u00B7 Opus");
  assert.strictEqual(D.limitName("Weekly"), "Weekly");
});
