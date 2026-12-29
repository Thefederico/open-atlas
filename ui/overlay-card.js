import { atlasBridge, isTauri } from "./bridge.js";
import { localizeBackendText, onLanguageChange, t } from "./i18n/index.js";

const titleEl = document.getElementById("cardTitle");
const badgeEl = document.getElementById("cardBadge");
const ruleEl = document.getElementById("cardRule");
const priceEl = document.getElementById("cardPrices");
const noteEl = document.getElementById("cardNote");
const pinBtn = document.getElementById("pinBtn");
const sendBtn = document.getElementById("sendBtn");

let focusItemName = "";
let lastSnap = null;

const STATE_LABELS = {
  NULL: "sin dato",
  FRESH: "al día",
  STALE: "desactualizado",
  LOW_LIQUIDITY: "baja liquidez",
};

function labelPriceState(state) {
  return t(STATE_LABELS[state] || String(state || "sin dato"));
}

function updatePinLabel() {
  const pinned = pinBtn.dataset.pinned === "1";
  pinBtn.textContent = pinned ? t("Fijado (preview)") : t("Pin");
}

function renderCard(snap) {
  const items = snap?.market_items || [];
  const item =
    items.find((m) => m.price.state === "NULL") ||
    items[0];
  if (item) {
    focusItemName = item.name;
    titleEl.textContent = item.name;
    badgeEl.textContent = labelPriceState(item.price.state);
    const ex = item.price.exalted != null ? item.price.exalted.toFixed(1) : "—";
    const ch = item.price.chaos != null ? item.price.chaos.toFixed(1) : "—";
    const dv = item.price.divine != null ? item.price.divine.toFixed(2) : "—";
    priceEl.textContent = `EX: ${ex}   CH: ${ch}   DIV: ${dv}`;
    noteEl.textContent =
      item.price.state === "NULL"
        ? t("sin datos verificables — prohibido asumir 0")
        : t("muestra n={{n}} · {{source}}", {
            n: item.price.sample_size,
            source: item.price.source,
          });
    sendBtn.disabled = false;
  } else {
    focusItemName = "";
    titleEl.textContent = t("Sin datos");
    badgeEl.textContent = t("sin dato");
    priceEl.textContent = "EX: —   CH: —   DIV: —";
    noteEl.textContent = t(
      "Sin precios cargados — actualiza el mercado para ver precios reales"
    );
    sendBtn.disabled = true;
  }
  if (snap?.platform) {
    ruleEl.textContent = snap.platform.mode_a_rule
      ? localizeBackendText(t(snap.platform.mode_a_rule))
      : "";
  }
}

async function hydrate() {
  try {
    lastSnap = await atlasBridge.getSnapshot();
    renderCard(lastSnap);
  } catch (err) {
    noteEl.textContent = t("error cargando snapshot: {{message}}", {
      message: localizeBackendText(err.message),
    });
  }
}

pinBtn.addEventListener("click", () => {
  const pinned = pinBtn.dataset.pinned === "1";
  const next = !pinned;
  pinBtn.dataset.pinned = next ? "1" : "0";
  updatePinLabel();
  if (isTauri()) {
    noteEl.textContent = next
      ? t("Modo A en primer plano (Win32 WS_EX_NOACTIVATE pendiente)")
      : t("Tarjeta desanclada");
  }
});

sendBtn.addEventListener("click", async () => {
  if (!focusItemName) return;
  const prompt = t("Evaluar {{name}} y protegerlo con Show en .filter", {
    name: focusItemName,
  });
  sendBtn.disabled = true;
  sendBtn.textContent = t("Enviando...");
  try {
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(
        { type: "open-atlas:ask-mago", prompt },
        window.location.origin
      );
      sendBtn.textContent = t("Enviado");
    } else {
      await atlasBridge.startMissionStream(prompt, false);
      sendBtn.textContent = t("Iniciado");
    }
  } catch (err) {
    sendBtn.textContent = t("Error");
    noteEl.textContent = localizeBackendText(err.message);
  } finally {
    sendBtn.disabled = false;
  }
});

window.addEventListener("message", (ev) => {
  if (ev.origin !== window.location.origin) return;
  if (ev.data?.type === "open-atlas:theme") {
    document.body.classList.toggle("theme-instrument", ev.data.theme === "panel");
  } else if (ev.data?.type === "open-atlas:refresh") {
    hydrate();
  }
});

onLanguageChange(() => {
  updatePinLabel();
  if (lastSnap) renderCard(lastSnap);
  else hydrate();
});

hydrate();
