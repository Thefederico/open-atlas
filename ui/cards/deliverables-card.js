// DeliverablesCard — turn-end card linking to the right-pane side-by-side .filter diff.

import { localizeBackendText, t } from "../i18n/index.js";

function esc(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

export function renderDeliverablesCard(entry, density = "standard", { onOpenRightDiff } = {}) {
  const diff = entry.filter_diff || null;
  const upgradesCount = Array.isArray(entry.upgrades) ? entry.upgrades.length : 0;
  const memoryNote = localizeBackendText(entry.memory_note || "");
  const hasDiff = Boolean(diff && Array.isArray(diff.diff_lines) && diff.diff_lines.length > 0);
  const added = hasDiff ? diff.diff_lines.filter((l) => l.kind === "add").length : 0;
  const removed = hasDiff ? diff.diff_lines.filter((l) => l.kind === "del").length : 0;

  const el = document.createElement("li");
  el.className = "tool-step oa-card oa-card-deliverables";
  el.dataset.cardKind = "deliverables";
  el.dataset.density = density;

  const stageStateRaw = String(diff?.stage_state || "");
  const stageKey = entry.resolved_status
    ? String(entry.resolved_status)
    : stageStateRaw === "APPLIED_WITH_BAK"
      ? "aplicado"
      : stageStateRaw === "STAGED_VALID"
        ? "listo para revisar"
        : stageStateRaw === "UNSTAGED"
          ? "sin cambios pendientes"
          : "borrador seguro";
  const stageLabel = t(stageKey);

  const parts = [];
  if (hasDiff) {
    parts.push(
      t("filtro {{stage}} (+{{added}} / -{{removed}})", {
        stage: stageLabel,
        added,
        removed,
      })
    );
  }
  if (upgradesCount > 0) parts.push(t("{{count}} enlace(s) trade2", { count: upgradesCount }));
  if (!parts.length) parts.push(t("sin artefactos de disco"));

  const btnHtml = hasDiff
    ? `<button type="button" class="btn btn-quiet oa-card-action" data-action="open-right-diff">${esc(
        t("Ver diff en panel derecho")
      )}</button>`
    : "";
  const extra = density === "verbose" && memoryNote ? `<span class="oa-card-meta">${esc(memoryNote)}</span>` : "";

  const statusPill = entry.resolved_status
    ? t(String(entry.resolved_status))
    : hasDiff
      ? "diff"
      : "ok";
  el.innerHTML = `<span class="role">${esc(t("entrega"))}</span><div class="oa-card-body"><span class="oa-card-summary">${esc(parts.join(" · "))}</span>${extra}${btnHtml}</div><span class="status">${esc(statusPill)}</span>`;

  if (hasDiff && typeof onOpenRightDiff === "function") {
    const btn = el.querySelector('[data-action="open-right-diff"]');
    if (btn) btn.addEventListener("click", () => onOpenRightDiff(diff));
  }
  return el;
}
