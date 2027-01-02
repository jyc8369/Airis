// Draws a reply as its text parts with the work rows between them. Titles, output, diffs and reports are untrusted:
// they are only set as plain text (the report goes through the same safe Markdown tree as replies).
(function (root) {
  "use strict";
  const { invoke } = root.__TAURI__.core;
  const expanded = new Set(); // row keys the user opened; survives redraws
  const cache = new Map(); // conversation:item:result -> detail of a finished item
  let generation = 0; // changes with the server, so answers of the previous one are not kept
  let markdown = null; // (target, source) => Promise, from app.js

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function init(render) {
    markdown = render;
  }

  function reset() {
    generation += 1;
    expanded.clear();
    cache.clear();
  }

  // Brings `container` up to date. Parts that did not change keep their nodes, so a streaming reply does not
  // redraw earlier text, and open rows and their scroll positions stay.
  function renderReply(container, text, items, opts) {
    const parts = Airis.workParts(text, items);
    if (opts.dropped) parts.unshift({ type: "note", at: 0, text: `${opts.dropped} earlier steps are not shown.` });
    const old = new Map([...container.children].map((n) => [n.dataset.part, n]));
    const nodes = parts.map((part) => {
      const key = `${part.type}:${part.at}`;
      let node = old.get(key);
      old.delete(key);
      if (!node) {
        node = el("div", { text: "seg", work: "work", note: "work-note" }[part.type]);
        node.dataset.part = key;
      }
      if (part.type === "note") node.textContent = part.text;
      else if (part.type === "text") {
        if (node.source !== part.text) {
          node.source = part.text;
          markdown(node, part.text);
        }
      } else {
        const signature = JSON.stringify([opts.live, part.items]);
        if (node.signature !== signature) {
          node.signature = signature;
          const focused = node.contains(document.activeElement) ? document.activeElement.dataset.key : null;
          node.replaceChildren(...Airis.workGroups(part.items).map((g) => groupNode(g, opts)));
          if (focused) node.querySelector(`[data-key="${CSS.escape(focused)}"]`)?.focus();
        }
      }
      return node;
    });
    for (const node of old.values()) node.remove();
    nodes.forEach((node, i) => {
      if (container.children[i] !== node) container.insertBefore(node, container.children[i] || null);
    });
    while (container.children.length > nodes.length) container.lastChild.remove();
  }

  // One row: a button when there is something to open. `body()` is called only while it is open.
  function row(key, label, { counts, state, body, open }) {
    const wrap = el("div", "work-row");
    const head = el(body ? "button" : "div", "work-head");
    head.dataset.key = key;
    const name = el("span", "work-label", label);
    name.title = label;
    head.append(name);
    if (counts) head.append(el("span", "work-add", "+" + counts.added), el("span", "work-del", "\u2212" + counts.removed));
    if (state) head.append(el("span", "work-state " + state.cls, state.text));
    wrap.append(head);
    if (!body) return wrap;
    head.type = "button";
    const chevron = el("span", "work-chevron", "›");
    head.append(chevron);
    const inner = el("div", "work-body");
    wrap.append(inner);
    const show = (on) => {
      head.setAttribute("aria-expanded", String(on));
      chevron.textContent = on ? "⌄" : "›";
      inner.hidden = !on;
      if (on && !inner.childElementCount) body(inner);
    };
    head.addEventListener("click", () => {
      const on = inner.hidden;
      if (on) expanded.add(key);
      else expanded.delete(key);
      show(on);
    });
    show(open || expanded.has(key));
    return wrap;
  }

  function stateOf(items, live) {
    if (items.some((i) => i.ok === false)) return { cls: "bad", text: "failed" };
    if (live && items.some((i) => i.ok == null && !i.hidden)) return { cls: "", text: "running…" };
    return null;
  }

  function groupNode(group, opts) {
    if (group.items.length === 1) return itemNode(group.items[0], opts);
    const first = group.items[0].id;
    return row("group:" + first, Airis.workGroupLabel(group), {
      state: stateOf(group.items, opts.live),
      open: group.items.some((i) => expanded.has(i.id)),
      body: (box) => box.append(...group.items.map((i) => itemNode(i, opts))),
    });
  }

  function itemNode(item, opts) {
    if (item.hidden) {
      return row(item.id, Airis.workItemLabel(item), { state: { cls: "", text: "hidden" } });
    }
    return row(item.id, Airis.workItemLabel(item), {
      counts: Airis.workCounts(item),
      state: stateOf([item], opts.live),
      body: (box) => loadDetail(box, item, opts),
    });
  }

  async function loadDetail(box, item, opts) {
    const key = `${opts.conv}:${item.id}:${item.ok}`;
    let detail = cache.get(key);
    if (!detail) {
      const at = generation;
      box.replaceChildren(el("div", "work-note", "Loading…"));
      try {
        detail = await invoke("work_detail", { id: opts.conv, item: item.id });
      } catch (e) {
        if (at !== generation) return;
        const retry = el("button", "work-retry", "Retry");
        retry.type = "button";
        retry.addEventListener("click", () => loadDetail(box, item, opts));
        box.replaceChildren(el("div", "work-note", String(e)), retry);
        return;
      }
      if (at !== generation) return;
      if (item.ok != null || !opts.live) cache.set(key, detail);
    }
    box.replaceChildren(...detailNodes(detail));
  }

  function clip(label, part) {
    const box = el("div", "work-part");
    box.append(el("div", "work-caption", label), el("div", "work-text", part.text));
    if (part.truncated) box.append(el("div", "work-note", "Truncated."));
    return box;
  }

  function diffNode(diff) {
    const box = el("div", "work-part");
    const lines = el("div", "work-diff");
    const inner = el("div", "work-diff-inner");
    for (const line of diff.lines || []) {
      const op = line.op === "+" ? "add" : line.op === "-" ? "del" : "ctx";
      const row = el("div", "diff-line " + op);
      row.append(
        el("span", "diff-no", line.old == null ? "" : String(line.old)),
        el("span", "diff-no", line.new == null ? "" : String(line.new)),
        el("span", "diff-op", line.op === "+" ? "+" : line.op === "-" ? "\u2212" : " "),
        el("span", "diff-text", line.text),
      );
      inner.append(row);
    }
    lines.append(inner);
    box.append(lines);
    if (diff.truncated) box.append(el("div", "work-note", "Truncated."));
    return box;
  }

  function detailNodes(d) {
    const nodes = [];
    if (d.path && (d.kind === "edit" || d.kind === "read")) nodes.push(el("div", "work-caption", d.path));
    if (d.command) nodes.push(clip("Command", d.command));
    if (d.diff) nodes.push(diffNode(d.diff));
    if (d.output) nodes.push(clip("Output", d.output));
    if (d.report) {
      const report = el("div", "work-report md");
      markdown(report, d.report.text);
      nodes.push(report);
      if (d.report.truncated) nodes.push(el("div", "work-note", "Truncated."));
    }
    if (!nodes.length) nodes.push(el("div", "work-note", "No details."));
    return nodes;
  }

  root.AirisWork = { init, reset, renderReply };
})(window);
