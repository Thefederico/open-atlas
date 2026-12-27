# Open Atlas — 3-Machine Setup (Mac mini M4 + Windows Desktop + Dev Laptop)

Clean split across your machines:
- **Mac mini M4 (24 GB, macOS):** Local/LAN AI inference server (`mlx_lm.server` + `Qwen3.5-9B-MLX-4bit`).
- **Desktop PC (Windows 10/11):** Plays Path of Exile 2 and runs **Open Atlas** (Tauri v2 + Rust, Win32 `WS_EX_NOACTIVATE` / `WGC+OCR` target).
- **Dev Laptop (any OS):** Clones the private repo for coding/review and can test `preview_server` or connect to the Mac mini over LAN.

## Measured Performance (Apple M4 · 24 GB)

| Engine & Model | Peak Memory | Prefill | Generation | Live Mission Result | Quality |
| --- | --- | --- | --- | --- | --- |
| LM Studio · `Qwen3.5-9B-MLX-8bit` | ~9.7 GiB | — | ~10.4–11.5 tok/s | 12.56s (`none`), 148.66s timeout (thinking ON) | Good |
| `mlx_lm.server` · `Qwen3.5-9B-MLX-4bit` | 5.29 GB | 24.6 tok/s | 21.9 tok/s | 9.00s `APPROVED` (`retries: 0`) | Minor slip ("convert ring into Divine Orb") |
| **`mlx_lm.server` · `Qwen3-14B-4bit` (default)** | **8.47 GB** | **63.8 tok/s** | **12.8 tok/s** | **14.99s `APPROVED` (`retries: 0`)** | **Spot-on (`Amethyst Ring 16.2 Ex`, `75% T11`, `Goldshaper SIN_DATOS`)** |

`Qwen3-14B-4bit` is the default because it gives accurate PoE 2 reasoning in ~15s (prefill is 2.6× faster than `Qwen3.5-9B-MLX-4bit`) while still leaving ~6.5 GiB available during active serving and returning ~15.3 GiB on `off`. Pass `AI_MODEL=lmstudio-community/Qwen3.5-9B-MLX-4bit` if you want maximum token speed (~9s) and lower RAM (~5.3 GB).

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

Environment overrides: `AI_MODEL` (default `mlx-community/Qwen3-14B-4bit`), `AI_PORT` (default `8080`), `AI_KV_BITS` (default `8` for native 40,960 ctx in ~3.1 GiB; set empty to disable), `AI_CACHE_BYTES` (default `3758096384` = 3.5 GiB).

### Context Window & KV Cache Math (`Qwen3-14B-4bit` on M4 · 24 GB)

`Qwen3-14B` has native `max_position_embeddings: 40960` (no `rope_scaling`) and `160 KiB/tok` fp16 KV cache (40 layers × 8 KV heads × 128 head_dim):

| Context Tokens | fp16 KV | 8-bit KV (default) | 4-bit KV | Total w/ 8.5 GB weights (8-bit KV) |
| --- | --- | --- | --- | --- |
| 32,768 | 5.00 GiB | 2.50 GiB | 1.25 GiB | ~11.0 GiB |
| **40,960 (native max)** | 6.25 GiB | **3.12 GiB** | 1.56 GiB | **~11.6 GiB** |

Going past `40,960` on `Qwen3-14B` exceeds its native RoPE range without scaling, so both Open Atlas (`LOCAL_CONTEXT_WINDOW_TOKENS = 40_960`, `LOCAL_MAX_PROMPT_TOKENS = 39_424`) and `ai-server-mode.sh` (`--kv-bits 8`, `3.5 GiB` prompt cache) target the full **40,960** native window safely.

Verified eject result on M4:
- `Qwen3-14B-4bit`: RAM available rose from `~6505 MiB` → `~15288 MiB` (`+8.78 GiB` released immediately on `off`).
- `Qwen3.5-9B-MLX-4bit`: RAM available rose from `~10826 MiB` → `~16595 MiB`.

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
- **Modelo:** `mlx-community/Qwen3-14B-4bit` *(or `lmstudio-community/Qwen3.5-9B-MLX-4bit`)*
- **API Key:** *(empty)*

> Security note: Keep `mlx_lm.server` on a trusted home LAN only — `--lan` binds without authentication.
