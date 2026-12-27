# Open Atlas — Mockup

## The idea
A single Tauri v2 + System Tray desktop companion for *Path of Exile 2* that unifies a local Rust agentic workspace (`cowork-studio`), a zero-VRAM instant market card (`overlay-card`, Mode A), and an opt-in click-through HUD (`overlay-hud`, Mode B WGC/OCR) — all governed by strict `NULL != 0` data integrity and human-in-the-loop `.filter` staging, validation, diff, and `.bak` atomic apply.

## The question
Does flipping between a zero-VRAM overlay card, a click-through HUD, and a live Cowork studio with an honest `NULL != 0` filter diff feel like one calm, trustworthy Path of Exile 2 companion?

## Verdict
**holds** — Using one disciplined Instrument Panel shell (matte `#0B1220` navy, Exalted gold accent, tabular monospace numbers, and hatched slate cells wherever data is `NULL`) makes switching between the overlay, the Rust agent trace, the Time Machine gaps, and the `.filter` diff feel genuinely unified and trustworthy instead of a pile of separate tools.

## Run command
```bash
open index.html
```
(No install, no server, no build step.)

## Three things to check
1. **The key moment (Overlay A → Cowork → `.filter` apply):** Open **Overlays A/B**, select **Kaom's Heart** (`— NULL`), click **Send to Cowork**, watch the 4-step Rust harness trace animate with the `NULL != 0` envelope, and click **Apply with .bak Backup**.
2. **Zero-VRAM vs Local GPU toggle:** Flip **Local Qwen · $0** ↔ **Cloud Credits · $4.82** in the top bar and watch RAM, VRAM (`+6.2 GB` vs `0 MB Game Safe`), latency, and the harness provider badge update live.
3. **Radical `NULL != 0` honesty:** Open **Time Machine** and switch between **Divine Orb** and **Kaom's Heart** (or toggle `EX` / `CH` / `DIV` and **MAD Band**) to see hatched vertical `NULL` breaks that never drop to zero; then check **Arbitrage** to see `n=2`, `STALE`, and `NULL` legs excluded before scoring.

## What is fake
- Market prices, `CurrencyRateSnapshot` parities, `Arbitrage` routes, `Gold fee` deductions, and `Signal Audit` stats are hard-coded sample arrays.
- The 4-step Rust agentic harness trace and `Client.txt` session summary are simulated with timed DOM updates.
- `.filter` validation, diff rendering, and **Apply with .bak Backup** only mutate in-memory UI state; no filesystem writes occur.
- `overlay-card` and `overlay-hud` are rendered inside a simulated dark PoE 2 stash canvas instead of real Win32 `WS_EX_NOACTIVATE` / `WS_EX_TRANSPARENT` windows or WGC/OCR capture.
- LLM mode switching updates telemetry readouts only; no requests hit Ollama or a Cloud Credits Gateway.

## Replace before building properly
- **Borrowed art / logos / fonts:** None. All icons (compass mark, item diamonds) are bespoke inline SVGs; fonts use system stacks (`ui-monospace` + `system-ui`).
- **Before shipping:** Replace simulated arrays with real Rust Capa 1 adapters (`poe.ninja`, `poe2scout`, GGG Currency Exchange, manual `trade2`), dynamic 80% token bucket rate limiter, SQLite WAL persistence with append-only `NULL != 0` snapshots, real Win32 overlay windows (`tauri-plugin-*` / Win32 FFI), passive `Client.txt` tailing, WGC/OCR closed-dictionary pipeline, transactional `.filter`/`.bak` NTFS writer, and the single Rust agentic loop targeting Ollama / LM Studio and the stateless Cloud LLM Credits Gateway.

## Build it properly
```text
/100x Build Open Atlas from <path-to-architecture-spec>/open_atlas_arquitectura_t_cnica_v3.md as a single Tauri v2 + Rust binary (no sidecars) with System Tray: implement Phase 1 first (poe.ninja, poe2scout, and GGG Currency Exchange adapters with an 80% dynamic Token Bucket, Circuit Breaker, triple-currency normalization, strict NULL != 0 SQLite WAL schema, and read-only Client.txt watcher), then Phase 2 (the single Rust agentic harness with coarse deterministic tools, Win32 WS_EX_NOACTIVATE overlay-card with Send to Cowork IPC, destroyable cowork-studio split-pane UI using the Instrument Panel look from this mockup, local Qwen via Ollama/LM Studio, and transactional .filter staging/validation/diff/.bak atomic apply).
```
