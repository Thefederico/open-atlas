import { atlasBridge, isTauri } from "./bridge.js";

const titleEl = document.getElementById("cardTitle");
const badgeEl = document.getElementById("cardBadge");
const ruleEl = document.getElementById("cardRule");
const priceEl = document.getElementById("cardPrices");
const noteEl = document.getElementById("cardNote");
const pinBtn = document.getElementById("pinBtn");
const sendBtn = document.getElementById("sendBtn");

let focusItemName = "Goldshaper";

async function hydrate() {
  try {
    const snap = await atlasBridge.getSnapshot();
    const item =
      snap.market_items.find((m) => m.price.state === "NULL") ||
      snap.market_items[0];
    if (item) {
      focusItemName = item.name;
      titleEl.textContent = item.name;
      badgeEl.textContent = item.price.state;
      const ex = item.price.exalted != null ? item.price.exalted.toFixed(1) : "—";
      const ch = item.price.chaos != null ? item.price.chaos.toFixed(1) : "—";
      const dv = item.price.divine != null ? item.price.divine.toFixed(2) : "—";
      priceEl.textContent = `EX: ${ex}   CH: ${ch}   DIV: ${dv}`;
      noteEl.textContent =
        item.price.state === "NULL"
          ? "sin datos verificables — prohibido asumir 0"
          : `muestra n=${item.price.sample_size} · ${item.price.source}`;
    }
    if (snap.platform) {
      ruleEl.textContent = snap.platform.mode_a_rule;
    }
  } catch (err) {
    noteEl.textContent = `error cargando snapshot: ${err.message}`;
  }
}

pinBtn.addEventListener("click", async () => {
  const pinned = pinBtn.dataset.pinned === "1";
  pinBtn.dataset.pinned = pinned ? "0" : "1";
  pinBtn.textContent = pinned ? "Pin" : "Fijado";
  if (isTauri()) {
    await atlasBridge.toggleWindow("overlay-card", true);
  }
});

sendBtn.addEventListener("click", async () => {
  sendBtn.disabled = true;
  sendBtn.textContent = "Enviando...";
  try {
    const res = await atlasBridge.runMission(
      `Evaluar ${focusItemName} y protegerlo con Show en .filter`,
      false
    );
    sendBtn.textContent = "Enviado";
    if (window.parent && window.parent !== window) {
      window.parent.postMessage(
        { type: "open-atlas:mission", mission: res },
        window.location.origin
      );
    }
  } catch (err) {
    sendBtn.textContent = "Error";
    noteEl.textContent = err.message;
  } finally {
    sendBtn.disabled = false;
  }
});

hydrate();
