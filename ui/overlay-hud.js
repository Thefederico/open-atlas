import { atlasBridge } from "./bridge.js";

const strip = document.getElementById("hudPills");
const modeLabel = document.getElementById("hudModeLabel");

async function hydrateHud() {
  try {
    const snap = await atlasBridge.getSnapshot();
    if (modeLabel && snap.platform) {
      modeLabel.textContent = snap.platform.mode_b_strict_hotkey
        ? `Modo B · Hotkey ${snap.platform.mode_b_hotkey} (1 acción = 1 captura · stub Windows)`
        : "Modo B · Flexible (no apto para revisión OAuth GGG · stub Windows)";
    }
    const div = snap.market_items.find((m) => m.id === "divine_orb");
    const nul = snap.market_items.find((m) => m.price.state === "NULL");
    const items = [];
    if (div && div.price.exalted != null) {
      items.push({ text: `Divine: ${div.price.exalted.toFixed(0)} Ex`, isNull: false });
    }
    if (nul) {
      const short = nul.name.split("(")[0].trim();
      items.push({ text: `${short}: sin datos`, isNull: true });
    }
    if (!items.length) {
      items.push({ text: "sin datos", isNull: true });
    }
    strip.innerHTML = items
      .map(
        (p) =>
          `<span class="pill ${p.isNull ? "null" : ""}">${p.text.replace(/</g, "&lt;")}</span>`
      )
      .join("");
  } catch (_) {
    strip.textContent = "sin conexión con núcleo Rust";
  }
}

window.addEventListener("message", (ev) => {
  if (ev.origin !== window.location.origin) return;
  if (ev.data?.type === "open-atlas:theme") {
    document.body.classList.toggle("theme-instrument", ev.data.theme === "panel");
  } else if (ev.data?.type === "open-atlas:refresh") {
    hydrateHud();
  }
});

hydrateHud();
