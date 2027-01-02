# ADR-002: Full Workspace Split (`core/*` + `domain-poe2/*`) & Zero-HTTP-Server Binary

- **Status:** Accepted (contract closed via Deep Research; pre-implementation blueprint — no Rust files moved yet)
- **Date:** 2026-12-30
- **Baseline commit:** `206b370` (`100x/open-atlas-mvp-v010`, after `100x/finish` at `614a702`)
- **Supersedes / refines:** Workspace layout portions of [`adr-001-strands-rust-workspace.md`](adr-001-strands-rust-workspace.md); removes the preview HTTP server described there; replaces the 7-specialist swarm with Option C (Hybrid) from [`Minimal Agent Harness, Domain Plugin, an.md`](Minimal%20Agent%20Harness,%20Domain%20Plugin,%20an.md).
- **Research basis:** [`research-plugin-agent-architecture.md`](research-plugin-agent-architecture.md) → [`Minimal Agent Harness, Domain Plugin, an.md`](Minimal%20Agent%20Harness,%20Domain%20Plugin,%20an.md).

---

## 1. Context

At baseline `206b370`, Open Atlas already compiles and passes tests as an 8-member Cargo workspace:

- `crates/atlas-core`
- `crates/atlas-auth`
- `crates/atlas-ingest`
- `crates/atlas-storage`
- `crates/atlas-guild`
- `crates/atlas-service`
- `crates/atlas-preview` (standalone Axum 0.8 HTTP + SSE preview server)
- `src-tauri` (`open-atlas` desktop shell)

However, three structural couplings block reuse of the core engine for future verticals (e.g., *Sim Rally Cowork*, bounded *AI Game Modder*) and contradict tightened product invariants:

1. **Game coupling inside core crates:** PoE 2 types (`MarketItem`, `CharacterProfile`, `ClientLogEvent`, `FilterDiff`), `.filter` validation, `poe2_verified_facts`, PoE 2 SQLite tables, and the 7 PoE 2 specialists live inside `atlas-core`, `atlas-storage`, `atlas-guild`, and `atlas-service`.
2. **Schema embedded inside the SQLite actor:** `StorageHandle` in `crates/atlas-storage/src/actor.rs` wraps `AtlasDb` instead of a raw `rusqlite::Connection`, forcing any minimalist harness or non-DB chatbot consumer to inherit PoE 2 tables and migrations.
3. **HTTP preview surface in the workspace:** `crates/atlas-preview` and the HTTP fallback in `ui/bridge.js` keep a web server alive inside the repo and CI packaging, contradicting the strict single-binary, zero-local-HTTP-server, Tauri-IPC-only target.
4. **Provider roadmap drift:** Earlier notes conflicted on whether MVP #1 ships a bespoke Cloud LLM Credits Gateway or strictly Local + BYOK.

---

## 2. Decisions

1. **Full workspace split before new features:** Reorganize the Cargo workspace into `crates/core/*`, `crates/domain-poe2/*`, and `src-tauri` before implementing new MVP #1 features (SQLite rollups, `SKILL.md` playbooks, Win32 overlay activation).
2. **Schema-agnostic `core-storage`:** `core-storage` owns only the SQLite WAL lifecycle, pragmas, bounded `mpsc` writer OS thread, `spawn_blocking` read-only WAL connections, and optional migration helper utilities. It defines **zero** tables. Each domain plugin (`poe2-plugin`) owns its schema, migrations, and repositories.
3. **Minimal `core-harness` + Option C (Hybrid) `DomainPlugin` + optional `SessionStore`:**
   - `core-harness` isolates `strands = "0.1.0"` (`default-features = false`, `features = ["openai", "anthropic"]`) behind `AgentRuntime` — zero `strands::*` types leak outward.
   - **Compiled authority (`DomainPlugin` trait in Rust):** owns plugin-specific SQLite WAL migrations (`core-storage` remains zero-table), typed coarse `DomainTool` handlers, deterministic `triage()`, opt-in `SubagentSpec` declarations (empty by default for Qwen 7B–14B), and unbypassable deny-only `GuardianPolicy` invariants.
   - **Embedded playbooks (`agentskills.io`-compatible `SKILL.md`):** bundled into the binary via `include_str!` with an optional **prose-only** local override (strictly intersecting requested tools against registered tools; Markdown can never add tools, widen path jails, or bypass HITL approvals).
   - **1 Root Agent + 3 MVP Missions (0 subagents by default):** replaces the 7-specialist swarm in `crates/atlas-guild/src/specialists.rs`. Fast path runs `DomainPlugin::triage()` (0 extra LLM turns) to load 1 `SKILL.md` playbook + 2–5 coarse tools (~1–2K tokens). Conversational fallback shows Level-1 skill metadata (~60–100 tokens/skill) + `activate_skill(mission_id)`. Stateless `Agent::as_tool` (`preserve_context: false`, `max_depth = 1`, `max_return_tokens` capped) is strictly an opt-in quarantine worker.
   - **Optional `SessionStore` trait** with `InMemorySessionStore` default so a minimalist DB-less chatbot builds without SQLite.
   - **Live streaming IPC:** `tauri::ipc::Channel<HarnessEvent>` for ordered streaming turns; paginated history reads via standard Tauri `invoke` commands (never bursting history over global events).
   - **Verified `strands 0.1.0` hardening (2 confirmed gaps at baseline `206b370`):**
     - `Cargo.lock` locks crates.io `strands 0.1.0` (prior to PR `#7170` parallel tool-call chunk-drop fix for Ollama/LM Studio) and `strands_adapter.rs` does not yet send `"parallel_tool_calls": false` for local endpoints — pin post-`237c5f6` / `0.1.1+` when available AND send `"parallel_tool_calls": false` for local 7B–14B profiles.
     - `strands_adapter.rs` currently uses `agent.add_hook(...)`, which does **not** propagate to subagents — wrap `GuardianPolicy` inside a `strands::plugins::Plugin` attached uniformly to every root and child `Agent::builder()`.
     - Additional mandatory adapter guards: dedicated Tokio task per active session (no `Mutex<Agent>` held across streams), immutable `InvocationState` (plugin-local counters with poison recovery), custom `CancelToken` passed into `ToolExecCtx` alongside `strands::CancelHandle`, `SchemaLint` at `ToolRegistry::register()` (forbid `$defs`/`$ref`/`oneOf`, require explicit nullable unions for `Option<T>` / `NULL != 0`, forbid `#[serde(default)]` on domain metrics), streaming `<think>...</think>` scrubber emitting ephemeral `ReasoningDelta` (pruned from persisted history), duplicate tool-call breaker (`2` identical calls), tool-stripping on final allowed turn, sealed `HarnessErr` mapping, explicit CRLF/LF preservation, and `MemoryManager` / `vended_tools::edit` disabled.
4. **Thin `core-service`:** `core-service` handles only generic application concerns: lifecycle/tray coordination, `SecretVault` wiring, generic AI provider registry contract, and the typed event bus. Each plugin owns its domain storage, commands, and workflows.
5. **Remove `atlas-preview` completely:** Delete `crates/atlas-preview`, remove the HTTP/SSE fallback from `ui/bridge.js` (strictly Tauri IPC only), and remove `preview_server.exe` / `open-atlas-preview-windows-x64.zip` from `.github/workflows/windows-ci.yml` and `README.md`. Zero HTTP servers remain in the workspace.
6. **Local + BYOK only in MVP #1:** MVP #1 ships Local (`Ollama`, `LM Studio`) + BYOK (`OpenAI`, `Anthropic`, `OpenRouter`, `Groq`, `Custom`) exclusively. The stateless **Cloud LLM Credits Gateway** is deferred to post-launch. The two-plane identity boundary remains intact in `core-auth` (optional Clerk Desktop Auth Handoff stays isolated from game data and is never required in Local/BYOK mode; GGG OAuth 2.1 stays behind `feature_ggg_oauth = false`).
7. **Strict `NULL != 0` and security invariants preserved:** `NULL` / `None` never coerces to `0` across storage, analytics, IPC, UI, or LLM JSON envelopes. `POESESSID` prohibition stays enforced in `poe2-plugin` / `poe2-core` (and generic secret-pattern blocking stays available in `core-harness` / `core-types`).
8. **Licensing (current vs future seam):** Keep `AGPL-3.0-or-later` across the entire workspace for now. **Future licensing note:** the `crates/core/*` vs `crates/domain-poe2/*` boundary is deliberately acyclic (`core/*` never depends on `domain-poe2/*`) so `crates/core/*` can later be dual-licensed or relicensed (e.g., `Apache-2.0` / `MIT`) for Open-Core reuse across sequential verticals without untangling game code.

---

## 3. Target Workspace Topology

```text
open-atlas/
├── Cargo.toml                     # Workspace root (9 members; atlas-preview removed)
├── crates/
│   ├── core/
│   │   ├── core-types/            # Game-agnostic errors, session events, projection, AI provider DTOs, approval/HITL DTOs, generic platform/auth DTOs, origin/secret helpers
│   │   ├── core-auth/             # SecretVault (Win Credential Mgr / macOS Keychain / InMemoryVault), PKCE S256, CSRF state, EphemeralLoopbackCapture, Clerk Desktop Auth Handoff plane
│   │   ├── core-storage/          # Pure SQLite WAL actor/pool (bounded mpsc writer + spawn_blocking WAL reader + migration runner helper). ZERO tables.
│   │   ├── core-harness/          # Minimal strands 0.1.0 adapter behind AgentRuntime, cancel token, token budget, deny-only guardian hook traits, SessionStore trait (+ InMemorySessionStore), SKILL.md loader skeleton
│   │   └── core-service/          # Thin app kernel: lifecycle/close-guard state, SecretVault handle, generic provider registry contract, broadcast event bus, plugin host shell
│   └── domain-poe2/
│       ├── poe2-core/             # PoE 2 domain models, verified PoE 2 v1.0.1 knowledge, .filter validator & atomic staging/.bak, POESESSID policy, Mode B capture policy
│       ├── poe2-ingest/           # TokenBucket (80% X-Rate-Limit-*), Circuit Breaker, EX/CH/DIV trimmed-median normalizer (NULL != 0), poe.ninja Exchange reader, PoB2 Base64+zlib/XML & clipboard importer, Client.txt 64 KiB tail
│       └── poe2-plugin/           # PoE 2 SQLite schema/migrations/repository (using core-storage), PoE 2 agent + specialists + coarse deterministic tools + guardian policy, PoE 2 service facade & GGG OAuth 2.1 optional module
├── src-tauri/                     # Single native desktop binary: System Tray, cowork-studio, overlay-card, overlay-hud, IPC command wiring only
├── ui/                            # Tauri-IPC-only WebView frontend (ui/bridge.js stripped of HTTP/SSE fallback)
└── tests/
    └── snapshots/                 # Replay fixtures (session.v1.*.jsonl)
```

### Dependency Direction (strictly acyclic)

```mermaid
flowchart TD
    Tauri["src-tauri (open-atlas)"] --> CoreService["core-service"]
    Tauri --> Poe2Plugin["poe2-plugin"]
    Poe2Plugin --> CoreHarness["core-harness"]
    Poe2Plugin --> CoreStorage["core-storage"]
    Poe2Plugin --> CoreAuth["core-auth"]
    Poe2Plugin --> Poe2Ingest["poe2-ingest"]
    Poe2Plugin --> Poe2Core["poe2-core"]
    Poe2Ingest --> Poe2Core
    Poe2Ingest --> CoreTypes["core-types"]
    Poe2Core --> CoreTypes
    CoreService --> CoreHarness
    CoreService --> CoreStorage
    CoreService --> CoreAuth
    CoreService --> CoreTypes
    CoreHarness --> CoreTypes
    CoreStorage --> CoreTypes
    CoreAuth --> CoreTypes
```

**Hard invariant:** No crate under `crates/core/*` may depend on any crate under `crates/domain-poe2/*` or mention Path of Exile 2, `.filter`, `POESESSID`, PoB2, `Client.txt`, or `trade2`.

---

## 4. Exact File-Move & Split Map

### 4.1 `crates/atlas-core` → `core-types` + `poe2-core`

| Current file | Destination | Split / Action |
|---|---|---|
| `crates/atlas-core/Cargo.toml` | `crates/core/core-types/Cargo.toml` + `crates/domain-poe2/poe2-core/Cargo.toml` | Create both manifests; `poe2-core` depends on `core-types`. |
| `crates/atlas-core/src/lib.rs` | `crates/core/core-types/src/lib.rs` + `crates/domain-poe2/poe2-core/src/lib.rs` | Re-export only domain-appropriate modules in each crate. |
| `crates/atlas-core/src/error.rs` | `crates/core/core-types/src/error.rs` | Move unchanged (`AtlasError`). |
| `crates/atlas-core/src/projection.rs` | `crates/core/core-types/src/projection.rs` | Move `MissionProjection`, `ProjectedStep`, `GuardianVetoRecord`, `ApprovalHistoryRecord`; generalize or move `SpecialistHandoffRecord` label strings (`specialist_id` stays generic `String`). |
| `crates/atlas-core/src/security.rs` | **Split:** `core-types/src/security.rs` + `poe2-core/src/security.rs` | `same_url_origin` (and generic forbidden-token check helper) → `core-types`. `check_no_poesessid` / `assert_no_poesessid` → `poe2-core`. |
| `crates/atlas-core/src/models.rs` | **Split:** `core-types/src/models.rs` + `poe2-core/src/models.rs` | **To `core-types`:** `GuildRole`, `GuildRunState`, `ApprovalKind` (generalized or tagged payload), `ApprovalDecision`, `ApprovalDiffMeta`, `PendingApproval`, `AtlasSessionEvent`, `SessionEventEnvelope`, `CloseGuardStatus`, `CouncilStep`, `ProviderLocality`, `ProviderApiFormat`, `AiProviderRecord`, `AiProviderView`, `AiProviderUpsert`, `ProviderProbeRequest`, `ProviderProbeResult`, `GuildMissionResult`, `PlatformCapabilities`, `CreditAccountCache`, `ClerkSessionView`, `SkillEntry`.<br>**To `poe2-core`:** `PriceState`, `TriplePrice`, `CurrencyRates`, `MarketItem`, `TimeMachinePoint`, `ArbitrageRoute`, `SignalAuditSummary`, `SignalAuditEntry`, `BreakerState`, `SourceHealth`, `CharacterSlot`, `CharacterSourceOrigin`, `CharacterProfile`, `FilterDiff`, `FilterStageState`, `DiffLine`, `UpgradeSuggestion`, `ClientLogEvent`, `ModeBCaptureAck`, `GggOAuthConfigView`, `GggOAuthStatusView`, `AuthOverviewSnapshot` (or composed DTO in `poe2-plugin`), `LibraryRuleDto`, `SetupConfig`, `DetectedPaths`, `CharacterProfileUpdate`, `CharacterImportMeta`, `SaveSetupRequest`, `WorkspaceSnapshot`. |
| `crates/atlas-core/src/knowledge.rs` | `crates/domain-poe2/poe2-core/src/knowledge.rs` | Move unchanged (verified PoE 2 v1.0.1 facts). |
| `crates/atlas-core/src/platform.rs` | **Split:** `core-types/src/staging.rs` (optional generic atomic write helper) + `poe2-core/src/platform.rs` | `validate_poe2_filter`, `stage_filter_proposal`, `apply_staged_filter_atomic`, `enforce_mode_b_capture_policy`, `detect_capabilities*` → `poe2-core`. Extract generic atomic `.bak` replace helper only where reused. |

### 4.2 `crates/atlas-auth` → `core-auth` + `poe2-plugin`

| Current file | Destination | Split / Action |
|---|---|---|
| `crates/atlas-auth/Cargo.toml` | `crates/core/core-auth/Cargo.toml` | Rename package to `core-auth`, depend on `core-types`. |
| `crates/atlas-auth/src/lib.rs` | `crates/core/core-auth/src/lib.rs` | Export `vault`, `pkce`, `clerk`. |
| `crates/atlas-auth/src/vault.rs` | `crates/core/core-auth/src/vault.rs` | Move unchanged (`SecretVault`, `WindowsCredentialVault`, `MacOsKeychainVault`, `InMemoryVault`, BYOK key helpers). |
| `crates/atlas-auth/src/auth.rs` | **Split:** `core-auth/src/pkce.rs` + `core-auth/src/clerk.rs` + `poe2-plugin/src/ggg_oauth.rs` | `generate_pkce_pair`, `verify_pkce_s256`, `generate_csrf_state`, `EphemeralLoopbackCapture`, `extract_callback_params` → `core-auth/src/pkce.rs`. `ClerkPendingLogin`, `ClerkTokenExchangeResult`, `ClerkAuthState` → `core-auth/src/clerk.rs`. `GGG_DISCLAIMER`, `validate_ggg_scopes`, `build_ggg_user_agent`, `GggOAuthPending`, `GggOAuthTokenMeta`, `GggOAuthState` → `poe2-plugin/src/ggg_oauth.rs` (behind `feature_ggg_oauth`). |

### 4.3 `crates/atlas-storage` → `core-storage` + `poe2-plugin`

| Current file | Destination | Split / Action |
|---|---|---|
| `crates/atlas-storage/Cargo.toml` | `crates/core/core-storage/Cargo.toml` | Rename to `core-storage`, keep `rusqlite` bundled + `tokio` + `core-types`. |
| `crates/atlas-storage/src/lib.rs` | `crates/core/core-storage/src/lib.rs` | Export `actor` (`StorageHandle`) and minimal WAL/migration runner helpers. |
| `crates/atlas-storage/src/actor.rs` | `crates/core/core-storage/src/actor.rs` | Refactor `StorageHandle` to own `rusqlite::Connection` instead of `AtlasDb`. Configure WAL pragmas on open; caller supplies optional init/migration closure. **Zero tables defined here.** |
| `crates/atlas-storage/src/db.rs` (~86 KB) | **Split:** `poe2-plugin/src/db.rs` (+ optional generic `provider_defaults.rs` in `core-service`) | Move `AtlasDb` schema, `character_profile`, `market_*`, `client_log`, `filter_staging`, `session_events` persistence, and legacy BYOK key migration into `poe2-plugin/src/db.rs` (driven by `core-storage::StorageHandle`). Move `locality_str`, `default_ai_providers`, `provider_to_view` into `core-service/src/providers.rs` (or keep generic provider structs in `core-types`). |

### 4.4 `crates/atlas-ingest` → `poe2-ingest`

| Current file | Destination | Split / Action |
|---|---|---|
| `crates/atlas-ingest/Cargo.toml` | `crates/domain-poe2/poe2-ingest/Cargo.toml` | Rename to `poe2-ingest`, depend on `core-types` and `poe2-core`. |
| `crates/atlas-ingest/src/lib.rs` | `crates/domain-poe2/poe2-ingest/src/lib.rs` | Move unchanged. |
| `crates/atlas-ingest/src/ingest.rs` | `crates/domain-poe2/poe2-ingest/src/ingest.rs` | Move unchanged (TokenBucket, Circuit Breaker, EX/CH/DIV trimmed median, `poe.ninja`, `Client.txt` tail). |
| `crates/atlas-ingest/src/pob2.rs` | `crates/domain-poe2/poe2-ingest/src/pob2.rs` | Move unchanged (PoB2 Base64+zlib/XML & clipboard importer). |

### 4.5 `crates/atlas-guild` → `core-harness` + `poe2-plugin`

| Current file | Destination | Split / Action |
|---|---|---|
| `crates/atlas-guild/Cargo.toml` | `crates/core/core-harness/Cargo.toml` | Rename to `core-harness`; only crate allowed to depend on `strands = "0.1.0"`. |
| `crates/atlas-guild/src/lib.rs` | `crates/core/core-harness/src/lib.rs` | Export minimal harness surface (`runtime`, `guardian`, `router`, `session_store`, `skill_loader` stub, `llm_client`). |
| `crates/atlas-guild/src/runtime.rs` | `crates/core/core-harness/src/runtime.rs` | Keep `AgentRuntime` and `MissionCancelToken`; expose `DomainPlugin`, `SkillFrontmatter`, `SkillPlaybook`, `SubagentSpec`, `DomainTool`, `ToolRegistry` (with `SchemaLint`), `GuardianPolicy`, `GuardVerdict`, `HarnessErr`, and `TurnRequest` (dropping PoE 2 fields `character`, `market`, `events`, `filter_target`). |
| `crates/atlas-guild/src/guardian.rs` | `crates/core/core-harness/src/guardian.rs` | Wrap plugin-supplied `GuardianPolicy` (deny-only) inside a `strands::plugins::Plugin` attached to every root and child `Agent::builder()` (replaces `agent.add_hook(...)`), plus duplicate tool-call breaker (`repeat >= 2`) and `MAX_GUARDIAN_RETRIES`. |
| `crates/atlas-guild/src/router.rs` | **Split:** `core-harness/src/router.rs` + `poe2-plugin/src/lib.rs` | Generic mission routing (`DomainPlugin::triage()` fast path + `activate_skill` Level-1 fallback). Drop peer-to-peer swarm handoffs and `SpecialistId` enum. |
| `crates/atlas-guild/src/specialists.rs` | `crates/domain-poe2/poe2-plugin/` (`prompts/root_kernel.md` + `skills/*/SKILL.md`) | Consolidate the 7 PoE 2 specialists into **1 lean root persona kernel** (≤400 tokens) + **3 embedded `SKILL.md` missions** (`filter-staging`, `pob-market-upgrade`, `campaign-log-audit`) with 0 subagents by default. |
| `crates/atlas-guild/src/strands_adapter.rs` | **Split:** `core-harness/src/strands_adapter.rs` + `poe2-plugin/src/tools.rs` | Keep `build_openai_compatible_model` (`OpenAIApi::Chat`, `"parallel_tool_calls": false` for local), `build_anthropic_model`, `strands::plugins::Plugin` guardian wrapper, streaming `<think>...</think>` scrubber, final-turn tool stripping, `CancelToken` injection into `ToolExecCtx`, and sealed `HarnessErr` mapping inside `core-harness`. Move the **4 coarse PoE 2 tools** (`stage_filter_patch`, `apply_approved_filter`, `query_pob_and_market`, `audit_client_log`) into `poe2-plugin/src/tools.rs`. |
| `crates/atlas-guild/src/legacy.rs` | **Split:** `core-harness/src/llm_client.rs` + `poe2-plugin/src/legacy_tools.rs` | Generic OpenAI-compatible/Anthropic inference, `probe_ai_provider_endpoint`, `openai_chat_completions_url`, `bound_context_to_token_budget`, `sanitize_llm_output`, `sanitize_single_line` → `core-harness`. PoE 2 deterministic helpers (`analyze_character_gaps`, `build_poe2_filter_text`, `tool_*`, `Poe2Guardian` rules incl. `POESESSID`, path jail, HITL `diff_sha256` token) → `poe2-plugin`. |
| *(new)* | `crates/core/core-harness/src/session_store.rs` | Optional `SessionStore` trait + `InMemorySessionStore` adapter for DB-less / minimalist chatbot usage (appended only after `AgentResult` settles; reasoning deltas pruned). |
| *(new)* | `crates/core/core-harness/src/skill_loader.rs` | `agentskills.io`-compatible YAML frontmatter + Markdown parser, `include_str!` embedded loader, prose-only local override validator (strictly intersects tools with `ToolRegistry`, never relaxes `GuardianPolicy`). |

### 4.6 `crates/atlas-service` → `core-service` + `poe2-plugin`

| Current file | Destination | Split / Action |
|---|---|---|
| `crates/atlas-service/Cargo.toml` | `crates/core/core-service/Cargo.toml` + `crates/domain-poe2/poe2-plugin/Cargo.toml` | `core-service` has zero `poe2-*` deps; `poe2-plugin` holds domain service orchestration. |
| `crates/atlas-service/src/lib.rs` (~1835 lines) | **Split:** `core-service/src/lib.rs` + `poe2-plugin/src/service.rs` | **To `core-service`:** `SecretVault` handle, `broadcast::Sender<SessionEventEnvelope>` event bus, active `MissionCancelToken` map, `force_close_confirmed` / close-guard coordination, `ClerkAuthState` handle, generic `AiProvider` probe/selection contracts.<br>**To `poe2-plugin`:** `AtlasService` / `Poe2Service` orchestration (`filter_target`, `staging_dir`, `backup_dir`, `ggg_bucket`, `eco_bucket`, `ggg_oauth`, `last_mode_b_capture_utc`, PoB2 import, market refresh, Time Machine, setup wizard, `.filter` stage/apply, snapshot assembly). |

### 4.7 Removed & Updated Surfaces

| Current path | Action | Details |
|---|---|---|
| `crates/atlas-preview/` | **DELETE** | Remove entire crate and its `Cargo.toml` workspace member entry (zero HTTP servers in workspace). |
| `src-tauri/Cargo.toml` | **UPDATE** | Replace `atlas-*` deps with `core-*` and `poe2-*` deps. |
| `src-tauri/src/lib.rs` | **UPDATE** | Update re-exports and wire `core-service` + `poe2-plugin` inside the single Tauri desktop binary. Keep `cowork-studio`, `overlay-card`, `overlay-hud`, System Tray, and `CloseRequested` guard intact. |
| `src-tauri/src/tests.rs` | **UPDATE** | Repoint imports to `core-*` and `poe2-*`; preserve all existing tests and snapshot replays (`tests/snapshots/session.v1.*.jsonl`). |
| `ui/bridge.js` | **UPDATE** | Strip `httpJson(...)` and every `fetch("/api/...")` / SSE fallback branch; keep strictly `window.__TAURI__.core.invoke` + Tauri event listeners. |
| `.github/workflows/windows-ci.yml` | **UPDATE** | Remove `cargo build -p atlas-preview ...`, `preview_server.exe`, and `open-atlas-preview-windows-x64.zip` packaging/release steps. |
| `Cargo.toml` | **UPDATE** | Replace workspace members & `[workspace.dependencies]` with the 9 new crates. |
| `README.md` | **UPDATE** | Reflect new workspace topology, remove `atlas-preview` run commands, and document Local + BYOK MVP #1 scope. |

---

## 5. Verification Gates (for the future refactor PR)

When implementation begins on a dedicated branch (`refactor/core-domain-poe2` from `206b370`), the split is complete only when:

1. `cargo check --workspace --all-targets --locked` passes with zero warnings for unused/leaked imports.
2. `cargo test --workspace --locked` passes with at least the baseline **42/42** tests (plus any new `core-storage` zero-table & `InMemorySessionStore` tests).
3. `node verify/check-currency-unit.mjs` passes (`NULL != 0` preserved across EX/CH/DIV).
4. **Dependency audit:** `cargo tree -p core-types -p core-auth -p core-storage -p core-harness -p core-service` shows **zero** `poe2-*` crates and **zero** HTTP server crates (`axum`, `tower-http`, etc.).
5. **Diff audit:** `gitnexus detect_changes` (or `git diff 206b370...HEAD`) confirms no unintended behavior change, intact ES/EN i18n, and zero remaining references to `atlas-preview` / `preview_server`.
6. Snapshot fixtures under `tests/snapshots/session.v1.*.jsonl` replay cleanly through `core-types::MissionProjection`, plus **3 new keyless replay fixtures** executed through `AgentRuntime`:
   - `session.v1.null_vs_zero_suppression.jsonl` (SQL `NULL` stays JSON `null`, rejects zero-coercion and Tool Suppression).
   - `session.v1.filter_hitl_and_loop_breaker.jsonl` (`HITL_REQUIRED`, `PATH_JAIL`, `POLICY_BLOCK`, repeat-call breaker at #2, `.bak` + CRLF preservation + atomic swap on verified `diff_sha256`).
   - `session.v1.ollama_think_chunk_cancel.jsonl` (`<think>` scrubbed from content/history, multi-chunk `index: 0`/`index: 1` tool calls preserved, mid-tool `CancelToken` abort with zero deadlock or partial staging).

---

## 6. Deferred Decisions & Revisit Triggers

- **Untrusted third-party executable plugins:** revisit compiled `DomainPlugin` only if community code plugins (beyond prose-only `SKILL.md` overrides) are added — introduce capability-restricted WASM or external `rmcp` stdio isolation.
- **Promoting `SubagentSpec` to parallel fan-out:** revisit 0-subagent default only when users run frontier cloud endpoints or ≥24 GB local GPUs (32B+ MoE models) for multi-source synthesis.
- **Cross-step temporal security policies:** back `GuardianPolicy` onto `strands`'s `dogwood` feature if *AI Game Modder* needs multi-file transactional invariants across call sequences.
- **Cloud LLM Credits Gateway (stateless proxy):** deferred post-MVP #1; Clerk Desktop Auth Handoff remains an isolated, optional plane in `core-auth`.
- **Dual-licensing `crates/core/*`:** workspace remains `AGPL-3.0-or-later` today; revisit when extracting/publishing `core/*` for secondary verticals (*Sim Rally Cowork*).
- **Native Windows Win32 overlay flags & WGC OCR:** tracked separately after workspace split completes.
