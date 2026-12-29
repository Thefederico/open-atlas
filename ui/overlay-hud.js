import { atlasBridge } from "./bridge.js";
import { localizeBackendText, onLanguageChange, t } from "./i18n/index.js";

const strip = document.getElementById("hudPills");
const modeLabel = document.getElementById("hudModeLabel");

let lastSnap = null;

function renderHud(snap) {
  if (modeLabel && snap?.platform) {
    modeLabel.textContent = snap.platform.mode_b_strict_hotkey
      ? t("Modo B · Hotkey {{hotkey}} (1 acción = 1 captura · stub Windows)", {
          hotkey: snap.platform.mode_b_hotkey,
        })
      : t("Modo B · Flexible (no apto para revisión OAuth GGG · stub Windows)");
  }
  const items = snap?.market_items || [];
  const div = items.find((m) => m.id === "divine_orb");
  const nul = items.find((m) => m.price.state === "NULL");
  const pills = [];
  if (div && div.price.exalted != null) {
    pills.push({
      text: t("Divine: {{value}} Ex", { value: div.price.exalted.toFixed(0) }),
      isNull: false,
    });
  }
  if (nul) {
    const short = nul.name.split("(")[0].trim();
    pills.push({
      text: t("{{name}}: sin datos", { name: short }),
      isNull: true,
    });
  }
  if (!pills.length) {
    pills.push({ text: t("sin datos"), isNull: true });
  }
  strip.innerHTML = pills
    .map(
      (p) =>
        `<span class="pill ${p.isNull ? "null" : ""}">${p.text.replace(/</g, "&lt;")}</span>`
    )
    .join("");
}

async function hydrateHud() {
  try {
    lastSnap = await atlasBridge.getSnapshot();
    renderHud(lastSnap);
  } catch (err) {
    strip.textContent = localizeBackendText(err?.message || t("sin conexión con núcleo Rust"));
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

onLanguageChange(() => {
  if (lastSnap) renderHud(lastSnap);
  else hydrateHud();
});

hydrateHud();
