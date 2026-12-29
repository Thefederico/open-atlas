// ApprovalGateCard — renders inline HITL approval status for staged .filter writes.

import { localizeBackendText, t } from "../i18n/index.js";

function esc(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function renderApprovalCard(entry, density = "standard") {
  const meta = entry.diff_meta || {};
  const added = Number(meta.added_lines || 0);
  const removed = Number(meta.removed_lines || 0);
  const nulls = Number(meta.null_preserved_lines || 0);
  const summary = localizeBackendText(
    entry.summary || t("Cambio de filtro listo para revisión.")
  );
  const resolved = Boolean(entry.decision);
  const decisionMap = {
    allow: "aprobado",
    deny: "denegado",
    modify: "editado",
  };

  const el = document.createElement("li");
  el.className = `tool-step oa-card oa-card-approval${resolved ? " resolved" : " awaiting"}`;
  el.dataset.cardKind = "approval_gate";
  el.dataset.density = density;

  const badge = resolved
    ? t(decisionMap[String(entry.decision)] || String(entry.decision))
    : t("esperando");
  const stats = t("+{{added}} / -{{removed}} / ={{nulls}} sin dato", {
    added,
    removed,
    nulls,
  });
  const body =
    density === "compact"
      ? `<span class="oa-card-summary">${esc(stats)}</span>`
      : resolved
        ? `<span class="oa-card-summary">${esc(summary)}</span><span class="oa-card-meta">${esc(stats)}</span>`
        : `<span class="oa-card-summary">${esc(summary)}</span><span class="oa-card-meta">${esc(
            t("{{stats}} · Enter aprobar · Esc denegar", { stats })
          )}</span>`;

  el.innerHTML = `<span class="role">${esc(t("aprobar"))}</span><div class="oa-card-body">${body}</div><span class="status">${esc(badge)}</span>`;
  return el;
}
