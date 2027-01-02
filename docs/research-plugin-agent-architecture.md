# Deep Research Prompt: Minimal Agent Harness + Domain Plugin & Subagent Architecture for Local-First Desktop Apps

> Copy and paste everything inside the **Prompt** section below into Deep Research.

---

## Prompt

I am architecting **Open Atlas**, a local-first, single-binary **Rust + Tauri v2** desktop application for Windows (with macOS dev) built around an agnostic core engine (`crates/core/*`) and swappable domain plugins (`crates/domain-poe2/*` for MVP #1, followed sequentially by *Sim Rally Cowork* and a bounded *AI Game Modder*).

### Fixed Constraints (do not propose contradicting these)
- **Single native binary in Rust + Tauri v2 + System Tray:** Zero sidecars (no Node/Bun/Python at runtime), zero persistent local HTTP servers. Communication with the WebView is exclusively Tauri IPC.
- **100% local deterministic agent harness:** The agent loop, `SKILL.md` playbook loader, JSON compaction, `max_steps`, deny-only guardrails, and coarse deterministic tools live in `crates/core/core-harness` wrapping the Rust **`strands` (`0.1.0`)** SDK behind an anti-corruption trait (`AgentRuntime`). Neither core crates nor plugins leak `strands::*` types outward.
- **Schema-agnostic storage:** `core-storage` is a pure SQLite WAL actor/pool with **zero** mandated tables so a consumer can build a minimalist DB-less chatbot on top of `core-harness` (`SessionStore` trait with `InMemorySessionStore`). Each plugin owns its own SQLite tables and migrations.
- **Small local models first (Qwen 7B–14B via Ollama / LM Studio) + BYOK cloud:** The harness must minimize tool-calling errors, hallucinated arguments, and context bloat on 7B–14B quantized local models, while working identically against OpenAI/Anthropic/OpenRouter/Groq BYOK endpoints.
- **Strict Human-in-the-Loop & `NULL != 0` integrity:** File edits (e.g., `.filter`) always go through staging → deterministic validation → `.bak` backup → diff → 1-click user approval → atomic replace. Missing data is strictly `NULL`, never `0`.
- **Single open architectural question:** How should **`core-harness`** expose registration of a **root agent, subagents (e.g., `Agent::as_tool`), coarse deterministic tools, `SKILL.md` playbooks, and domain-specific deny-only guardrails** so that `domain-poe2` (and future plugins) plug cleanly into a minimal `strands`-based core?

### Research Questions
1. **Production patterns in modern desktop/local-first AI apps (2024–2026):**
   How do apps like **Claude Desktop / Cowork**, **Cursor**, **Zed**, **OpenCode**, **Continue**, **Jan**, **Goose (Block)**, **Codex CLI**, **Windsurf**, and **Tauri/Rust AI agents** architect the boundary between:
   - a minimal core agent runtime,
   - pluggable domain/root agent personas,
   - subagents / delegated specialists,
   - deterministic tools, and
   - declarative `SKILL.md` / instruction playbooks (progressive disclosure vs eager system-prompt injection)?

2. **Compile-time Rust traits vs declarative manifests vs hybrid:**
   Compare three concrete plugin-registration designs for a **single-binary Rust desktop app** (no dynamic `.so`/`.dll` loading or WASM sandbox required for first-party plugins):
   - **Option A — Static Rust `DomainPlugin` trait:** Root agent prompt, subagents (`SubagentSpec`), tools (`ToolSpec` + typed Rust handlers + JSON Schema), and `GuardianPolicy` compiled in via Cargo crate dependency.
   - **Option B — Fully declarative disk manifests + `SKILL.md`:** Agent/subagent definitions, tool allowlists, routing hints, and prompts loaded from disk (YAML frontmatter + Markdown) with hot-reload, while only primitive tool handlers stay in Rust.
   - **Option C — Hybrid (typed Rust capabilities + declarative `SKILL.md` playbooks):** Rust plugin registers typed deterministic tools, SQLite repository, and deny-only safety invariants; root/subagent composition, workflow instructions, and task playbooks live in versioned `SKILL.md` files (bundled via `include_str!` / embedded assets with optional local override).

   Evaluate each on: testability, hot-iteration speed, Qwen 7B–14B reliability, safety/guardrail bypass risk, multi-vertical reuse (*PoE 2* → *Sim Rally* → *Game Modder*), and simplicity in Rust (compile times, trait ergonomics, avoiding over-engineering).

3. **Subagent / Specialist ergonomics for Qwen 7B–14B:**
   - What is the empirically most reliable pattern when running small local models (7B–14B) on a consumer GPU playing a heavy game alongside it:
     - Single root orchestrator calling subagents via `Agent::as_tool` (`preserve_context: false`)?
     - Deterministic Rust triage/router picking ONE specialist per turn before invoking the LLM?
     - Progressive `SKILL.md` activation (load 1 skill playbook per mission instead of stuffing 7 specialist prompts)?
   - How do modern harnesses prevent ping-pong handoffs, schema drift, malformed JSON tool arguments, and `<think>` tag leakage?

4. **Rust `strands` SDK / anti-corruption layer specifics:**
   - Check the latest real capabilities and idiomatic patterns for composing tools, `Agent::as_tool` subagents, hooks (before/after tool call, deny-only guardrails), streaming events, and structured output validation in Rust agent SDKs (`strands`, `rig`, `genai`, `goose-mcp` / `rmcp` architecture patterns — keeping `strands` behind `AgentRuntime`).
   - Identify concrete pitfalls when wrapping `strands` behind a plugin trait (lifetimes, `Send + Sync`, tool schema generation with `schemars`, cancellation propagation, error normalization).

5. **Concrete recommendation & minimal API sketch:**
   - Recommend **one** primary design (and note when to revisit it) tailored to Open Atlas's exact constraints.
   - Provide a **minimal, idiomatic Rust trait/struct sketch** (≤ 120 lines of pseudocode/Rust) showing:
     - `core-harness`: plugin registration interface, `SKILL.md` frontmatter schema, `ToolRegistry`, `GuardianPolicy`, optional `SessionStore`.
     - `domain-poe2`: registering 1 root agent + 3 MVP missions (`.filter` staging, PoB2+market upgrades, `Client.txt` campaign audit) vs 7 specialists.
   - List 3 concrete failure modes to test via keyless replay fixtures (`session.vN.jsonl`) before shipping.

### Output Format
- Cite primary sources (official docs, GitHub repos, engineering posts, source files, exact versions/dates where possible).
- Use concise comparison tables; avoid vague hype or enterprise multi-tenant microservice advice.
- Clearly distinguish **verified fact** from **architectural inference**.
