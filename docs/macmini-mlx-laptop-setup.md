# Open Atlas — 3-Machine Setup (Mac mini M4 + Windows Desktop + Dev Laptop)

Clean split across your machines:
- **Mac mini M4 (24 GB, macOS):** Local/LAN AI inference server (`mlx_lm.server` + `Qwen3.5-9B-MLX-4bit`).
- **Desktop PC (Windows 10/11):** Plays Path of Exile 2 and runs **Open Atlas** (Tauri v2 + Rust, Win32 `WS_EX_NOACTIVATE` / `WGC+OCR` target).
- **Dev Laptop (any OS):** Clones the private repo for coding/review and can test `preview_server` or connect to the Mac mini over LAN.

## Measured Performance (Apple M4 · 24 GB)

| Engine & Model | Memory | Speed | Live Mission Result |
| --- | --- | --- | --- |
| LM Studio · `Qwen3.5-9B-MLX-8bit` | ~9.7 GiB | ~10.4–11.5 tok/s | 12.56s (`reasoning_effort: "none"`), 148.66s timeout with thinking ON |
| **`mlx_lm.server` · `Qwen3.5-9B-MLX-4bit`** | **~5.1–5.3 GiB** | **21.9 tok/s gen / 24.6 tok/s prompt** | **9.00s `APPROVED` (`retries: 0`)** |

Switching from 8-bit to 4-bit cuts unified memory in half and roughly doubles token speed because M4 memory bandwidth (~120 GB/s) bounds decoding speed.

## 1. Mac mini M4 AI Server Toggle (`scripts/ai-server-mode.sh`)

```bash
# Install once (if not installed)
uv tool install mlx-lm --upgrade

# Turn ON (cleans idle heavy apps, keeps Mac awake, exposes LAN endpoint)
./scripts/ai-server-mode.sh on --lan

# Toggle automatically (ON -> OFF/eject, OFF -> ON)
./scripts/ai-server-mode.sh toggle --lan

# Stop server and eject the ~5.1 GiB model from unified/Metal RAM
./scripts/ai-server-mode.sh off

# Inspect server state, LAN URL, and top RAM processes
./scripts/ai-server-mode.sh status
```

Useful flags:
- `--include-browsers` — also gracefully quits Chrome/Arc/Brave/Firefox/Safari.
- `--purge` — runs `sudo purge` after cleanup/eject to flush inactive page cache.
- `--thinking` — leaves Qwen 3.5 thinking enabled (disabled by default for fast responses).
- `--kv-bits 4|8` — optional KV cache quantization for long contexts.
- `--dry-run` — previews actions without closing apps or starting the server.

Environment overrides: `AI_MODEL` (default `lmstudio-community/Qwen3.5-9B-MLX-4bit`), `AI_PORT` (default `8080`), `AI_CACHE_BYTES` (default `2147483648` = 2 GiB).

Verified eject result on M4: RAM available rose from `~10826 MiB` → `~16595 MiB` immediately on `off`.

## 2. Desktop PC (Windows 10/11 — PoE 2 + Open Atlas)

Prerequisites:
- **Rust** via `rustup` (MSVC toolchain: `x86_64-pc-windows-msvc`)
- **Visual Studio Build Tools** with *Desktop development with C++*
- **WebView2 Runtime** (preinstalled on Windows 11)

PowerShell:
```powershell
git clone https://github.com/Thefederico/open-atlas.git
cd open-atlas
git checkout 100x/zero-config-oauth-clerk

# Run Rust tests
cargo test --manifest-path src-tauri/Cargo.toml

# Run preview server
$env:PORT = "4173"
cargo run --manifest-path src-tauri/Cargo.toml --bin preview_server

# Or build/run native Tauri v2 desktop app
cargo install tauri-cli --locked
cargo tauri dev
# cargo tauri build
```

> Pending Windows hardware work: in `src-tauri/src/platform.rs`, `win32_noactivate_supported` (`WS_EX_NOACTIVATE` / `WS_EX_TOOLWINDOW` / `WS_EX_TRANSPARENT`) and `wgc_ocr_supported` (`WGC+OCR`) are staged as stubs (`false`) until implemented and verified on the Windows PC alongside PoE 2.

## 3. Connect Open Atlas (Windows PC or Dev Laptop) to Mac mini AI Server

In Open Atlas → **Config** → **Agregar proveedor de IA**:
- **Nombre:** `MLX Mac mini`
- **Localidad:** `Local`
- **Formato:** `OpenAI`
- **Base URL:** `http://192.168.1.54:8080/v1` *(verify current IP with `./scripts/ai-server-mode.sh status` on the Mac mini)*
- **Modelo:** `lmstudio-community/Qwen3.5-9B-MLX-4bit`
- **API Key:** *(empty)*

> Security note: Keep `mlx_lm.server` on a trusted home LAN only — `--lan` binds without authentication.
