# Open Atlas — El Gremio (Tauri v2 + Rust)

**Open Atlas** is a single-binary **Tauri v2 + Rust** desktop companion for *Path of Exile 2* (v1.0.1 *Conquerors of Wraeclast*) that unifies:
- **El Gremio (Capa 2.5 in Rust):** 6-role multi-agent harness (`Estratega`, `Explorador`, `Mago`, `Herrero` / *La Fragua*, `Guardián` with a hard 3-retry veto guardrail, and `Escriba` / *El Consejo*) backed by the verified PoE 2 v1.0.1 knowledge pack (*La Biblioteca* from `docs/db.md`).
- **Local Ingestion & Analytics (Capas 1 & 2 in Rust):** SQLite WAL (`rusqlite` bundled), dynamic 80% Token Bucket (`X-Rate-Limit-*`), per-source Circuit Breaker, triple-currency normalization (`Exalted`, `Chaos`, `Divine`) with trimmed median and strict `NULL != 0` integrity, Time Machine (MAD + real broken `NULL` gaps), Arbitrage Engine (Gold fee deduction, excluding `NULL`/`Stale` legs), Signal Audit, and read-only `Client.txt` tail parser. Starts with an **honest empty database** (zero dummy players, prices, candles, or logs).
- **3-Step Setup Wizard (`ui/`):** First-run configuration flow for PoE 2 install path (with auto-detection), read-only `Client.txt`, `.filter` target (validated `.filter` file, never a directory), active league, and character profile (manual stats or read-only **PoB2 Base64+zlib/XML** preview committed transactionally on Save). Blank optional stats persist strictly as `NULL`, never `0`. Reopenable anytime from **Config**.
- **Human-in-the-Loop `.filter` Safety:** Isolated staging → PoE 2 syntax & shadowed-rule validation → diff viewer → timestamped `.bak` backup → atomic rename.
- **Multi-Window WebView UI (`ui/`):** Obsidian & Ruby Terminal default theme (`#090809` / `#e11d48`) with a live Instrument Panel (`#0B1220` / `#D4A72C`) switch, `cowork-studio`, `overlay-card` (Mode A), and `overlay-hud` (Mode B). Root `index.html` is the static design mockup; `ui/` is the Tauri frontend served by the app and `preview_server` (`tiny_http` + `ureq`, zero TypeScript/Node/Python backend sidecars).

## Prerequisites & Run

Requires **Rust** (`cargo`, 1.77+) and Tauri v2 OS WebView dependencies (Xcode CLT + WebKit on macOS; WebView2 + MSVC on Windows). Licensed under [GNU AGPL-3.0-or-later](LICENSE) — any modified version distributed or offered as a network service must publish its source code under the same license.

```bash
# Run Rust unit & integration tests (NULL != 0, Token Bucket 80%, Guardián 3-retry veto, .filter/.bak)
cargo test --manifest-path src-tauri/Cargo.toml

# Run formal property checks + ledger verification
100x verify status

# Launch the pure-Rust local preview server (serves ui/ + /api/* from SQLite WAL)
PORT=4173 cargo run --manifest-path src-tauri/Cargo.toml --bin preview_server

# Launch the Tauri v2 desktop app (macOS / Windows)
cargo run --manifest-path src-tauri/Cargo.toml
```

> **Environment variables:**
> - `OPEN_ATLAS_DATA_DIR`: override the local SQLite WAL / backups directory.
> - `OPEN_ATLAS_FILTER_PATH`: target a specific `.filter` file (otherwise auto-detects `Documents/My Games/Path of Exile 2/OpenAtlas.filter` if present, or app data).
> - `OPEN_ATLAS_CLIENT_TXT`: tail a real PoE 2 `Client.txt` in read-only mode.
> - `OPEN_ATLAS_MARKET_FEED_URL`: override the read-only PoE 2 currency feed (defaults to `poe.ninja` PoE 2 Exchange Overview JSON API; set `OPEN_ATLAS_DISABLE_LIVE_MARKET=1` to skip live fetches and keep SQLite `NULL` offline).

## Windows CI & Releases

The GitHub Actions workflow [`.github/workflows/windows-ci.yml`](.github/workflows/windows-ci.yml) runs on `windows-latest` (`x86_64-pc-windows-msvc`) for pushes to `main` / `100x/**`, PRs to `main`, `v*` tags, and manual dispatch (with selectable `bundles`: `nsis,msi`, `nsis`, `msi`, or `none`).

- **Checks:** validates `src-tauri/icons/icon.ico` and `tauri.conf.json`, then runs `cargo check --all-targets --locked`, `cargo test --locked` (offline/memory-vault env), and `node verify/check-currency-unit.mjs`.
- **Artifacts (`open-atlas-windows-x64`, 14-day retention):** `open-atlas.exe`, `preview_server.exe`, NSIS `.exe` and WiX `.msi` installers, and `SHA256SUMS.txt`.
- **Releases:** pushing a `v*` tag creates or updates a draft GitHub Release with all Windows x64 artifacts attached.

## Honest Limits

- **Windows Overlays & WGC/OCR:** Win32 `WS_EX_NOACTIVATE`, `WS_EX_TOOLWINDOW`, `WS_EX_TRANSPARENT`, and Windows Graphics Capture OCR currently expose platform capability stubs (`false`) pending a native Windows CI/hardware test pass.
- **Market Feeds & `Client.txt`:** Refreshing market sources probes GGG's public leagues endpoint (recording measured latency and consuming the persistent 80% token bucket) and fetches read-only `poe.ninja` PoE 2 Exchange JSON rates into SQLite WAL (with real `TokenBucket`/error tracking in `source_health_state` and strict `NULL != 0` for unverified items). When offline or when a probe fails, prices stay `NULL` and source health reports `NULL` instead of fake `FRESH` or seed fixtures. `Client.txt` tailing seeks at most the last 64 KiB with lossy UTF-8.
- **LLM Inference & Multi-Provider Config:** Configure local providers (**Ollama** / **LM Studio**, auto-normalizing `/v1`, `6s` timeout) and BYOK cloud providers (**OpenAI**, **Anthropic**, **OpenRouter**, **Groq**, **Custom**, `12s` timeout) directly in the **Config** tab. API keys are masked in UI responses, stored in owner-only (`0600`) SQLite, never sent cross-origin on URL changes, and can be cleared anytime. When offline or unconfigured, El Gremio falls back cleanly to Guardián-verified Rust synthesis.
- **Zero-Config Auth & Optional Modules:** Operates 100% without GGG OAuth (local PoB2 Base64+zlib/XML & clipboard importer with `source_origin` + `NULL` preservation, passive `Client.txt` sync, local `.filter`/`.bak` staging). `POESESSID` is strictly prohibited across Rust validation, SQLite, and El Guardián. Optional **Clerk Desktop Auth Handoff** (for future Cloud Credits) and **GGG OAuth 2.1 Public Client + PKCE** (`feature_ggg_oauth=false` by default, ephemeral `127.0.0.1` 60s loopback socket, OS credential vault only) are decoupled in [docs/oauth-clerk-architecture.md](docs/oauth-clerk-architecture.md). Mode B (WGC/OCR) defaults to strict manual hotkey (`1 human action = 1 capture`).
- **Legal:** This product isn't affiliated with, sponsored by, or endorsed by Grinding Gear Games in any way. Provided "AS IS" without warranty of any kind under the [GNU AGPL-3.0-or-later](LICENSE) license; use at your own risk.
