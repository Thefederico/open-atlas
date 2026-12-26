# Open Atlas — El Gremio (Tauri v2 + Rust)

**Open Atlas** is a single-binary **Tauri v2 + Rust** desktop companion for *Path of Exile 2* (v1.0.1 *Conquerors of Wraeclast*) that unifies:
- **El Gremio (Capa 2.5 in Rust):** 6-role multi-agent harness (`Estratega`, `Explorador`, `Mago`, `Herrero` / *La Fragua*, `Guardián` with a hard 3-retry veto guardrail, and `Escriba` / *El Consejo*) backed by the verified PoE 2 v1.0.1 knowledge pack (*La Biblioteca* from `docs/db.md`).
- **Local Ingestion & Analytics (Capas 1 & 2 in Rust):** SQLite WAL (`rusqlite` bundled), dynamic 80% Token Bucket (`X-Rate-Limit-*`), per-source Circuit Breaker, triple-currency normalization (`Exalted`, `Chaos`, `Divine`) with trimmed median and strict `NULL != 0` integrity, Time Machine (MAD + real broken `NULL` gaps), Arbitrage Engine (Gold fee deduction, excluding `NULL`/`Stale` legs), Signal Audit, and read-only `Client.txt` tail parser (falls back to SQLite seed data when offline or unconfigured).
- **Human-in-the-Loop `.filter` Safety:** Isolated staging → PoE 2 syntax & shadowed-rule validation → diff viewer → timestamped `.bak` backup → atomic rename.
- **Multi-Window WebView UI (`ui/`):** Obsidian & Ruby Terminal default theme (`#090809` / `#e11d48`) with a live Instrument Panel (`#0B1220` / `#D4A72C`) switch, `cowork-studio`, `overlay-card` (Mode A), and `overlay-hud` (Mode B). Root `index.html` is the static design mockup; `ui/` is the Tauri frontend served by the app and `preview_server` (`tiny_http` + `ureq`, zero TypeScript/Node/Python backend sidecars).

## Commands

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

## Honest Limits

- **Windows Overlays & WGC/OCR:** Win32 `WS_EX_NOACTIVATE`, `WS_EX_TOOLWINDOW`, `WS_EX_TRANSPARENT`, and Windows Graphics Capture OCR currently expose platform capability stubs (`false`) pending a native Windows CI/hardware test pass.
- **Market Feeds & `Client.txt`:** Live market probes and `Client.txt` tailing run when reachable/configured (`OPEN_ATLAS_CLIENT_TXT`) and fall back to local SQLite seed snapshots offline.
- **GGG `realm=poe2` API Boundaries:** `account:stashes`, `account:league_accounts`, and the Public Stash River API do not exist in PoE 2; live OAuth requires an approved client ID, and overlay reads remain strictly `1 manual keypress = 1 read`.
- **LLM Inference:** Local mode probes Ollama/LM Studio (`http://127.0.0.1:11434/v1`) and falls back cleanly to deterministic Rust synthesis when offline.
- **Legal:** This product isn't affiliated with or endorsed by Grinding Gear Games in any way.
