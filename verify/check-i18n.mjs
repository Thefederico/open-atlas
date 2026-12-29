// Verifies the vendored i18next UI catalogue stays complete and consistent.
// No external dependencies: intended to run as `node verify/check-i18n.mjs`.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const read = (rel) => fs.readFileSync(path.join(root, rel), "utf8");
const fail = [];
const check = (ok, message) => {
  if (!ok) fail.push(message);
};

const en = (await import(pathToFileURL(path.join(root, "ui/i18n/en.js")).href)).default;
const es = (await import(pathToFileURL(path.join(root, "ui/i18n/es.js")).href)).default;

check(en && typeof en === "object", "ui/i18n/en.js must export an object");
check(es && typeof es === "object", "ui/i18n/es.js must export an object");

// 1. No duplicate keys in the English catalogue, and no empty translations.
const enSource = read("ui/i18n/en.js");
const declaredKeys = [...enSource.matchAll(/^\s*"((?:[^"\\]|\\.)*)"\s*:/gm)].map((m) => {
  try {
    return JSON.parse(`"${m[1]}"`);
  } catch {
    return m[1];
  }
});
const seen = new Map();
for (const key of declaredKeys) seen.set(key, (seen.get(key) || 0) + 1);
for (const [key, count] of seen) {
  if (count > 1) fail.push(`duplicate key in ui/i18n/en.js: ${JSON.stringify(key)} (${count}x)`);
}
for (const [key, value] of Object.entries(en)) {
  if (typeof value !== "string" || value.trim() === "") {
    fail.push(`empty/invalid English translation for ${JSON.stringify(key)}`);
  }
}
for (const key of Object.keys(es)) {
  if (!(key in en)) fail.push(`Spanish override key missing from en.js: ${JSON.stringify(key)}`);
}

// 2. Every literal t("...") call in the UI must have a catalogue entry.
const jsFiles = [
  "ui/app.js",
  "ui/overlay-card.js",
  "ui/overlay-hud.js",
  "ui/cards/generic-step-card.js",
  "ui/cards/specialist-card.js",
  "ui/cards/guardian-card.js",
  "ui/cards/approval-card.js",
  "ui/cards/deliverables-card.js",
];
const jsKeys = new Set();
for (const file of jsFiles) {
  const text = read(file);
  for (const match of text.matchAll(/\bt\(\s*"/g)) {
    let i = match.index + match[0].length;
    let raw = "";
    while (i < text.length) {
      const ch = text[i];
      if (ch === "\\") {
        raw += ch + (text[i + 1] ?? "");
        i += 2;
        continue;
      }
      if (ch === '"') break;
      raw += ch;
      i += 1;
    }
    try {
      jsKeys.add(JSON.parse(`"${raw}"`));
    } catch {
      jsKeys.add(raw);
    }
  }
}
for (const key of jsKeys) {
  if (!(key in en)) fail.push(`${JSON.stringify(key)} used in t() is missing from ui/i18n/en.js`);
}

// Dynamic t(variable) keys that come from client-side label maps.
const dynamicKeys = [
  "listo para revisar",
  "aplicado con respaldo",
  "sin cambios pendientes",
  "pendiente de aprobación",
  "aprobado",
  "cancelado",
  "escalado (límite de vetos)",
  "denegado",
  "editado y aprobado",
  "al día",
  "desactualizado",
  "baja liquidez",
  "sin dato",
  "PoB2 local",
  "Portapapeles",
  "Manual",
  "Sin configurar",
  "Seed offline",
  "aplicado",
  "descartado",
  "borrador seguro",
  "editado",
  "esperando",
  "Triaje Mago",
  "Clases y Mecánicas",
  "Objetos y Tasación",
  "Mercado",
  "Filtros .filter",
  "especialista",
  "estratega",
  "explorador",
  "mago",
  "herrero",
  "guardián",
  "escriba",
  "gremio",
  "paso",
  "verificado",
  "veto",
  "aprobar",
  "entrega",
  "1 pulsación manual = 1 lectura (vista previa; Win32 NOACTIVATE pendiente de prueba en Windows)",
  "Cumplimiento GGG: Zero-Config (PoB2 + Client.txt + .filter/.bak); POESESSID prohibido; WGC/OCR pendiente de prueba en Windows",
  "Estricto GGG: 1 pulsación manual de Ctrl+Shift+D = 1 captura WGC/OCR (sin polling continuo)",
];
for (const key of dynamicKeys) {
  if (!(key in en)) fail.push(`${JSON.stringify(key)} dynamic label is missing from ui/i18n/en.js`);
}

// 3. Every static HTML text node / user-facing attribute must be translatable.
// Tokens below are brand names, class names, provider names, technical scopes or
// placeholders that intentionally remain identical in both languages.
const untranslated = new Set([
  ").", "+", ",", ".", "...", "0", ">", "—", "ES", "EN",
  "open atlas", "Overlay", "Ctrl+Shift+D", "in-memory",
  "Anthropic", "Groq", "LM Studio", "Ollama Local", "OpenAI", "OpenRouter", "OpenAI-compatible",
  "Witch", "Sorceress", "Ranger", "Huntress", "Warrior", "Monk", "Mercenary", "Druid",
  "account:profile", "account:leagues", "account:characters", "account:item_filter",
  "dev@openatlas.app", "open_atlas_desktop", "http://127.0.0.1:11434/v1",
  "qwen2.5:7b, llama3.1:8b", "sk-...",
]);

const decode = (value) =>
  value
    .replace(/&nbsp;/g, "\u00a0")
    .replace(/&lt;/g, "<")
    .replace(/&gt;/g, ">")
    .replace(/&quot;/g, '"')
    .replace(/&#39;/g, "'")
    .replace(/&#10;/g, "\n")
    .replace(/&amp;/g, "&");

const htmlFiles = ["ui/index.html", "ui/overlay-card.html", "ui/overlay-hud.html"];
for (const file of htmlFiles) {
  const raw = read(file);
  check(
    /<script src="\.\/vendor\/i18next\.min\.js"><\/script>/.test(raw),
    `${file} must load ./vendor/i18next.min.js`
  );
  const scriptIdx = raw.indexOf('./vendor/i18next.min.js');
  const moduleIdx = raw.indexOf('type="module"');
  check(scriptIdx >= 0 && moduleIdx > scriptIdx, `${file} must load i18next before its module script`);

  const stripped = raw
    .replace(/<!--[\s\S]*?-->/g, "")
    .replace(/<script[\s\S]*?<\/script>/gi, "")
    .replace(/<style[\s\S]*?<\/style>/gi, "")
    .replace(/<noscript[\s\S]*?<\/noscript>/gi, "")
    // Inline code/pre text is skipped by the runtime, but the surrounding text
    // nodes stay separate; a marker keeps them from merging into one key.
    .replace(/<(code|pre)\b[^>]*>[\s\S]*?<\/\1>/gi, "\u0000");
  for (const match of stripped.matchAll(/>([^<]+)</g)) {
    for (const part of match[1].split("\u0000")) {
      const text = decode(part).trim();
      if (!text || untranslated.has(text)) continue;
      if (!(text in en)) fail.push(`${file} static text ${JSON.stringify(text)} is missing from ui/i18n/en.js`);
    }
  }
  for (const match of raw.matchAll(/\b(placeholder|aria-label|title|alt)="([^"]*)"/g)) {
    const text = decode(match[2]);
    if (!text || untranslated.has(text)) continue;
    if (!(text in en)) fail.push(`${file} attribute ${match[1]}="${text}" is missing from ui/i18n/en.js`);
  }
}

// 4. Required runtime wiring points.
const indexHtml = read("ui/index.html");
check(/data-lang="es"/.test(indexHtml) && /data-lang="en"/.test(indexHtml), "ui/index.html must include ES/EN language buttons");
const i18nIndex = read("ui/i18n/index.js");
check(
  /first\.startsWith\("es"\)\s*\?\s*"es"\s*:\s*"en"/.test(i18nIndex),
  "OS-locale detection must map es* to Spanish and everything else to English"
);
check(/onLanguageChange/.test(read("ui/app.js")), "ui/app.js must subscribe to language changes");
check(/onLanguageChange/.test(read("ui/overlay-card.js")), "ui/overlay-card.js must subscribe to language changes");
check(/onLanguageChange/.test(read("ui/overlay-hud.js")), "ui/overlay-hud.js must subscribe to language changes");
check(/localizeBackendText\(sk\.name\)/.test(read("ui/app.js")), "ui/app.js renderSkills must localize playbook names");
check(/localizeBackendText\(sel\.item_name\)/.test(read("ui/app.js")), "ui/app.js renderDoll must localize fallback item names");
check(/launchMission\(t\(q\)/.test(read("ui/app.js")), "ui/app.js starter chips must submit localized prompts");
check(/localizeBackendText\(t\(f\.rule\)\)/.test(read("ui/app.js")), "ui/app.js library facts must translate and pass through localizeBackendText");

// 5. Unit tests for deterministic Rust backend text translation.
const { translateBackendText } = await import(
  pathToFileURL(path.join(root, "ui/i18n/backend-text.js")).href
);
const backendCases = [
  ["Editor Asistido de .filter", "Assisted .filter Editor"],
  ["Plan de Upgrades con Presupuesto", "Budget Upgrade Plan"],
  ["Auditoría de Progreso / Campaña", "Progress / Campaign Audit"],
  ["Proveedor 'ollama' no encontrado.", "Provider 'ollama' not found."],
  ["El nombre del proveedor es obligatorio.", "Provider name is required."],
  ["La URL base debe empezar con http:// o https://.", "Base URL must start with http:// or https://."],
  ["Agrega al menos un modelo (ej. qwen2.5:7b o gpt-4o-mini).", "Add at least one model (e.g. qwen2.5:7b or gpt-4o-mini)."],
  ["Valor demasiado largo en active_league.", "Value too long in active_league."],
  ["La ruta de Client.txt no puede ser una carpeta; selecciona el archivo Client.txt.", "The Client.txt path cannot be a folder; select the Client.txt file."],
  ["La ruta del filtro no puede ser una carpeta; debe terminar en .filter.", "The filter path cannot be a folder; it must end in .filter."],
  ["La ruta del archivo de filtro debe terminar en .filter.", "The filter file path must end in .filter."],
  ["El nombre del personaje es obligatorio.", "Character name is required."],
  ["El nombre del personaje no puede superar 64 caracteres.", "Character name cannot exceed 64 characters."],
  ["El presupuesto en Exalted debe ser >= 0.", "Exalted budget must be >= 0."],
  ["El presupuesto en Divine debe ser >= 0.", "Divine budget must be >= 0."],
  ["El nivel debe estar entre 1 y 100.", "Level must be between 1 and 100."],
  ["Resistencia de Frío debe estar entre -100% y 90%.", "Cold Resistance must be between -100% and 90%."],
  ["Presupuesto debe ser >= 0 y resistencia de Caos entre -100% y 90%.", "Budget must be >= 0 and Chaos Resistance between -100% and 90%."],
  ["Escribe una consulta antes de enviarla al Gremio.", "Write a question before sending it to The Guild."],
  ["No hay archivo .bak previo disponible para revertir.", "No previous .bak backup file is available to restore."],
  ["Error leyendo respaldo: permission denied", "Error reading backup: permission denied"],
  ["Servidor local conectado (0 modelos cargados).", "Local server connected (0 models loaded)."],
  ["SIN_DATOS (mercado vacío)", "NO_DATA (empty market)"],
  ["El contenido descomprimido no contiene `<PathOfBuilding`.", "The decompressed content does not contain `<PathOfBuilding`."],
  ["Texto de portapapeles demasiado grande.", "Clipboard text is too large."],
  ["Ítem PoB2", "PoB2 item"],
  ["Importado de PoB2", "Imported from PoB2"],
  ["Ítem del portapapeles", "Clipboard item"],
  ["Importado desde portapapeles", "Imported from clipboard"],
  ["Resumen compactado: old note", "Compacted summary: old note"],
  ["\n[contexto acotado al límite de tokens]", "\n[context trimmed to token limit]"],
  ["10.0 Ex (BAJA_LIQUIDEZ)", "10.0 Ex (LOW_LIQUIDITY)"],
  ["Borrador de filtro PoE 2 v1.0.1 listo para revisar (Show fail-safe para 2 ítems sin dato) y 1 de 3 enlaces trade2 dentro de presupuesto.", "PoE 2 v1.0.1 filter draft ready for review (Show fail-safe for 2 items without data) and 1 of 3 trade2 links within budget."],
  ["VETO (Seguridad GGG): Prohibido solicitar, leer o almacenar POESESSID.", "VETO (GGG Security): Forbidden to request, read or store POESESSID."],
  ["Ollama Local no responde en 127.0.0.1:11434 — análisis offline verificado. Misión 'filter_and_protection' (Review my resistances) -> pendiente de aprobación (vetos 0/3, Caos sin dato).", "Ollama Local is not responding at 127.0.0.1:11434 — verified offline analysis. Mission 'filter and protection' (Review my resistances) -> awaiting approval (vetoes 0/3, Chaos no data)."],
  ["Ruta upgrade_and_market (análisis offline verificado); recuperó 0 notas de El Escriba; hasta 3 reintentos del Guardián.", "Route upgrade and market (verified offline analysis); retrieved 0 notes from The Scribe; up to 3 Guardian retries."],
  ["Ruta campaign_audit (análisis offline verificado); recuperó 0 notas de El Escriba; hasta 3 reintentos del Guardián.", "Route campaign audit (verified offline analysis); retrieved 0 notes from The Scribe; up to 3 Guardian retries."],
  ["Ollama Local no responde en 127.0.0.1:11434 — análisis offline verificado. JudgeExile (, lvl 78, origen: manual) cumple caps elementales/caos observados y reservas de Spirit.", "Ollama Local is not responding at 127.0.0.1:11434 — verified offline analysis. JudgeExile (lvl 78, origin: manual) meets observed elemental/chaos caps and Spirit reserves."],
  ["Custom user prompt stays intact", "Custom user prompt stays intact"],
];
for (const [input, expected] of backendCases) {
  const actual = translateBackendText(input);
  check(actual === expected, `backend-text mismatch for ${JSON.stringify(input)}: got ${JSON.stringify(actual)}, expected ${JSON.stringify(expected)}`);
}
// Ensure translated strings do not accidentally leak Spanish accents (except user text).
for (const [input] of backendCases.slice(0, -1)) {
  const actual = translateBackendText(input);
  check(!/[áéíóúñÁÉÍÓÚÑ¿¡]/.test(actual), `backend-text left Spanish accent in ${JSON.stringify(actual)} (from ${JSON.stringify(input)})`);
}

if (fail.length) {
  console.error(`i18n check failed (${fail.length}):`);
  for (const message of fail) console.error(`  - ${message}`);
  process.exit(1);
}
console.log(
  `i18n check passed: ${Object.keys(en).length} English keys, ${jsKeys.size} t() literals, ${htmlFiles.length} HTML files, ${backendCases.length} backend-text cases, 0 duplicates.`
);
