// SpecialistDelegationCard — renders bounded anti-ping-pong handoffs between the 7 PoE 2 specialists.

import { localizeBackendText, t } from "../i18n/index.js";

function esc(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

const SPECIALIST_LABELS = {
  triage_mago: "Triaje Mago",
  clases_mecanicas: "Clases y Mecánicas",
  early_game: "Early Game",
  mid_game: "Mid Game",
  endgame: "Endgame",
  objetos_tasacion: "Objetos y Tasación",
  mercado_tiempo_real: "Mercado",
  filtros_botin: "Filtros .filter",
};

export function renderSpecialistDelegationCard(entry, density = "standard") {
  const from = t(SPECIALIST_LABELS[entry.from] || entry.from || "Triaje Mago");
  const to = t(SPECIALIST_LABELS[entry.to] || entry.to || "especialista");
  const hop = Number(entry.hop || 1);
  const reason = localizeBackendText(
    entry.reason || t("Consulta aislada (preserve_context: false)")
  );

  const el = document.createElement("li");
  el.className = "tool-step oa-card oa-card-specialist";
  el.dataset.cardKind = "specialist_delegation";
  el.dataset.density = density;

  const body =
    density === "compact"
      ? `<span class="oa-card-summary">${esc(from)} → ${esc(to)}</span>`
      : density === "verbose"
        ? `<span class="oa-card-summary">${esc(from)} → <strong>${esc(to)}</strong></span><span class="oa-card-meta">${esc(
            t("{{reason}} · salto {{hop}}/2 · contexto aislado", { reason, hop })
          )}</span>`
        : `<span class="oa-card-summary">${esc(from)} → <strong>${esc(to)}</strong> · ${esc(reason)}</span>`;

  el.innerHTML = `<span class="role">handoff</span><div class="oa-card-body">${body}</div><span class="status">${hop}/2</span>`;
  return el;
}
