# Open Atlas — Design System Specification

> **Estado de fuentes inspeccionadas (auditoría del repositorio):**
> Este documento consolida las dos fuentes de verdad presentes en el repositorio para evitar valores inventados o contradicciones silenciosas:
> 1. **Implementación activa ([index.html](file:///Users/fede/Dev/Projects/open-atlas/index.html) en `HEAD`, `ac3278b`) — Variante `Obsidian & Ruby Terminal`:** tema oscuro `#090809` con acento rubí (`#e11d48` / `#f43f5e`), navegación de 5 vistas (`Mago`, `Filtro`, `Mejoras`, `Overlay`, `Mercado`), trazas en lenguaje humano (`revisarPersonaje`, `consultarPrecios`, `prepararFiltro`), regla *"Una pulsación de tecla = una lectura"*, botón `Aplicar y guardar copia` y panel lateral de personaje equipado (`Svalinn`, 12 ranuras y resistencias incluyendo `caos -12%`).
> 2. **Especificación base ([MOCKUP.md](file:///Users/fede/Dev/Projects/open-atlas/MOCKUP.md) y baseline `a5304b5:index.html`) — Variante `Instrument Panel Navy`:** tema `#0B1220` con acento *Exalted Gold* (`#D4A72C`), telemetría en vivo (`RAM`, `VRAM`, `LATENCY`), patrón rayado diagonal (`.null-hatch`), `overlay-card` (Modo A) + `overlay-hud` (Modo B), `Time Machine` con banda MAD y tabla de `Arbitrage`.
>
> Cada token y componente indica explícitamente su origen (`[HEAD]` = `index.html` actual, `[INSTRUMENT]` = `MOCKUP.md` / `a5304b5:index.html`, `[DEDUCIDO]` = extendido fielmente para cubrir estados de producción faltantes en el mockup).

---

## 1. Principios de Diseño (Core Philosophy)

### 1.1 Estética "Instrument Panel" & Terminal Sobria
- **Cero ruido gamer:** Prohibidos los gradientes neón agresivos, partículas decorativas continuas, brillos de rareza saturados sobre fondos oscuros o *backdrop-blur* costosos.
- **Jerarquía por contraste de superficie y línea de 1px:** La separación entre bloques se construye mediante diferencias sutiles de luminancia (`#0B1220` → `#101C2F` → `#142238` → `#192A44` en `[INSTRUMENT]`; `#090809` → `#110d0f` → `#181114` en `[HEAD]`) y divisores de `1px solid`, no mediante elevación pesada con `box-shadow`.
- **Alta densidad legible y calma:** En `[INSTRUMENT]` conviven múltiples cuadrantes técnicos; en `[HEAD]` domina el aire tipográfico en una columna central de lectura (`max-width: 680px`) flanqueada por navegación izquierda (`168px`) y el panel del personaje (`304px`).

### 1.2 Integridad de Datos Radical (`NULL != 0`)
- **Regla inquebrantable:** Un precio ausente, ilíquido (`n < 5`) o no verificable **nunca** se coerce a `0`, ni en tablas, ni en totales de presupuesto, ni en series temporales.
- **Representación tripartita obligatoria:**
  1. **Numérica / textual:** símbolo `—`, `sin datos` (`[HEAD]`) o `— NULL` (`[INSTRUMENT]`).
  2. **Superficial / patrón:** relleno rayado diagonal en 45° (`.null-hatch` / `#nullHatch`) o borde discontinuo (`border-style: dashed`).
  3. **Temporal:** interrupción real del trazo SVG (`flush()` / `flushSeg()` al encontrar `null`), con banda vertical etiquetada (`sin datos` / `NULL`). Jamás interpolar ni caer a eje `0`.

### 1.3 Seguridad y Control Humano (*Human-in-the-loop*)
- **Propuesta vs. ejecución:** El agente nunca muta archivos `.filter` en disco de forma silenciosa. Toda edición pasa por: *Propuesta del agente* → *Validación* → *Visor de Diff (`+`/`-`/bloque `NULL`)* → *Acción explícita con respaldo `.bak`* (`Aplicar y guardar copia` / `Apply with .bak Backup`).
- **Cumplimiento PoE 2 / GGG:**
  - Lectura manual en overlays: *"Una pulsación de tecla = una lectura"* (`[HEAD]`, evitando sondeo continuo WGC).
  - Sin *auto-whisper* ni automatización de comercio (`No auto-whisper · opens official trade2 only`).
  - Aviso legal visible de forma persistente: `This product isn't affiliated with or endorsed by Grinding Gear Games in any way.`

### 1.4 Rendimiento Zero-VRAM
- **Pilas tipográficas nativas:** `ui-monospace` y `system-ui` sin fuentes web externas (0 KB de descarga, 0 ms de bloqueo de render).
- **Alineación numérica estable:** `font-variant-numeric: tabular-nums` obligatorio en toda cifra de divisa, resistencia, porcentaje, latencia, RAM/VRAM o timestamp.
- **Gráficos ligeros:** SVG inline para iconos/gráficas y `<canvas>` 2D estático para el patrón *Bayer dither* inferior (`drawDither()`, sin loop `requestAnimationFrame`). En overlays sobre el juego (`overlay-card` y `overlay-hud`), **cero `backdrop-filter: blur`** y **cero animaciones continuas** para no competir con la GPU de *Path of Exile 2*.

---

## 2. Design Tokens

### 2.1 Variables CSS `:root`

#### A. Tema Activo — `Obsidian & Ruby Terminal` (`[HEAD] index.html`)
```css
:root {
  /* Superficies */
  --bg: #090809;
  --surface: #110d0f;
  --surface-hover: #181114;

  /* Bordes y líneas */
  --line: #2a181e;
  --line-strong: #4a1e2a;

  /* Texto */
  --ink: #f3eff0;
  --ink-soft: #b8afb2;
  --ink-mute: #7c7175;

  /* Acento de marca (Rubí) */
  --ruby: #e11d48;
  --ruby-bright: #f43f5e;
  --ruby-soft: #fda4af;
  --ruby-dim: #5e1123;

  /* Semánticos adicionales presentes en :root / SVG / canvas */
  --warn: #fbbf24;
  --ruby-deep: #9f1239;              /* [HEAD] usado en drawDither() */
  --diff-add-bg: rgba(225, 29, 72, 0.11);
  --chart-gap-bg: rgba(225, 29, 72, 0.05);
  --prompt-scrim: rgba(9, 8, 9, 0.88);
  --disclaimer-scrim: rgba(9, 8, 9, 0.9);

  /* Tipografía y geometría */
  --font-mono: ui-monospace, "SF Mono", "JetBrains Mono", Menlo, Consolas, monospace;
  --font-sans: system-ui, -apple-system, "Segoe UI", sans-serif;
  --radius: 2px;
  --measure: 1320px;
}
```

#### B. Tema Instrument Panel — `Navy & Exalted Gold` (`[INSTRUMENT] MOCKUP.md / a5304b5`)
```css
:root {
  /* Superficies Navy Mate */
  --bg: #0B1220;
  --bg-deep: #070C16;
  --panel: #142238;
  --panel-alt: #101C2F;
  --panel-raised: #192A44;
  --overlay-card-bg: #0E182A;
  --overlay-card-head: #09111F;
  --grid-line: #1E2F49;

  /* Bordes */
  --line: #243754;
  --line-bright: #334C72;
  --btn-hover-bg: #1F3557;
  --btn-hover-border: #496A9B;

  /* Texto */
  --ink: #E8EEF8;
  --ink-secondary: #CBD5E1;          /* texto de resúmenes y NULL legible */
  --ink-ctx: #94A3B8;                /* contexto diff / guion NULL */
  --mute: #8FA3BF;
  --line-num: #475569;

  /* Acento Exalted Gold */
  --accent: #D4A72C;
  --accent-dim: #7A5F16;
  --accent-bright: #F2D27A;
  --accent-hover: #E3B63D;
  --accent-border: #E7BF52;

  /* Estados de datos y juego */
  --signal: #4ADE80;                 /* Fresh (<10m) / OK / Diff + */
  --signal-ink: #86EFAC;
  --signal-banner-ink: #A7F3D0;
  --stale: #EAB308;                  /* Stale (>30m) */
  --stale-ink: #FDE047;
  --lowliq: #F97316;                 /* Low liquidity / VRAM warn / Riesgo alto */
  --lowliq-ink: #FDBA74;
  --null: #64748B;                   /* NULL / Sin datos / Offline */
  --danger: #F87171;                 /* Error / Diff - */
  --danger-ink: #FCA5A5;

  /* Rarezas de ítem PoE 2 */
  --rarity-unique: #F59E0B;
  --rarity-currency: #F2D27A;
  --rarity-rare: #FDE047;
  --rarity-gem: #38BDF8;

  /* Tipografía y geometría */
  --mono: ui-monospace, "SF Mono", Menlo, Consolas, monospace;
  --sans: system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  --radius: 6px;
  --radius-sm: 4px;
  --radius-xs: 3px;
}
```

---

### 2.2 Design Tokens en Formato JSON W3C (DTCG)

```json
{
  "$schema": "https://tr.designtools.io/format/2025.10/",
  "openAtlas": {
    "color": {
      "instrumentNavy": {
        "surface": {
          "bg": { "$value": "#0B1220", "$type": "color", "$description": "[INSTRUMENT] Lienzo principal navy mate" },
          "bgDeep": { "$value": "#070C16", "$type": "color", "$description": "[INSTRUMENT] Topbar, footer y fondo de gráficas" },
          "panel": { "$value": "#142238", "$type": "color", "$description": "[INSTRUMENT] Contenedor de panel principal" },
          "panelAlt": { "$value": "#101C2F", "$type": "color", "$description": "[INSTRUMENT] Subnav, cabeceras de panel, filas de traza" },
          "panelRaised": { "$value": "#192A44", "$type": "color", "$description": "[INSTRUMENT] Botones y switch activo" },
          "overlayCard": { "$value": "#0E182A", "$type": "color", "$description": "[INSTRUMENT] Fondo opaco Modo A" },
          "overlayCardHead": { "$value": "#09111F", "$type": "color", "$description": "[INSTRUMENT] Cabecera Modo A" }
        },
        "border": {
          "default": { "$value": "#243754", "$type": "color" },
          "bright": { "$value": "#334C72", "$type": "color" },
          "grid": { "$value": "#1E2F49", "$type": "color" },
          "nullDashed": { "$value": "rgba(148, 163, 184, 0.45)", "$type": "color" }
        },
        "text": {
          "primary": { "$value": "#E8EEF8", "$type": "color" },
          "secondary": { "$value": "#CBD5E1", "$type": "color" },
          "muted": { "$value": "#8FA3BF", "$type": "color" },
          "context": { "$value": "#94A3B8", "$type": "color" },
          "lineNumber": { "$value": "#475569", "$type": "color" }
        },
        "brand": {
          "exalted": { "$value": "#D4A72C", "$type": "color", "$description": "[INSTRUMENT] Acento principal Exalted Gold" },
          "exaltedDim": { "$value": "#7A5F16", "$type": "color" },
          "exaltedBright": { "$value": "#F2D27A", "$type": "color" },
          "exaltedHover": { "$value": "#E3B63D", "$type": "color" }
        },
        "semantic": {
          "fresh": { "$value": "#4ADE80", "$type": "color" },
          "freshInk": { "$value": "#86EFAC", "$type": "color" },
          "stale": { "$value": "#EAB308", "$type": "color" },
          "staleInk": { "$value": "#FDE047", "$type": "color" },
          "lowLiq": { "$value": "#F97316", "$type": "color" },
          "lowLiqInk": { "$value": "#FDBA74", "$type": "color" },
          "null": { "$value": "#64748B", "$type": "color" },
          "danger": { "$value": "#F87171", "$type": "color" },
          "dangerInk": { "$value": "#FCA5A5", "$type": "color" },
          "diffAddBg": { "$value": "rgba(74, 222, 128, 0.09)", "$type": "color" },
          "diffDelBg": { "$value": "rgba(248, 113, 113, 0.09)", "$type": "color" },
          "madBandFill": { "$value": "rgba(212, 167, 44, 0.12)", "$type": "color" }
        },
        "rarity": {
          "unique": { "$value": "#F59E0B", "$type": "color" },
          "currency": { "$value": "#F2D27A", "$type": "color" },
          "rare": { "$value": "#FDE047", "$type": "color" },
          "gem": { "$value": "#38BDF8", "$type": "color" }
        }
      },
      "obsidianRuby": {
        "surface": {
          "bg": { "$value": "#090809", "$type": "color", "$description": "[HEAD] Lienzo obsidiana mate" },
          "surface": { "$value": "#110d0f", "$type": "color", "$description": "[HEAD] Ranuras de equipo y botones secundarios" },
          "surfaceHover": { "$value": "#181114", "$type": "color", "$description": "[HEAD] Hover de ranuras" }
        },
        "border": {
          "default": { "$value": "#2a181e", "$type": "color" },
          "strong": { "$value": "#4a1e2a", "$type": "color" }
        },
        "text": {
          "primary": { "$value": "#f3eff0", "$type": "color" },
          "soft": { "$value": "#b8afb2", "$type": "color" },
          "muted": { "$value": "#7c7175", "$type": "color" }
        },
        "brand": {
          "ruby": { "$value": "#e11d48", "$type": "color", "$description": "[HEAD] Rubí primario" },
          "rubyBright": { "$value": "#f43f5e", "$type": "color", "$description": "[HEAD] Rubí activo / foco / texto de enlace" },
          "rubySoft": { "$value": "#fda4af", "$type": "color", "$description": "[HEAD] Rubí suave para texto resaltado y diff +" },
          "rubyDim": { "$value": "#5e1123", "$type": "color", "$description": "[HEAD] Rubí atenuado para inactivos y bordes" },
          "rubyDeep": { "$value": "#9f1239", "$type": "color", "$description": "[HEAD] Usado en banda superior del Bayer dither" }
        },
        "semantic": {
          "warn": { "$value": "#fbbf24", "$type": "color" },
          "diffAddBg": { "$value": "rgba(225, 29, 72, 0.11)", "$type": "color" },
          "chartGapBg": { "$value": "rgba(225, 29, 72, 0.05)", "$type": "color" },
          "resLow": { "$value": "#f43f5e", "$type": "color", "$description": "[HEAD] Resistencia bajo cap o negativa (ej. frío 51%, caos -12%)" },
          "resCap": { "$value": "#f3eff0", "$type": "color", "$description": "[HEAD] Resistencia en cap (ej. fuego 75%, rayo 76%)" },
          "resOkAlt": { "$value": "#4ADE80", "$type": "color", "$description": "[INSTRUMENT] Resistencia en cap" },
          "resWarnAlt": { "$value": "#F97316", "$type": "color", "$description": "[INSTRUMENT] Resistencia bajo cap o negativa" }
        }
      }
    },
    "typography": {
      "fontFamily": {
        "mono": { "$value": ["ui-monospace", "SF Mono", "JetBrains Mono", "Menlo", "Consolas", "monospace"], "$type": "fontFamily" },
        "sans": { "$value": ["system-ui", "-apple-system", "Segoe UI", "Roboto", "sans-serif"], "$type": "fontFamily" }
      },
      "fontSize": {
        "micro": { "$value": "9px", "$type": "dimension", "$description": "[INSTRUMENT] Etiquetas de SVG / rareza / badges" },
        "label": { "$value": "10px", "$type": "dimension", "$description": "[HEAD/INSTRUMENT] Etiquetas de ranura, telemetría y labels uppercase" },
        "xs": { "$value": "11px", "$type": "dimension", "$description": "[HEAD/INSTRUMENT] Disclaimer GGG, valores de ranura, tabla compacta" },
        "sm": { "$value": "12px", "$type": "dimension", "$description": "[HEAD/INSTRUMENT] Detalle de equipo, subtítulos, resúmenes" },
        "base": { "$value": "13px", "$type": "dimension", "$description": "[INSTRUMENT] Base body / [HEAD] botones y enlaces" },
        "md": { "$value": "14px", "$type": "dimension", "$description": "[HEAD] Base body monoespaciado y navegación" },
        "prose": { "$value": "14.5px", "$type": "dimension", "$description": "[HEAD] Respuesta principal del Mago" },
        "kpi": { "$value": "18px", "$type": "dimension", "$description": "[INSTRUMENT] Stat tiles de Time Machine y Audit" },
        "heroPrice": { "$value": "28px", "$type": "dimension", "$description": "[HEAD] Precio destacado en overlay-preview" }
      },
      "lineHeight": {
        "tight": { "$value": 1.25, "$type": "number" },
        "compact": { "$value": 1.45, "$type": "number", "$description": "[INSTRUMENT] body" },
        "code": { "$value": 1.55, "$type": "number", "$description": "[INSTRUMENT] diff-box" },
        "relaxed": { "$value": 1.65, "$type": "number", "$description": "[HEAD] body" },
        "prose": { "$value": 1.7, "$type": "number", "$description": "[HEAD] reply-text" }
      }
    },
    "spacing": {
      "2xs": { "$value": "2px", "$type": "dimension" },
      "xs": { "$value": "4px", "$type": "dimension" },
      "sm": { "$value": "6px", "$type": "dimension" },
      "md": { "$value": "8px", "$type": "dimension" },
      "base": { "$value": "10px", "$type": "dimension" },
      "lg": { "$value": "12px", "$type": "dimension" },
      "xl": { "$value": "14px", "$type": "dimension" },
      "2xl": { "$value": "16px", "$type": "dimension" },
      "3xl": { "$value": "20px", "$type": "dimension" },
      "4xl": { "$value": "28px", "$type": "dimension" },
      "section": { "$value": "40px", "$type": "dimension", "$description": "[HEAD] gap entre columnas del shell" }
    },
    "borderRadius": {
      "sharp": { "$value": "2px", "$type": "dimension", "$description": "[HEAD] Terminal Obsidian & Ruby" },
      "badge": { "$value": "3px", "$type": "dimension", "$description": "[INSTRUMENT] Badges y HUD pills" },
      "control": { "$value": "4px", "$type": "dimension", "$description": "[INSTRUMENT] Inputs, celdas y trazas" },
      "panel": { "$value": "6px", "$type": "dimension", "$description": "[INSTRUMENT] Paneles y botones" },
      "pill": { "$value": "99px", "$type": "dimension", "$description": "[INSTRUMENT] Progress track y score bar" }
    }
  }
}
```

---

### 2.3 Tipografía y Regla Numérica Tabular

| Rol | Pila | Tamaño | Peso | Tracking / Caso | Uso |
| :--- | :--- | :--- | :--- | :--- | :--- |
| **Prosa / UI Principal (`[HEAD]`)** | `--font-mono` | `14px`–`14.5px` | `400` / `600` | normal | Navegación, respuestas del Mago, prompt y tablas. |
| **UI Densa (`[INSTRUMENT]`)** | `--sans` | `13px` | `400` / `600` | normal | Descripciones y cuerpo de paneles. |
| **Etiquetas de Instrumento (`[INSTRUMENT]`)** | `--mono` | `10px` | `600` | `0.09em`, `uppercase` | Cabeceras `.label`, encabezados `th`. |
| **Números / Precios / Telemetría** | `--font-mono` / `--mono` | `10px`–`28px` | `600`–`700` | `tabular-nums` | `.num`, `.doll-res`, `.overlay-price`, `.budget-inline`, `.oc-curr .val`, `.telemetry-bar`. |

**Regla obligatoria de alineación tabular:**
```css
.tabular,
.num,
.doll-res,
.overlay-price,
.item-pick .price,
.oc-curr .val,
.hud-pill,
.stat-val,
.budget-inline,
.telemetry-bar {
  font-variant-numeric: tabular-nums;
}
```

---

### 2.4 Espaciado, Radios, Bordes y Elevación

- **Escala espacial observada:**
  - Micro-gaps internos: `4px` (`.res-grid`), `6px` (`.doll-res`, `.oc-price-grid`, `.diff-list`), `8px` (`.doll-grid`, `.tool-steps`, `.trace-list`).
  - Padding de contenedores: `8px 6px` (`.gear-slot`), `9px 12px` (`.panel-head`), `12px` (`.panel-body`), `10px 16px` (`[INSTRUMENT]` `.topbar`), `22px 28px 12px` (`[HEAD]` `.topbar`).
  - Separación estructural en `[HEAD]`: `grid-template-columns: 168px minmax(0, 1fr) 304px; gap: 40px; max-width: 1320px`.
- **Elevación (Sin `box-shadow` difusos):**
  - El sistema **no usa sombras proyectadas** (`drop-shadow`). La profundidad se comunica estrictamente por **contraste de superficie** (`--bg-deep` < `--bg` < `--panel-alt` < `--panel` < `--panel-raised`) y **grosor/contraste de borde** (`1px solid var(--line)` → `var(--line-strong)` / `var(--ruby)` / `var(--accent)`).
  - Única excepción de borde direccional de énfasis: `border-top: 2px solid var(--accent)` en `.overlay-card` y `border-left: 3px solid <estado>` en `.trace-step` y `.hud-toast`.

---

### 2.5 Patrones y Texturas CSS / SVG / Canvas

#### 1. Patrón Rayado Diagonal (*Hatched Slate*) para `NULL` (`[INSTRUMENT]`)
Usado en celdas `.null-hatch`, filas de arbitraje excluidas y líneas `.diff-null`:
```css
.null-hatch {
  background-image: repeating-linear-gradient(
    -45deg,
    rgba(100, 116, 139, 0.14),
    rgba(100, 116, 139, 0.14) 5px,
    rgba(15, 23, 42, 0.35) 5px,
    rgba(15, 23, 42, 0.35) 10px
  );
  border: 1px dashed rgba(148, 163, 184, 0.45) !important;
  color: #CBD5E1;
}
```
Variante SVG `<defs>` para columnas verticales `NULL` en *Time Machine*:
```xml
<pattern id="nullHatch" width="8" height="8" patternTransform="rotate(45)" patternUnits="userSpaceOnUse">
  <line x1="0" y1="0" x2="0" y2="8" stroke="rgba(148,163,184,0.28)" stroke-width="3" />
</pattern>
```

#### 2. Banda `sin datos` en `[HEAD]`
En la variante `Obsidian & Ruby`, el bloque ausente usa borde discontinuo y tinte rubí al 5%:
```css
/* HTML SVG rect en drawChart() */
fill="rgba(225,29,72,0.05)" stroke="#4a1e2a" stroke-dasharray="4 4"

/* Bloque diff NULL */
.diff-null {
  color: var(--ink-soft);
  border-left: 2px dashed var(--ink-mute);
  padding-left: 10px;
}
```

#### 3. Suelo Halftone / *Bayer Dither 4×4* (`[HEAD]`)
Canvas fijo en la parte inferior (`height: 150px` desktop, `92px` móvil, `z-index: 1`, `pointer-events: none`), con celda de `6px` (`4×4` matriz Bayer), densidad `Math.pow(t, 2.35) * 0.92` + modulación senoidal, escalado por `window.devicePixelRatio || 1`, usando `#9f1239`, `#e11d48` y `#f43f5e`.

---

## 3. Componentes Core y Anatomía

### 3.1 Shell de Navegación y Top Bar

| Subcomponente | Variante `[HEAD]` (`index.html`) | Variante `[INSTRUMENT]` (`a5304b5`) |
| :--- | :--- | :--- |
| **Top Bar (`.topbar`)** | Izquierda: marca `open atlas` + `.mode-inline` (`local` / `nube`). Derecha: `.league-tag` (`Svalinn · nivel 78 · gratis en tu PC` / `nube ($4.82 · sin usar tu GPU)`). | Izquierda: `.brand-mark` SVG romboidal + `OPEN ATLAS`. Derecha: `.chip` Liga/Personaje, `.mode-switch` (`Local Qwen · $0` / `Cloud Credits · $4.82`) y `.health-strip` con puntos de estado de adaptadores. |
| **Navegación principal** | `.sidebar` vertical izquierda (`168px`) con `.nav-btn` + indicador cuadrado `.sq` (`10×10px`) para: **Mago**, **Filtro**, **Mejoras**, **Overlay**, **Mercado**. En `<= 780px` pasa a fila horizontal con `flex-wrap: wrap`. | `.subnav` horizontal con `.tabs` (`Cowork Studio`, `Overlays A/B`, `Time Machine`, `Arbitrage`) + `.budget-inline` (`RAM`, `VRAM`, `LATENCY`, `INTEGRITY NULL != 0`). |
| **Telemetría / Footer** | Sin barra técnica de telemetría (resumido en `.league-tag`). Solo `.prompt-wrap` inferior + `.ggg-disclaimer` persistente. | `.telemetry-bar` inferior: `TRAY 31 MB RAM`, `SQLITE WAL Batch 10s`, `TOKEN BUCKET 64% / 80% cap`, `MODE B CYCLE 118 ms (P95)`, `PROVIDER`. |

**Estados del selector de modo e ítems de navegación:**
- `default`: texto apagado (`--ink-mute`), borde inferior transparente (`.mode-link`) o cuadrado `--ruby-dim` (`.nav-btn .sq`).
- `hover`: texto `--ink`, cuadrado cambia a `--ruby-bright`.
- `active`: texto `--ruby-bright` + borde inferior `--ruby` (`[HEAD]`), o `--panel-raised` + texto `--accent` + `inset 0 0 0 1px rgba(212,167,44,0.55)` (`[INSTRUMENT]`).
- `focus-visible`: `outline: 2px solid var(--ruby-bright); outline-offset: 2px` (`[HEAD]`) / `outline: 2px solid var(--accent)` (`[INSTRUMENT]`).
- `disabled` **`[DEDUCIDO]`**: `opacity: 0.45; cursor: not-allowed; pointer-events: none` cuando un proveedor local (Ollama) o cuenta no está disponible.

---

### 3.2 Tarjetas de Producto / Divisa y Overlays (`overlay-card` y `overlay-hud`)

#### A. Modo A — Tarjeta Instantánea (`.overlay-card` / `.overlay-preview`)
- **Principio operativo:** *"Una pulsación de tecla = una lectura"* (`[HEAD]`), cache `<10 ms`, sin *blur*.
- **Anatomía (`[INSTRUMENT]` `.overlay-card`):**
  1. **`.oc-head`**: Nombre del ítem (`.oc-title`), base/ilvl (`.oc-base`) y badge de frescura/estado (`FRESH 3m`, `STALE 42m`, `— NULL`).
  2. **`.oc-price-grid`**: Grid de 3 columnas (`EX`, `CH`, `DIV`) en `--mono` `14px` `tabular-nums`. La divisa principal resalta en `--accent`. Si el dato es nulo, muestra `—`.
  3. **`.oc-meta`**: Variación 24h, tamaño de muestra (`n=...`) y fuente (`poe.ninja`, `poe2scout`, etc.).
  4. **`.oc-affixes`**: Expandible únicamente cuando `.overlay-card` tiene clase `.pinned`.
  5. **`.oc-actions`**: `Pin/Unpin` (secundario) + `Send to Cowork` (`btn-primary`).
- **Anatomía simplificada (`[HEAD]` `.overlay-preview` + `.item-picks`):**
  - Selector de 2 columnas (`.item-picks`), borde superior `1px solid var(--ruby)`, tipo (`.league-tag`), precio hero `28px` (`.overlay-price`, mutado a `--ink-mute` con `.is-null`), metadata en texto natural y botones `Preguntar al mago` + `Ver historial`.

#### B. Modo B — Click-Through HUD (`.hud-pill` y `.hud-toast`)
- **Anatomía:**
  - `.hud-pill`: píldora fija en esquina superior derecha del slot (`top: 6px; right: 6px`), fondo opaco `#0B1220`, `font-size: 9.5px`, `tabular-nums`, `pointer-events: none`.
  - `.hud-toast`: banner pasivo superior derecho (`max-width: 260px`), `border-left: 3px solid var(--accent)`, `pointer-events: none`.
- **Variantes de estado:**
  - `fresh`: borde `--signal` (`#4ADE80`), texto `--ink`.
  - `stale`: borde `--stale` (`#EAB308`), texto `#FDE047`.
  - `lowliq`: borde `--lowliq` (`#F97316`), texto `#FDBA74`.
  - `null`: `border: 1px dashed var(--null)`, texto `#CBD5E1` (`— NULL`).
  - `hidden` (HUD OFF): `display: none` cuando el contenedor no tiene `.hud-on`.

---

### 3.3 Trazas de Agente (Rust Harness Trace)

- **Variante simplificada (`[HEAD]` `.tool-steps`):**
  - Lista vertical limpia sin cajas (`gap: 8px`).
  - Cada `.tool-step` consta de: cuadrado indicador (`10×10px`, `.sq-solid` o `.sq-null`), nombre de herramienta (`revisarPersonaje`, `consultarPrecios`, `prepararFiltro`) en `--ruby-bright`, y resumen inline `.note` en `--ink-mute` (`hielo 51%, caos -12%`, `1 objeto sin datos`, `copia lista`).
  - Cursor final `.cursor-line` con bloque parpadeante `.cursor-block` (`9×18px`, `animation: blink 1.1s steps(1, end) infinite`, respetando `prefers-reduced-motion`).
- **Variante técnica (`[INSTRUMENT]` `.trace-list` / `.trace-step`):**
  - Cabecera de panel con proveedor (`LOCAL QWEN 14B` vs `CLOUD GATEWAY · 0 VRAM`), `.step-progress` (`4 / 4`) y tarjetas de paso con `border-left: 3px solid`:
    - `default / done`: `--signal` (`#4ADE80`)
    - `running`: `--accent` (`#D4A72C`)
    - `has-null`: `--null` (`#64748B`)
    - `pending`: `opacity: 0.35; border-left-color: var(--line-bright)`
  - Contiene `.trace-head` (herramienta + duración + badge), `.trace-summary` y bloque colapsable/compacto `.trace-json`.

---

### 3.4 Visor de Diff de Filtros (`.filter`)

- **Anatomía (`[HEAD]` `.diff-list` / `[INSTRUMENT]` `.diff-box`):**
  - Banner de estado/seguridad previo: aviso humano (`"Tu archivo original no se toca hasta que lo apruebes"` / `.validation-banner` `"Syntax & shadow check passed"`).
  - Contenedor monoespaciado con `overflow-x: auto` y líneas `white-space: pre`. En `[INSTRUMENT]` incluye número de línea `.ln` (`min-width: 24px`, `user-select: none`).
- **Sintaxis visual de bloques:**
  - **Eliminado (`-`, `.diff-del`):** `[HEAD]` texto `--ink-mute` con `text-decoration: line-through`; `[INSTRUMENT]` fondo `rgba(248,113,113,0.09)` + texto `#FCA5A5`.
  - **Añadido (`+`, `.diff-add`):** `[HEAD]` fondo `rgba(225,29,72,0.11)` + texto `--ruby-soft`; `[INSTRUMENT]` fondo `rgba(74,222,128,0.09)` + texto `#86EFAC`. Incluye comentarios inline de paridad (`# 118.4 exalted`).
  - **Bloque `NULL` (`.diff-null`):** `[HEAD]` borde izquierdo `2px dashed var(--ink-mute)` (`Kaom's Heart se mantiene visible # sin datos hoy`); `[INSTRUMENT]` textura `.null-hatch` completa en la fila.
- **Botón transaccional y estado aplicado:**
  - `default`: `.btn-primary` (`Aplicar y guardar copia` / `Apply with .bak Backup`).
  - `applied`: transiciona a `.btn-done` (`[HEAD]`, texto `Aplicado con copia`) o `.btn-applied` (`[INSTRUMENT]`), deshabilita re-envío (`if (filterApplied) return`) y actualiza la nota de respaldo (`.bak`).

---

### 3.5 Tablas de Equipamiento / Mejoras y Arbitraje

- **Tabla de Mejoras (`[HEAD]` `.clean-table`):**
  - Sin fondos alternos ni bordes verticales; solo `border-bottom: 1px solid var(--line)`.
  - Columnas: `Objeto`, `Qué resuelve`, `Precio` (`.num` alineado a derecha con `tabular-nums`), `Buscar` (botón `.text-link` `ver`).
  - **Fila `NULL` (`Oblivion Spine`):** prefijo visual `.sq-null` (`border: 1px dashed var(--ink-mute)`), descripción `sin datos suficientes` en `--ink-mute`, precio `—` y acción `manual`. Excluida explícitamente del total calculado (`Total estimado: 32.5 exalted de 40 disponibles`).
- **Tabla de Arbitraje (`[INSTRUMENT]` `.data-table`):**
  - Columnas: `Route`, `Type`, `Gross`, `Gold Fee`, `Net %`, `Score` (`.score-bar` `68×6px` + valor numérico), `State` (badge).
  - **Filas excluidas (`score === 0`):** reciben la clase `.null-hatch` en toda la fila `<tr>`, valores `—` en lugar de `0%`, y badge específico del motivo de exclusión (`EXCL. n=2` en `lowliq`, `EXCL. STALE` en `stale`, `EXCL. NULL` en `null`).

---

### 3.6 Gráficas de Historial (`Mercado` / `Time Machine`)

- **Anatomía SVG:**
  - Contenedor fluido (`viewBox="0 0 680 210"` en `[HEAD]`, `920 280` en `[INSTRUMENT]`), grilla horizontal sutil (`1px`, `#2a181e` / `#1E2F49`) y etiquetas de eje en `ui-monospace` `10px`–`11px`.
  - **Comportamiento ante `NULL`:**
    1. El algoritmo itera punto por punto y cierra (`flush` / `flushSeg`) la ruta `<path>` al encontrar `null`, reabriendo un nuevo `<path>` tras el hueco. **Nunca** traza segmentos hacia `0` ni puentea dos lecturas separadas por un hueco.
    2. Cada intervalo contiguo de valores `null` dibuja un `<rect>` vertical desde `padT` hasta `padT + plotH` con borde discontinuo y etiqueta centrada `sin datos` (`[HEAD]`) o `NULL` sobre relleno `url(#nullHatch)` (`[INSTRUMENT]`).
  - **Banda MAD (`[INSTRUMENT]`):** `<polygon>` con relleno `rgba(212,167,44,0.12)` alrededor de la mediana, activable mediante `MAD Band: ON/OFF`.
  - **Controles de serie:** selector de ítem (`Divine Orb`, `Kaom's Heart`, `Astramentis`) y conmutador de unidad (`EX` / `CH` / `DIV`) en `[INSTRUMENT]`.

---

### 3.7 Panel de Personaje, Paper-Doll y Resistencias

- **Anatomía (`[HEAD]` `.char-panel` / `.char-card`):**
  - Columna derecha (`304px`) con separador `border-left: 1px solid var(--line)` (en `<= 1080px` pasa debajo de la columna central con `border-top` y `max-width: 440px`).
  - **Cabecera (`.char-head`):** monograma/avatar cuadrado `.char-mini` (`44×44px`, borde `--ruby`), nombre (`Svalinn`), nivel + ascendencia (`Nivel 78 Invoker`) y liga (`Dawn of the Hunt`).
  - **Silueta de 12 ranuras (`.doll-grid`):** `grid-template-columns: repeat(3, minmax(0, 1fr)); gap: 8px`.
    - Variantes de `.gear-slot`:
      - `default`: fondo `--surface`, borde `--line`, etiqueta `.slot-k` (`10px`) + nombre `.slot-v` (`11px`).
      - `.tall`: `min-height: 76px` para arma, mano secundaria y pechera.
      - `.empty`: `border-style: dashed`, texto `--ink-mute` (ranura vacía o sin precio hoy).
      - `.warn`: `border-color: var(--ruby)`, texto `--ruby-soft` (dato antiguo o prioridad de mejora).
      - `.selected`: `border-color: var(--ruby-bright)` (sincronizada con `.doll-detail`).
  - **Panel de resistencias (`.doll-res` / `[INSTRUMENT]` `.res-grid`):**
    - 4 columnas (`fuego`, `frío`, `rayo`, `caos`) en `tabular-nums`.
    - Resistencia en cap (`fuego 75%`, `rayo 76%`): valor en `--ink` (`[HEAD]`) o `.ok` `--signal` (`[INSTRUMENT]`).
    - Resistencia insuficiente o negativa (`frío 51%`, `caos -12%`): clase `.low` (`--ruby-bright` en `[HEAD]`) o `.warn` (`--lowliq` en `[INSTRUMENT]`). **Siempre** conserva el signo `-` explícito en valores negativos.
  - **Detalle de ranura (`.doll-detail`) y enlace OAuth (`.oauth-row`):**
    - Muestra modificadores de la pieza seleccionada y acción contextual `preguntar al mago sobre esto`.
    - Estado de cuenta opt-in: alterna `modo local (sin cuenta)` ↔ `GGG OAuth · equipo sincronizado` (`conectar GGG` / `desconectar`), respetando que PoE 2 no expone Stash Tabs por API oficial.

---

### 3.8 Matriz de Estados Globales (`default` → `loading`)

| Estado | Implementación existente (`[HEAD]` / `[INSTRUMENT]`) | Regla faltante / `[DEDUCIDO]` para Tauri v2 |
| :--- | :--- | :--- |
| `default` | Superficie base + borde `--line` | — |
| `hover` | `--surface-hover` + `--line-strong` (`[HEAD]`) / `#1F3557` (`[INSTRUMENT]`) | — |
| `active` / `selected` | Borde `--ruby-bright` o `--accent`, texto brillante | Añadir `aria-current="page"` en nav y `aria-pressed` en toggles |
| `disabled` | Solo botón aplicado (`.btn-done`, `cursor: default`) | `[DEDUCIDO]` `opacity: 0.45; cursor: not-allowed; pointer-events: none` |
| `null` | `—`, `sin datos`, `.sq-null`, `.null-hatch`, corte en SVG | Obligatorio en todo snapshot sin ofertas verificables |
| `stale` | `.warn` (`[HEAD]`), `.badge-stale` `#EAB308` (`[INSTRUMENT]`) | Mostrar edad exacta (`42m`, `>30m`) junto al color |
| `loading` | `.trace-step.running` + `.progress-fill` (`[INSTRUMENT]`) | `[DEDUCIDO]` En `[HEAD]` usar `.tool-step` con texto `--ink-soft` y prefijo textual `...`, sin spinners GPU |

---

## 4. Guías de Uso, Accesibilidad y Contraste

### 4.1 Auditoría de Contraste WCAG 2.1 (Valores Calculados)

#### Sobre fondo `Instrument Panel Navy` (`#0B1220`)
| Par de colores | Ratio | WCAG AA (4.5:1) | WCAG AAA (7:1) | Veredicto / Acción |
| :--- | :--- | :--- | :--- | :--- |
| `#E8EEF8` (`--ink`) sobre `#0B1220` | **16.06:1** | Cumple | Cumple | Texto principal óptimo. |
| `#CBD5E1` (`secondary / NULL text`) sobre `#0B1220` | **12.61:1** | Cumple | Cumple | Usar siempre para texto dentro de `.null-hatch`. |
| `#8FA3BF` (`--mute`) sobre `#0B1220` | **7.27:1** | Cumple | Cumple | Cumple incluso en texto secundario. |
| `#D4A72C` (`--accent`) sobre `#0B1220` | **8.35:1** | Cumple | Cumple | Apto para texto, iconos y precios clave. |
| `#0B1220` sobre `#D4A72C` (`.btn-primary`) | **8.35:1** | Cumple | Cumple | Texto oscuro sobre dorado Exalted. |
| `#4ADE80` (`--signal`) sobre `#0B1220` | **10.74:1** | Cumple | Cumple | Estado `FRESH` y `OK`. |
| `#EAB308` (`--stale`) sobre `#0B1220` | **9.76:1** | Cumple | Cumple | Estado `STALE`. |
| `#F97316` (`--lowliq`) sobre `#0B1220` | **6.68:1** | Cumple | AA+ | Estado `LOW LIQ` / alerta Caos. |
| `#F87171` (`--danger`) sobre `#0B1220` | **6.77:1** | Cumple | AA+ | Errores / eliminaciones diff. |
| `#64748B` (`--null`) sobre `#0B1220` | **3.93:1** | **Falla texto normal** | Falla | **Solo usar para bordes/puntos/rayado**; texto siempre en `#CBD5E1`. |
| `#8FA3BF` sobre `#142238` (`--panel`) | **6.20:1** | Cumple | AA+ | Etiquetas sobre panel. |

#### Sobre fondo `Obsidian & Ruby` (`#090809`)
| Par de colores | Ratio | WCAG AA (4.5:1) | Veredicto / Remediación `[DEDUCIDO]` |
| :--- | :--- | :--- | :--- |
| `#F3EFF0` (`--ink`) sobre `#090809` | **17.53:1** | Cumple (AAA) | Texto principal. |
| `#B8AFB2` (`--ink-soft`) sobre `#090809` | **9.34:1** | Cumple (AAA) | Prosa y detalles de equipo. |
| `#FDA4AF` (`--ruby-soft`) sobre `#090809` | **10.57:1** | Cumple (AAA) | Resaltados y `.diff-add`. |
| `#F43F5E` (`--ruby-bright`) sobre `#090809` | **5.45:1** | Cumple (AA) | Activos, enlaces y resistencias bajas. |
| `#7C7175` (`--ink-mute`) sobre `#090809` | **4.26:1** | **Justo bajo 4.5:1** | Subir a `#8B7F83` (`>= 4.9:1`) en producción para etiquetas pequeñas (`10px`–`12px`). |
| `#F3EFF0` sobre `#E11D48` (`.btn-primary`) | **4.12:1** | **Solo AA Large (3:1)** | Oscurecer relleno de botón primario a `#BE123C` (`#F3EFF0` sobre `#BE123C` ≈ `5.3:1`) o usar texto `#090809` sobre `#F43F5E`. |

### 4.2 Redundancia No Cromática (Daltonismo y Lectura Rápida)
Nunca comunicar un estado exclusivamente por color:
1. **Datos ausentes (`NULL`):** borde `dashed` (`.sq-null`, `.gear-slot.empty`, `.diff-null`), textura diagonal `.null-hatch` y texto explícito (`—`, `sin datos`, `— NULL`, `EXCL. NULL`).
2. **Diff de filtro:** prefijos `+` y `-` + `text-decoration: line-through` en líneas eliminadas.
3. **Frescura y liquidez:** prefijos textuales y edad (`FRESH 3m`, `STALE 42m`, `n=2`, `42m`).
4. **Resistencias:** etiqueta de elemento + porcentaje con signo (`caos -12%`), además de clase `.low` / `.warn`.
5. **Movimiento reducido:** `@media (prefers-reduced-motion: reduce)` detiene la animación `.cursor-block` dejándola fija en `opacity: 1` y desactiva transiciones.

---

### 4.3 Reglas de Uso (*Do's & Don'ts*)

| Haz esto (**Do**) | Evita esto (**Don't**) |
| :--- | :--- |
| Usa `NULL` / `—` / `sin datos` y corta la línea SVG cuando falten ofertas. | Nunca muestres `0 ex` ni conectes líneas de gráfica cruzando ventanas sin datos. |
| Aplica `tabular-nums` en cualquier precio, resistencia, ratio, latencia o tabla. | Nunca renderices columnas numéricas con dígitos proporcionales que bailen al actualizarse. |
| Exige vista previa de `diff` y copia `.bak` antes de sobrescribir un `.filter`. | Nunca apliques cambios al filtro de botín automáticamente sin confirmación humana. |
| Mantén overlays opacos (`overlay-card` / `hud-pill`), compactos y por pulsación manual. | Nunca agregues `backdrop-filter: blur()`, polling WGC continuo ni animaciones infinitas sobre el juego. |
| Reutiliza tokens de `:root` (ya sea la paleta `Obsidian & Ruby` de `HEAD` o `Instrument Panel Navy` de `MOCKUP.md` sin mezclarlas en una misma vista). | Nunca mezcles acentos `#D4A72C` y `#e11d48` o tarjetas con `box-shadow` pesados dentro de la variante minimalista `HEAD`. |
| Muestra siempre el aviso legal de GGG y limita el alcance PoE 2 a datos permitidos (`account:characters`, sin asumir Stash Tabs API). | Nunca prometas lectura oficial del alijo (*Stash Tabs*) de PoE 2 ni automatices mensajes en `trade2`. |
