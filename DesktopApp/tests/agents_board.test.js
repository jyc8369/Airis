const { test } = require("node:test");
const assert = require("node:assert");
const A = require("../ui/state.js");

const NOW = 1_800_000_000_000;
const job = (id, extra) => ({
  id, task_id: "t-" + id, agent: "claude", model: null, state: "running", workdir: "work/Relay",
  depends_on: [], depth: 0, created: NOW - 60000, updated: NOW - 30000, ...extra,
});
const conv = (id, extra) => ({ id, title: "첫 질문", engine: "claude", state: "idle", updated: 1, archived: false, agents: [], ...extra });
const agent = (id, extra) => ({
  id, title: "Research " + id, state: "running", started: NOW - 120000, ended: null, status: null, parent: null, model: null, ...extra,
});
const board = (jobs, conversations) => A.agentBoard({ jobs, conversations: conversations || [], now: NOW });
const names = (b) => b.projects.map((p) => p.lead.name);

test("mm:ss clock: minutes are not capped, bad values count as zero", () => {
  assert.equal(A.agentClock(0), "00:00");
  assert.equal(A.agentClock(65000), "01:05");
  assert.equal(A.agentClock(125 * 60000 + 3000), "125:03");
  assert.equal(A.agentClock(-5000), "00:00");
  assert.equal(A.agentClock(NaN), "00:00");
});

test("jobs are grouped by folder, and a job with no folder gets its own project", () => {
  const b = board([job("a"), job("b", { workdir: "work/Airis" }), job("c", { workdir: null }), job("d", { workdir: "" })]);
  assert.deepEqual(names(b).sort(), ["No folder", "work/Airis", "work/Relay"].sort());
  const relay = b.projects.find((p) => p.lead.name === "work/Relay");
  assert.equal(relay.lead.caption, "Folder");
  assert.equal(relay.lead.kind, "lead");
  assert.equal(b.projects.find((p) => p.lead.name === "No folder").workers.length, 2);
});

test("a project with a running worker comes first, then the most recently changed", () => {
  const b = board([
    job("old-done", { workdir: "work/A", state: "succeeded", updated: NOW - 9000000 }),
    job("new-done", { workdir: "work/B", state: "succeeded", updated: NOW - 1000 }),
    job("live", { workdir: "work/C", state: "running" }),
  ]);
  assert.deepEqual(names(b), ["work/C", "work/B", "work/A"]);
});

test("every server state has a tone and a label; an unknown state is grey", () => {
  const cases = [
    ["running", "running", "Running"], ["succeeded", "done", "Done"], ["failed", "failed", "Failed"],
    ["queued", "queued", "Queued"], ["held", "queued", "Held"], ["blocked", "queued", "Blocked"],
    ["cancelled", "queued", "Cancelled"], ["dropped", "queued", "Dropped"], ["weird", "queued", "Unknown"],
  ];
  for (const [state, tone, label] of cases) {
    const w = board([job("x", { state })]).projects[0].workers[0];
    assert.equal(w.tone, tone, state);
    assert.ok(w.stateLine.startsWith(label + " · "), `${state}: ${w.stateLine}`);
  }
});

test("time on a job: running since its last change, queued since it was created, finished how long it took", () => {
  const w = (extra) => board([job("x", extra)]).projects[0].workers[0];
  assert.equal(w({ state: "running", updated: NOW - 30000 }).stateLine, "Running · 00:30");
  assert.equal(w({ state: "held", created: NOW - 200000 }).stateLine, "Held · 03:20");
  assert.equal(w({ state: "succeeded", created: NOW - 600000, updated: NOW - 300000 }).stateLine, "Done · 05:00");
});

test("a worker shows its name, caption, and the dependency and depth as text", () => {
  const w = board([job("j1", { task_id: "api-contract", agent: "codex", model: "gpt", depends_on: ["aa11bbcc22", "dd"], depth: 2 })])
    .projects[0].workers[0];
  assert.equal(w.name, "api-contract");
  assert.equal(w.caption, "Codex · gpt");
  assert.equal(w.task, "After aa11bbcc, dd · Depth 2");
  assert.equal(w.level, 2);
  const plain = board([job("j2")]).projects[0].workers[0];
  assert.equal(plain.task, "No dependencies");
  assert.equal(plain.caption, "Claude");
  assert.equal(plain.name, "t-j2");
});

test("a job without a task id is named by its id; depth beyond the cap keeps the last step", () => {
  const w = board([job("only-id", { task_id: "", depth: 9 })]).projects[0].workers[0];
  assert.equal(w.name, "only-id");
  assert.equal(w.level, 3);
});

test("workers are in the order they were created", () => {
  const b = board([job("late", { created: NOW - 1000 }), job("early", { created: NOW - 9000 })]);
  assert.deepEqual(b.projects[0].workers.map((w) => w.name), ["t-early", "t-late"]);
});

test("a project takes the busiest tone of its workers: running, then failed, then queued, then done", () => {
  const tone = (states) => board(states.map((state, i) => job("j" + i, { state }))).projects[0].lead.tone;
  assert.equal(tone(["succeeded", "running", "failed"]), "running");
  assert.equal(tone(["succeeded", "failed", "queued"]), "failed");
  assert.equal(tone(["succeeded", "held"]), "queued");
  assert.equal(tone(["succeeded", "succeeded"]), "done");
});

test("a conversation with sub-agents is a project: its title leads, its sub-agents are workers with their depth", () => {
  const c = conv(7, { agents: [agent("a1"), agent("a3", { parent: "a1", title: "Read docs", model: "haiku" })] });
  const b = board([], [c]);
  const p = b.projects[0];
  assert.equal(p.key, "conversation:7");
  assert.equal(p.lead.name, "첫 질문");
  assert.equal(p.lead.caption, "Conversation");
  assert.deepEqual(p.workers.map((w) => [w.name, w.level]), [["Research a1", 0], ["Read docs", 1]]);
  assert.equal(p.workers[1].caption, "Sub-agent · haiku");
});

test("a conversation whose sub-agent entries are all malformed is left out too", () => {
  const b = board([], [conv(5, { agents: [null, 3, "x"] })]);
  assert.deepEqual(b.projects, []);
});

test("archived conversations and conversations without sub-agents are left out", () => {
  const b = board([], [conv(1, { archived: true, agents: [agent("x")] }), conv(2), conv(3, { agents: null }), conv(4, { agents: [agent("y")] })]);
  assert.deepEqual(b.projects.map((p) => p.key), ["conversation:4"]);
});

test("a running sub-agent shows its current step; a finished one never shows an old step", () => {
  const running = board([], [conv(1, { agents: [agent("a", { status: "Reading 3 docs" })] })]).projects[0].workers[0];
  assert.equal(running.task, "Reading 3 docs");
  assert.equal(running.tone, "running");
  const done = board([], [conv(1, { agents: [agent("a", { state: "done", ended: NOW - 1000, status: "Writing notes" })] })])
    .projects[0].workers[0];
  assert.equal(done.task, "Delegated by 첫 질문");
  assert.equal(done.tone, "done");
  assert.equal(done.stateLine, "Done · 01:59");
  const nested = board([], [conv(1, { agents: [agent("p"), agent("c", { parent: "p", state: "failed", ended: NOW })] })])
    .projects[0].workers[1];
  assert.equal(nested.task, "Delegated by Research p");
  assert.equal(nested.tone, "failed");
});

test("a conversation's lead runs its clock from the first start, to now while something is live", () => {
  const c = conv(1, { agents: [agent("a", { started: NOW - 300000, state: "done", ended: NOW - 100000 }), agent("b", { started: NOW - 200000 })] });
  assert.equal(board([], [c]).projects[0].lead.stateLine, "Running · 05:00");
  const finished = conv(2, { agents: [agent("a", { started: NOW - 300000, state: "done", ended: NOW - 100000 })] });
  assert.equal(board([], [finished]).projects[0].lead.stateLine, "Done · 03:20");
});

test("the root card counts every project and worker, and an empty board is idle", () => {
  const b = board([job("a"), job("b", { state: "failed" }), job("c", { state: "held", workdir: null })], [conv(9, { agents: [agent("x", { state: "done", ended: NOW })] })]);
  assert.equal(b.root.kind, "root");
  assert.equal(b.root.tone, "running");
  assert.equal(b.root.task, "3 projects · 4 workers · 1 running · 1 failed · 1 queued · 1 done");
  const empty = board([], []);
  assert.equal(empty.root.stateLine, "Idle");
  assert.equal(empty.root.task, "0 projects · 0 workers");
  assert.deepEqual(empty.projects, []);
});

test("malformed and repeated jobs are skipped, and a missing list is an empty board", () => {
  const b = board([null, 5, {}, { id: 7 }, job("dup"), job("dup", { state: "failed" })], null);
  assert.equal(b.projects[0].workers.length, 1);
  assert.equal(b.projects[0].workers[0].tone, "running", "the first copy of a repeated id is kept");
  assert.deepEqual(A.agentBoard({ jobs: undefined, conversations: undefined, now: NOW }).projects, []);
});

test("the note above the board says what is missing, and nothing when the board is complete", () => {
  assert.equal(A.agentBoardNote("ready"), null);
  assert.equal(A.agentBoardNote("loading"), null);
  assert.match(A.agentBoardNote("old"), /does not list delegate jobs/);
  assert.match(A.agentBoardNote("unavailable"), /daemon is not answering/);
  assert.match(A.agentBoardNote("offline"), /Can't reach the server/);
  assert.equal(A.agentBoardNote("error", "Too busy."), "Delegate jobs are not available: Too busy.");
  assert.equal(A.agentBoardNote("error"), "Delegate jobs are not available.");
});

test("the board asks every 3 s, never while a request is out, and only on screen", () => {
  assert.equal(A.BOARD_REFRESH_MS, 3000);
  assert.equal(A.boardFetchDue(0, 5000, false), true);
  assert.equal(A.boardFetchDue(1000, 3999, false), false);
  assert.equal(A.boardFetchDue(1000, 4000, false), true);
  assert.equal(A.boardFetchDue(0, 10, true), false);
  assert.equal(A.boardShown("agents", false), true);
  assert.equal(A.boardShown("agents", true), false, "a hidden window stops the board");
  assert.equal(A.boardShown("chat", false), false);
  assert.equal(A.boardShown("docs", false), false);
});

test("the tab names are chat, docs and agents; any other value opens chat", () => {
  assert.equal(A.parseView("agents"), "agents");
  assert.equal(A.parseView("nope"), "chat");
});

test("elbow: a straight drop when the two centres line up, otherwise down, across, down", () => {
  assert.equal(A.elbowPath({ x: 100, y: 10 }, { x: 100.2, y: 60 }), "M100 10 V60");
  assert.equal(A.elbowPath({ x: 100, y: 10 }, { x: 300, y: 60 }), "M100 10 V35 H300 V60");
});

test("sub-agent dialog: a running agent shows its step, a finished or failed one its state", () => {
  assert.equal(A.agentStatusText(agent("a", { status: "Writing notes" })), "Writing notes");
  assert.equal(A.agentStatusText(agent("a", { status: "   " })), "Running");
  assert.equal(A.agentStatusText(agent("a", { state: "done", status: "Writing notes" })), "Done");
  assert.equal(A.agentStatusText(agent("a", { state: "failed", status: "Reading 3 docs" })), "Failed");
});

test("active delegate jobs are global, with only running and queued states and live clocks", () => {
  const jobs = [job("a"), job("b", { agent: "codex", state: "queued", workdir: null }),
    job("c", { state: "held" }), job("d", { state: "succeeded" }), job("e", { state: "running", workdir: "other" })];
  const view = { status: "ready", jobs };
  const active = A.activeDelegateJobs(view, NOW);
  assert.equal(active.summary, "2 agents running · 1 queued");
  assert.deepEqual(active.rows, [
    { name: "t-a", agent: "claude", state: "Running · 00:30" },
    { name: "t-b", agent: "codex", state: "Queued · 01:00" },
    { name: "t-e", agent: "claude", state: "Running · 00:30" },
  ]);
  assert.equal(A.activeDelegateJobs(view, NOW + 1000).rows[0].state, "Running · 00:31");
  assert.equal(A.activeDelegateJobs({ status: "ready", jobs: jobs.slice(2, 4) }, NOW).summary, "");
  assert.equal(A.activeDelegateJobs({ status: "offline", jobs }, NOW).summary, "");
  assert.equal(A.delegatePollingShown("chat", false), true);
  assert.equal(A.delegatePollingShown("agents", false), true);
  assert.equal(A.delegatePollingShown("docs", false), false);
  assert.equal(A.delegatePollingShown("chat", true), false);
});
