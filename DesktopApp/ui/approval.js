// Approval-waiting state of an agent card: its tone, label and styling hooks. This file is NOT loaded by index.html and
// nothing calls it yet. It waits until the server can say that an agent waits for approval (the plan note keeps it apart).
// Orange is reserved for this state; the board's other tones never use it.
(function (root) {
  "use strict";
  const TONE = "approval";
  const LABEL = "Waiting for approval";
  const COLOR = "#f59e0b";

  // A finished card is never shown as waiting: its work is over whatever the caller thinks.
  function approvalCard(card, awaiting) {
    if (!awaiting || !card || card.tone === "done" || card.tone === "failed") return card;
    const at = String(card.stateLine || "").indexOf(" · ");
    const clock = at >= 0 ? card.stateLine.slice(at) : "";
    return { ...card, tone: TONE, stateLine: LABEL + clock };
  }

  // The attributes a card carries so the stylesheet can colour it (style.css: .ag-card[data-tone="approval"]).
  function hooks(card) {
    return { "data-tone": card.tone, "data-kind": card.kind };
  }

  const api = { TONE, LABEL, COLOR, approvalCard, hooks };
  if (typeof module !== "undefined") module.exports = api;
  root.AirisApproval = api;
})(typeof window !== "undefined" ? window : globalThis);
