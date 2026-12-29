import { atlasBridge } from "./bridge.js";
import { FEATURES } from "./features.js";
import { convertSeriesUnit, mountUnitSwitcher } from "./features/currency-unit.js";
import { renderLibraryPanel, wireRollbackButton } from "./features/library-rollback.js";
import { renderCardByKind } from "./cards/registry.js";
import {
  getLanguage,
  localizeBackendText,
  onLanguageChange,
  t,
  wireLanguageSwitcher,
} from "./i18n/index.js";

// === Incremental keyed rAF reconciler & streaming/HITL state ===
const cardNodes = new Map();
const cardEntries = [];
let densityMode = (() => {
  try {
    return localStorage.getItem("open_atlas_density") || "standard";
  } catch {
    return "standard";
  }
})();
let activeStreamSessionId = null;
let unsubscribeStream = null;
let pendingApproval = null;
let streamRafHandle = null;
let pendingStreamText = null;
let streamDirtyCards = false;
let streamBuffer = "";
let missionHasStarted = false;
let lastUpgrades = [];
let lastTimeMachineSeries = null;
let lastFilterDiff = null;
let lastRightPaneDiff = null;
let lastLibraryFacts = null;
let lastMarketRefreshState = null;
let platformNoteKey = "Una pulsación de tecla = una lectura. Selecciona un objeto para ver su tarjeta.";
let platformNoteVars = null;

function setPlatformNote(key, vars = null) {
  platformNoteKey = key;
  platformNoteVars = vars;
  const el = document.getElementById("platformNote");
  if (el) el.textContent = t(key, vars);
}

function updateThemeButtonLabel() {
  const themeBtn = document.getElementById("modeTheme");
  if (!themeBtn) return;
  themeBtn.textContent = document.body.classList.contains("theme-instrument")
    ? t("Tema: Panel")
    : t("Tema: Ruby");
}

function missionCursorText(m) {
  const mModel = m.llm_model
    ? localizeBackendText(m.llm_model)
    : m.llm_mode === "cloud"
    ? t("nube")
    : t("análisis offline verificado");
  return t("{{state}} ({{retries}}/{{max}} vetos · {{model}})", {
    state: humanizeState(m.state),
    retries: m.retries ?? 0,
    max: m.max_retries ?? 3,
    model: mModel,
  });
}

function humanizeState(state) {
  const s = String(state || "").trim();
  const map = {
    STAGED_VALID: "listo para revisar",
    APPLIED_WITH_BAK: "aplicado con respaldo",
    UNSTAGED: "sin cambios pendientes",
    AWAITING_APPROVAL: "pendiente de aprobación",
    APPROVED: "aprobado",
    CANCELLED: "cancelado",
    ESCALATED: "escalado (límite de vetos)",
    allow: "aprobado",
    deny: "denegado",
    modify: "editado y aprobado",
    FRESH: "al día",
    STALE: "desactualizado",
    LOW_LIQUIDITY: "baja liquidez",
    NULL: "sin dato",
    SIN_DATOS: "sin dato",
  };
  return map[s] ? t(map[s]) : s;
}

function humanizeError(raw, context = "") {
  const msg = String(raw || "").trim();
  const lower = msg.toLowerCase();
  if (lower.includes("no valid positive poe 2 currency rates")) {
    return t("No hay tasas recientes para esta liga en poe.ninja. Prueba cambiar la liga a \"Standard\" en Config.");
  }
  if (
    lower.includes("connection refused") ||
    lower.includes("connect error") ||
    lower.includes("os error 61") ||
    lower.includes("no se detectó servidor local")
  ) {
    if (context === "probe") {
      return t("No se detectó servidor local activo. Inicia Ollama o LM Studio, o agrega una API key en la nube.");
    }
    return t("No se pudo conectar con el servidor remoto. Verifica tu conexión o cambia a modo local.");
  }
  if (lower.includes("timed out") || lower.includes("timeout")) {
    return t("Tiempo de espera agotado al conectar. Verifica que el servicio esté activo e inténtalo de nuevo.");
  }
  return localizeBackendText(msg);
}

function setStatusNote(el, text, isError = false) {
  if (!el) return;
  el.textContent = text || "";
  el.classList.toggle("error-note", Boolean(isError && text));
}

function isPrimaryCardKind(kind, entry) {
  if (kind === "deliverables" || kind === "guardian_veto") return true;
  if (kind === "approval_gate") {
    // When pending, #hitlApprovalBar already renders the interactive yellow approval bar in the dock.
    return Boolean(entry?.decision);
  }
  return false;
}

function syncMagoVisibility() {
  const hasMission = Boolean(
    activeStreamSessionId || missionHasStarted || snapshot?.last_mission || cardEntries.length > 0
  );
  const fp = snapshot?.filter_preview;
  const hasActiveDiff = Boolean(
    fp &&
      fp.stage_state !== "UNSTAGED" &&
      Array.isArray(fp.diff_lines) &&
      fp.diff_lines.length > 0
  );
  const starter = document.getElementById("starterPrompts");
  const controlsRow = document.getElementById("magoControlsRow");
  const btnFiltro = document.getElementById("btnGoFiltro");
  const primaryUl = document.getElementById("primaryCards");
  const traceDetails = document.getElementById("councilTraceDetails");
  if (starter) starter.hidden = hasMission;
  if (controlsRow) controlsRow.hidden = !hasMission;
  if (btnFiltro) {
    btnFiltro.hidden = !hasActiveDiff;
    btnFiltro.classList.toggle("btn-primary", fp?.stage_state === "STAGED_VALID");
    btnFiltro.classList.toggle("btn-quiet", fp?.stage_state !== "STAGED_VALID");
  }
  if (primaryUl) primaryUl.hidden = primaryUl.children.length === 0;
  if (traceDetails) {
    const traceCount = document.getElementById("toolSteps")?.children.length || 0;
    traceDetails.hidden = traceCount === 0;
  }
}

function buildHumanReplyText(m) {
  if (!m) return "";
  if (m.state === "ESCALATED") {
    return localizeBackendText(
      m.answer_summary || t("El Guardián detuvo esta respuesta tras alcanzar el límite de seguridad.")
    );
  }
  const steps = Array.isArray(m.steps) ? m.steps : [];
  const magoStep = steps.find((s) => String(s.role).toLowerCase() === "mago");
  const estStep = steps.find((s) => String(s.role).toLowerCase() === "estratega");
  const estSummary = String(estStep?.summary || "");
  const offlineMatch = estSummary.match(
    /^([^.]*(?:no responde|is not responding)[^—]*—\s*(?:análisis offline verificado|verified offline analysis)\.?)/i
  );
  const offlineNotice = offlineMatch
    ? `${localizeBackendText(offlineMatch[1].trim().replace(/\.?$/, "."))} `
    : "";
  const budget = snapshot?.character?.budget_exalted ?? Infinity;
  const upgrades = Array.isArray(m.upgrades) ? m.upgrades : [];
  const inBudgetCount = upgrades.filter(
    (u) => u.price_state !== "NULL" && u.est_exalted != null && u.est_exalted <= budget
  ).length;
  const diffNote = m.filter_diff
    ? t("Filtro: {{rules}} reglas revisadas ({{state}}).", {
        rules: m.filter_diff.affected_rules,
        state: humanizeState(m.filter_diff.stage_state),
      })
    : t("Sin cambios propuestos en tu .filter.");
  const upgradeNote = upgrades.length
    ? upgrades.length === 1
      ? t("{{inBudget}} de 1 mejora dentro de tu presupuesto.", { inBudget: inBudgetCount })
      : t("{{inBudget}} de {{total}} mejoras dentro de tu presupuesto.", {
          inBudget: inBudgetCount,
          total: upgrades.length,
        })
    : "";
  const noData = t("sin dato");
  const mainBodyRaw = localizeBackendText(magoStep?.summary ? magoStep.summary : m.answer_summary || "")
    .replace(/\[(?:síntesis local verificada|verified local synthesis)\]\s*/gi, "")
    .replace(/\(\s*,\s*/g, "(")
    .replace(/\b(?:SIN_DATOS|NO_DATA)\b/g, noData)
    .replace(/\(NULL\)/g, t("(sin dato)"))
    .replace(/\bNULL\b/g, noData);
  const mainBody =
    getLanguage() === "es"
      ? mainBodyRaw
          .replace(/\blvl\s+(\d+)\b/gi, "nivel $1")
          .replace(/\borigen:\s*unconfigured\b/gi, "origen: sin configurar")
      : mainBodyRaw;
  const lead =
    offlineNotice && mainBody.toLowerCase().startsWith(offlineNotice.trim().toLowerCase())
      ? ""
      : offlineNotice;
  return `${lead}${mainBody} ${diffNote}${upgradeNote ? ` ${upgradeNote}` : ""}`.trim();
}

function setRightPaneTab(tab) {
  const charPane = document.getElementById("rightPaneChar");
  const diffPane = document.getElementById("rightPaneDiff");
  const btnChar = document.getElementById("btnRightTabChar");
  const btnDiff = document.getElementById("btnRightTabDiff");
  const showDiff = tab === "diff";
  if (charPane) charPane.hidden = showDiff;
  if (diffPane) diffPane.hidden = !showDiff;
  if (btnChar) {
    btnChar.classList.toggle("active", !showDiff);
    btnChar.setAttribute("aria-selected", String(!showDiff));
  }
  if (btnDiff) {
    btnDiff.classList.toggle("active", showDiff);
    btnDiff.setAttribute("aria-selected", String(showDiff));
  }
}

function renderRightPaneDiff(diff) {
  const list = document.getElementById("rightDiffList");
  const stateEl = document.getElementById("rightDiffState");
  const applyBtn = document.getElementById("btnRightDiffApply");
  if (!list || !diff) return;
  lastRightPaneDiff = diff;
  if (stateEl) {
    stateEl.textContent = humanizeState(diff.stage_state || "UNSTAGED");
  }
  if (applyBtn) {
    const isStaged = diff.stage_state === "STAGED_VALID";
    applyBtn.disabled = !isStaged;
    applyBtn.textContent =
      diff.stage_state === "APPLIED_WITH_BAK"
        ? t("Aplicado (.bak)")
        : t("Aplicar (.bak)");
  }
  if (diff.stage_state === "APPLIED_WITH_BAK") {
    list.innerHTML = `<div class="diff-line diff-ctx">${escapeHtml(
      t("Propuesta aplicada con respaldo .bak. Sin cambios pendientes.")
    )}</div>`;
    return;
  }
  list.innerHTML = (diff.diff_lines || [])
    .slice(0, 120)
    .map((l) => {
      const cls =
        l.kind === "add"
          ? "diff-add"
          : l.kind === "del"
          ? "diff-del"
          : l.kind === "null"
          ? "diff-null"
          : "diff-ctx";
      return `<div class="diff-line ${cls}">${escapeHtml(l.text)}</div>`;
    })
    .join("");
}

function openRightPaneDiff(diff) {
  if (diff) renderRightPaneDiff(diff);
  setRightPaneTab("diff");
}

function clearStreamCards() {
  cardEntries.length = 0;
  cardNodes.clear();
  const primaryUl = document.getElementById("primaryCards");
  const ul = document.getElementById("toolSteps");
  if (primaryUl) {
    primaryUl.textContent = "";
    primaryUl.hidden = true;
  }
  if (ul) ul.textContent = "";
  const traceDetails = document.getElementById("councilTraceDetails");
  if (traceDetails) {
    traceDetails.hidden = true;
    traceDetails.open = false;
  }
}

function upsertCardEntry(key, kind, entry) {
  const existingIdx = cardEntries.findIndex((c) => c.key === key);
  if (existingIdx >= 0) {
    cardEntries[existingIdx] = { key, kind, entry };
  } else {
    cardEntries.push({ key, kind, entry });
  }
  streamDirtyCards = true;
  scheduleStreamFlush();
}

function scheduleStreamFlush() {
  if (streamRafHandle !== null) return;
  streamRafHandle = window.requestAnimationFrame(() => {
    streamRafHandle = null;
    if (pendingStreamText !== null) {
      const replyEl = document.getElementById("replyText");
      if (replyEl) replyEl.textContent = pendingStreamText;
      pendingStreamText = null;
    }
    if (streamDirtyCards) {
      flushCardsKeyed();
      streamDirtyCards = false;
    }
  });
}

function flushCardsKeyed() {
  const primaryUl = document.getElementById("primaryCards");
  const traceUl = document.getElementById("toolSteps");
  if (!traceUl && !primaryUl) return;
  if (primaryUl) primaryUl.dataset.density = densityMode;
  if (traceUl) traceUl.dataset.density = densityMode;

  const activeKeys = new Set();
  let primaryPos = 0;
  let tracePos = 0;
  for (let idx = 0; idx < cardEntries.length; idx++) {
    const item = cardEntries[idx];
    activeKeys.add(item.key);
    const targetUl = isPrimaryCardKind(item.kind, item.entry) && primaryUl ? primaryUl : traceUl;
    if (!targetUl) continue;
    const pos = targetUl === primaryUl ? primaryPos++ : tracePos++;
    const sig = `${getLanguage()}:${densityMode}:${item.kind}:${JSON.stringify(item.entry)}`;
    let node = cardNodes.get(item.key);
    if (!node || node.dataset.renderSig !== sig) {
      const fresh = renderCardByKind(item.kind, item.entry, densityMode, {
        onOpenRightDiff: openRightPaneDiff,
      });
      fresh.dataset.cardKey = item.key;
      fresh.dataset.renderSig = sig;
      if (node && node.parentNode === targetUl) {
        targetUl.replaceChild(fresh, node);
      } else {
        if (node && node.parentNode) node.parentNode.removeChild(node);
        targetUl.insertBefore(fresh, targetUl.children[pos] || null);
      }
      node = fresh;
      cardNodes.set(item.key, fresh);
    } else if (node.parentNode !== targetUl || targetUl.children[pos] !== node) {
      targetUl.insertBefore(node, targetUl.children[pos] || null);
    }
  }
  for (const [k, node] of cardNodes.entries()) {
    if (!activeKeys.has(k)) {
      if (node.parentNode) node.parentNode.removeChild(node);
      cardNodes.delete(k);
    }
  }
  const traceSummary = document.getElementById("councilTraceSummary");
  const traceDetails = document.getElementById("councilTraceDetails");
  if (traceSummary) {
    traceSummary.textContent =
      tracePos === 1
        ? t("Ver trazado de El Gremio (1 paso)")
        : t("Ver trazado de El Gremio ({{count}} pasos)", { count: tracePos });
  }
  if (traceDetails) {
    traceDetails.hidden = tracePos === 0;
    if (densityMode === "verbose" && tracePos > 0) {
      traceDetails.open = true;
    } else if (densityMode !== "verbose" && !traceDetails.dataset.userToggled) {
      traceDetails.open = false;
    }
  }
  if (primaryUl) primaryUl.hidden = primaryPos === 0;
}

function applyDensityMode(nextMode) {
  densityMode = ["compact", "standard", "verbose"].includes(nextMode) ? nextMode : "standard";
  try {
    localStorage.setItem("open_atlas_density", densityMode);
  } catch {
    // ignore storage quota errors
  }
  document.querySelectorAll("[data-density-opt]").forEach((btn) => {
    btn.classList.toggle("active", btn.dataset.densityOpt === densityMode);
  });
  streamDirtyCards = true;
  scheduleStreamFlush();
}

function renderHitlBar(approval) {
  pendingApproval = approval || null;
  const bar = document.getElementById("hitlApprovalBar");
  const metaEl = document.getElementById("hitlDiffMeta");
  const sumEl = document.getElementById("hitlSummary");
  const editor = document.getElementById("hitlModifyEditor");
  const btnAllow = document.getElementById("btnHitlAllow");
  const btnModToggle = document.getElementById("btnHitlModifyToggle");
  const btnModApply = document.getElementById("btnHitlModifyApply");
  const noteEl = document.getElementById("hitlStatusNote");
  if (!bar) return;

  if (!approval) {
    bar.hidden = true;
    bar.classList.remove("editing");
    if (editor) editor.hidden = true;
    if (btnAllow) btnAllow.hidden = false;
    if (btnModToggle) btnModToggle.textContent = t("Modificar");
    if (btnModApply) btnModApply.hidden = true;
    setStatusNote(noteEl, "", false);
    return;
  }
  bar.hidden = false;
  bar.classList.remove("editing");
  if (editor) editor.hidden = true;
  if (btnAllow) btnAllow.hidden = false;
  if (btnModToggle) btnModToggle.textContent = t("Modificar");
  if (btnModApply) btnModApply.hidden = true;
  const m = approval.diff_meta || {};
  if (metaEl) {
    metaEl.textContent = t("+{{added}} / -{{removed}} / ={{nulls}} sin dato", {
      added: m.added_lines || 0,
      removed: m.removed_lines || 0,
      nulls: m.null_preserved_lines || 0,
    });
  }
  if (sumEl) {
    sumEl.textContent = localizeBackendText(
      approval.summary || t("Propuesta de filtro lista para revisión.")
    );
  }
  setStatusNote(noteEl, "", false);
  const stagedContent =
    snapshot?.last_mission?.filter_diff?.staged_content ||
    snapshot?.filter_preview?.staged_content ||
    "";
  if (editor && stagedContent) {
    editor.value = stagedContent;
  }
}

function refreshHitlLanguage() {
  const bar = document.getElementById("hitlApprovalBar");
  const btnModToggle = document.getElementById("btnHitlModifyToggle");
  const editing = Boolean(
    bar?.classList.contains("editing") &&
      document.getElementById("hitlModifyEditor") &&
      !document.getElementById("hitlModifyEditor").hidden
  );
  if (btnModToggle) {
    btnModToggle.textContent = editing ? t("Cancelar edición") : t("Modificar");
  }
  if (!pendingApproval) return;
  const metaEl = document.getElementById("hitlDiffMeta");
  const sumEl = document.getElementById("hitlSummary");
  const m = pendingApproval.diff_meta || {};
  if (metaEl) {
    metaEl.textContent = t("+{{added}} / -{{removed}} / ={{nulls}} sin dato", {
      added: m.added_lines || 0,
      removed: m.removed_lines || 0,
      nulls: m.null_preserved_lines || 0,
    });
  }
  if (sumEl) {
    sumEl.textContent = localizeBackendText(
      pendingApproval.summary || t("Propuesta de filtro lista para revisión.")
    );
  }
}

function setStreamingControls(active) {
  const cancelBtn = document.getElementById("btnMissionCancel");
  const sendBtn = document.getElementById("btnPromptSend");
  const tag = document.getElementById("streamStateTag");
  if (cancelBtn) cancelBtn.hidden = !active;
  if (sendBtn) sendBtn.disabled = active;
  if (tag) {
    tag.textContent = active
      ? t("transmitiendo...")
      : pendingApproval
      ? t("esperando aprobación")
      : t("listo");
  }
}

const PIXEL_PALETTE = {
  K: "var(--ink)",
  S: "var(--ink-soft)",
  M: "var(--ink-mute)",
  R: "var(--ruby-bright)",
  D: "var(--ruby)",
  P: "var(--ruby-soft)",
  W: "var(--warn)",
};

const SPRITES = {
  invoker: [
    "...SSMMMMMMSS...",
    "...SMKKKKKKMS...",
    "..SSMKMKMKMMSS..",
    "..SSMKKKKKKMSS..",
    "..SSMMKKKKMMSS..",
    "...SSMMMMMMSS...",
    "....SDDDDDDS....",
    "...SSDRRRRDSS...",
    "..SSSDDRRDDSSS..",
    "..SMSSDDDDSSMS..",
    ".SMMSSSDDSSSMMS.",
    ".SMMMSSSSSSMMMS.",
    "................",
    "................",
  ],
  weapon: [
    "...........PP.",
    "..........PRR.",
    ".........PRRS.",
    "........SSMS..",
    ".......SSMS...",
    "......SSMS....",
    ".....SSMS.....",
    "....SSMS......",
    "...SSMS.......",
    "..SSMS........",
    "..SMS.........",
    "..MM..........",
    "..............",
    "..............",
  ],
  helm: [
    "..S........S..",
    "..SS..PP..SS..",
    "..SSSRRRRSSS..",
    "...SSRRRRSS...",
    "...SSKKKKSS...",
    "..SSMKMMKMSS..",
    "..SMMMMMMMMS..",
    "..SMKKMMKKMS..",
    "..SMKMMMMKMS..",
    "..SMKMMMMKMS..",
    "...SMMMMMMS...",
    "...SM....MS...",
    "..............",
    "..............",
  ],
  offhand: [
    "..............",
    "....PPPPPP....",
    "...PRRRRRRP...",
    "..PRRKKKKRRP..",
    "..PRKWWWWKRP..",
    "..PRKWWWWKRP..",
    "..PRRKKKKRRP..",
    "...PRRRRRRP...",
    "...SDDDDDDS...",
    "....SDDDDS....",
    ".....SDDS.....",
    "......SS......",
    "..............",
    "..............",
  ],
  amulet: [
    "...S......S...",
    "..S........S..",
    "..S........S..",
    "...S......S...",
    "....S....S....",
    ".....SSSS.....",
    "....SSPPSS....",
    "...SPRRRRPS...",
    "...SRKKKKRS...",
    "...SPRRRRPS...",
    "....SDRRDS....",
    ".....SDDS.....",
    "......SS......",
    "..............",
  ],
  chest: [
    "..SSS....SSS..",
    ".SSKSS..SSKSS.",
    ".SMMSSKKSSSMS.",
    "..SMSSPPSSMS..",
    "..SMKRRRRKMS..",
    "..SMKRRRRKMS..",
    "..SMSSDDSSMS..",
    "...SMSSSSMS...",
    "...SMKKKKMS...",
    "...SMSSSSMS...",
    "...SMMMMMMS...",
    "...SS....SS...",
    "..............",
    "..............",
  ],
  ring: [
    "..............",
    ".....PPPP.....",
    "....PRRRRP....",
    "....PRKKRP....",
    ".....SDDS.....",
    "...SS....SS...",
    "..SS......SS..",
    "..SM......MS..",
    "..SM......MS..",
    "..SS......SS..",
    "...SS....SS...",
    "....SSSSSS....",
    "..............",
    "..............",
  ],
  ringEmpty: [
    "..............",
    ".....MMMM.....",
    "....M....M....",
    ".....MMMM.....",
    "...MM....MM...",
    "..MM......MM..",
    "..M........M..",
    "..M........M..",
    "..MM......MM..",
    "...MM....MM...",
    "....MMMMMM....",
    "..............",
    "..............",
    "..............",
  ],
  gloves: [
    "..............",
    "...SS.SS.SS...",
    "..SSKSSKSSKS..",
    "..SMKSMKSMKS..",
    "..SMMMMMMMMS..",
    "..SMMRRRRMMSS.",
    "..SMMDDSSMMKS.",
    "...SMMMMMMMS..",
    "...SMKKKKMS...",
    "...SMSSSSMS...",
    "...SMMMMMMS...",
    "..............",
    "..............",
    "..............",
  ],
  belt: [
    "..............",
    "..............",
    "..............",
    ".....SSSS.....",
    "....SPRRPS....",
    ".SSSSRKKRSSSS.",
    "SMMMMRKKRMMMMS",
    "SMMMMRRRRMMMMS",
    ".SSSSSDDSSSSS.",
    "....SSSSSS....",
    "..............",
    "..............",
    "..............",
    "..............",
  ],
  boots: [
    "..............",
    ".....SSSS.....",
    "....SSKKSS....",
    "....SMKKMS....",
    "....SMRRMS....",
    "....SMDDMS....",
    "....SMSSMS....",
    "...SSMMMMMS...",
    "..SSKKKKMMMS..",
    "..SMMMMMMMMS..",
    "..SSSSSSSSSS..",
    "..............",
    "..............",
    "..............",
  ],
  flaskLife: [
    ".....KKKK.....",
    ".....SSSS.....",
    "......SS......",
    "....SSSSSS....",
    "...SM....MS...",
    "..SM..PP..MS..",
    "..SMRRRRRRMS..",
    "..SMRRRRRRMS..",
    "..SMDDDDDDMS..",
    "..SMDDDDDDMS..",
    "...SMMMMMMS...",
    "....SSSSSS....",
    "..............",
    "..............",
  ],
  flaskMana: [
    ".....KKKK.....",
    ".....SSSS.....",
    "......SS......",
    "....SSSSSS....",
    "...SM....MS...",
    "..SM..KK..MS..",
    "..SMKKKKKKMS..",
    "..SMSSSSSSMS..",
    "..SMSSSSSSMS..",
    "..SMMMMMMMMS..",
    "...SMMMMMMS...",
    "....SSSSSS....",
    "..............",
    "..............",
  ],
  divine: [
    "..............",
    "....WWWWWW....",
    "...WWKKKKWW...",
    "..WWKWWWWKWW..",
    "..WKWWKKWWKW..",
    "..WKWKKKKWKW..",
    "..WWKWWWWKWW..",
    "..WWKKKKKKWW..",
    "...WWKWWKWW...",
    "....WWWWWW....",
    ".....WWWW.....",
    "..............",
    "..............",
    "..............",
  ],
  chaos: [
    "..............",
    "....SSSSSS....",
    "...SSKKKKSS...",
    "..SSKMMMMKSS..",
    "..SKMKRRKMKSS.",
    "..SKMRKKRMKSS.",
    "..SSKMMMMKSS..",
    "...SSKKKKSS...",
    "....SSMMSS....",
    ".....SSSS.....",
    "..............",
    "..............",
    "..............",
    "..............",
  ],
  jewel: [
    "..............",
    "......SS......",
    ".....SPPS.....",
    "....SPRRPS....",
    "...SPRKKRPS...",
    "..SSPRKKRPSS..",
    "..SSDRRRRDSS..",
    "...SSDRRDSS...",
    "....SSDDSS....",
    ".....SSSS.....",
    "......SS......",
    "..............",
    "..............",
    "..............",
  ],
};

function escapeHtml(s) {
  return String(s ?? "")
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

function safeHttpsUrl(url) {
  if (typeof url === "string" && url.startsWith("https://")) return url;
  return "https://www.pathofexile.com/trade2";
}

function shortWorkspacePath(p) {
  if (!p) return "";
  const parts = String(p).split(/[\\/]/).filter(Boolean);
  return parts.slice(-2).join("/");
}

function pixelIcon(name, size = 18) {
  const rows = SPRITES[name] || SPRITES.jewel;
  const grid = rows.length;
  let rects = "";
  for (let y = 0; y < grid; y++) {
    const row = rows[y];
    for (let x = 0; x < row.length; x++) {
      const fill = PIXEL_PALETTE[row[x]];
      if (fill) rects += `<rect x="${x}" y="${y}" width="1" height="1" fill="${fill}"/>`;
    }
  }
  return `<svg class="px-ico" width="${size}" height="${size}" viewBox="0 0 ${grid} ${grid}" aria-hidden="true">${rects}</svg>`;
}

function slotIconKey(slotName) {
  const map = {
    Weapon: "weapon",
    Helm: "helm",
    Helmet: "helm",
    Offhand: "offhand",
    Amulet: "amulet",
    "Body Armour": "chest",
    "Ring 1": "ring",
    Gloves: "gloves",
    Belt: "belt",
    Boots: "boots",
    "Flask 1": "flaskLife",
    "Ring 2": "ringEmpty",
    "Flask 2": "flaskMana",
  };
  return map[slotName] || "jewel";
}

function itemIconKey(item) {
  if (!item) return "jewel";
  if (item.id === "divine_orb") return "divine";
  if (item.id === "chaos_orb" || item.category === "Essence") return "chaos";
  if (item.category === "Shield") return "offhand";
  if (item.category === "Ring") return "ring";
  if (item.category === "Belt") return "belt";
  if (item.category === "Boots") return "boots";
  return "jewel";
}

let snapshot = null;
let selectedSlotIdx = 0;
let selectedItemId = "divine_orb";
let currentTmItem = "divine_orb";
let currentTmUnit = "EX";
let setupStep = 1;
let setupDismissed = false;
let setupOpenedManually = false;
let pendingCharMeta = null;
let showMadBand = FEATURES.timeMachineMadBand;

function switchView(name) {
  document.body.dataset.view = name;
  document.querySelectorAll(".nav-btn").forEach((b) => {
    const active = b.dataset.view === name;
    b.classList.toggle("active", active);
    b.setAttribute("aria-current", active ? "page" : "false");
  });
  document.querySelectorAll(".view").forEach((v) => {
    v.classList.toggle("active", v.id === `view-${name}`);
  });
  const stageEl = document.querySelector(".stage");
  if (stageEl) stageEl.scrollTop = 0;
  if (name === "mercado" && snapshot) {
    loadAndDrawTimeMachine(currentTmItem);
  }
}

const PROVIDER_PRESETS = {
  ollama: {
    name: "Ollama Local",
    locality: "local",
    api_format: "openai",
    base_url: "http://127.0.0.1:11434/v1",
    models: "qwen2.5:7b, llama3.1:8b",
  },
  lmstudio: {
    name: "LM Studio",
    locality: "local",
    api_format: "openai",
    base_url: "http://127.0.0.1:1234/v1",
    models: "local-model",
  },
  openai: {
    name: "OpenAI",
    locality: "cloud",
    api_format: "openai",
    base_url: "https://api.openai.com/v1",
    models: "gpt-4o-mini, gpt-4.1-mini, gpt-4o",
  },
  anthropic: {
    name: "Anthropic",
    locality: "cloud",
    api_format: "anthropic",
    base_url: "https://api.anthropic.com/v1",
    models: "claude-sonnet-4-20250514, claude-3-5-haiku-latest",
  },
  openrouter: {
    name: "OpenRouter",
    locality: "cloud",
    api_format: "openai",
    base_url: "https://openrouter.ai/api/v1",
    models: "openai/gpt-4o-mini, anthropic/claude-3.5-sonnet",
  },
  groq: {
    name: "Groq",
    locality: "cloud",
    api_format: "openai",
    base_url: "https://api.groq.com/openai/v1",
    models: "llama-3.3-70b-versatile",
  },
  custom: {
    name: "",
    locality: "cloud",
    api_format: "openai",
    base_url: "https://",
    models: "",
  },
};

function updateModeHint(data) {
  const modeHint = document.getElementById("modeHint");
  if (!modeHint) return;
  const ggg = (data.source_health || []).find((s) => s.source.includes("GGG Currency"));
  const capText = ggg
    ? `GGG 80%: ${ggg.available_tokens.toFixed(0)}/${ggg.effective_cap_80pct}`
    : "";
  const providers = data.providers || [];
  const activeProv = providers.find((p) => p.id === data.active_provider_id);
  const localityWord = activeProv?.locality === "cloud" ? t("nube") : t("local");
  const modelTag = data.active_model
    ? `${data.active_model} (${localityWord})`
    : t("fallback Rust");
  const charName = data.character?.name?.trim() || t("Sin personaje");
  modeHint.textContent = `${charName} · ${modelTag}${capText ? ` · ${capText}` : ""}`;
}

function updateCharProfileFormMeta(data) {
  const budgetInput = document.getElementById("inputBudgetEx");
  const hasCharProfile = Boolean(data.character?.name?.trim());
  if (budgetInput) {
    budgetInput.placeholder = hasCharProfile ? "0" : t("Opcional");
  }
  const charForm = document.getElementById("charProfileForm");
  if (charForm) {
    charForm.title = hasCharProfile
      ? ""
      : t("Configura un personaje en el asistente para editar estos valores");
  }
}

function platformText(value) {
  return value ? localizeBackendText(t(String(value))) : "";
}

function renderPlatformDetails(data) {
  const techDetails = document.getElementById("platformTechDetails");
  if (!techDetails || !data?.platform) return;
  techDetails.innerHTML = [
    `<div class="quiet-row"><strong>${escapeHtml(t("Sistema:"))}</strong> ${escapeHtml(data.platform.os)}</div>`,
    `<div class="quiet-row"><strong>${escapeHtml(t("Modo A:"))}</strong> ${escapeHtml(platformText(data.platform.mode_a_rule))}</div>`,
    `<div class="quiet-row"><strong>${escapeHtml(t("Modo B:"))}</strong> ${escapeHtml(platformText(data.platform.mode_b_capture_rule))}</div>`,
    `<div class="quiet-row"><strong>${escapeHtml(t("Política GGG:"))}</strong> ${escapeHtml(platformText(data.platform.ggg_tos_note))}</div>`,
  ].join("");
}

function renderSnapshot(data) {
  snapshot = data;

  updateModeHint(data);

  const budgetInput = document.getElementById("inputBudgetEx");
  const chaosInput = document.getElementById("inputResChaos");
  const hasCharProfile = Boolean(data.character?.name?.trim());
  const hasBudgetOrChaos =
    (data.character?.budget_exalted || 0) > 0 || data.character?.res_chaos != null;
  if (budgetInput) {
    budgetInput.value =
      hasCharProfile || hasBudgetOrChaos
        ? String(Math.round(data.character.budget_exalted || 0))
        : "";
  }
  if (chaosInput) chaosInput.value = data.character.res_chaos != null ? String(data.character.res_chaos) : "";
  updateCharProfileFormMeta(data);
  const charForm = document.getElementById("charProfileForm");
  if (charForm) {
    charForm.querySelectorAll("input, button[type='submit']").forEach((el) => {
      el.disabled = !hasCharProfile;
    });
  }

  renderSetupSummaryCard(data);
  const setupDone = Boolean(data.setup?.completed);
  const banner = document.getElementById("setupPendingBanner");
  if (banner) {
    banner.style.display = setupDone ? "none" : "flex";
  }
  const btnBanner = document.getElementById("btnBannerOpenSetup");
  if (btnBanner) {
    btnBanner.classList.toggle("btn-primary", !setupDone);
    btnBanner.classList.toggle("btn-quiet", setupDone);
  }

  renderModelSelector(data);
  renderProvidersConfig(data);
  renderAuthAndPolicyPanels(data);
  renderDoll(data.character);
  renderFilterDiff(data.filter_preview);
  renderRightPaneDiff(data.filter_preview);
  renderHitlBar(data.pending_approval || null);
  setStreamingControls(Boolean(activeStreamSessionId));
  renderOverlayItems(data.market_items);
  renderMarket(data);
  renderSkills(data.skills || []);
  renderClientEvents(data.client_events || []);
  setPlatformNote("Una pulsación de tecla = una lectura. Selecciona un objeto para ver su tarjeta.");
  renderPlatformDetails(data);

  if (data.last_mission) {
    missionHasStarted = true;
    renderMission(data.last_mission, { syncFilterDiff: false });
    if (data.active_session_id && !activeStreamSessionId) {
      atlasBridge
        .getSessionEvents(data.active_session_id, 0)
        .then((res) => {
          const evs = res?.events || [];
          if (!evs.length || activeStreamSessionId) return;
          clearStreamCards();
          streamBuffer = "";
          for (const env of evs) {
            if (env?.event?.type === "approval_requested" || env?.event?.type === "approval_decided" || env?.event?.type === "specialist_delegated" || env?.event?.type === "guardian_veto" || env?.event?.type === "step_recorded" || env?.event?.type === "deliverables_ready") {
              handleSessionEnvelope(env, { replay: true });
            }
          }
          if (data.pending_approval) {
            renderHitlBar(data.pending_approval);
            setStreamingControls(false);
          }
        })
        .catch(() => {});
    }
  } else {
    document.getElementById("userPrompt").textContent = data.character?.name
      ? t("¿En qué te ayudo hoy con {{name}}?", { name: data.character.name })
      : t("Configura tu personaje o elige una consulta rápida abajo.");
    clearStreamCards();
    document.getElementById("replyText").textContent = "";
    document.getElementById("cursorStatus").textContent = t("listo");
    renderUpgrades([]);
  }
  syncMagoVisibility();

  if (data.setup && !data.setup.completed && !setupDismissed && !setupOpenedManually) {
    openSetupWizard(data, { auto: true });
  }
}

function refreshLanguageUI() {
  updateThemeButtonLabel();
  wireLanguageSwitcher();
  refreshPathBadges();

  if (snapshot) {
    updateModeHint(snapshot);
    updateCharProfileFormMeta(snapshot);
    renderSetupSummaryCard(snapshot);
    const wizard = document.getElementById("setupWizard");
    if (wizard && !wizard.hidden && setupStep === 3) renderSetupReview();
    renderModelSelector(snapshot);
    renderProvidersConfig(snapshot);
    renderAuthAndPolicyPanels(snapshot, { preserveTransientNotes: false });
    renderDoll(snapshot.character);
    if (snapshot.filter_preview) {
      renderFilterDiff(snapshot.filter_preview);
      renderRightPaneDiff(snapshot.filter_preview);
    } else {
      if (lastFilterDiff) renderFilterDiff(lastFilterDiff);
      if (lastRightPaneDiff) renderRightPaneDiff(lastRightPaneDiff);
    }
    renderOverlayItems(snapshot.market_items || []);
    renderMarket(snapshot, { keepChart: true });
    if (lastTimeMachineSeries !== null) renderTimeMachineChart(lastTimeMachineSeries);
    renderSkills(snapshot.skills || []);
    if (lastLibraryFacts) {
      renderLibraryPanel(
        document.getElementById("libraryList"),
        lastLibraryFacts.map((f) => ({
          ...f,
          domain: t(f.domain),
          rule: localizeBackendText(t(f.rule)),
        }))
      );
    }
    renderClientEvents(snapshot.client_events || []);
    renderPlatformDetails(snapshot);
    setPlatformNote(platformNoteKey, platformNoteVars);
  }

  const refreshBtn = document.getElementById("btnRefreshMarket");
  if (refreshBtn) {
    refreshBtn.textContent = refreshBtn.disabled ? t("Actualizando...") : t("Actualizar mercado");
  }
  const marketNoteEl = document.getElementById("refreshMarketNote");
  if (marketNoteEl && lastMarketRefreshState) {
    if (lastMarketRefreshState.kind === "key") {
      setStatusNote(
        marketNoteEl,
        t(lastMarketRefreshState.key, lastMarketRefreshState.vars),
        lastMarketRefreshState.isError
      );
    } else if (lastMarketRefreshState.kind === "error") {
      setStatusNote(
        marketNoteEl,
        humanizeError(lastMarketRefreshState.raw, "market"),
        true
      );
    } else if (lastMarketRefreshState.kind === "items") {
      const itemsLabel =
        lastMarketRefreshState.count === 1
          ? t("1 ítem")
          : t("{{count}} ítems", { count: lastMarketRefreshState.count });
      const vars = { items: itemsLabel, latency: lastMarketRefreshState.latency };
      setStatusNote(marketNoteEl, t(lastMarketRefreshState.key, vars), false);
    }
  }
  const setupWizard = document.getElementById("setupWizard");
  if (setupWizard && !setupWizard.hidden && setupStep === 2) {
    const setupErrEl = document.getElementById("setupFormError");
    if (setupErrEl && setupErrEl.textContent.trim()) {
      const checked = validateSetupCharacterInputs();
      setupErrEl.textContent = checked.ok ? "" : checked.error;
    }
  }

  refreshProviderFormLanguage();
  refreshHitlLanguage();
  streamDirtyCards = true;
  flushCardsKeyed();
  const isActivelyStreaming = Boolean(activeStreamSessionId && !pendingApproval);
  setStreamingControls(isActivelyStreaming);

  if (!isActivelyStreaming) {
    if (missionHasStarted && snapshot?.last_mission) {
      const reply = document.getElementById("replyText");
      if (reply) reply.textContent = buildHumanReplyText(snapshot.last_mission);
      const cursor = document.getElementById("cursorStatus");
      if (cursor) cursor.textContent = missionCursorText(snapshot.last_mission);
    } else if (pendingApproval) {
      const cursor = document.getElementById("cursorStatus");
      if (cursor) cursor.textContent = t("pendiente de aprobación (Enter aprobar · Esc denegar)");
    } else if (!missionHasStarted) {
      const userPrompt = document.getElementById("userPrompt");
      if (userPrompt) {
        userPrompt.textContent = snapshot?.character?.name
          ? t("¿En qué te ayudo hoy con {{name}}?", { name: snapshot.character.name })
          : t("Configura tu personaje o elige una consulta rápida abajo.");
      }
      const cursor = document.getElementById("cursorStatus");
      if (cursor && !pendingApproval) cursor.textContent = t("listo");
    }
  }
  renderUpgrades(lastUpgrades);
}

function renderModelSelector(data) {
  const select = document.getElementById("activeModelSelect");
  const badge = document.getElementById("activeModelLocality");
  if (!select || !badge) return;

  const providers = (data.providers || []).filter((p) => p.enabled && p.models.length);
  const localProvs = providers.filter((p) => p.locality === "local");
  const cloudProvs = providers.filter((p) => p.locality === "cloud");

  const buildOptions = (list, locLabel) =>
    list
      .map((p) =>
        p.models
          .map((m) => {
            const val = `${p.id}::${m}`;
            const keyWarn = p.locality === "cloud" && !p.has_api_key ? t(" · falta API key") : "";
            return `<option value="${escapeHtml(val)}">${escapeHtml(m)} · ${escapeHtml(locLabel)} (${escapeHtml(p.name)}${escapeHtml(keyWarn)})</option>`;
          })
          .join("")
      )
      .join("");

  let html = "";
  if (localProvs.length) {
    html += `<optgroup label="${escapeHtml(t("Local (en tu PC)"))}">${buildOptions(localProvs, t("local"))}</optgroup>`;
  } else {
    html += `<optgroup label="${escapeHtml(t("Local (en tu PC)"))}"><option value="__open_config_local__">${escapeHtml(t("+ Agregar Ollama / LM Studio (local)"))}</option></optgroup>`;
  }
  if (cloudProvs.length) {
    html += `<optgroup label="${escapeHtml(t("Nube (API)"))}">${buildOptions(cloudProvs, t("nube"))}</optgroup>`;
  } else {
    html += `<optgroup label="${escapeHtml(t("Nube (API)"))}"><option value="__open_config_cloud__">${escapeHtml(t("+ Agregar OpenAI / Anthropic / OpenRouter (nube)"))}</option></optgroup>`;
  }
  select.innerHTML = html;

  const currentVal =
    data.active_provider_id && data.active_model
      ? `${data.active_provider_id}::${data.active_model}`
      : "";
  const activeProv = providers.find((p) => p.id === data.active_provider_id);
  if (currentVal && Array.from(select.options).some((o) => o.value === currentVal)) {
    select.value = currentVal;
  }

  if (activeProv) {
    const isCloud = activeProv.locality === "cloud";
    badge.textContent = isCloud ? t("nube") : t("local");
    badge.className = `locality-badge ${isCloud ? "cloud" : "local"}`;
  } else {
    badge.textContent = t("rust");
    badge.className = "locality-badge local";
  }
}

function applyProviderPreset(presetKey) {
  const preset = PROVIDER_PRESETS[presetKey];
  if (!preset) return;
  document.getElementById("provId").value = "";
  document.getElementById("provName").value = preset.name;
  document.getElementById("provLocality").value = preset.locality;
  document.getElementById("provFormat").value = preset.api_format;
  document.getElementById("provBaseUrl").value = preset.base_url;
  document.getElementById("provModels").value = preset.models;
  document.getElementById("provApiKey").value = "";
  document.getElementById("provEnabled").checked = true;
  const formTitle = document.getElementById("providerFormTitle");
  if (formTitle) formTitle.textContent = t("Agregar proveedor de IA");
  const formSummary = document.getElementById("providerFormSummary");
  if (formSummary) formSummary.textContent = t("Agregar proveedor de IA");
  document.getElementById("btnSaveProvider").textContent = t("Agregar proveedor");
  document.getElementById("btnCancelProvider").style.display = "none";
  const clearKey = document.getElementById("provClearApiKey");
  const clearWrap = document.getElementById("provClearKeyWrap");
  if (clearKey) clearKey.checked = false;
  if (clearWrap) clearWrap.style.display = "none";
  updateApiKeyHint(preset.locality, false, "");
}

function updateApiKeyHint(locality, hasKey, hint) {
  const el = document.getElementById("provApiKeyHint");
  if (!el) return;
  if (hasKey) {
    el.textContent = t("(guardada {{hint}} — deja vacío para mantener)", { hint });
  } else if (locality === "local") {
    el.textContent = t("(opcional en local)");
  } else {
    el.textContent = t("(requerida para nube)");
  }
}

function resetProviderForm() {
  document.getElementById("provId").value = "";
  document.getElementById("provName").value = "";
  document.getElementById("provLocality").value = "cloud";
  document.getElementById("provFormat").value = "openai";
  document.getElementById("provBaseUrl").value = "";
  document.getElementById("provApiKey").value = "";
  document.getElementById("provModels").value = "";
  document.getElementById("provEnabled").checked = true;
  const formTitle = document.getElementById("providerFormTitle");
  if (formTitle) formTitle.textContent = t("Agregar proveedor de IA");
  const formSummary = document.getElementById("providerFormSummary");
  if (formSummary) formSummary.textContent = t("Agregar proveedor de IA");
  document.getElementById("btnSaveProvider").textContent = t("Agregar proveedor");
  document.getElementById("btnCancelProvider").style.display = "none";
  const clearKey = document.getElementById("provClearApiKey");
  const clearWrap = document.getElementById("provClearKeyWrap");
  if (clearKey) clearKey.checked = false;
  if (clearWrap) clearWrap.style.display = "none";
  updateApiKeyHint("cloud", false, "");
}

function editProviderInForm(p) {
  const details = document.getElementById("providerFormDetails");
  if (details) details.open = true;
  document.getElementById("provId").value = p.id;
  document.getElementById("provName").value = p.name;
  document.getElementById("provLocality").value = p.locality;
  document.getElementById("provFormat").value = p.api_format || "openai";
  document.getElementById("provBaseUrl").value = p.base_url;
  document.getElementById("provApiKey").value = "";
  document.getElementById("provModels").value = (p.models || []).join(", ");
  document.getElementById("provEnabled").checked = Boolean(p.enabled);
  const clearKey = document.getElementById("provClearApiKey");
  const clearWrap = document.getElementById("provClearKeyWrap");
  if (clearKey) clearKey.checked = false;
  if (clearWrap) clearWrap.style.display = p.has_api_key ? "inline-flex" : "none";
  const formTitle = document.getElementById("providerFormTitle");
  if (formTitle) formTitle.textContent = t("Editar proveedor: {{name}}", { name: p.name });
  const formSummary = document.getElementById("providerFormSummary");
  if (formSummary) formSummary.textContent = t("Editar proveedor: {{name}}", { name: p.name });
  document.getElementById("btnSaveProvider").textContent = t("Guardar cambios");
  document.getElementById("btnCancelProvider").style.display = "inline-flex";
  updateApiKeyHint(p.locality, p.has_api_key, p.api_key_hint);
  document.getElementById("providerFormNote").textContent = "";
  if (details && typeof details.scrollIntoView === "function") {
    details.scrollIntoView({ behavior: "smooth", block: "nearest" });
  }
  document.getElementById("provName").focus();
}

function refreshProviderFormLanguage() {
  const id = document.getElementById("provId")?.value.trim() || "";
  const p = (snapshot?.providers || []).find((item) => item.id === id);
  const formTitle = document.getElementById("providerFormTitle");
  const formSummary = document.getElementById("providerFormSummary");
  const saveBtn = document.getElementById("btnSaveProvider");
  const cancelBtn = document.getElementById("btnCancelProvider");
  if (p) {
    const title = t("Editar proveedor: {{name}}", { name: p.name });
    if (formTitle) formTitle.textContent = title;
    if (formSummary) formSummary.textContent = title;
    if (saveBtn) saveBtn.textContent = t("Guardar cambios");
    if (cancelBtn) cancelBtn.textContent = t("Cancelar edición");
    updateApiKeyHint(p.locality, p.has_api_key, p.api_key_hint);
  } else {
    if (formTitle) formTitle.textContent = t("Agregar proveedor de IA");
    if (formSummary) formSummary.textContent = t("Agregar proveedor de IA");
    if (saveBtn) saveBtn.textContent = t("Agregar proveedor");
    if (cancelBtn) cancelBtn.textContent = t("Cancelar edición");
    const locality = document.getElementById("provLocality")?.value || "local";
    updateApiKeyHint(locality, false, "");
  }
}

function setProvidersFeedback(text, isError = false) {
  const statusEl = document.getElementById("providersStatusNote");
  const formEl = document.getElementById("providerFormNote");
  setStatusNote(statusEl, text, isError);
  setStatusNote(formEl, text, isError);
}

function renderProviderRow(p, data) {
  const isCloud = p.locality === "cloud";
  const locLabel = isCloud ? t("nube") : t("local");
  const fmtLabel = p.api_format === "anthropic" ? "Anthropic API" : "OpenAI API";
  const keyLabel = p.has_api_key
    ? `API key: ${escapeHtml(p.api_key_hint)}`
    : escapeHtml(isCloud ? t("sin API key") : t("sin API key (local)"));
  const statusText = p.enabled ? t("activo") : t("desactivado");
  const modelChips = (p.models || [])
    .map((m) => {
      const isActive = data.active_provider_id === p.id && data.active_model === m;
      return `<button type="button" class="model-chip ${isActive ? "active" : ""}" data-select-prov="${escapeHtml(p.id)}" data-select-model="${escapeHtml(m)}" ${p.enabled ? "" : "disabled"}>${escapeHtml(m)}</button>`;
    })
    .join("");

  return `
    <div class="provider-row ${p.enabled ? "" : "is-disabled"}">
      <div class="provider-row-head">
        <strong>${escapeHtml(p.name)}</strong>
        <span class="locality-badge ${isCloud ? "cloud" : "local"}">${escapeHtml(locLabel)}</span>
        <span class="league-tag">${fmtLabel} · ${escapeHtml(statusText)}</span>
      </div>
      <div class="provider-meta">
        <span>${escapeHtml(p.base_url)}</span>
        <span>${keyLabel}</span>
      </div>
      <div class="provider-models">${modelChips}</div>
      <div class="provider-actions">
        <button type="button" class="text-link" data-toggle-prov="${escapeHtml(p.id)}">${escapeHtml(p.enabled ? t("Desactivar") : t("Activar"))}</button>
        <button type="button" class="text-link" data-probe-prov="${escapeHtml(p.id)}">${escapeHtml(t("Probar / detectar"))}</button>
        <button type="button" class="text-link" data-edit-prov="${escapeHtml(p.id)}">${escapeHtml(t("Editar"))}</button>
        <button type="button" class="text-link" data-delete-prov="${escapeHtml(p.id)}">${escapeHtml(t("Eliminar"))}</button>
      </div>
    </div>`;
}

function renderProvidersConfig(data) {
  const listEl = document.getElementById("providersList");
  const countEl = document.getElementById("providersCountNote");
  if (!listEl) return;

  const providers = data.providers || [];
  const enabledProviders = providers.filter((p) => p.enabled);
  const disabledProviders = providers.filter((p) => !p.enabled);
  if (countEl) {
    countEl.textContent =
      enabledProviders.length === 1
        ? t("1 activo de {{total}} configurados", { total: providers.length })
        : t("{{enabled}} activos de {{total}} configurados", {
            enabled: enabledProviders.length,
            total: providers.length,
          });
  }

  if (!providers.length) {
    listEl.innerHTML = `<div class="provider-row"><span class="note" style="color:var(--ink-mute);">${escapeHtml(
      t("Sin proveedores configurados. Abre \"Agregar proveedor de IA\" abajo para configurar Ollama local, OpenAI o Anthropic.")
    )}</span></div>`;
    return;
  }

  const prevDisabledOpen = Boolean(document.getElementById("disabledProvidersDetails")?.open);
  const enabledHtml = enabledProviders.length
    ? enabledProviders.map((p) => renderProviderRow(p, data)).join("")
    : `<div class="provider-row"><span class="note" style="color:var(--ink-mute);">${escapeHtml(
        t("Ningún proveedor activo. Activa uno en la lista desplegable o agrega uno nuevo.")
      )}</span></div>`;
  const disabledHtml = disabledProviders.length
    ? `<details class="quiet-details config-details" id="disabledProvidersDetails"${prevDisabledOpen ? " open" : ""}>
        <summary>${escapeHtml(t("Proveedores desactivados ({{count}})", { count: disabledProviders.length }))}</summary>
        <div class="provider-list provider-list-nested">${disabledProviders.map((p) => renderProviderRow(p, data)).join("")}</div>
      </details>`
    : "";

  listEl.innerHTML = enabledHtml + disabledHtml;

  listEl.querySelectorAll("[data-select-prov]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      try {
        renderSnapshot(
          await atlasBridge.selectActiveModel(btn.dataset.selectProv, btn.dataset.selectModel)
        );
      } catch (err) {
        setProvidersFeedback(localizeBackendText(err.message));
      }
    });
  });

  listEl.querySelectorAll("[data-toggle-prov]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const p = providers.find((item) => item.id === btn.dataset.toggleProv);
      if (!p) return;
      try {
        const updated = await atlasBridge.upsertAiProvider({
          id: p.id,
          name: p.name,
          locality: p.locality,
          api_format: p.api_format,
          base_url: p.base_url,
          api_key: null,
          clear_api_key: false,
          models: p.models,
          enabled: !p.enabled,
        });
        renderSnapshot(updated);
        setProvidersFeedback(
          t(p.enabled ? "{{name}} desactivado." : "{{name}} activado.", { name: p.name })
        );
      } catch (err) {
        setProvidersFeedback(localizeBackendText(err.message));
      }
    });
  });

  listEl.querySelectorAll("[data-edit-prov]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const p = providers.find((item) => item.id === btn.dataset.editProv);
      if (p) editProviderInForm(p);
    });
  });

  listEl.querySelectorAll("[data-probe-prov]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const p = providers.find((item) => item.id === btn.dataset.probeProv);
      if (!p) return;
      setProvidersFeedback(t("Probando {{name}}...", { name: p.name }));
      try {
        const res = await atlasBridge.probeAiProvider({ provider_id: p.id });
        if (res.ok && p.locality === "local" && res.discovered_models?.length) {
          const merged = Array.from(new Set([...res.discovered_models, ...p.models]));
          const updated = await atlasBridge.upsertAiProvider({
            id: p.id,
            name: p.name,
            locality: p.locality,
            api_format: p.api_format,
            base_url: p.base_url,
            api_key: null,
            clear_api_key: false,
            models: merged,
            enabled: true,
          });
          renderSnapshot(updated);
        }
        const preview = res.discovered_models?.length
          ? ` (${res.discovered_models.slice(0, 5).join(", ")}${res.discovered_models.length > 5 ? "..." : ""})`
          : "";
        setProvidersFeedback(
          res.ok ? `${localizeBackendText(res.message)}${preview}` : humanizeError(res.message, "probe"),
          !res.ok
        );
      } catch (err) {
        setProvidersFeedback(humanizeError(err.message, "probe"), true);
      }
    });
  });

  listEl.querySelectorAll("[data-delete-prov]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      try {
        renderSnapshot(await atlasBridge.deleteAiProvider(btn.dataset.deleteProv));
        setProvidersFeedback(t("Proveedor eliminado."));
      } catch (err) {
        setProvidersFeedback(localizeBackendText(err.message));
      }
    });
  });
}

const SOURCE_ORIGIN_LABELS = {
  pob2: "PoB2 local",
  client_log: "Client.txt",
  clipboard: "Portapapeles",
  oauth: "GGG OAuth 2.1",
  manual: "Manual",
  unconfigured: "Sin configurar",
  seed: "Seed offline",
};

function parseOptionalInt(id) {
  const el = document.getElementById(id);
  const raw = el ? el.value.trim() : "";
  if (raw === "") return null;
  const n = Number(raw);
  return Number.isFinite(n) ? Math.trunc(n) : null;
}

function setPathBadge(id, exists, value) {
  const el = document.getElementById(id);
  if (!el) return;
  if (!value || !value.trim()) {
    el.dataset.i18nKey = "opcional";
    el.textContent = t("opcional");
    el.className = "path-badge";
    return;
  }
  const key = exists ? "encontrado" : "no encontrado en disco";
  el.dataset.i18nKey = key;
  el.textContent = t(key);
  el.className = `path-badge ${exists ? "ok" : "missing"}`;
}

function refreshPathBadges() {
  document.querySelectorAll(".path-badge[data-i18n-key]").forEach((el) => {
    el.textContent = t(el.dataset.i18nKey);
  });
}

function populateSetupForm(data, { preservePaths = false } = {}) {
  const s = data?.setup || {};
  const c = data?.character || {};

  const setVal = (id, v) => {
    const el = document.getElementById(id);
    if (el) el.value = v == null ? "" : String(v);
  };
  if (!preservePaths) {
    setVal("setupInstallPath", s.poe2_install_path || "");
    setVal("setupClientTxtPath", s.client_txt_path || "");
    setVal("setupFilterPath", s.filter_path || "");
    setVal("setupLeague", s.league || "");
    setPathBadge("statusInstallPath", Boolean(s.install_path_exists), s.poe2_install_path || "");
    setPathBadge("statusClientTxt", Boolean(s.client_txt_exists), s.client_txt_path || "");
    setPathBadge("statusFilterPath", Boolean(s.filter_path_exists), s.filter_path || "");
  }

  setVal("setupCharName", c.name || "");
  setVal("setupCharClass", c.class_name || "");
  setVal("setupCharAscendancy", c.ascendancy || "");
  setVal("setupCharLevel", c.level);
  setVal("setupCharArea", c.area_tier || "");
  setVal("setupCharBudgetEx", c.budget_exalted ? Math.round(c.budget_exalted) : "");
  setVal("setupCharBudgetDiv", c.budget_divine ? c.budget_divine : "");
  setVal("setupCharResFire", c.res_fire);
  setVal("setupCharResCold", c.res_cold);
  setVal("setupCharResLight", c.res_lightning);
  setVal("setupCharResChaos", c.res_chaos);
  setVal("setupCharLife", c.life);
  setVal("setupCharEs", c.energy_shield);
  setVal("setupCharSpiritUsed", c.spirit_used);
  setVal("setupCharSpiritMax", c.spirit_max);

  const skipChk = document.getElementById("chkSetupSkipChar");
  if (skipChk) skipChk.checked = false;
  const errEl = document.getElementById("setupFormError");
  if (errEl) errEl.textContent = "";
}

function validateSetupCharacterInputs() {
  const skip = Boolean(document.getElementById("chkSetupSkipChar")?.checked);
  if (skip) return { ok: true, draft: null };
  const name = document.getElementById("setupCharName")?.value.trim() || "";
  if (!name) {
    return {
      ok: false,
      error: t("Ingresa el nombre del personaje o marca 'Saltar personaje por ahora'."),
    };
  }
  if (name.length > 64) {
    return {
      ok: false,
      error: t("El nombre del personaje no puede superar 64 caracteres."),
    };
  }
  const readNum = (id, label, { min = -Infinity, max = Infinity, integer = false } = {}) => {
    const raw = document.getElementById(id)?.value.trim() || "";
    if (raw === "") return { ok: true, value: null };
    const n = Number(raw);
    if (!Number.isFinite(n)) {
      return { ok: false, error: t("{{label}} debe ser un número válido.", { label }) };
    }
    if (integer && !Number.isInteger(n)) {
      return { ok: false, error: t("{{label}} debe ser un número entero.", { label }) };
    }
    if (n < min || n > max) {
      if (!Number.isFinite(max)) {
        return {
          ok: false,
          error: t("{{label}} debe ser mayor o igual a {{min}}.", { label, min }),
        };
      }
      return {
        ok: false,
        error: t("{{label}} debe estar entre {{min}} y {{max}}.", { label, min, max }),
      };
    }
    return { ok: true, value: n };
  };

  const budgetEx = readNum("setupCharBudgetEx", t("Presupuesto Exalted"), { min: 0 });
  if (!budgetEx.ok) return budgetEx;
  const budgetDiv = readNum("setupCharBudgetDiv", t("Presupuesto Divine"), { min: 0 });
  if (!budgetDiv.ok) return budgetDiv;
  const level = readNum("setupCharLevel", t("Nivel"), { min: 1, max: 100, integer: true });
  if (!level.ok) return level;
  const resFire = readNum("setupCharResFire", t("Resistencia de Fuego %"), { min: -100, max: 90, integer: true });
  if (!resFire.ok) return resFire;
  const resCold = readNum("setupCharResCold", t("Resistencia de Frío %"), { min: -100, max: 90, integer: true });
  if (!resCold.ok) return resCold;
  const resLight = readNum("setupCharResLight", t("Resistencia de Rayo %"), { min: -100, max: 90, integer: true });
  if (!resLight.ok) return resLight;
  const resChaos = readNum("setupCharResChaos", t("Resistencia de Caos %"), { min: -100, max: 90, integer: true });
  if (!resChaos.ok) return resChaos;
  const life = readNum("setupCharLife", t("Vida"), { min: 0, integer: true });
  if (!life.ok) return life;
  const es = readNum("setupCharEs", t("Energy Shield"), { min: 0, integer: true });
  if (!es.ok) return es;
  const spiritUsed = readNum("setupCharSpiritUsed", t("Spirit usado"), { min: 0, integer: true });
  if (!spiritUsed.ok) return spiritUsed;
  const spiritMax = readNum("setupCharSpiritMax", t("Spirit máx"), { min: 0, integer: true });
  if (!spiritMax.ok) return spiritMax;

  return {
    ok: true,
    draft: {
      name,
      class_name: document.getElementById("setupCharClass")?.value.trim() || "",
      ascendancy: document.getElementById("setupCharAscendancy")?.value.trim() || "",
      level: level.value,
      league: document.getElementById("setupLeague")?.value.trim() || "",
      area_tier: document.getElementById("setupCharArea")?.value.trim() || "",
      life: life.value,
      energy_shield: es.value,
      spirit_used: spiritUsed.value,
      spirit_max: spiritMax.value,
      res_fire: resFire.value,
      res_cold: resCold.value,
      res_lightning: resLight.value,
      res_chaos: resChaos.value,
      budget_exalted: budgetEx.value ?? 0,
      budget_divine: budgetDiv.value ?? 0,
    },
  };
}

function collectCharacterDraft() {
  const checked = validateSetupCharacterInputs();
  if (!checked.ok) throw new Error(checked.error);
  return checked.draft;
}

function renderSetupReview() {
  const host = document.getElementById("setupReviewBody");
  if (!host) return;
  const install = document.getElementById("setupInstallPath")?.value.trim() || "";
  const clientTxt = document.getElementById("setupClientTxtPath")?.value.trim() || "";
  const filterPath = document.getElementById("setupFilterPath")?.value.trim() || "";
  const league = document.getElementById("setupLeague")?.value.trim() || "";
  const checked = validateSetupCharacterInputs();
  const ch = checked.ok ? checked.draft : null;
  const fmt = (v, suffix = "") =>
    v == null || v === ""
      ? `<strong class="is-null">${escapeHtml(t("Sin configurar"))}</strong>`
      : `<strong>${escapeHtml(String(v) + suffix)}</strong>`;

  const charBlock = ch
    ? `
      <div class="setup-review-block">
        <h3>${escapeHtml(t("Personaje (manual / precargado)"))}</h3>
        <div class="setup-review-row"><span>${escapeHtml(t("Nombre"))}</span>${fmt(ch.name)}</div>
        <div class="setup-review-row"><span>${escapeHtml(t("Clase / Ascendencia"))}</span><strong>${escapeHtml([ch.class_name, ch.ascendancy].filter(Boolean).join(" · ") || "—")}</strong></div>
        <div class="setup-review-row"><span>${escapeHtml(t("Nivel"))}</span>${fmt(ch.level)}</div>
        <div class="setup-review-row"><span>${escapeHtml(t("Presupuesto"))}</span><strong>${ch.budget_exalted} Ex · ${ch.budget_divine} Div</strong></div>
        <div class="setup-review-row is-stack"><span>${escapeHtml(t("Res. F/C/L/Caos"))}</span><strong>${[ch.res_fire, ch.res_cold, ch.res_lightning, ch.res_chaos].map((v) => (v == null ? `<span class="is-null">${escapeHtml(t("Sin dato"))}</span>` : `${v}%`)).join(" / ")}</strong></div>
        <div class="setup-review-row is-stack"><span>${escapeHtml(t("Vida / ES / Spirit"))}</span><strong>${[ch.life, ch.energy_shield, ch.spirit_max].map((v) => (v == null ? `<span class="is-null">${escapeHtml(t("Sin dato"))}</span>` : v)).join(" / ")}</strong></div>
      </div>`
    : `
      <div class="setup-review-block">
        <h3>${escapeHtml(t("Personaje"))}</h3>
        <div class="setup-review-row"><span>${escapeHtml(t("Estado"))}</span><strong class="is-null">${escapeHtml(t("sin configurar todavía"))}</strong></div>
        <p class="league-tag" style="margin:8px 0 0;">${escapeHtml(t("Podrás importar un código PoB2 o configurarlo manualmente en cualquier momento."))}</p>
      </div>`;

  host.innerHTML = `
    <div class="setup-review-block">
      <h3>${escapeHtml(t("Rutas de PoE 2 y liga"))}</h3>
      <div class="setup-review-row is-stack"><span>${escapeHtml(t("Instalación"))}</span>${fmt(install)}</div>
      <div class="setup-review-row is-stack"><span>Client.txt</span>${fmt(clientTxt)}</div>
      <div class="setup-review-row is-stack"><span>${escapeHtml(t("Filtro (.filter)"))}</span>${fmt(filterPath)}</div>
      <div class="setup-review-row"><span>${escapeHtml(t("Liga activa"))}</span>${fmt(league)}</div>
    </div>
    ${charBlock}
  `;
}

function setSetupStep(step) {
  setupStep = Math.max(1, Math.min(3, step));
  document.querySelectorAll("[data-setup-step-tab]").forEach((tab) => {
    const n = Number(tab.dataset.setupStepTab);
    tab.classList.toggle("active", n === setupStep);
    tab.classList.toggle("done", n < setupStep);
    tab.setAttribute("aria-selected", n === setupStep ? "true" : "false");
  });
  [1, 2, 3].forEach((n) => {
    const panel = document.getElementById(`setupStep${n}`);
    if (panel) {
      panel.hidden = n !== setupStep;
      panel.classList.toggle("active", n === setupStep);
    }
  });
  const backBtn = document.getElementById("btnSetupBack");
  const nextBtn = document.getElementById("btnSetupNext");
  const saveBtn = document.getElementById("btnSetupSave");
  if (backBtn) backBtn.hidden = setupStep === 1;
  if (nextBtn) nextBtn.hidden = setupStep === 3;
  if (saveBtn) saveBtn.hidden = setupStep !== 3;
  const errEl = document.getElementById("setupFormError");
  if (errEl) errEl.textContent = "";
  if (setupStep === 3) renderSetupReview();
}

function openSetupWizard(data = snapshot, { auto = false } = {}) {
  const wizard = document.getElementById("setupWizard");
  if (!wizard) return;
  setupOpenedManually = !auto;
  pendingCharMeta = null;
  populateSetupForm(data);
  setSetupStep(1);
  wizard.hidden = false;
  document.body.classList.add("is-setup");
  resizeLava();
}

function closeSetupWizard({ dismissed = false } = {}) {
  const wizard = document.getElementById("setupWizard");
  if (wizard) wizard.hidden = true;
  document.body.classList.remove("is-setup");
  if (dismissed) setupDismissed = true;
  setupOpenedManually = false;
  window.scrollTo(0, 0);
  resizeLava();
}

function renderSetupSummaryCard(data) {
  const stateEl = document.getElementById("setupSummaryState");
  const bodyEl = document.getElementById("setupSummaryBody");
  if (!stateEl || !bodyEl || !data?.setup) return;
  const s = data.setup;
  stateEl.textContent = s.completed ? t("configurado") : t("pendiente");
  bodyEl.innerHTML = [
    `<div class="quiet-row"><strong>${escapeHtml(t("Instalación:"))}</strong> ${escapeHtml(s.poe2_install_path || t("sin configurar"))} (${escapeHtml(s.install_path_exists ? t("encontrada") : t("no verificada"))})</div>`,
    `<div class="quiet-row"><strong>Client.txt:</strong> ${escapeHtml(s.client_txt_path || t("sin configurar"))} (${escapeHtml(s.client_txt_exists ? t("encontrado") : t("no verificado"))})</div>`,
    `<div class="quiet-row"><strong>${escapeHtml(t("Filtro (.filter):"))}</strong> ${escapeHtml(s.filter_path || t("sin configurar"))} (${escapeHtml(s.filter_path_exists ? t("existe") : t("se creará al aplicar"))})</div>`,
    `<div class="quiet-row"><strong>${escapeHtml(t("Liga:"))}</strong> ${escapeHtml(s.league || t("sin definir"))}</div>`,
  ].join("");
}

function renderAuthAndPolicyPanels(data, { preserveTransientNotes = false } = {}) {
  const auth = data.auth;
  const plat = data.platform;

  // Mode B strict hotkey policy box
  const chkStrict = document.getElementById("chkModeBStrict");
  const hotkeyLabel = document.getElementById("modeBHotkeyLabel");
  const policyTag = document.getElementById("modeBPolicyTag");
  if (chkStrict && plat) chkStrict.checked = Boolean(plat.mode_b_strict_hotkey);
  if (hotkeyLabel && plat) hotkeyLabel.textContent = plat.mode_b_hotkey || "Ctrl+Shift+D";
  if (policyTag && plat) {
    policyTag.textContent = plat.mode_b_strict_hotkey
      ? t("Estricto · 1 acción humana = 1 captura")
      : t("Flexible (activar estricto antes de OAuth GGG)");
  }

  if (!auth) return;

  // Plane 1: Clerk internal identity
  const clerk = auth.clerk;
  const clerkStateTag = document.getElementById("clerkStateTag");
  const clerkVaultLabel = document.getElementById("clerkVaultLabel");
  const clerkCreditNote = document.getElementById("clerkCreditNote");
  const btnClerkLogin = document.getElementById("btnClerkLogin");
  const btnClerkLogout = document.getElementById("btnClerkLogout");
  const btnBillingLocal = document.getElementById("btnBillingLocal");
  const btnBillingCredits = document.getElementById("btnBillingCredits");
  if (clerkStateTag) {
    clerkStateTag.textContent = clerk.authenticated
      ? t("Sesión activa: {{name}}", { name: clerk.display_name || clerk.clerk_user_id })
      : t("Modo Local $0 (sin sesión)");
  }
  if (clerkVaultLabel) clerkVaultLabel.textContent = clerk.vault_backend || "in-memory";
  if (clerkCreditNote) {
    const bal =
      clerk.credit_cache?.balance_credits != null
        ? t("{{credits}} créditos", { credits: clerk.credit_cache.balance_credits })
        : t("sin saldo remoto sincronizado");
    clerkCreditNote.textContent = t(
      "Caché de créditos: {{bal}} · modo activo: {{mode}}.",
      { bal, mode: clerk.credit_cache?.billing_mode || "local" }
    );
  }
  if (btnClerkLogin) btnClerkLogin.style.display = clerk.authenticated ? "none" : "";
  if (btnClerkLogout) btnClerkLogout.style.display = clerk.authenticated ? "" : "none";
  if (btnBillingLocal && btnBillingCredits) {
    const isCredits = clerk.credit_cache?.billing_mode === "cloud_credits";
    btnBillingLocal.classList.toggle("active", !isCredits);
    btnBillingCredits.classList.toggle("active", isCredits);
  }

  // Plane 2: Optional GGG OAuth 2.1 module
  const ggg = auth.ggg_oauth;
  const gggFlagTag = document.getElementById("gggFlagTag");
  const chkGgg = document.getElementById("chkGggOAuthFlag");
  const gggBox = document.getElementById("gggOAuthConfigBox");
  const gggClientId = document.getElementById("gggClientId");
  const gggEmail = document.getElementById("gggContactEmail");
  const gggUa = document.getElementById("gggUaPreview");
  const gggNote = document.getElementById("gggOAuthNote");
  const btnLogoutGgg = document.getElementById("btnLogoutGggOAuth");
  if (gggFlagTag) {
    gggFlagTag.textContent = ggg.feature_enabled
      ? t("feature_ggg_oauth: activo")
      : t("feature_ggg_oauth: desactivado");
  }
  if (chkGgg) chkGgg.checked = Boolean(ggg.feature_enabled);
  if (gggBox) gggBox.style.display = ggg.feature_enabled ? "" : "none";
  if (gggClientId && document.activeElement !== gggClientId) gggClientId.value = ggg.config?.client_id || "";
  if (gggEmail && document.activeElement !== gggEmail) gggEmail.value = ggg.config?.contact_email || "";
  if (Array.isArray(ggg.config?.scopes)) {
    document.querySelectorAll(".ggg-scope-chk").forEach((chk) => {
      chk.checked = ggg.config.scopes.includes(chk.value);
    });
  }
  if (gggUa) {
    const ua = ggg.config?.user_agent_preview;
    gggUa.textContent = ua
      ? t(
          "User-Agent: {{ua}} · Scopes prohibidos: service:*, account:stashes. Tokens 10h/7d solo en {{vault}}.",
          { ua, vault: ggg.vault_backend }
        )
      : t(
          "Configura client_id y email para previsualizar User-Agent. Tokens 10h/7d solo en {{vault}}.",
          { vault: ggg.vault_backend }
        );
  }
  if (gggNote && !preserveTransientNotes) {
    gggNote.textContent = localizeBackendText(ggg.status_note || "");
  }
  if (btnLogoutGgg) btnLogoutGgg.style.display = ggg.authenticated ? "" : "none";
}

function formatResItem(label, val) {
  if (val == null) {
    return `<div class="res-item is-null">${label}<b>—</b></div>`;
  }
  return `<div class="res-item ${val < 75 ? "low" : ""}">${label}<b>${val}%</b></div>`;
}

function formatDefenseItem(label, val) {
  if (val == null || val === "") {
    return `<div class="res-item is-null">${label}<b>—</b></div>`;
  }
  return `<div class="res-item">${label}<b>${escapeHtml(String(val))}</b></div>`;
}

function renderDollDefenses(c) {
  const el = document.getElementById("dollDefenses");
  if (!el) return;
  const spirit =
    c?.spirit_used != null && c?.spirit_max != null
      ? `${c.spirit_used}/${c.spirit_max}`
      : c?.spirit_max != null
      ? String(c.spirit_max)
      : c?.spirit_used != null
      ? String(c.spirit_used)
      : null;
  el.innerHTML = `
    ${formatDefenseItem(t("vida"), c?.life)}
    ${formatDefenseItem("ES", c?.energy_shield)}
    ${formatDefenseItem(t("spirit"), spirit)}
  `;
}

function renderDoll(c) {
  const originLabel = localizeBackendText(
    t(SOURCE_ORIGIN_LABELS[c.source_origin] || c.source_origin || "Sin configurar")
  );
  const hasChar = Boolean(c.name && c.name.trim());
  document.getElementById("charPortrait").innerHTML = pixelIcon("invoker", 34);

  if (!hasChar) {
    document.getElementById("charName").textContent = t("Sin personaje");
    document.getElementById("charSub").textContent = t("Configura tu build o importa PoB2");
    document.getElementById("charLeague").textContent = snapshot?.setup?.league || t("Sin liga");
    document.getElementById("dollGrid").innerHTML = "";
    document.getElementById("dollRes").innerHTML = `
      ${formatResItem(t("fuego"), null)}
      ${formatResItem(t("frío"), null)}
      ${formatResItem(t("rayo"), null)}
      ${formatResItem(t("caos"), null)}
    `;
    renderDollDefenses(null);
    document.getElementById("dollDetail").innerHTML = `
      <div class="empty-doll-cta">
        <div>${escapeHtml(t("Aún no hay personaje configurado."))}</div>
        <button type="button" class="btn btn-quiet" id="btnDollOpenSetup" style="margin-top:8px;">${escapeHtml(t("Configurar personaje"))}</button>
      </div>
    `;
    document.getElementById("btnDollOpenSetup")?.addEventListener("click", () => {
      openSetupWizard(snapshot, { auto: false });
      setSetupStep(2);
    });
    const originRow = document.getElementById("charOriginRow");
    if (originRow) originRow.textContent = t("Zero-Config · sin configurar");
    return;
  }

  const lvlText = c.level != null ? t("Nivel {{level}}", { level: c.level }) : t("Nivel —");
  document.getElementById("charName").textContent = c.name;
  document.getElementById("charSub").textContent = `${lvlText}${c.ascendancy ? ` ${c.ascendancy}` : c.class_name ? ` ${c.class_name}` : ""}`;
  document.getElementById("charLeague").textContent = `${c.area_tier || c.league || "—"} (${c.budget_exalted} Ex)`;
  const originRow = document.getElementById("charOriginRow");
  if (originRow) {
    const extras = [];
    if (c.gems?.length) extras.push(t("{{count}} gemas", { count: c.gems.length }));
    if (c.passive_nodes_count != null) {
      extras.push(t("{{count}} nodos", { count: c.passive_nodes_count }));
    }
    originRow.textContent = t("Zero-Config · origen: {{origin}}", { origin: originLabel }) +
      (extras.length ? ` (${extras.join(", ")})` : "");
  }

  const slots = c.slots || [];
  if (selectedSlotIdx >= slots.length) selectedSlotIdx = 0;

  document.getElementById("dollGrid").innerHTML = slots
    .map((s, idx) => {
      const icoKey = slotIconKey(s.slot);
      const isTall = s.slot === "Weapon" || s.slot === "Offhand" || s.slot === "Body Armour";
      const isWarn = s.stats_summary.includes("0% Chaos") || s.stats_summary.includes("sin Caos");
      const isEmpty = s.rarity === "Empty";
      const cls = [
        "gear-slot",
        isTall ? "tall" : "",
        isWarn ? "warn" : "",
        isEmpty ? "empty" : "",
        idx === selectedSlotIdx ? "selected" : "",
      ]
        .filter(Boolean)
        .join(" ");
      const iconHtml = `<span class="slot-ico">${pixelIcon(icoKey, isTall ? 24 : 16)}</span>`;
      return isTall
        ? `<button type="button" class="${cls}" data-slot-idx="${idx}">
             <span class="slot-k">${escapeHtml(s.slot)}</span>
             ${iconHtml}
             <span class="slot-v">${escapeHtml(localizeBackendText(s.item_name))}</span>
           </button>`
        : `<button type="button" class="${cls}" data-slot-idx="${idx}">
             <span class="slot-top"><span class="slot-k">${escapeHtml(s.slot)}</span>${iconHtml}</span>
             <span class="slot-v">${escapeHtml(localizeBackendText(s.item_name))}</span>
           </button>`;
    })
    .join("");

  document.querySelectorAll("[data-slot-idx]").forEach((btn) => {
    btn.addEventListener("click", () => {
      selectedSlotIdx = Number(btn.dataset.slotIdx);
      renderDoll(snapshot.character);
    });
  });

  document.getElementById("dollRes").innerHTML = `
    ${formatResItem(t("fuego"), c.res_fire)}
    ${formatResItem(t("frío"), c.res_cold)}
    ${formatResItem(t("rayo"), c.res_lightning)}
    ${formatResItem(t("caos"), c.res_chaos)}
  `;
  renderDollDefenses(c);

  const sel = slots[selectedSlotIdx];
  if (sel) {
    const selName = localizeBackendText(sel.item_name);
    const selStats = localizeBackendText(sel.stats_summary);
    document.getElementById("dollDetail").innerHTML = `
      <div class="doll-detail-head">
        ${pixelIcon(slotIconKey(sel.slot), 20)}
        <strong>${escapeHtml(selName)}</strong>
      </div>
      <div>${escapeHtml(selStats)}</div>
      <div style="margin-top:4px;">
        <button type="button" class="text-link" id="askSlotBtn">${escapeHtml(t("preguntar al mago sobre esto"))}</button>
      </div>
    `;
    document.getElementById("askSlotBtn").addEventListener("click", () => {
      launchMission(
        t("Revisa mi {{slot}}: {{item}} ({{stats}})", {
          slot: sel.slot,
          item: selName,
          stats: selStats,
        }),
        false
      );
    });
  } else {
    document.getElementById("dollDetail").innerHTML = `
      <div class="league-tag">${escapeHtml(t("Sin equipo importado aún. Importa un código PoB2 o un ítem con Ctrl+C en Mejoras."))}</div>
    `;
  }
}

function renderMission(m, { syncFilterDiff = true } = {}) {
  document.getElementById("userPrompt").textContent = m.prompt;
  cardEntries.length = 0;
  for (const st of m.steps || []) {
    const kind = st.vetoed
      ? "guardian_veto"
      : st.role === "guardian"
      ? "guardian_audit"
      : st.role === "herrero"
      ? "filter_forge"
      : "generic_step";
    cardEntries.push({
      key: `step-${st.step_index}-${st.action}`,
      kind,
      entry: { step: st },
    });
  }
  if (m.filter_diff || (m.upgrades && m.upgrades.length)) {
    const resolvedStatus =
      m.filter_diff?.stage_state === "APPLIED_WITH_BAK"
        ? "aplicado"
        : m.filter_diff?.stage_state === "UNSTAGED" && m.state === "CANCELLED"
        ? "descartado"
        : null;
    cardEntries.push({
      key: "deliverables-tail",
      kind: "deliverables",
      entry: {
        filter_diff: m.filter_diff || null,
        upgrades: m.upgrades || [],
        memory_note: m.memory_note || "",
        resolved_status: resolvedStatus,
      },
    });
  }
  flushCardsKeyed();

  document.getElementById("replyText").textContent = buildHumanReplyText(m);
  document.getElementById("cursorStatus").textContent = missionCursorText(m);
  syncMagoVisibility();

  if (syncFilterDiff && m.filter_diff) {
    renderFilterDiff(m.filter_diff);
    renderRightPaneDiff(m.filter_diff);
  }
  renderUpgrades(m.upgrades || []);
}

function renderFilterDiff(diff) {
  if (!diff) return;
  lastFilterDiff = diff;
  const isReady = diff.stage_state === "STAGED_VALID";
  const hasBak = Boolean(diff.backup_path);

  const applyBtn = document.getElementById("btnApply");
  applyBtn.disabled = !isReady;
  applyBtn.textContent =
    diff.stage_state === "APPLIED_WITH_BAK"
      ? hasBak
        ? t("Aplicado con copia")
        : t("Aplicado (archivo creado)")
      : diff.stage_state === "UNSTAGED"
      ? t("Restaurado (sin cambios pendientes)")
      : t("Aplicar y guardar copia");

  const rbBtn = document.getElementById("rollbackFilterBtn");
  if (FEATURES.libraryAndRollback && hasBak) {
    rbBtn.style.display = "inline-flex";
    rbBtn.disabled = false;
  } else {
    rbBtn.style.display = "none";
  }

  const stateLabel = humanizeState(diff.stage_state);
  const target = shortWorkspacePath(diff.target_path);
  document.getElementById("applyNote").textContent = hasBak
    ? t("estado {{state}} · destino {{path}} (respaldo {{backup}})", {
        state: stateLabel,
        path: target,
        backup: shortWorkspacePath(diff.backup_path),
      })
    : t("estado {{state}} · destino {{path}}", {
        state: stateLabel,
        path: target,
      });

  document.getElementById("diffList").innerHTML = diff.diff_lines
    .map((l) => {
      const cls =
        l.kind === "add"
          ? "diff-add"
          : l.kind === "del"
          ? "diff-del"
          : l.kind === "null"
          ? "diff-null"
          : "";
      return `<div class="diff-row ${cls}">${escapeHtml(l.text)}</div>`;
    })
    .join("");
}

function renderUpgrades(upgrades) {
  lastUpgrades = Array.isArray(upgrades) ? upgrades : [];
  const tbody = document.getElementById("upgradesBody");
  if (!lastUpgrades.length) {
    tbody.innerHTML = `<tr><td colspan="4" style="color:var(--ink-mute);">${escapeHtml(
      t("Ejecuta al mago para generar recomendaciones dentro del presupuesto.")
    )}</td></tr>`;
    return;
  }
  const budget = snapshot?.character?.budget_exalted ?? Infinity;
  let inBudgetSum = 0;
  let overBudgetCount = 0;
  tbody.innerHTML = lastUpgrades
    .map((u) => {
      const isNull = u.price_state === "NULL" || u.est_exalted == null;
      const isOver = !isNull && u.est_exalted > budget;
      if (!isNull && !isOver) inBudgetSum += u.est_exalted;
      if (isOver) overBudgetCount += 1;
      const safeUrl = safeHttpsUrl(u.trade2_url);
      const priceText = isNull
        ? "—"
        : isOver
        ? escapeHtml(t("{{price}} ex (>presupuesto)", { price: u.est_exalted.toFixed(1) }))
        : `${u.est_exalted.toFixed(1)} ex`;
      return `
        <tr class="${isNull ? "is-null" : ""}">
          <td><strong>${escapeHtml(localizeBackendText(u.target_item))}</strong><div style="color:var(--ink-mute); font-size:12px;">${escapeHtml(u.slot)}</div></td>
          <td style="color:var(--ink-soft);">${escapeHtml(localizeBackendText(u.reason))}</td>
          <td class="num">${priceText}</td>
          <td class="num">
            <a class="text-link" href="${escapeHtml(safeUrl)}" target="_blank" rel="noopener noreferrer">${escapeHtml(t("abrir trade2"))}</a>
          </td>
        </tr>`;
    })
    .join("");

  const overNote = overBudgetCount > 0
    ? t(", {{count}} fuera de presupuesto", { count: overBudgetCount })
    : "";
  document.getElementById("upgradesTotal").textContent = t(
    "Total verificable en presupuesto: {{sum}} exalted (objetos sin datos{{overNote}} excluidos de la suma).",
    { sum: inBudgetSum.toFixed(1), overNote }
  );
}

function renderClientEvents(events) {
  const host = document.getElementById("clientLogList");
  if (!events || !events.length) {
    host.innerHTML = `<div class="quiet-row" style="color:var(--ink-mute);">${escapeHtml(
      t("Sin ruta de Client.txt configurada o sin eventos recientes.")
    )}</div>`;
    return;
  }
  host.innerHTML = events
    .map(
      (e) =>
        `<div class="quiet-row"><strong>${escapeHtml(e.kind)}</strong> ${escapeHtml(e.timestamp)} — ${escapeHtml(localizeBackendText(e.detail))}</div>`
    )
    .join("");
}

function renderSkills(skills) {
  document.getElementById("skillsList").innerHTML = skills
    .map((sk) => {
      const statusText = sk.verified ? t("SHA-256 verificado") : t("sin verificar");
      return `<div class="quiet-row"><strong>${escapeHtml(localizeBackendText(sk.name))}</strong> v${escapeHtml(sk.version)} (${escapeHtml(statusText)}) — ${escapeHtml(t("herramientas:"))} ${escapeHtml(sk.allowed_tools.join(", "))}</div>`;
    })
    .join("");
}

function renderOverlayItems(items) {
  const askBtn = document.getElementById("ovAskMago");
  if (!items || !items.length) {
    document.getElementById("itemPicks").innerHTML = "";
    document.getElementById("ovIcon").innerHTML = "";
    document.getElementById("ovName").textContent = t("Sin ítems todavía");
    document.getElementById("ovType").textContent = t("sin dato");
    const priceEl = document.getElementById("ovPrice");
    priceEl.textContent = t("sin datos");
    priceEl.classList.add("is-null");
    document.getElementById("ovMeta").textContent = t(
      "Aún no hay precios cargados. Pulsa Actualizar mercado en la vista Mercado."
    );
    if (askBtn) {
      askBtn.disabled = true;
      askBtn.classList.remove("btn-primary");
      askBtn.classList.add("btn-quiet");
    }
    return;
  }
  if (askBtn) {
    askBtn.disabled = false;
    askBtn.classList.add("btn-primary");
    askBtn.classList.remove("btn-quiet");
  }
  const sel = items.find((m) => m.id === selectedItemId) || items[0];
  selectedItemId = sel.id;

  document.getElementById("itemPicks").innerHTML = items
    .map((it) => {
      const isNull = it.price.state === "NULL" || it.price.exalted == null;
      return `
        <button type="button" class="item-pick ${it.id === sel.id ? "selected" : ""}" data-pick-id="${escapeHtml(it.id)}">
          <span class="item-label">${pixelIcon(itemIconKey(it), 16)}<span>${escapeHtml(it.name)}</span></span>
          <span class="price ${isNull ? "is-null" : ""}">${isNull ? "—" : `${it.price.exalted.toFixed(1)} ex`}</span>
        </button>`;
    })
    .join("");

  document.querySelectorAll("[data-pick-id]").forEach((b) => {
    b.addEventListener("click", () => {
      selectedItemId = b.dataset.pickId;
      renderOverlayItems(snapshot.market_items);
    });
  });

  const isNull = sel.price.state === "NULL" || sel.price.exalted == null;
  document.getElementById("ovIcon").innerHTML = pixelIcon(itemIconKey(sel), 18);
  document.getElementById("ovName").textContent = sel.name;
  document.getElementById("ovType").textContent = `${sel.category} (${humanizeState(sel.price.state)})`;
  const priceEl = document.getElementById("ovPrice");
  priceEl.textContent = isNull ? t("sin datos") : `${sel.price.exalted.toFixed(1)} exalted`;
  priceEl.classList.toggle("is-null", isNull);
  document.getElementById("ovMeta").textContent = isNull
    ? t("cero ofertas verificables — prohibido asumir 0")
    : t("{{chaos}} chaos, {{divine}} divine (muestra n={{n}})", {
        chaos: sel.price.chaos ?? "—",
        divine: sel.price.divine ?? "—",
        n: sel.price.sample_size,
      });
}

function renderMarket(data, { keepChart = false } = {}) {
  const demoTag = document.getElementById("marketDemoTag");
  if (demoTag) {
    const items = data.market_items || [];
    const hasLive = items.some((it) => {
      const src = (it.price?.source || "").toLowerCase();
      return src.includes("(live)") || src.includes("en vivo");
    });
    demoTag.textContent = !items.length
      ? t("Sin datos · historial vacío")
      : hasLive
      ? t("En vivo · historial local")
      : t("Datos locales · historial local");
  }

  const mBody = document.getElementById("marketBody");
  if (!data.market_items || !data.market_items.length) {
    mBody.innerHTML = `<tr><td colspan="6" style="color:var(--ink-mute);">${escapeHtml(
      t("Sin ítems todavía. Pulsa \"Actualizar mercado\" para consultar precios reales.")
    )}</td></tr>`;
  } else {
    mBody.innerHTML = data.market_items
      .map((it) => {
        const isNull = it.price.state === "NULL";
        return `
          <tr class="${isNull ? "is-null" : ""}">
            <td>${escapeHtml(it.name)}</td>
            <td class="num">${it.price.exalted != null ? it.price.exalted.toFixed(1) : "—"}</td>
            <td class="num hide-sm">${it.price.chaos != null ? it.price.chaos.toFixed(1) : "—"}</td>
            <td class="num hide-sm">${it.price.divine != null ? it.price.divine.toFixed(2) : "—"}</td>
            <td class="num">${it.price.sample_size}</td>
            <td class="num">${escapeHtml(humanizeState(it.price.state))}</td>
          </tr>`;
      })
      .join("");
  }

  if (!keepChart) renderTimeMachineChart(data.time_machine);

  document.getElementById("arbitrageBody").innerHTML = data.arbitrage_routes
    .map(
      (r) => `
      <div class="quiet-row">
        <strong>${escapeHtml(r.path)}</strong> (${escapeHtml(t("oro {{fee}}", { fee: r.gold_fee }))}) — ${
        r.excluded_reason
          ? `<span style="color:var(--warn)">${escapeHtml(localizeBackendText(r.excluded_reason))}</span>`
          : escapeHtml(
              t("+{{pct}}% neto (score {{score}})", {
                pct: r.net_profit_pct,
                score: r.opportunity_score,
              })
            )
      }
      </div>`
    )
    .join("");

  const tabsHost = document.getElementById("tmItemTabs");
  if (tabsHost) {
    const items = data.market_items || [];
    if (!items.length) {
      tabsHost.innerHTML = `<span class="league-tag" style="margin-right:8px;">${escapeHtml(t("Sin ítems aún"))}</span>`;
    } else {
      if (!items.some((it) => it.id === currentTmItem)) currentTmItem = items[0].id;
      tabsHost.innerHTML = items
        .slice(0, 5)
        .map(
          (it) =>
            `<button type="button" class="mode-link ${it.id === currentTmItem ? "active" : ""}" data-tm-item="${escapeHtml(it.id)}">${escapeHtml(it.name)}</button>`
        )
        .join("");
      tabsHost.querySelectorAll("[data-tm-item]").forEach((btn) => {
        btn.addEventListener("click", async () => {
          currentTmItem = btn.dataset.tmItem;
          tabsHost.querySelectorAll("[data-tm-item]").forEach((b) => b.classList.toggle("active", b === btn));
          await loadAndDrawTimeMachine(currentTmItem);
        });
      });
    }
  }

  const a = data.signal_audit;
  document.getElementById("auditSummary").textContent =
    a.total_signals === 0
      ? t("Auditoría de señales: sin señales emitidas todavía (acierto —, retorno mediano —, sin verificar —).")
      : t(
          "Auditoría de señales: {{signals}} emitidas, acierto {{win}}%, retorno mediano {{median}}%, sin verificar {{nulls}}%.",
          {
            signals: a.total_signals,
            win: a.win_rate_pct,
            median: a.median_return_pct,
            nulls: a.null_unverifiable_pct,
          }
        );

  document.getElementById("sourceHealthBody").innerHTML = data.source_health
    .map(
      (s) => `
      <tr>
        <td>${escapeHtml(s.source)}${s.last_error ? `<div style="color:var(--ink-mute); font-size:12px;">${escapeHtml(localizeBackendText(s.last_error))}</div>` : ""}</td>
        <td>${escapeHtml(s.breaker)}</td>
        <td class="num">${s.available_tokens.toFixed(0)}/${s.effective_cap_80pct}</td>
        <td class="num hide-sm">${s.reported_limit}</td>
        <td class="num">${escapeHtml(s.freshness)}${s.latency_ms != null ? ` (${s.latency_ms}ms)` : ""}</td>
      </tr>`
    )
    .join("");
}

function renderTimeMachineChart(rawPoints) {
  lastTimeMachineSeries = rawPoints || null;
  const svg = document.getElementById("timeMachineSvg");
  if (!rawPoints || !rawPoints.length) {
    svg.innerHTML = `
      <rect x="24" y="24" width="632" height="172" fill="rgba(225,29,72,0.05)" stroke="var(--line-strong)" stroke-dasharray="4 4"/>
      <text x="340" y="114" text-anchor="middle" fill="var(--ink-mute)" font-size="13">${escapeHtml(
        t("sin datos históricos para este ítem")
      )}</text>`;
    return;
  }

  const points = FEATURES.tripleCurrencyUnitSwitch
    ? convertSeriesUnit(rawPoints, currentTmUnit, snapshot?.rates)
    : rawPoints.map((p) => ({
        ...p,
        display_value: p.median_exalted,
        display_mad: p.mad_exalted,
      }));

  const W = 680, H = 220, padL = 56, padR = 20, padT = 22, padB = 30;
  const vals = points.map((p) => p.display_value).filter((v) => v !== null && v !== undefined);
  if (!vals.length) {
    svg.innerHTML = `
      <rect x="24" y="24" width="${W - 48}" height="${H - 48}" fill="rgba(251,191,36,0.07)" stroke="var(--warn)" stroke-dasharray="4 4"/>
      <text x="${W / 2}" y="${H / 2 + 4}" text-anchor="middle" fill="var(--warn)" font-size="13">${escapeHtml(
        t("sin datos verificables (prohibido bajar a 0)")
      )}</text>`;
    return;
  }

  const rawMin = Math.min(...vals);
  const rawMax = Math.max(...vals);
  const rawDiff = rawMax - rawMin;
  let minV, maxV;
  if (rawDiff < 0.001) {
    const base = Math.abs(vals[0] || 0);
    const pad = Math.max(0.5, base * 0.05);
    minV = Math.max(0, vals[0] - pad);
    maxV = vals[0] + pad;
  } else {
    const span = Math.max(0.05, rawDiff);
    minV = rawMin - span * 0.25;
    maxV = rawMax + span * 0.25;
  }
  const midV = (minV + maxV) / 2;
  const dec = currentTmUnit === "DIV" ? 2 : 1;
  const xStep = points.length > 1 ? (W - padL - padR) / (points.length - 1) : 0;
  const xFor = (idx) => (points.length > 1 ? padL + idx * xStep : (padL + W - padR) / 2);
  const yFor = (v) => H - padB - ((v - minV) / Math.max(0.0001, maxV - minV)) * (H - padT - padB);

  let out = [];
  [maxV, midV, minV].forEach((val) => {
    const y = yFor(val);
    out.push(`<line x1="${padL}" y1="${y.toFixed(1)}" x2="${W - padR}" y2="${y.toFixed(1)}" stroke="var(--line)" stroke-width="1"/>`);
    out.push(`<text x="${padL - 8}" y="${(y + 4).toFixed(1)}" text-anchor="end" fill="var(--ink-mute)" font-size="12">${val.toFixed(dec)}</text>`);
  });
  out.push(`<text x="${padL - 8}" y="14" text-anchor="end" fill="var(--ink-soft)" font-size="12">${escapeHtml(currentTmUnit)}</text>`);

  let seg = [];
  const flush = () => {
    if (seg.length > 1) {
      out.push(`<polyline fill="none" stroke="var(--ruby-bright)" stroke-width="2.2" points="${seg.join(" ")}" />`);
    }
    seg = [];
  };

  points.forEach((p, idx) => {
    const x = xFor(idx);
    if (p.display_value === null || p.display_value === undefined) {
      flush();
      out.push(`<rect x="${(x - 22).toFixed(1)}" y="${padT}" width="44" height="${H - padT - padB}" fill="rgba(225,29,72,0.06)" stroke="var(--warn)" stroke-dasharray="4 4" />`);
      out.push(`<text x="${x.toFixed(1)}" y="${((padT + H - padB) / 2 + 4).toFixed(1)}" text-anchor="middle" fill="var(--warn)" font-size="12">${escapeHtml(
        t("n/d")
      )}</text>`);
    } else {
      const y = yFor(p.display_value);
      if (showMadBand && FEATURES.timeMachineMadBand && p.display_mad != null) {
        const yTop = yFor(p.display_value + p.display_mad);
        const yBot = yFor(p.display_value - p.display_mad);
        out.push(`<line x1="${x.toFixed(1)}" y1="${yTop.toFixed(1)}" x2="${x.toFixed(1)}" y2="${yBot.toFixed(1)}" stroke="var(--ruby-soft)" stroke-width="5" stroke-opacity="0.24"/>`);
      }
      seg.push(`${x.toFixed(1)},${y.toFixed(1)}`);
      out.push(`<circle cx="${x.toFixed(1)}" cy="${y.toFixed(1)}" r="3.6" fill="var(--bg)" stroke="var(--ruby-soft)" stroke-width="1.8"/>`);
      if (points.length === 1) {
        out.push(`<text x="${x.toFixed(1)}" y="${(y - 10).toFixed(1)}" text-anchor="middle" fill="var(--ink)" font-size="12">${p.display_value.toFixed(dec)} ${escapeHtml(currentTmUnit)}</text>`);
      }
    }
    out.push(`<text x="${x.toFixed(1)}" y="${H - 8}" text-anchor="middle" fill="var(--ink-mute)" font-size="12">${escapeHtml(p.timestamp)}</text>`);
  });
  flush();
  svg.innerHTML = out.join("");
}

async function loadAndDrawTimeMachine(itemId) {
  try {
    const series = await atlasBridge.getTimeMachine(itemId);
    renderTimeMachineChart(series);
  } catch (err) {
    document.getElementById("chartNote").textContent = localizeBackendText(err.message);
  }
}

function handleSessionEnvelope(env, opts = {}) {
  if (!env || !env.event) return;
  const ev = env.event;
  const isReplay = Boolean(opts.replay);
  switch (ev.type) {
    case "mission_started":
      document.getElementById("userPrompt").textContent = ev.prompt || "";
      document.getElementById("cursorStatus").textContent = t(
        "en curso · {{provider}} ({{model}})",
        {
          provider: ev.provider_name ? localizeBackendText(ev.provider_name) : t("Gremio"),
          model: localizeBackendText(ev.model || ""),
        }
      );
      break;
    case "specialist_delegated":
      upsertCardEntry(`handoff-${env.seq}`, "specialist_delegation", ev);
      break;
    case "guardian_veto":
      upsertCardEntry(`veto-${env.seq}`, "guardian_veto", {
        ...ev,
        kind: "guardian_veto",
      });
      break;
    case "step_recorded": {
      const action = String(ev.step?.action || "");
      if (ev.step?.vetoed && (action === "veto_gate_audit" || action.startsWith("guardian_veto_"))) {
        break;
      }
      const kind = ev.presentation_meta?.card_kind || (ev.step?.vetoed ? "guardian_veto" : "generic_step");
      upsertCardEntry(`step-${env.seq}`, kind, ev);
      break;
    }
    case "token_delta":
      streamBuffer += ev.text || "";
      pendingStreamText = localizeBackendText(streamBuffer);
      scheduleStreamFlush();
      break;
    case "deliverables_ready":
      upsertCardEntry("deliverables-tail", "deliverables", ev);
      if (!isReplay && ev.filter_diff) {
        if (snapshot) snapshot.filter_preview = ev.filter_diff;
        renderFilterDiff(ev.filter_diff);
        renderRightPaneDiff(ev.filter_diff);
      }
      if (!isReplay && Array.isArray(ev.upgrades)) renderUpgrades(ev.upgrades);
      break;
    case "approval_requested":
      upsertCardEntry(`approval-${ev.approval_id}`, "approval_gate", ev);
      if (!isReplay) {
        renderHitlBar({
          approval_id: ev.approval_id,
          session_id: env.session_id,
          kind: ev.kind,
          summary: ev.summary,
          diff_meta: ev.diff_meta,
        });
        setThinking(false);
        setStreamingControls(false);
        document.getElementById("cursorStatus").textContent = t(
          "pendiente de aprobación (Enter aprobar · Esc denegar)"
        );
        atlasBridge
          .getSnapshot()
          .then((fresh) => {
            if (!fresh) return;
            snapshot = fresh;
            if (fresh.last_mission) {
              const r = document.getElementById("replyText");
              if (r) r.textContent = buildHumanReplyText(fresh.last_mission);
            }
            syncMagoVisibility();
          })
          .catch(() => {});
      }
      break;
    case "approval_decided": {
      const existing = cardEntries.find((c) => c.key === `approval-${ev.approval_id}`)?.entry;
      upsertCardEntry(`approval-${ev.approval_id}`, "approval_gate", {
        decision: ev.decision,
        summary: ev.note,
        diff_meta: existing?.diff_meta || ev.diff_meta || null,
      });
      const deliv = cardEntries.find((c) => c.key === "deliverables-tail");
      if (deliv) {
        const nextStatus = ev.decision === "deny" ? "descartado" : "aplicado";
        upsertCardEntry("deliverables-tail", "deliverables", {
          ...deliv.entry,
          resolved_status: nextStatus,
        });
      }
      if (!isReplay) {
        renderHitlBar(null);
        setStreamingControls(false);
      }
      break;
    }
    case "mission_completed":
      if (ev.answer_summary) {
        pendingStreamText = localizeBackendText(ev.answer_summary);
        scheduleStreamFlush();
      }
      document.getElementById("cursorStatus").textContent = t(
        "{{state}} ({{retries}}/3 vetos del guardián)",
        { state: humanizeState(ev.state), retries: ev.retries ?? 0 }
      );
      finishStream();
      atlasBridge.getSnapshot().then(renderSnapshot).catch(() => {});
      break;
    case "mission_failed":
      pendingStreamText = t("Error en misión: {{message}}", {
        message: localizeBackendText(ev.error?.message || t("desconocido")),
      });
      scheduleStreamFlush();
      finishStream();
      break;
    default:
      break;
  }
}

function finishStream() {
  if (typeof unsubscribeStream === "function") {
    unsubscribeStream();
    unsubscribeStream = null;
  }
  activeStreamSessionId = null;
  setThinking(false);
  setStreamingControls(false);
}

async function launchMission(prompt, simulateFlaw) {
  if (unsubscribeStream) finishStream();
  missionHasStarted = true;
  switchView("mago");
  clearStreamCards();
  streamBuffer = "";
  pendingStreamText = t("Conectando con El Gremio...");
  scheduleStreamFlush();
  setThinking(true);
  setStreamingControls(true);
  syncMagoVisibility();

  try {
    const started = await atlasBridge.startMissionStream(prompt, simulateFlaw);
    activeStreamSessionId = started.session_id;
    unsubscribeStream = atlasBridge.subscribeSessionEvents(
      activeStreamSessionId,
      handleSessionEnvelope,
      () => {
        // SSE closed or errored; ensure controls release only if no active session remains
      }
    );
  } catch (err) {
    // Graceful fallback to synchronous endpoint if stream unavailable
    try {
      const res = await atlasBridge.runMission(prompt, simulateFlaw);
      renderMission(res);
    } catch (inner) {
      document.getElementById("replyText").textContent = t(
        "Error ejecutando El Gremio: {{message}}",
        { message: localizeBackendText(inner.message || err.message) }
      );
    } finally {
      finishStream();
    }
  }
}

/* Signature bottom boiling pixel lava floor */
const reducedMotionQuery = window.matchMedia("(prefers-reduced-motion: reduce)");
const LAVA_RAMP_RUBY = [
  "#1b070c", "#380a14", "#630d1e", "#9f1239", "#be123c",
  "#e11d48", "#f43f5e", "#ea580c", "#f97316", "#fbbf24",
];
const LAVA_RAMP_INSTRUMENT = [
  "#070C16", "#0B1220", "#101C2F", "#192A44", "#243754",
  "#7A5F16", "#A4801E", "#D4A72C", "#E3B63D", "#F2D27A",
];

const lavaState = {
  heat: 0,
  targetHeat: 0,
  phase: 0,
  lastTime: 0,
  bubbles: [],
  sparks: [],
  w: 0,
  h: 0,
  dpr: 1,
};

function setThinking(active) {
  document.body.classList.toggle("is-thinking", active);
  lavaState.targetHeat = active ? 1 : 0;
  if (reducedMotionQuery.matches) renderLavaFrame(performance.now());
}

function resizeLava() {
  const canvas = document.getElementById("ditherCanvas");
  if (!canvas) return;
  const dpr = Math.min(window.devicePixelRatio || 1, 3);
  const rect = canvas.getBoundingClientRect();
  const w = Math.round(rect.width) || window.innerWidth;
  const h = Math.round(rect.height) || 150;
  canvas.width = Math.round(w * dpr);
  canvas.height = Math.round(h * dpr);
  lavaState.w = w;
  lavaState.h = h;
  lavaState.dpr = dpr;
  if (reducedMotionQuery.matches) renderLavaFrame(performance.now());
}

function stepLavaParticles(dt, cell) {
  const { w, h, heat } = lavaState;
  const surfaceBase = h * (0.58 - heat * 0.24);
  const spawnRate = heat > 0.2 ? 0.55 + heat * 0.9 : 0.08;

  if (Math.random() < spawnRate && lavaState.bubbles.length < 36) {
    const bx = Math.floor((Math.random() * w) / cell) * cell;
    const by = h - cell * (1 + Math.floor(Math.random() * 4));
    lavaState.bubbles.push({
      x: bx,
      y: by,
      vy: (26 + Math.random() * 52) * (0.5 + heat * 1.35),
      targetY: Math.max(8, surfaceBase - cell * (1 + Math.random() * (2 + heat * 5))),
      size: Math.random() < 0.35 + heat * 0.35 ? 2 : 1,
    });
  }

  for (let i = lavaState.bubbles.length - 1; i >= 0; i--) {
    const b = lavaState.bubbles[i];
    b.y -= b.vy * dt;
    if (b.y <= b.targetY) {
      const burstCount = heat > 0.2 ? 3 : 1;
      for (let k = 0; k < burstCount; k++) {
        lavaState.sparks.push({
          x: b.x + (Math.random() - 0.5) * 14,
          y: b.y,
          vx: (Math.random() - 0.5) * (35 + heat * 50),
          vy: -(30 + Math.random() * (45 + heat * 65)),
          life: 0.35 + Math.random() * 0.35,
        });
      }
      lavaState.bubbles.splice(i, 1);
    }
  }

  for (let i = lavaState.sparks.length - 1; i >= 0; i--) {
    const s = lavaState.sparks[i];
    s.x += s.vx * dt;
    s.y += s.vy * dt;
    s.vy += 170 * dt;
    s.life -= dt;
    if (s.life <= 0 || s.y > h) lavaState.sparks.splice(i, 1);
  }
}

function renderLavaFrame(now) {
  const canvas = document.getElementById("ditherCanvas");
  if (!canvas || !lavaState.w || !lavaState.h) return;
  const ctx = canvas.getContext("2d");
  const { w, h, dpr } = lavaState;
  const dt = lavaState.lastTime ? Math.min(0.08, (now - lavaState.lastTime) / 1000) : 0.03;
  lavaState.lastTime = now;

  if (reducedMotionQuery.matches) {
    lavaState.heat = lavaState.targetHeat;
  } else {
    lavaState.heat += (lavaState.targetHeat - lavaState.heat) * Math.min(1, dt * 4.5);
    lavaState.phase += dt * (0.9 + lavaState.heat * 3.8);
    stepLavaParticles(dt, 6);
  }

  const isInst = document.body.classList.contains("theme-instrument");
  const ramp = isInst ? LAVA_RAMP_INSTRUMENT : LAVA_RAMP_RUBY;
  const heat = lavaState.heat;
  const phase = lavaState.phase;
  const cell = 6;
  const bayer4 = [
    [0, 8, 2, 10],
    [12, 4, 14, 6],
    [3, 11, 1, 9],
    [15, 7, 13, 5],
  ];

  ctx.save();
  ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
  ctx.clearRect(0, 0, w, h);

  const cols = Math.ceil(w / cell);
  const rows = Math.ceil(h / cell);
  const crestRatio = 0.56 - heat * 0.22;

  for (let x = 0; x < cols; x++) {
    const wave =
      Math.sin(x * 0.14 + phase * 1.4) * (0.06 + heat * 0.09) +
      Math.cos(x * 0.07 - phase * 0.9) * (0.04 + heat * 0.06) +
      Math.sin(x * 0.31 + phase * 2.6) * (heat * 0.05);
    const colCrest = crestRatio + wave;

    for (let y = 0; y < rows; y++) {
      const ny = y / Math.max(1, rows - 1);
      if (ny < colCrest - 0.18) continue;
      const depth = (ny - colCrest) / Math.max(0.15, 1 - colCrest);
      const threshold = (bayer4[y % 4][x % 4] + 0.5) / 16;

      if (depth < 0) {
        const edgeProb = 1 + depth * 5.2;
        if (edgeProb > threshold) {
          ctx.fillStyle = ramp[heat > 0.45 && (x + y) % 3 === 0 ? 3 : 1];
          ctx.fillRect(x * cell, y * cell, cell - 1, cell - 1);
        }
        continue;
      }

      const plasma =
        0.5 +
        0.28 * Math.sin(x * 0.19 + y * 0.27 - phase * 1.7) +
        0.22 * Math.cos(x * 0.11 - y * 0.34 + phase * 1.2);
      const energy = Math.min(0.99, Math.max(0, depth * 0.62 + plasma * (0.32 + heat * 0.45) + heat * 0.24));

      if (energy < 0.22 && threshold > energy * 3) continue;

      const idx = Math.min(ramp.length - 1, Math.floor(energy * ramp.length));
      ctx.fillStyle = ramp[idx];
      const pad = depth > 0.55 ? 0 : 1;
      ctx.fillRect(x * cell, y * cell, cell - pad, cell - pad);
    }
  }

  for (const b of lavaState.bubbles) {
    const px = Math.round(b.x / cell) * cell;
    const py = Math.round(b.y / cell) * cell;
    const span = b.size * cell;
    ctx.fillStyle = heat > 0.3 ? ramp[9] : ramp[6];
    ctx.fillRect(px, py, span - 1, span - 1);
  }

  for (const s of lavaState.sparks) {
    const px = Math.round(s.x / 3) * 3;
    const py = Math.round(s.y / 3) * 3;
    ctx.fillStyle = s.life > 0.25 ? ramp[9] : ramp[8];
    ctx.fillRect(px, py, 3, 3);
  }

  ctx.restore();
}

function startLavaLoop() {
  resizeLava();
  if (reducedMotionQuery.matches) {
    renderLavaFrame(performance.now());
    return;
  }
  let lastTick = 0;
  function tick(now) {
    const interval = lavaState.heat > 0.05 || lavaState.targetHeat > 0 ? 40 : 85;
    if (!document.hidden && now - lastTick >= interval) {
      lastTick = now;
      renderLavaFrame(now);
    }
    requestAnimationFrame(tick);
  }
  requestAnimationFrame(tick);
}

/* Wire event listeners cleanly (zero inline onclick) */
function wireControls() {
  document.getElementById("brandLink").addEventListener("click", (e) => {
    e.preventDefault();
    switchView("mago");
  });

  document.querySelectorAll(".nav-btn").forEach((btn) => {
    btn.addEventListener("click", () => switchView(btn.dataset.view));
  });

  // Setup wizard flow controls
  const runDetectPaths = async (noteId) => {
    const noteEl = document.getElementById(noteId);
    if (noteEl) noteEl.textContent = t("Buscando rutas de Path of Exile 2...");
    try {
      const det = await atlasBridge.detectPaths();
      const foundParts = [];
      if (det.poe2_install_path) {
        const el = document.getElementById("setupInstallPath");
        if (el) el.value = det.poe2_install_path;
        setPathBadge("statusInstallPath", true, det.poe2_install_path);
        foundParts.push(t("instalación"));
      }
      if (det.client_txt_path) {
        const el = document.getElementById("setupClientTxtPath");
        if (el) el.value = det.client_txt_path;
        setPathBadge("statusClientTxt", true, det.client_txt_path);
        foundParts.push("Client.txt");
      }
      if (det.filter_path) {
        const el = document.getElementById("setupFilterPath");
        if (el && !el.value.trim()) el.value = det.filter_path;
        setPathBadge("statusFilterPath", Boolean(det.filter_path), det.filter_path);
        foundParts.push(t("filtro"));
      }
      if (noteEl) {
        noteEl.textContent = foundParts.length
          ? t("Detectado: {{parts}}. Puedes ajustar cualquier ruta manualmente.", {
              parts: foundParts.join(", "),
            })
          : t(
              "No se detectó instalación automática ({{count}} ubicaciones revisadas). Escribe la ruta manualmente si lo deseas.",
              { count: det.checked_locations?.length || 0 }
            );
      }
      return det;
    } catch (err) {
      if (noteEl) noteEl.textContent = localizeBackendText(err.message);
      return null;
    }
  };

  document.getElementById("btnSetupDetect")?.addEventListener("click", () => runDetectPaths("setupDetectNote"));
  document.getElementById("btnConfigDetectPaths")?.addEventListener("click", async () => {
    openSetupWizard(snapshot, { auto: false });
    await runDetectPaths("setupDetectNote");
  });
  document.getElementById("btnOpenSetupWizard")?.addEventListener("click", () => openSetupWizard(snapshot, { auto: false }));
  document.getElementById("btnBannerOpenSetup")?.addEventListener("click", () => openSetupWizard(snapshot, { auto: false }));
  document.getElementById("btnSetupSkip")?.addEventListener("click", () => closeSetupWizard({ dismissed: true }));

  document.querySelectorAll("[data-setup-step-tab]").forEach((tab) => {
    tab.addEventListener("click", () => {
      const targetStep = Number(tab.dataset.setupStepTab);
      const errEl = document.getElementById("setupFormError");
      if (targetStep === 3) {
        const checked = validateSetupCharacterInputs();
        if (!checked.ok) {
          setSetupStep(2);
          if (errEl) errEl.textContent = checked.error;
          return;
        }
      }
      setSetupStep(targetStep);
    });
  });
  document.getElementById("setupCharName")?.addEventListener("input", (ev) => {
    if (pendingCharMeta && pendingCharMeta.decoded_name) {
      const cur = (ev.target.value || "").trim().toLowerCase();
      if (cur !== pendingCharMeta.decoded_name.toLowerCase()) {
        pendingCharMeta = null;
      }
    }
  });
  document.getElementById("btnSetupBack")?.addEventListener("click", () => setSetupStep(setupStep - 1));
  document.getElementById("btnSetupNext")?.addEventListener("click", () => {
    const errEl = document.getElementById("setupFormError");
    if (setupStep === 2) {
      const checked = validateSetupCharacterInputs();
      if (!checked.ok) {
        if (errEl) errEl.textContent = checked.error;
        return;
      }
    }
    if (errEl) errEl.textContent = "";
    setSetupStep(setupStep + 1);
  });

  document.getElementById("btnSetupCharManual")?.addEventListener("click", () => {
    document.getElementById("btnSetupCharManual").classList.add("active");
    document.getElementById("btnSetupCharPob").classList.remove("active");
    document.getElementById("setupCharManualPane").hidden = false;
    document.getElementById("setupCharPobPane").hidden = true;
  });
  document.getElementById("btnSetupCharPob")?.addEventListener("click", () => {
    document.getElementById("btnSetupCharPob").classList.add("active");
    document.getElementById("btnSetupCharManual").classList.remove("active");
    document.getElementById("setupCharManualPane").hidden = true;
    document.getElementById("setupCharPobPane").hidden = false;
  });
  document.getElementById("btnSetupImportPob")?.addEventListener("click", async () => {
    const raw = document.getElementById("setupPobRaw")?.value || "";
    const noteEl = document.getElementById("setupPobNote");
    try {
      const preview = await atlasBridge.parsePob2Preview(raw);
      pendingCharMeta = {
        decoded_name: (preview.name || "").trim(),
        source_origin: preview.source_origin || "pob2",
        slots: preview.slots || [],
        gems: preview.gems || [],
        passive_nodes_count: preview.passive_nodes_count ?? null,
      };
      const setVal = (id, v) => {
        const el = document.getElementById(id);
        if (el) el.value = v == null ? "" : String(v);
      };
      setVal("setupCharName", preview.name || "");
      setVal("setupCharClass", preview.class_name || "");
      setVal("setupCharAscendancy", preview.ascendancy || "");
      setVal("setupCharLevel", preview.level);
      setVal("setupCharArea", preview.area_tier || "");
      setVal("setupCharResFire", preview.res_fire);
      setVal("setupCharResCold", preview.res_cold);
      setVal("setupCharResLight", preview.res_lightning);
      setVal("setupCharResChaos", preview.res_chaos);
      setVal("setupCharLife", preview.life);
      setVal("setupCharEs", preview.energy_shield);
      setVal("setupCharSpiritUsed", preview.spirit_used);
      setVal("setupCharSpiritMax", preview.spirit_max);
      const skipChk = document.getElementById("chkSetupSkipChar");
      if (skipChk) skipChk.checked = false;
      if (noteEl) {
        setStatusNote(
          noteEl,
          t(
            "PoB2 decodificado (sin guardar aún): {{name}} ({{items}}, {{gems}}). Confirma en el paso 3.",
            {
              name: preview.name,
              items: t("{{count}} ítems", { count: pendingCharMeta.slots.length }),
              gems: t("{{count}} gemas", { count: pendingCharMeta.gems.length }),
            }
          ),
          false
        );
      }
      document.getElementById("btnSetupCharManual")?.click();
    } catch (err) {
      setStatusNote(noteEl, humanizeError(err.message), true);
    }
  });

  document.getElementById("btnSetupSave")?.addEventListener("click", async () => {
    const btn = document.getElementById("btnSetupSave");
    const errEl = document.getElementById("setupFormError");
    errEl.textContent = "";
    btn.disabled = true;
    try {
      const charDraft = collectCharacterDraft();
      const metaPayload =
        charDraft && pendingCharMeta
          ? {
              source_origin: pendingCharMeta.source_origin,
              slots: pendingCharMeta.slots,
              gems: pendingCharMeta.gems,
              passive_nodes_count: pendingCharMeta.passive_nodes_count,
            }
          : null;
      const req = {
        poe2_install_path: document.getElementById("setupInstallPath")?.value.trim() || "",
        client_txt_path: document.getElementById("setupClientTxtPath")?.value.trim() || "",
        filter_path: document.getElementById("setupFilterPath")?.value.trim() || "",
        league: document.getElementById("setupLeague")?.value.trim() || "",
        character: charDraft,
        character_meta: metaPayload,
      };
      const updated = await atlasBridge.saveSetupConfig(req);
      closeSetupWizard({ dismissed: false });
      renderSnapshot(updated);
      switchView("mago");
    } catch (err) {
      errEl.textContent = localizeBackendText(err.message);
    } finally {
      btn.disabled = false;
    }
  });

  const modelSelect = document.getElementById("activeModelSelect");
  if (modelSelect) {
    modelSelect.addEventListener("change", async () => {
      const val = modelSelect.value;
      if (val === "__open_config_cloud__" || val === "__open_config_local__") {
        applyProviderPreset(val === "__open_config_cloud__" ? "openai" : "ollama");
        switchView("config");
        if (snapshot) renderModelSelector(snapshot);
        return;
      }
      const sep = val.indexOf("::");
      if (sep <= 0) return;
      const providerId = val.slice(0, sep);
      const model = val.slice(sep + 2);
      try {
        renderSnapshot(await atlasBridge.selectActiveModel(providerId, model));
      } catch (err) {
        document.getElementById("cursorStatus").textContent = localizeBackendText(err.message);
      }
    });
  }

  const openProvBtn = document.getElementById("openProvidersConfig");
  if (openProvBtn) {
    openProvBtn.addEventListener("click", () => switchView("config"));
  }

  document.querySelectorAll("[data-preset]").forEach((btn) => {
    btn.addEventListener("click", () => {
      applyProviderPreset(btn.dataset.preset);
      document.getElementById("providerFormNote").textContent = "";
    });
  });

  const provLocalityEl = document.getElementById("provLocality");
  if (provLocalityEl) {
    provLocalityEl.addEventListener("change", () => {
      const editingId = document.getElementById("provId").value;
      const existing = (snapshot?.providers || []).find((p) => p.id === editingId);
      updateApiKeyHint(
        provLocalityEl.value,
        Boolean(existing?.has_api_key),
        existing?.api_key_hint || ""
      );
    });
  }

  const providerForm = document.getElementById("providerForm");
  if (providerForm) {
    providerForm.addEventListener("submit", async (e) => {
      e.preventDefault();
      const noteEl = document.getElementById("providerFormNote");
      const id = document.getElementById("provId").value.trim() || null;
      const name = document.getElementById("provName").value.trim();
      const locality = document.getElementById("provLocality").value;
      const api_format = document.getElementById("provFormat").value;
      const base_url = document.getElementById("provBaseUrl").value.trim();
      const apiKeyRaw = document.getElementById("provApiKey").value.trim();
      const models = document
        .getElementById("provModels")
        .value.split(",")
        .map((s) => s.trim())
        .filter(Boolean);
      const enabled = document.getElementById("provEnabled").checked;

      try {
        const updated = await atlasBridge.upsertAiProvider({
          id,
          name,
          locality,
          api_format,
          base_url,
          api_key: apiKeyRaw || null,
          clear_api_key: Boolean(document.getElementById("provClearApiKey")?.checked),
          models,
          enabled,
        });
        renderSnapshot(updated);
        resetProviderForm();
        noteEl.textContent = t(
          "Proveedor \"{{name}}\" guardado y disponible en la selección de modelos.",
          { name }
        );
      } catch (err) {
        noteEl.textContent = localizeBackendText(err.message);
      }
    });
  }

  const probeBtn = document.getElementById("btnProbeProvider");
  if (probeBtn) {
    probeBtn.addEventListener("click", async () => {
      const noteEl = document.getElementById("providerFormNote");
      const provId = document.getElementById("provId").value.trim() || null;
      const locality = document.getElementById("provLocality").value;
      const api_format = document.getElementById("provFormat").value;
      const base_url = document.getElementById("provBaseUrl").value.trim();
      const apiKeyRaw = document.getElementById("provApiKey").value.trim();

      probeBtn.disabled = true;
      noteEl.textContent = t("Probando conexión...");
      try {
        const res = await atlasBridge.probeAiProvider({
          provider_id: provId,
          locality,
          api_format,
          base_url: base_url || null,
          api_key: apiKeyRaw || null,
        });
        if (res.ok && locality === "local" && res.discovered_models?.length) {
          document.getElementById("provModels").value = res.discovered_models.join(", ");
        }
        const preview = res.discovered_models?.length
          ? ` (${res.discovered_models.slice(0, 5).join(", ")}${res.discovered_models.length > 5 ? "..." : ""})`
          : "";
        setStatusNote(
          noteEl,
          res.ok ? `${localizeBackendText(res.message)}${preview}` : humanizeError(res.message, "probe"),
          !res.ok
        );
      } catch (err) {
        setStatusNote(noteEl, humanizeError(err.message, "probe"), true);
      } finally {
        probeBtn.disabled = false;
      }
    });
  }

  const cancelBtn = document.getElementById("btnCancelProvider");
  if (cancelBtn) {
    cancelBtn.addEventListener("click", () => {
      resetProviderForm();
      document.getElementById("providerFormNote").textContent = "";
    });
  }

  const themeBtn = document.getElementById("modeTheme");
  const syncOverlayThemes = (inst) => {
    const msg = { type: "open-atlas:theme", theme: inst ? "panel" : "ruby" };
    ["iframeOverlayCard", "iframeOverlayHud"].forEach((id) => {
      const frame = document.getElementById(id);
      if (frame?.contentWindow) {
        frame.contentWindow.postMessage(msg, window.location.origin);
      }
    });
  };
  ["iframeOverlayCard", "iframeOverlayHud"].forEach((id) => {
    const frame = document.getElementById(id);
    if (frame) {
      frame.addEventListener("load", () => {
        syncOverlayThemes(document.body.classList.contains("theme-instrument"));
      });
    }
  });
  if (!FEATURES.instrumentThemeSwitch) {
    themeBtn.style.display = "none";
  } else {
    themeBtn.addEventListener("click", () => {
      const inst = document.body.classList.toggle("theme-instrument");
      themeBtn.classList.toggle("active", inst);
      updateThemeButtonLabel();
      syncOverlayThemes(inst);
      if (reducedMotionQuery.matches) renderLavaFrame(performance.now());
    });
  }

  document.getElementById("btnGoFiltro").addEventListener("click", () => switchView("filtro"));
  document.getElementById("btnGoMejoras").addEventListener("click", () => switchView("mejoras"));
  document.getElementById("btnRunVeto").addEventListener("click", () =>
    launchMission(t("Probar veto del guardián ante conversión NULL a 0"), true)
  );

  document.getElementById("btnApply").addEventListener("click", async () => {
    const btn = document.getElementById("btnApply");
    btn.disabled = true;
    try {
      await atlasBridge.applyFilter();
      const fresh = await atlasBridge.getSnapshot();
      renderSnapshot(fresh);
    } catch (err) {
      document.getElementById("applyNote").textContent = localizeBackendText(err.message);
      btn.disabled = false;
    }
  });

  if (FEATURES.libraryAndRollback) {
    wireRollbackButton(document.getElementById("rollbackFilterBtn"), async () => {
      const rb = document.getElementById("rollbackFilterBtn");
      rb.disabled = true;
      try {
        const restored = await atlasBridge.rollbackFilter();
        renderFilterDiff(restored);
        const fresh = await atlasBridge.getSnapshot();
        snapshot = fresh;
        renderSetupSummaryCard(fresh);
      } catch (err) {
        document.getElementById("applyNote").textContent = localizeBackendText(err.message);
        rb.disabled = false;
      }
    });
  } else {
    document.getElementById("libraryDetails").style.display = "none";
  }

  if (!FEATURES.skillRegistryInspector) {
    document.getElementById("skillsDetails").style.display = "none";
  }

  document.getElementById("ovAskMago").addEventListener("click", () => {
    const sel = snapshot?.market_items?.find((m) => m.id === selectedItemId);
    if (!sel) return;
    launchMission(
      t("Evalúa {{name}} y ajusta mi filtro respetando sin datos", { name: sel.name }),
      false
    );
  });
  document.getElementById("ovGoMarket").addEventListener("click", () => switchView("mercado"));

  document.getElementById("btnOpenModeA").addEventListener("click", async () => {
    const res = await atlasBridge.toggleWindow("overlay-card", true);
    setPlatformNote(
      res.preview
        ? "Modo A activo en vista previa (en Tauri abre la ventana flotante overlay-card)."
        : "Ventana overlay-card mostrada."
    );
  });
  document.getElementById("btnOpenModeB").addEventListener("click", async () => {
    const res = await atlasBridge.toggleWindow("overlay-hud", true);
    setPlatformNote(
      res.preview
        ? "Modo B activo en vista previa (en Tauri abre la ventana overlay-hud)."
        : "Ventana overlay-hud mostrada."
    );
  });

  document.querySelectorAll("[data-tm-item]").forEach((btn) => {
    btn.addEventListener("click", async () => {
      currentTmItem = btn.dataset.tmItem;
      document.querySelectorAll("[data-tm-item]").forEach((b) => b.classList.toggle("active", b === btn));
      await loadAndDrawTimeMachine(currentTmItem);
    });
  });

  const madBtn = document.getElementById("btnMadToggle");
  if (!FEATURES.timeMachineMadBand) {
    madBtn.style.display = "none";
  } else {
    madBtn.addEventListener("click", async () => {
      showMadBand = !showMadBand;
      madBtn.classList.toggle("active", showMadBand);
      madBtn.setAttribute("aria-pressed", String(showMadBand));
      await loadAndDrawTimeMachine(currentTmItem);
    });
  }

  if (FEATURES.tripleCurrencyUnitSwitch) {
    mountUnitSwitcher(document.getElementById("tmUnitRow"), async (u) => {
      currentTmUnit = u;
      await loadAndDrawTimeMachine(currentTmItem);
    });
  }

  document.getElementById("btnRefreshMarket").addEventListener("click", async () => {
    const btn = document.getElementById("btnRefreshMarket");
    const noteEl = document.getElementById("refreshMarketNote");
    btn.disabled = true;
    btn.textContent = t("Actualizando...");
    lastMarketRefreshState = { kind: "key", key: "Consultando poe.ninja...", vars: null, isError: false };
    if (noteEl) noteEl.textContent = t("Consultando poe.ninja...");
    try {
      const updated = await atlasBridge.refreshMarket();
      renderSnapshot(updated);
      if (currentTmItem !== "divine_orb") {
        await loadAndDrawTimeMachine(currentTmItem);
      }
      if (noteEl) {
        const eco = (updated.source_health || []).find((s) =>
          (s.source || "").toLowerCase().includes("poe.ninja")
        );
        const count = (updated.market_items || []).length;
        const itemsLabel = count === 1 ? t("1 ítem") : t("{{count}} ítems", { count });
        if (count > 0 && eco?.freshness === "FRESH") {
          const latency = eco.latency_ms ?? "—";
          lastMarketRefreshState = {
            kind: "items",
            key: "Actualizado ({{items}} · {{latency}}ms).",
            count,
            latency,
          };
          setStatusNote(
            noteEl,
            t("Actualizado ({{items}} · {{latency}}ms).", {
              items: itemsLabel,
              latency,
            }),
            false
          );
        } else if (eco?.last_error) {
          lastMarketRefreshState = { kind: "error", raw: eco.last_error };
          setStatusNote(noteEl, humanizeError(eco.last_error, "market"), true);
        } else {
          lastMarketRefreshState = {
            kind: "items",
            key: "Completado ({{items}}).",
            count,
            latency: "—",
          };
          setStatusNote(noteEl, t("Completado ({{items}}).", { items: itemsLabel }), false);
        }
      }
      ["iframeOverlayCard", "iframeOverlayHud"].forEach((id) => {
        const frame = document.getElementById(id);
        if (frame?.contentWindow) {
          frame.contentWindow.postMessage({ type: "open-atlas:refresh" }, window.location.origin);
        }
      });
    } catch (err) {
      document.getElementById("auditSummary").textContent = localizeBackendText(err.message);
    } finally {
      btn.disabled = false;
      btn.textContent = t("Actualizar mercado");
    }
  });

  document.getElementById("promptForm").addEventListener("submit", async (e) => {
    e.preventDefault();
    const input = document.getElementById("promptInput");
    const q = input.value.trim();
    if (!q) return;
    input.value = "";
    await launchMission(q, false);
  });

  const charForm = document.getElementById("charProfileForm");
  if (charForm) {
    charForm.addEventListener("submit", async (e) => {
      e.preventDefault();
      const budgetRaw = document.getElementById("inputBudgetEx").value.trim();
      const chaosRaw = document.getElementById("inputResChaos").value.trim();
      if (budgetRaw === "") {
        document.getElementById("upgradesTotal").textContent = t(
          "Error guardando perfil: Presupuesto Exalted es obligatorio."
        );
        return;
      }
      const budget = Number(budgetRaw);
      const resChaos = chaosRaw === "" ? null : Number(chaosRaw);
      if (!Number.isFinite(budget) || (resChaos !== null && !Number.isFinite(resChaos))) {
        document.getElementById("upgradesTotal").textContent = t(
          "Error guardando perfil: Ingresa valores numéricos válidos."
        );
        return;
      }
      try {
        await atlasBridge.updateCharacter(budget, resChaos === null ? null : Math.trunc(resChaos));
        const updated = await atlasBridge.getSnapshot();
        renderSnapshot(updated);
      } catch (err) {
        document.getElementById("upgradesTotal").textContent = t(
          "Error guardando perfil: {{message}}",
          { message: localizeBackendText(err.message) }
        );
      }
    });
  }

  // Zero-Config character import (PoB2, Clipboard, Client.txt)
  const importNote = document.getElementById("importCharNote");
  const importRaw = document.getElementById("importRawInput");
  document.getElementById("btnImportPob2")?.addEventListener("click", async () => {
    try {
      const updated = await atlasBridge.importPob2(importRaw?.value || "");
      renderSnapshot(updated);
      if (importNote) {
        importNote.textContent = t(
          "PoB2 importado: {{name}} ({{items}}, {{gems}}, origen: {{origin}}).",
          {
            name: updated.character.name,
            items: t("{{count}} ítems", { count: updated.character.slots.length }),
            gems: t("{{count}} gemas", { count: updated.character.gems.length }),
            origin: updated.character.source_origin,
          }
        );
      }
    } catch (err) {
      if (importNote) importNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnImportClipboard")?.addEventListener("click", async () => {
    try {
      const updated = await atlasBridge.importClipboard(importRaw?.value || "");
      renderSnapshot(updated);
      if (importNote) {
        importNote.textContent = t(
          "Portapapeles aplicado (origen: {{origin}}). Campos no observados quedan sin dato.",
          { origin: updated.character.source_origin }
        );
      }
    } catch (err) {
      if (importNote) importNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnSyncClientLog")?.addEventListener("click", async () => {
    try {
      const updated = await atlasBridge.syncClientLogCharacter();
      renderSnapshot(updated);
      if (importNote) {
        importNote.textContent = t(
          "Sincronizado con Client.txt: zona \"{{area}}\", nivel {{level}}.",
          {
            area: updated.character.area_tier,
            level: updated.character.level ?? "—",
          }
        );
      }
    } catch (err) {
      if (importNote) importNote.textContent = localizeBackendText(err.message);
    }
  });

  // Mode B strict hotkey controls (1 manual keypress = 1 capture)
  const modeBNote = document.getElementById("modeBCaptureNote");
  document.getElementById("chkModeBStrict")?.addEventListener("change", async (e) => {
    try {
      const updated = await atlasBridge.setModeBStrictHotkey(Boolean(e.target.checked));
      renderSnapshot(updated);
      document.getElementById("iframeOverlayHud")?.contentWindow?.postMessage(
        { type: "open-atlas:refresh" },
        window.location.origin
      );
      if (modeBNote) modeBNote.textContent = platformText(updated.platform.mode_b_capture_rule);
    } catch (err) {
      if (modeBNote) modeBNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnModeBCapture")?.addEventListener("click", async () => {
    try {
      const ack = await atlasBridge.triggerModeBCapture(true);
      if (modeBNote) modeBNote.textContent = localizeBackendText(ack.message);
    } catch (err) {
      if (modeBNote) modeBNote.textContent = localizeBackendText(err.message);
    }
  });

  // Plane 1: Clerk internal identity controls
  const clerkNote = document.getElementById("clerkActionNote");
  document.getElementById("btnClerkLogin")?.addEventListener("click", async () => {
    try {
      const view = await atlasBridge.startClerkLogin(false);
      if (clerkNote) {
        clerkNote.textContent = t(
          "Handoff PKCE generado. Abrir en navegador externo: {{url}} (redirect: {{redirect}})",
          { url: view.pending_login_url, redirect: view.redirect_uri }
        );
      }
    } catch (err) {
      if (clerkNote) clerkNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnClerkLogout")?.addEventListener("click", async () => {
    try {
      renderSnapshot(await atlasBridge.logoutClerk());
      if (clerkNote) {
        clerkNote.textContent = t(
          "Sesión Clerk cerrada y tokens eliminados de la bóveda SO."
        );
      }
    } catch (err) {
      if (clerkNote) clerkNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnBillingLocal")?.addEventListener("click", async () => {
    try {
      renderSnapshot(await atlasBridge.setBillingMode("local"));
      if (clerkNote) clerkNote.textContent = t("Modo Local / BYOK ($0) activo.");
    } catch (err) {
      if (clerkNote) clerkNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnBillingCredits")?.addEventListener("click", async () => {
    try {
      renderSnapshot(await atlasBridge.setBillingMode("cloud_credits"));
      if (clerkNote) {
        clerkNote.textContent = t(
          "Modo Cloud Credits seleccionado (requiere sesión Clerk)."
        );
      }
    } catch (err) {
      if (clerkNote) clerkNote.textContent = localizeBackendText(err.message);
    }
  });

  // Plane 2: Optional GGG OAuth 2.1 controls
  const gggNote = document.getElementById("gggOAuthNote");
  const selectedGggScopes = () =>
    Array.from(document.querySelectorAll(".ggg-scope-chk:checked")).map((el) => el.value);
  document.getElementById("chkGggOAuthFlag")?.addEventListener("change", async (e) => {
    try {
      renderSnapshot(await atlasBridge.setGggOAuthFlag(Boolean(e.target.checked)));
    } catch (err) {
      if (gggNote) gggNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnSaveGggConfig")?.addEventListener("click", async () => {
    try {
      const cid = document.getElementById("gggClientId")?.value || "";
      const email = document.getElementById("gggContactEmail")?.value || "";
      renderSnapshot(await atlasBridge.updateGggOAuthConfig(cid, email, selectedGggScopes()));
      if (gggNote) {
        gggNote.textContent = t(
          "Configuración Public Client guardada (sin client_secret)."
        );
      }
    } catch (err) {
      if (gggNote) gggNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnStartGggOAuth")?.addEventListener("click", async () => {
    try {
      const view = await atlasBridge.startGggOAuthLogin();
      if (gggNote) {
        gggNote.textContent = t(
          "PKCE S256 preparado. Redirect efímero: {{redirect}}. Authorize URL: {{url}}",
          {
            redirect: view.ephemeral_redirect_uri,
            url: view.pending_authorize_url,
          }
        );
      }
    } catch (err) {
      if (gggNote) gggNote.textContent = localizeBackendText(err.message);
    }
  });
  document.getElementById("btnLogoutGggOAuth")?.addEventListener("click", async () => {
    try {
      renderSnapshot(await atlasBridge.logoutGggOAuth());
      if (gggNote) {
        gggNote.textContent = t(
          "Sesión GGG desconectada y tokens borrados de la bóveda SO."
        );
      }
    } catch (err) {
      if (gggNote) gggNote.textContent = localizeBackendText(err.message);
    }
  });

  document.querySelectorAll("[data-starter-prompt]").forEach((btn) => {
    btn.addEventListener("click", () => {
      const q = btn.dataset.starterPrompt;
      if (q) launchMission(t(q), false);
    });
  });

  document.getElementById("councilTraceDetails")?.addEventListener("toggle", (e) => {
    e.currentTarget.dataset.userToggled = "1";
  });

  window.addEventListener("message", (ev) => {
    if (ev.origin !== window.location.origin) return;
    if (ev.data?.type === "open-atlas:ask-mago" && ev.data.prompt) {
      launchMission(String(ev.data.prompt), false);
    } else if (ev.data?.type === "open-atlas:mission" && ev.data.mission) {
      missionHasStarted = true;
      renderMission(ev.data.mission);
      switchView("mago");
    }
  });

  window.addEventListener("resize", resizeLava);

  // Density switcher (Compacto / Estándar / Detallado)
  applyDensityMode(densityMode);
  document.querySelectorAll("[data-density-opt]").forEach((btn) => {
    btn.addEventListener("click", () => applyDensityMode(btn.dataset.densityOpt));
  });

  // Right-pane tabs (Personaje | Diff .filter)
  document.getElementById("btnRightTabChar")?.addEventListener("click", () => setRightPaneTab("char"));
  document.getElementById("btnRightTabDiff")?.addEventListener("click", () => setRightPaneTab("diff"));
  document.getElementById("btnRightDiffOpenTab")?.addEventListener("click", () => switchView("filtro"));
  document.getElementById("btnRightDiffApply")?.addEventListener("click", async () => {
    const btn = document.getElementById("btnRightDiffApply");
    if (btn) btn.disabled = true;
    try {
      await atlasBridge.applyFilter();
      const fresh = await atlasBridge.getSnapshot();
      renderSnapshot(fresh);
    } catch (err) {
      if (btn) btn.disabled = false;
      document.getElementById("applyNote").textContent = localizeBackendText(err.message);
    }
  });

  // Streaming cooperative cancel
  document.getElementById("btnMissionCancel")?.addEventListener("click", async () => {
    if (!activeStreamSessionId) return;
    try {
      await atlasBridge.cancelMission(activeStreamSessionId);
      document.getElementById("cursorStatus").textContent = t("Cancelación solicitada...");
    } catch (err) {
      document.getElementById("cursorStatus").textContent = localizeBackendText(err.message);
    }
  });

  // HITL Composer approval actions (Allow / Deny / Modify)
  const hitlNote = document.getElementById("hitlStatusNote");
  const hitlEditor = document.getElementById("hitlModifyEditor");
  const hitlModApply = document.getElementById("btnHitlModifyApply");
  const submitHitl = async (decision, modifiedContent = null) => {
    if (!pendingApproval) return;
    try {
      const updated = await atlasBridge.decideApproval(
        pendingApproval.approval_id,
        decision,
        modifiedContent
      );
      renderSnapshot(updated);
      setStreamingControls(false);
    } catch (err) {
      setStatusNote(hitlNote, humanizeError(err.message), true);
    }
  };
  document.getElementById("btnHitlAllow")?.addEventListener("click", () => submitHitl("allow"));
  document.getElementById("btnHitlDeny")?.addEventListener("click", () => submitHitl("deny"));
  document.getElementById("btnHitlModifyToggle")?.addEventListener("click", () => {
    const bar = document.getElementById("hitlApprovalBar");
    const btnAllow = document.getElementById("btnHitlAllow");
    const btnModToggle = document.getElementById("btnHitlModifyToggle");
    const open = Boolean(hitlEditor?.hidden);
    if (bar) bar.classList.toggle("editing", open);
    if (btnAllow) btnAllow.hidden = open;
    if (btnModToggle) btnModToggle.textContent = open ? t("Cancelar edición") : t("Modificar");
    if (hitlEditor) {
      hitlEditor.hidden = !open;
      const stagedContent =
        snapshot?.last_mission?.filter_diff?.staged_content ||
        snapshot?.filter_preview?.staged_content ||
        "";
      if (open && stagedContent) {
        hitlEditor.value = stagedContent;
      }
    }
    if (hitlModApply) hitlModApply.hidden = !open;
  });
  hitlModApply?.addEventListener("click", () =>
    submitHitl("modify", hitlEditor ? hitlEditor.value : "")
  );

  // Keyboard shortcuts: Enter approves pending HITL (outside inputs/interactive controls), Esc denies HITL before cancelling stream
  document.addEventListener("keydown", (e) => {
    const tag = (e.target?.tagName || "").toLowerCase();
    const isInteractive =
      tag === "input" ||
      tag === "textarea" ||
      tag === "select" ||
      tag === "button" ||
      tag === "a" ||
      tag === "summary" ||
      e.target?.getAttribute?.("role") === "button" ||
      e.target?.isContentEditable;
    const isTextInput = tag === "input" || tag === "textarea" || tag === "select" || e.target?.isContentEditable;
    if (e.key === "Escape") {
      if (pendingApproval && !isTextInput) {
        e.preventDefault();
        submitHitl("deny");
      } else if (activeStreamSessionId) {
        e.preventDefault();
        atlasBridge.cancelMission(activeStreamSessionId).catch(() => {});
      }
    } else if (e.key === "Enter" && pendingApproval && !isInteractive) {
      e.preventDefault();
      submitHitl("allow");
    }
  });

  // Close guard (Tauri event + web beforeunload)
  const cgBanner = document.getElementById("closeGuardBanner");
  const cgText = document.getElementById("closeGuardText");
  atlasBridge.onCloseGuardPrompt((info) => {
    if (cgText && info.reason) cgText.textContent = localizeBackendText(info.reason);
    if (cgBanner) cgBanner.hidden = false;
  });
  document.getElementById("btnCloseGuardStay")?.addEventListener("click", () => {
    if (cgBanner) cgBanner.hidden = true;
  });
  document.getElementById("btnCloseGuardForce")?.addEventListener("click", () => {
    atlasBridge.confirmForceClose().catch(() => {});
  });
  window.addEventListener("beforeunload", (e) => {
    if (activeStreamSessionId || pendingApproval) {
      e.preventDefault();
      e.returnValue = "";
    }
  });
}

wireLanguageSwitcher();
onLanguageChange(() => refreshLanguageUI());
wireControls();
startLavaLoop();

(async () => {
  try {
    const snap = await atlasBridge.getSnapshot();
    renderSnapshot(snap);
    if (FEATURES.libraryAndRollback) {
      const facts = await atlasBridge.getLibraryFacts();
      lastLibraryFacts = facts;
      renderLibraryPanel(
        document.getElementById("libraryList"),
        facts.map((f) => ({
          ...f,
          domain: t(f.domain),
          rule: localizeBackendText(t(f.rule)),
        }))
      );
    }
  } catch (err) {
    document.getElementById("replyText").textContent = t(
      "No se pudo iniciar el núcleo Rust: {{message}}",
      { message: localizeBackendText(err.message) }
    );
  }
})();
