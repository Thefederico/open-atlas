# Mac mini M4 AI Server (`mlx-lm`) + Laptop Setup

Verified setup for **Open Atlas** using an Apple M4 Mac mini (24 GB unified RAM) as the local/LAN inference server and a laptop running the Open Atlas client.

## Measured Performance (Apple M4 · 24 GB)

| Engine & Model | Memory | Speed | Live Mission Result |
| --- | --- | --- | --- |
| LM Studio · `Qwen3.5-9B-MLX-8bit` | ~9.7 GiB | ~10.4–11.5 tok/s | 12.56s (`reasoning_effort: "none"`), 148.66s timeout with thinking ON |
| **`mlx_lm.server` · `Qwen3.5-9B-MLX-4bit`** | **~5.1–5.3 GiB** | **21.9 tok/s gen / 24.6 tok/s prompt** | **9.00s `APPROVED` (`retries: 0`)** |

Switching from 8-bit to 4-bit cuts unified memory in half and roughly doubles token speed because M4 memory bandwidth (~120 GB/s) bounds decoding speed.

## 1. Mac mini AI Server Toggle (`scripts/ai-server-mode.sh`)

```bash
# Install once (if not installed)
uv tool install mlx-lm --upgrade

# Toggle ON (cleans idle heavy apps, keeps Mac awake, exposes LAN endpoint)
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

## 2. Clone & Run on the Laptop

```bash
git clone https://github.com/Thefederico/open-atlas.git
cd open-atlas
git checkout 100x/zero-config-oauth-clerk

# Run Rust tests
cargo test --manifest-path src-tauri/Cargo.toml

# Run local preview server (or Tauri app)
PORT=4173 cargo run --manifest-path src-tauri/Cargo.toml --bin preview_server
```

In Open Atlas → **Config** → **Agregar proveedor de IA**:
- **Nombre:** `MLX Mac mini`
- **Localidad:** `Local`
- **Formato:** `OpenAI`
- **Base URL:** `http://192.168.1.54:8080/v1` *(verify current IP with `./scripts/ai-server-mode.sh status` on the Mac mini)*
- **Modelo:** `lmstudio-community/Qwen3.5-9B-MLX-4bit`
- **API Key:** *(empty)*

> Note: Keep `mlx_lm.server` on a trusted home LAN only — it binds without authentication when `--lan` is used.
