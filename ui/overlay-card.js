import { atlasBridge, isTauri } from "./bridge.js";

const titleEl = document.getElementById("cardTitle");
const badgeEl = document.getElementById("cardBadge");
const ruleEl = document.getElementById("cardRule");
const priceEl = document.getElementById("cardPrices");
const noteEl = document.getElementById("cardNote");
const pinBtn = document.getElementById("pinBtn");
const sendBtn = document.getElementById("sendBtn");

let focusItemName = "";

const STATE_LABELS = {
  NULL: "sin dato",
  FRESH: "al día",
  STALE: "desactualizado",
  LOW_LIQUIDITY: "baja liquidez",
};

function labelPriceState(state) {
  return STATE_LABELS[state] || String(state || "sin dato");
}

async function hydrate() {
  try {
    const snap = await atlasBridge.getSnapshot();
    const item =
      snap.market_items.find((m) => m.price.state === "NULL") ||
      snap.market_items[0];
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
          ? "sin datos verificables — prohibido asumir 0"
          : `muestra n=${item.price.sample_size} · ${item.price.source}`;
      sendBtn.disabled = false;
    } else {
      focusItemName = "";
      titleEl.textContent = "Sin datos";
      badgeEl.textContent = "sin dato";
      priceEl.textContent = "EX: —   CH: —   DIV: —";
      noteEl.textContent = "Sin precios cargados — actualiza el mercado para ver precios reales";
      sendBtn.disabled = true;
    }
    if (snap.platform) {
      ruleEl.textContent = snap.platform.mode_a_rule;
    }
  } catch (err) {
    noteEl.textContent = `error cargando snapshot: ${err.message}`;
  }
}

pinBtn.addEventListener("click", () => {
  const pinned = pinBtn.dataset.pinned === "1";
  const next = !pinned;
  pinBtn.dataset.pinned = next ? "1" : "0";
  pinBtn.textContent = next ? "Fijado (preview)" : "Pin";
  if (isTauri()) {
    noteEl.textContent = next
      ? "Modo A en primer plano (Win32 WS_EX_NOACTIVATE pendiente)"
      : "Tarjeta desanclada";
  }
});

sendBtn.addEventListener("click", async () => {
  if (!focusItemName) return;
  const prompt = `Evaluar ${focusItemName} y protegerlo con Show en .filter`;
  sendBtn.disabled = true;
  sendBtn.textContent = "Enviando...";
  try {
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(
        { type: "open-atlas:ask-mago", prompt },
        window.location.origin
      );
      sendBtn.textContent = "Enviado";
    } else {
      await atlasBridge.startMissionStream(prompt, false);
      sendBtn.textContent = "Iniciado";
    }
  } catch (err) {
    sendBtn.textContent = "Error";
    noteEl.textContent = err.message;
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

hydrate();
