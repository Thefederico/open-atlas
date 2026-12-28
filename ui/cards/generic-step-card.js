// GenericStepCard — safe default fallback card for any tool or step event.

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

export function renderGenericStepCard(entry, density = "standard") {
  const step = entry.step || entry;
  const role = String(step.role || "gremio");
  const action = String(step.action || "paso");
  const summary = String(step.summary || "");
  const status = String(step.data_status || "NULL");
  const vetoed = Boolean(step.vetoed);

  const el = document.createElement("li");
  el.className = `tool-step oa-card oa-card-generic${vetoed ? " vetoed" : ""}`;
  el.dataset.cardKind = "generic_step";
  el.dataset.density = density;

  const badge = vetoed
    ? "veto"
    : status === "FRESH"
      ? "verificado"
      : status === "STALE"
        ? "desactualizado"
        : status === "LOW_LIQUIDITY"
          ? "baja liquidez"
          : "sin dato";

  const statusLabel =
    status === "FRESH"
      ? "verificado"
      : status === "STALE"
        ? "desactualizado"
        : status === "LOW_LIQUIDITY"
          ? "baja liquidez"
          : "sin dato";
  const detailHtml =
    density === "compact"
      ? `<span class="oa-card-summary oa-card-summary-clip" title="${esc(summary)}">${esc(compactText(summary, 74))}</span>`
      : density === "verbose"
        ? `<span class="oa-card-summary">${esc(summary)}</span><span class="oa-card-meta">${esc(action)} · privilegio: ${esc(step.privilege || "read_only")} · estado: ${esc(statusLabel)}</span>`
        : `<span class="oa-card-summary">${esc(summary)}</span>`;

  el.innerHTML = `<span class="role">${esc(role)}</span><div class="oa-card-body">${detailHtml}</div><span class="status">${esc(badge)}</span>`;
  return el;
}
