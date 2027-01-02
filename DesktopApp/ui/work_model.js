// The work log of a reply (Relay/API.md, Work log) as rows between its text parts. No DOM here, so node tests it.
(function (root) {
  "use strict";
  const Airis = root.Airis || (root.Airis = {});

  const category = (item) => (["command", "read", "edit", "agent"].includes(item.kind) ? item.kind : "tool");
  const GROUPED = new Set(["command", "read", "tool"]); // edits and sub-agent reports keep one row each

  function baseName(path) {
    return String(path || "").split(/[\\/]/).filter(Boolean).pop() || "";
  }

  // Adjacent items of one category become one group. The order of the items is kept.
  function workGroups(items) {
    const groups = [];
    for (const item of items) {
      const kind = category(item);
      const last = groups[groups.length - 1];
      if (last && last.kind === kind && GROUPED.has(kind)) last.items.push(item);
      else groups.push({ kind, items: [item] });
    }
    return groups;
  }

  // Cuts the reply's text where work happened. `text_offset` counts characters (code points), not UTF-16 units.
  // Returns [{ type: "text", at, text } | { type: "work", at, items }] in reading order.
  function workParts(text, items) {
    const chars = Array.from(String(text || ""));
    const list = (Array.isArray(items) ? items : []).filter((i) => i && typeof i.id === "string");
    const offset = (i) => Math.min(Math.max(Math.floor(Number(i.text_offset)) || 0, 0), chars.length);
    const parts = [];
    let from = 0;
    const pushText = (to) => {
      const piece = chars.slice(from, to).join("");
      if (piece.trim()) parts.push({ type: "text", at: from, text: piece });
      from = Math.max(from, to);
    };
    for (const item of list) {
      const at = Math.max(offset(item), from);
      pushText(at);
      const last = parts[parts.length - 1];
      if (last && last.type === "work") last.items.push(item);
      else parts.push({ type: "work", at, items: [item] });
    }
    pushText(chars.length);
    return parts;
  }

  const plural = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;

  // The name of one item on its own row.
  function workItemLabel(item) {
    const title = String(item.title || "");
    switch (category(item)) {
      case "read": return "Read " + (baseName(item.path) || title || "file");
      case "edit": return baseName(item.path || title) || "File";
      case "agent": return "Report from subagent" + (title ? " · " + title : "");
      default: return title || (item.kind === "command" ? "Command" : "Tool");
    }
  }

  function workGroupLabel(group) {
    if (group.items.length === 1) return workItemLabel(group.items[0]);
    const n = group.items.length;
    if (group.kind === "command") return "Ran " + plural(n, "command");
    if (group.kind === "read") return "Read " + plural(n, "file");
    return "Used " + plural(n, "tool");
  }

  // { added, removed } of an edit row, or null when unknown (a hidden file has none).
  function workCounts(item) {
    if (item.hidden || item.kind !== "edit" || (item.added == null && item.removed == null)) return null;
    return { added: Number(item.added) || 0, removed: Number(item.removed) || 0 };
  }

  Object.assign(Airis, { workGroups, workParts, workItemLabel, workGroupLabel, workCounts });
  if (typeof module !== "undefined") module.exports = Airis;
})(typeof window !== "undefined" ? window : globalThis);
