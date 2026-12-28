# Open Atlas — El Gremio (v0.1.0, Tauri v2 + Rust Workspace)

**Open Atlas** is a single-binary **pure-Rust** desktop companion for *Path of Exile 2* (v1.0.1 *Conquerors of Wraeclast*) with zero Node or Python backend sidecars.

## Architecture (8-Member Cargo Workspace)

- **`crates/atlas-core`**: Shared domain models, `AtlasError`, *La Biblioteca* verified PoE 2 v1.0.1 facts (`docs/db.md`), pure event-sourced `MissionProjection`, platform `.filter` validation & atomic `.bak` rename, and `POESESSID` / URL-origin security invariants.
- **`crates/atlas-auth`**: Two-plane auth boundary (optional Clerk desktop handoff & disabled-by-default GGG OAuth 2.1 Public Client + PKCE `S256`) and OS-backed `SecretVault` (macOS Keychain / Windows Credential Manager, plus `InMemoryVault` for tests and headless CI).
- **`crates/atlas-ingest`**: Dynamic 80% Token Bucket (`X-Rate-Limit-*`), per-source Circuit Breaker, triple-currency normalization (`Exalted`, `Chaos`, `Divine`) with trimmed median and strict `NULL != 0` integrity, `poe.ninja` PoE 2 Exchange reader, PoB2 Base64+zlib/XML & clipboard importer (`source_origin` preserved), and read-only `Client.txt` tail parser (64 KiB cap).
- **`crates/atlas-storage`**: SQLite WAL (`rusqlite` bundled) behind a bounded `mpsc` writer actor with `spawn_blocking` reads, `session_events` append-only log, and automatic legacy migration moving BYOK `api_key` values out of SQLite into `SecretVault`.
- **`crates/atlas-guild`**: Official `strands = { version = "0.1.0", default-features = false, features = ["openai", "anthropic"] }` SDK isolated behind `AgentRuntime` (zero AWS Bedrock SDK crates, zero `strands::*` types leaked outside `strands_adapter.rs`). Registers all 7 PoE 2 specialists from `docs/prompts-strands-poe2.md` as `Agent::as_tool` (`preserve_context: false`), bounded anti-ping-pong `SpecialistRouter` (`max_handoffs = 2`, `visited` set), monotonic deny-only `El Guardián` hooks (`MAX_GUARDIAN_RETRIES = 3`), `<think>...</think>` sanitizer, context token budget, and cooperative cancellation (`CancelHandle`).
- **`crates/atlas-service`**: Single `AtlasService` facade consumed by both `src-tauri` IPC commands and `crates/atlas-preview` Axum routes without duplicating business logic.
- **`crates/atlas-preview`**: Pure-Rust **Axum 0.8** HTTP + SSE server (`GET /api/sessions/{id}/stream` with `Last-Event-ID` replay) serving `ui/` and `/api/*` from SQLite WAL.
- **`src-tauri`**: Tauri v2 desktop shell emitting `atlas:session-event`, multi-window views (`cowork-studio`, `overlay-card`, `overlay-hud`), and `CloseRequested` guard when a mission is running or a `.filter` diff awaits approval.

## WebView UI (`ui/`)

- **3-Step Setup Wizard:** Empty DB starts with zero dummy data and opens the setup wizard (PoE 2 path auto-detection, `.filter` file validation, league, and manual or read-only PoB2 character profile). Blank optional stats persist strictly as `NULL`, never `0`.
- **Streaming Cards & Density Modes:** Decoupled `ui/cards/` modules via `cardRegistry[kind]` (with safe `GenericStepCard` fallback), keyed `requestAnimationFrame` incremental rendering, and **Compacto / Estándar / Detallado** density switches.
- **HITL Composer & Right-Pane Diff:** Real `AwaitingApproval` state with composer controls (`Enter` Allow, `Esc` Deny/Cancel, Modify), opening staged `.filter` diffs side-by-side in the right pane (`Personaje | Diff .filter`) before `.bak` copy + atomic rename.
- **Dual Themes:** Obsidian & Ruby Terminal default (`#090809` / `#e11d48`) with live Instrument Panel (`#0B1220` / `#D4A72C`) switch.

## Prerequisites & Run

Requires **Rust** (`cargo`, 1.77+), **Node.js 22+** (only for offline JS property checks — never used at runtime), and Tauri v2 OS WebView dependencies (Xcode CLT + WebKit on macOS; WebView2 + MSVC + CMake on Windows). Licensed under [GNU AGPL-3.0-or-later](LICENSE).

```bash
# Run all workspace unit & integration tests (uses InMemoryVault in tests; no Keychain prompts)
cargo test --workspace

# Offline-only test run (if crates are already cached)
cargo test --workspace --offline

# Run exhaustive JS currency-unit property check (NULL != 0 across EX/CH/DIV)
node verify/check-currency-unit.mjs

# Check formal verification ledger (13 active properties)
100x verify status

# Launch the pure-Rust Axum HTTP + SSE preview server (serves ui/ + /api/*)
PORT=4173 cargo run -p atlas-preview --bin preview_server

# Launch the Tauri v2 desktop app (macOS / Windows)
cargo run -p open-atlas
```

> **Environment variables:**
> - `OPEN_ATLAS_DATA_DIR`: override the local SQLite WAL / staging / backups directory.
> - `OPEN_ATLAS_VAULT_MODE=memory`: use ephemeral `InMemoryVault` for headless preview/CI runs (default uses OS Keychain / Credential Manager).
> - `OPEN_ATLAS_FILTER_PATH`: target a specific `.filter` file.
> - `OPEN_ATLAS_CLIENT_TXT`: tail a real PoE 2 `Client.txt` in read-only mode.
> - `OPEN_ATLAS_MARKET_FEED_URL`: override the read-only PoE 2 currency feed (defaults to `poe.ninja` PoE 2 Exchange Overview JSON API).
> - `OPEN_ATLAS_DISABLE_LIVE_MARKET=1`: skip live market fetches and keep SQLite prices `NULL` offline.
> - `OPEN_ATLAS_DISABLE_OLLAMA=1`: disable local Ollama probing during tests or offline runs.

## Windows CI & Releases

The GitHub Actions workflow [`.github/workflows/windows-ci.yml`](.github/workflows/windows-ci.yml) targets the root Cargo workspace on `windows-latest` (`x86_64-pc-windows-msvc`) for pushes to `main` / `100x/**`, PRs to `main`, `v*` tags, and manual dispatch (`bundles`: `nsis,msi`, `nsis`, `msi`, or `none`).

- **`aws-lc-sys` build support:** sets `AWS_LC_SYS_PREBUILT_NASM: "1"` and verifies `cmake --version` before building.
- **Checks:** validates `src-tauri/icons/icon.ico` and `tauri.conf.json`, then runs `cargo check --workspace --all-targets --locked`, `cargo test --workspace --locked`, and `node verify/check-currency-unit.mjs`.
- **Artifacts (`target/x86_64-pc-windows-msvc/release` → `open-atlas-windows-x64`):** `open-atlas.exe`, `open-atlas-preview-windows-x64.zip` (`preview_server.exe` + `ui/`), NSIS `.exe` and WiX `.msi` installers, and `SHA256SUMS.txt`.
- **Releases:** pushing a `v*` tag creates or updates a draft GitHub Release with all Windows x64 artifacts attached.

## Honest Limits (v0.1.0)

- **Windows Overlays & WGC/OCR:** Win32 `WS_EX_NOACTIVATE`, `WS_EX_TOOLWINDOW`, `WS_EX_TRANSPARENT`, and Windows Graphics Capture OCR expose platform capability stubs (`false`) pending native Windows CI/hardware validation.
- **Market Feeds & `Client.txt`:** When offline or when a probe fails, prices and source health stay `NULL` rather than fabricating `FRESH` or seed rows. `Client.txt` tailing reads at most the last 64 KiB with lossy UTF-8.
- **No `account:stashes` in PoE 2:** Automated stash tab polling is excluded because GGG does not expose `account:stashes` for Path of Exile 2.
- **Local & BYOK LLM Fallback:** Local providers (**Ollama** / **LM Studio**, OpenAI-compatible with `params: {"stream_options": null}`, `45s` timeout) and BYOK cloud providers (**OpenAI**, **Anthropic** with custom `base_url`, **OpenRouter**, **Groq**, **Custom**, `30s` timeout) are configured in **Config**. BYOK keys are stored in `SecretVault` (OS Keychain / Credential Manager), masked in `AiProviderView`, never stored in plaintext SQLite, and never sent cross-origin. When no LLM server is reachable, El Gremio falls back honestly to Guardián-verified Rust synthesis.
- **Strict `POESESSID` Prohibition:** `POESESSID` is rejected across Rust validation, SQLite, auth, and `El Guardián`. Mode B defaults to strict manual hotkey (`1 human action = 1 capture`).
- **Legal:** This product isn't affiliated with, sponsored by, or endorsed by Grinding Gear Games in any way. Provided "AS IS" without warranty of any kind under the [GNU AGPL-3.0-or-later](LICENSE) license; use at your own risk.
