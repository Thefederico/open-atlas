# DeepSeek Harness (`dsh`) -> Open Atlas Future Roadmap

Saved for upcoming iterations after the current 100x baseline run.

## Architecture Baseline (Updated)
- **Decoupled Identity (Clerk), Zero-Config PoE 2, & Optional GGG OAuth 2.1:** Open Atlas ships 100% Zero-Config for PoE 2 (PoB2 Base64+zlib/XML + clipboard importer with `source_origin` and `NULL != 0` stats, passive `Client.txt`, `.filter`/`.bak`, public market feeds). `POESESSID` is strictly forbidden. Optional Clerk Desktop Auth Handoff (for Cloud Credits) and `feature_ggg_oauth` (GGG OAuth 2.1 Public Client + PKCE + ephemeral `127.0.0.1` 60s socket) persist tokens exclusively in the OS credential vault (`src-tauri/src/vault.rs`), never in SQLite. See [oauth-clerk-architecture.md](oauth-clerk-architecture.md).
- **Multi-Provider BYOK + Local AI Routing (no binary `local/nube` toggle or Cloud Credits proxy):** Users configure any local (`Ollama`, `LM Studio`) or remote (`OpenAI`, `Anthropic`, `OpenRouter`, `Groq`, `Custom`) provider directly in `#view-config`, with masked API keys in `AiProviderView`, live endpoint probing/model discovery, and unified model selection (`#activeModelSelect`) in the composer. Future `dsh` / Strands agent stages route directly through `resolve_active_provider()` instead of a bespoke Cloud Gateway.

## P0 (Core & Protocol & HITL)
- **Event-Sourced Session Log + Pure Projection:** Add `session_events (session_id, seq, kind, payload_json, ignorable, created_at)` in `src-tauri/src/db.rs` and `AtlasSessionEvent` enum + pure Rust fold (`MissionProjection`), replacing the monolithic `GuildMissionResult` blob.
- **Live Streaming + Watermarks + Cancellation:** Execute missions in a background Rust worker with `AtomicBool` cancellation (`cancel_mission`), emitting monotonic `seq` events via Tauri `app.emit("atlas:session-event", ...)` and SSE `GET /api/sessions/{id}/stream` in `preview_server.rs`, streaming tokens from whichever local or BYOK provider is active.
- **HITL Approval Gate on Composer:** Add `AwaitingApproval { approval_id, kind, summary, diff_meta }` in `guild.rs` + `decide_approval(id, allow/deny/modify)` replacing inline mission submission with Enter/Esc shortcuts.

## P1 (UI Cards, Monotonic Safety, Keyless QA)
- **Decoupled Tool Cards (`ui/cards/`):** Persist `presentation_meta` per event and render specialized cards via `cardRegistry[kind]` with safe fallback to `GenericStepCard`.
- **Monotonic Guardrails + Typed `AtlasError`:** Replace string errors with serializable `AtlasError { code, domain, message, recoverable }` and enforce deny-only `guardian_audit` over both LLM text and `La Fragua` artifacts before any staging/disk effect.
- **OS Keychain Secret Storage + Keyless Session Replay Tests:** Move BYOK provider `api_key` values from SQLite `user_config` into OS Keychain (`keyring` crate) while keeping `AiProviderView` masking, and add recorded `session.vN.jsonl` fixtures under `src-tauri/tests/snapshots/` verifying projections, vetos, `NULL != 0`, and `.filter` diffs without live API calls.

## P2 (UI Performance & Desktop Polish)
- **Density Modes + Incremental `rAF` Rendering:** Add `Compact / Standard / Verbose` step folding, `requestAnimationFrame` keyed row updates (no full `.innerHTML` rebuilds), and strict CSS selector hygiene (no ancestor `:has()`, no unkeyed `* + *`).
- **Deliverables Tail + Right-Pane Diff + Quit Inspection:** Attach turn-end Deliverables Card opening side-by-side `.filter` diff in the right pane alongside the character paper-doll, plus Tauri `on_window_event::CloseRequested` guard for active missions or unstaged/unapplied diffs.
- **Strands Agents Rust Harness Evaluation:** Evaluate `strands-agents` Rust SDK for Capa 2.5 El Gremio + 7 PoE 2 specialists (`docs/prompts-strands-poe2.md`) backed by the multi-provider registry.
