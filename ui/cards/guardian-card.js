// GuardianAuditCard & veto card — renders monotonic deny-only Guardián verdicts.

function esc(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function compactText(s, max = 72) {
  const str = String(s ?? "").replace(/\s+/g, " ").trim();
  if (str.length <= max) return str;
  const cut = str.slice(0, max - 1);
  const lastSpace = cut.lastIndexOf(" ");
  return `${(lastSpace > 40 ? cut.slice(0, lastSpace) : cut).trimEnd()}…`;
}

export function renderGuardianCard(entry, density = "standard") {
  const isVeto = entry.kind === "guardian_veto" || Boolean(entry.vetoed) || Boolean(entry.step?.vetoed);
  const summary = Array.isArray(entry.reasons)
    ? entry.reasons.join(" · ")
    : String(entry.step?.summary || entry.summary || "Auditoría deny-only completada.");
  const summaryMatch = summary.match(/reintento\s+(\d+)\s*\/\s*(\d+)/i);
  const rawAttempt =
    entry.attempt ??
    entry.presentation_meta?.attempt ??
    (summaryMatch ? Number(summaryMatch[1]) : null);
  const maxRetries = entry.max_retries ?? (summaryMatch ? Number(summaryMatch[2]) : 3);
  const attempt = rawAttempt != null && Number.isFinite(rawAttempt)
    ? Math.min(Math.max(1, Number(rawAttempt)), maxRetries)
    : null;

  const el = document.createElement("li");
  el.className = `tool-step oa-card oa-card-guardian${isVeto ? " vetoed" : " verified"}`;
  el.dataset.cardKind = isVeto ? "guardian_veto" : "guardian_audit";
  el.dataset.density = density;

  const statusText = isVeto
    ? attempt ? `veto ${attempt}/${maxRetries}` : "veto"
    : "ok";
  const body =
    density === "compact"
      ? `<span class="oa-card-summary oa-card-summary-clip" title="${esc(summary)}">${esc(compactText(summary, 74))}</span>`
      : density === "verbose"
        ? `<span class="oa-card-summary">${esc(summary)}</span><span class="oa-card-meta">Política monotónica deny-only · NULL != 0 · POESESSID bloqueado</span>`
        : `<span class="oa-card-summary">${esc(summary)}</span>`;

  el.innerHTML = `<span class="role">guardián</span><div class="oa-card-body">${body}</div><span class="status">${esc(statusText)}</span>`;
  return el;
}
