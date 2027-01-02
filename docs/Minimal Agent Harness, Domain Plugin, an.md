Minimal Agent Harness, Domain Plugin, and Subagent Architecture for Open Atlas

Open Atlas should adopt Option C (Hybrid) as its plugin registration architecture: a compile-time Rust DomainPlugin trait owns typed coarse tools, per-plugin SQLite WAL migrations, deterministic mission triage, opt-in stateless SubagentSpec declarations, and unbypassable deny-only GuardianPolicy invariants, while task workflows and mission instructions live in agentskills.io-compatible SKILL.md playbooks embedded via include_str! with an optional prose-only local override. To maximize reliability on quantized Qwen 7B–14B models sharing a consumer GPU with Path of Exile 2, core-harness should run a single root agent paired with deterministic Rust triage and progressive SKILL.md activation—loading one mission playbook and 2–5 coarse tools per turn—rather than a 7-specialist Agent::as_tool swarm, reserving stateless Agent::as_tool (preserve_context: false, max_depth = 1) strictly as an opt-in quarantine worker for high-volume text synthesis.

Three verified facts from the official Rust strands 0.1.0 SDK (strands-agents/harness-sdk, released December 1, 2026) directly shape how core-harness must implement its AgentRuntime anti-corruption layer. First, strands 0.1.0 requires Rust Edition 2024 / MSRV 1.96+ and does not implement a native Ollama provider in Rust; Ollama and LM Studio must route through OpenAIModel (default-features = false, features = ["openai", "anthropic"] to omit the default AWS Bedrock provider) using OpenAIApi::Chat and a custom base_url. Second, strands 0.1.0 shipped with a streaming bug (Issue #6803 in strands/src/models/openai/chat.rs::map_delta, resolved post-release in PR #7170 on December 15, 2026) that silently drops all parallel tool calls except the last one on Ollama/LM Studio chunked SSE streams. Third, strands's SkillConfig::allowed_tools field is explicitly not enforced, and hooks attached dynamically via agent.add_hook() do not run inside subagents—requiring core-harness to enforce tool scoping and deny-only guardrails inside a strands::plugins::Plugin attached uniformly to every root and child agent builder.

Throughout this brief, empirical results and source-verified SDK behaviors are distinguished as verified facts, while Open Atlas design choices and cross-vertical projections are explicitly marked as architectural inferences.

Production Desktop and Local-First Agent Patterns (2024–2026)

Between late 2024 and late 2026, production desktop and local-first coding and cowork agents converged on a five-layer boundary: a minimal compiled core loop owning lifecycle limits, streaming, and policy hooks; native deterministic tools; compact always-on rules or persona kernels; progressively disclosed SKILL.md playbooks; and context-isolated subagents restricted to narrow, non-recursive delegation. Verified facts across ten reference architectures show where these seams held up in practice and where naive abstractions broke under desktop workloads.

System / Runtime	Core Runtime & IPC	Pluggable Domain / Persona Boundary	Subagents / Delegation	Deterministic Tools	Playbooks / Rules Loading	Key Production Lesson for Open Atlas
Claude Desktop / Cowork & Claude Code	Shared agentic engine (Cowork merged into Claude Sep 16, 2026); Cowork uses local Linux VM, Claude Code uses local HITL sandbox	Plugins bundle .claude-plugin/plugin.json, skills/, agents/*.md, hooks/hooks.json, and .mcp.json	Isolated context windows via agents/*.md; tools/disallowedTools narrow scope; plugin subagents ignore frontmatter hooks, mcpServers, permissionMode, and initialPrompt	Native filesystem/bash + MCP connectors; hard policy enforced in PreToolUse hooks	3-level progressive SKILL.md (frontmatter metadata, triggered body, on-demand resources); third-party audit of the 17 official plugins notes skills absorbed commands (181/186 components)	Keep a hard separation between advisory Markdown (CLAUDE.md/rules) and compiled hook enforcement; never allow subagent Markdown to weaken host hooks
Cursor	VS Code fork + proprietary Tab/Composer engine	.cursor/rules/*.mdc, .cursor/agents/, VS Code extensions	Single-level custom subagents (.cursor/agents/); up to 8 cloud background agents with no nesting (per secondary tool guides)	Built-in editor/terminal tools + MCP servers	Scoped .mdc frontmatter (globs, alwaysApply, "Apply Intelligently") + procedural SKILL.md	Overlapping rule globs cause silent last-loaded-wins conflicts; keep scopes disjoint and active tool counts minimal
Zed	Native Rust GPUI editor; built-in Agent Panel + external BYOA via ACP SDK 5.10.0	Profiles (Write/Ask/Minimal/custom) for tool grouping; .rules, CLAUDE.md, AGENTS.md, .agents/skills	Internal spawn_agent (agent/src/subagent.rs) + external ACP agent threads	Native Rust buffer/LSP/git tools + per-server MCP toggles	Passive rules files; active commands, hooks, and skills under phased proposal (#57890)	Memory safety warning (#60134): agent/ACP threads referencing 300–536 MiB workspace log files grew Zed main RSS to 20–28 GB (systemd-oomd kill); never inline raw logs
OpenCode	CLI/server harness with V2 session runner	.opencode/agents/<name>.md or opencode.jsonc (primary, subagent, all)	Background child sessions with fresh context; built-in general subagent cannot spawn subagents	Ordered permissions rules (action, wildcard resource, allow/ask/deny; last match wins)	SKILL.md + per-agent system prompt; steps cap strips tools on final turn to force text summary	Models frequently miss auto-triggered skills (#7418/#7457), requiring explicit invocation paths; stripping tools on the final step prevents unfinished loops
Continue	VS Code / JetBrains extension + CLI (cn)	YAML/Markdown assistant blocks (config.yaml)	Mode split (Agent / Chat / Edit / Autocomplete) rather than multi-agent swarms	MCP servers + built-in workspace tools; manual capabilities: [tool_use] toggle for Ollama	.continue/rules/*.md joined in lexicographical order (01-, 02-) via globs/alwaysApply	Local Ollama models claiming tool support frequently fail silently; deterministic capability profiling and explicit fallbacks matter
Jan (Menlo Research)	Tauri v2 (src-tauri/) + React WebView; migrated off Electron	Frontend JS extensions (extensions/) + native Rust Tauri plugins (hardware, llamacpp)	Single-assistant profiles	Native Tauri commands (invoke) calling Rust plugins directly with zero internal IPC overhead; MCP + localhost:1337 server + llama.cpp sidecar	Custom assistant system prompts	Validates Tauri v2 IPC into direct in-process Rust plugins, while illustrating why Open Atlas avoids Jan's sidecar binary and local HTTP server
Goose (Block / AAIF)	Rust core (goose) + desktop UI & CLI	Migrating builtin stdio goose-mcp extensions into in-process Rust Platform Extensions (#7675, Mar 2026)	delegate tool (ad-hoc, source-based, combined) + task-specific sub-recipes; split out of summon	Privileged in-process Rust tools + build-time bundled/locked MCP configs	Skills and Recipes retained natively in core (not toggleable extensions)	Key validation: Block moved first-party tools out of stdio MCP into in-process Rust, rejected wrapping external ACP loops inside its provider loop (#11384), and hit replay backpressure drops above ~1,024 blocks (#11559)
Codex CLI (codex-rs)	Modular Rust workspace (core, skills, rollout, protocol)	AGENTS.md + codex-rs/skills embedded via include_dir! with hashed .marker cache	Experimental subagents; multi_agents.rs forbids proactive spawning for ordinary reasoning efforts unless explicitly requested (#36973)	Approval policies + OS sandboxes; deterministic rollout JSONL store	Progressive SKILL.md discovery; explicit mentions (mentions.rs) + SkillPolicy	Direct blueprint for single-binary embedded SKILL.md assets; also shows successful subagent returns must be hard-capped (#40526 10K-token spill bug)
Windsurf	VS Code fork + Cascade agent	Workspace/global Rules, Workflows, Skills, and Cascade Hooks (v1.12.41 per secondary coverage)	Parallel multi-agent sessions (Wave 13, Dec 2025 per secondary coverage)	Codebase indexing + MCP + programmatic Cascade Hooks for policy/PII checks	Official triad: Rules (short persistent), Workflows (manual-only), Skills (auto-detected + supporting files)	Clear distinction between manual deterministic triggers, auto-selected playbooks, and programmatic policy hooks
Rust Agent Libraries (rig, agentai, agentd, Tauri v2)	tauri::ipc::Channel<T> for ordered streaming; Tokio async islands	Trait-based plugins & stateless agent configs owning external Conversation (agentai)	Process-group supervision (agentd) or explicit PromptHook control (rig v0.30)	ToolCallHookAction::Skip { reason } (rig v0.30) returns structured denials to the LLM	HistoryProcessor (agentai) prunes reasoning and images from finished turns	Use tauri::ipc::Channel rather than global Events for token streams (Events eval JS and can arrive out of order); prune reasoning traces between turns

A decisive shift in 2025–2026 agent engineering is the move from eager system-prompt injection (dumping all domain rules and tool specs upfront) to 3-level progressive disclosure standardized around SKILL.md (agentskills.io, reported as contributed to the Linux Foundation's Agentic AI Foundation in October 2026). Under Anthropic's official Skills architecture and the agentskills.io specification, Level 1 loads only concise YAML metadata (name ≤ 64 chars and description ≤ 1,024 chars, ~100 tokens per skill) at startup; Level 2 loads the SKILL.md Markdown body (recommended <5,000 tokens / <500 lines) only when triggered; and Level 3 fetches scripts or reference files strictly on demand. At the same time, Goose's March 2026 consolidation (aaif-goose/goose#7675)—abandoning separate goose-mcp stdio processes for built-ins in favor of in-process Rust Platform Extensions while keeping Skills native to the core—confirms that Open Atlas's zero-sidecar single-binary constraint aligns with the direction mature Rust desktop agents have settled on.

Architectural inference: Two verified desktop failure reports also dictate concrete core-harness data-plane rules. Because Zed's 20–28 GB RSS explosion (zed#60134) stemmed from pulling 300–536 MiB workspace logs into active agent state, domain-poe2's Client.txt campaign audit tool must stream-tail and aggregate logs inside Rust, returning only compact JSON summaries to the model. Likewise, because Goose's session replay (goose#11559) dropped subscribers when bursting >1,024 content blocks without backpressure, Open Atlas should paginate historical thread reads via standard Tauri invoke commands and reserve tauri::ipc::Channel<HarnessEvent> strictly for live streaming turns.

Plugin Registration: Static Traits vs. Declarative Manifests vs. Hybrid

For a single-binary Rust desktop app where first-party verticals (domain-poe2, Sim Rally Cowork, and a bounded AI Game Modder) link statically via Cargo without dynamic .dll/.so loading or WASM sandboxing, the core design choice is where to place the boundary between compiled Rust and declarative assets.

Evaluation Dimension	Option A: Static Rust DomainPlugin Trait	Option B: Fully Declarative Disk Manifests + SKILL.md	Option C: Hybrid (Compiled Rust Capabilities + Embedded SKILL.md Playbooks)
Testability	Highest. Prompts, tool schemas, routing, and policies compile-check and unit-test directly without disk fixtures.	Moderate. Requires manifest parsers, mock directory trees, and runtime cross-validation; drift between YAML names and Rust handlers surfaces only at runtime.	High. Rust tools, schemas, triage, and GuardianPolicy unit-test directly; embedded SKILL.md files parse and cross-validate against ToolRegistry inside cargo test.
Hot-Iteration Speed	Slow. Editing a PoE 2 workflow prompt or mission checklist triggers cargo build and Tauri binary relink.	Fastest. Edit YAML/Markdown on disk and hot-reload without recompiling Rust.	Fast for prose, safe for code. Optional dev/local override folder hot-reloads SKILL.md workflow instructions without relinking, while compiled safety invariants stay fixed.
Qwen 7B–14B Reliability	High when disciplined, though slow recompiles encourage bundling broad catch-all prompts into Rust string constants.	Lowest. Manifest sprawl easily creates overlapping descriptions, conflicting rules (documented in Cursor .mdc setups), or >15 active tools—inducing choice paralysis on 7B–14B models.	Highest. Enforces strict single-mission activation and 2–5 tool views in Rust while enabling rapid empirical prompt iteration against keyless Qwen 7B–14B replay fixtures.
Safety & Guardrail Bypass Risk	Lowest. Disk edits or downloaded files cannot expand tool scopes or bypass HITL staging.	High. Anthropic's official security docs warn to treat Skills like installed software, and strands 0.1.0 SkillConfig::allowed_tools is not enforced. Tampered manifests could widen tool access or weaken approval gates.	Very Low. Compiled GuardianPolicy is strictly deny-only and authoritative; local SKILL.md overrides can refine reasoning or narrow tools but can never add tools, widen path jails, or bypass HITL tokens.
Multi-Vertical Reuse (PoE 2 → Sim Rally → Game Modder)	Good, though frequent game patches, league resets, or mod-workflow tweaks force full binary releases.	Poor for rich domain logic. Sim Rally telemetry decoding, PoB2 XML math, plugin-owned SQLite WAL migrations, and atomic .filter/mod patching require stateful Rust code beyond YAML.	Optimal. Each vertical is one self-contained Cargo crate owning its SQLite tables, deterministic parsers/stagers, and safety boundary, while workflow playbooks evolve rapidly as portable SKILL.md files.
Simplicity & Ergonomics in Rust	Simple with plain traits (skipping custom proc-macros per SkilJ's design rationale); minimal workspace compile overhead.	Deceptively complex. Forces building a custom YAML DSL interpreter, glob permission matcher, file watcher, symlink sanitizer (cf. Codex #56162), and dynamic schema binder.	Simple and idiomatic. One compact DomainPlugin trait + standard frontmatter parser + include_str!. Zero proc-macros, fast incremental workspace builds (changing domain-poe2 never recompiles core-harness or strands).

Architectural inference grounded in verified facts: Option B violates Open Atlas's safety and simplicity invariants for two documented reasons. First, verified design choices in both Claude Code and strands 0.1.0 confirm that declarative frontmatter cannot serve as a security boundary: Claude Code strips hooks, mcpServers, and permissionMode from plugin subagent frontmatter, and strands-rs/strands/src/vended_plugins/skills/skill.rs explicitly marks allowed_tools as (experimental, not enforced). Second, writing a generic disk-manifest permission interpreter recreates half of OpenCode or Cedar before MVP #1 ships. Conversely, Option A slows iteration precisely where game companions change weekly—balance patches, filter syntax conventions, telemetry coaching heuristics, and game-modding checklists.

Option C strikes the right compile-time boundary by adapting the embedded-skill pattern verified in openai/codex (codex-rs/skills/src/lib.rs):

1. Compiled Authority (DomainPlugin in Rust): Owns plugin-specific SQLite WAL migrations (core-storage remains 100% schema-agnostic), typed coarse DomainTool handlers, deterministic mission triage, opt-in SubagentSpec declarations, and the deny-only GuardianPolicy.

2. Embedded Playbooks (include_str!): Bundles each mission's SKILL.md directly inside the single native binary, preventing missing-asset failures on Windows and guaranteeing deterministic CI replay snapshots.

3. Bounded Local Override (Prose Only): In dev mode or an explicit user override directory, core-harness may substitute a local SKILL.md matching an existing mission_id, strictly intersecting its requested tools list against registered tools and never permitting Markdown to relax GuardianPolicy.

Subagent and Specialist Ergonomics for Qwen 7B–14B Alongside Heavy Games

Designing agent topology for Open Atlas requires balancing two constraints simultaneously: consumer GPU VRAM contention during active gameplay and non-linear reliability degradation across multi-turn chains on 7B–14B models. No independent peer-reviewed benchmark was found that directly compares Agent::as_tool vs. deterministic Rust routing vs. progressive SKILL.md activation on Qwen 7B–14B; accordingly, the architectural recommendation below synthesizes verified hardware profiling, tool-calling benchmarks, and multi-agent failure studies.

Consumer GPU VRAM Contention While Gaming

Hardware optimization benchmarks (pcoptimizedsettings.com) and community GPU telemetry for Path of Exile 2 report 5–6 GB VRAM at Medium texture quality and 6–8 GB VRAM at High/Ultra across 1080p and 1440p, with dense endgame maps and towns holding roughly 6.0–6.6 GB active. Alongside that load, independent hardware testing on an 8 GB NVIDIA RTX 3070 using llama.cpp (Q4_K_M, Flash Attention ON; localllm.in, updated April 1, 2026) demonstrates a sharp offload cliff: models fitting 100% inside VRAM (Qwen3.5-9B, and GLM-4.6V-Flash through 16K context) sustain 55–58 tokens/sec, whereas spilling even 4 layers to system RAM drops GLM-4.6V-Flash by ~70% (from 58.2 t/s at 4K and 54.9 t/s at 16K down to 17.4 t/s at 32K) and stalls partially offloaded 12B–14B models (Nemotron Nano 12B, Gemma 3 12B, Phi-4 14B) at 1.8–10.9 t/s, with prefill falling from 1,932 t/s (Qwen3.5-9B at 4K) to 169–570 t/s.

Context architecture compounds this gap. Model-card memory calculations compiled by vdf.ai (October 6, 2026) show that full-attention 8B models require 4.6–5.4 GB of 16-bit KV cache for a single 32K-token session (Ministral 3 8B: 4.6 GB across 34/34 layers; Granite 4.2 8B: 5.4 GB across 40/40 layers), whereas hybrid linear/full-attention models like Qwen3.5-9B keep a growing KV cache in only 8 of 32 layers, needing 1.1 GB at 32K (and 128–512 MiB at 4K–16K).

Architectural inference: Once Path of Exile 2 claims 5–8 GB of VRAM alongside Windows desktop compositor overhead, a 12–16 GB gaming GPU leaves tight headroom for a Q4_K_M 7B–9B model (4.5–5.9 GB weights) and virtually none for a second concurrent subagent KV cache or bloated 32K-token prompts. Keeping active turn contexts in the 4K–8K range (~128–256 MiB KV cache on Qwen3.5-9B) protects both local token speed and Path of Exile 2 1% low frame times.

Empirical Tool-Calling Accuracy vs. Multi-Turn and Multi-Agent Collapse

Four bodies of verified evidence show that quantized Qwen 8B–14B models handle narrow, single-hop tool calling well while degrading rapidly as turn counts, tool counts, and inter-agent hops increase. First, in Docker's practical evaluation of 21 models across 3,570 test cases on an M4 Max (vendor engineering blog, June 30, 2025), qwen3:14B-Q4_K_M reached 0.971 F1 (matching gpt-4 at 0.974, though at ~142 s vs. ~5 s average batch latency) and qwen3:8B-Q4_K_M scored 0.919 F1 (close to unquantized qwen3:8B-F16 at 0.933 and ~84 s latency), observing no meaningful tool-calling degradation from 4-bit quantization. On newer vendor-reported model cards compiled by vdf.ai (October 2026), Qwen3.5-9B posts 66.1 on BFCL-V4 and 79.1 on TAU2-Bench (caveat: vendor harnesses differ across TAU2-Bench, making cross-vendor scores non-comparable).

Second, across the April 2026 Berkeley Function Calling Leaderboard (BFCL) snapshot cited by vdf.ai, open models lose ground sharply when moving from single-turn calls to multi-turn loops: Qwen3-32B (FC) falls from 82.01% to 47.87% (-34.1 percentage points), Llama 3.3 70B Instruct (FC) drops from 76.61% to 21.50% (-55.1 pp), and Gemma 3 27B (prompt) falls from 74.54% to 10.75% (-63.8 pp). (Caveat: this BFCL snapshot predates Qwen3.5 and Gemma 4.) Illustrative compounding probability underscores the penalty of extra hops: at 85% per-turn reliability, a 2-step mission succeeds 0.85² = 72.3% of the time, whereas a 6-step orchestrator-to-subagent-to-tool chain succeeds only 0.85⁶ = 37.7% of the time.

Third, UC Berkeley's MAST study (Cemri et al., March 2025, arXiv:2503.13657, analyzing 1,642 runs across 5–7 frameworks) observed 41%–86.7% multi-agent failure rates across benchmarks, clustering into System Design / Specification (~41.8%–44.2%), Inter-Agent Misalignment (~32.3%–36.9%), and Task Verification (~21.3%–23.5%), with Step Repetition (15.7%–17.1%), Unaware of Termination Conditions (9.8%–12.4%), and Disobeying Task Specification (11.0%–11.8%) leading the taxonomy. (Exact category shares vary slightly across the 14-mode and 16-mode MAST revisions.) Fourth, tool-selection selectivity research on BFCL (arXiv:2605.24660v2, June 7, 2026) showed that shorter adaptive tool shortlists lifted even Claude Sonnet 4.6 from 87.1% (fixed 5 tools) to 93.1%, and from 60.9% to 76.8% on medium-difficulty queries. Separately, arXiv:2606.25605v1 (June 2026) documents Tool Suppression, where combining strict structured output constraints with tool calling leads models to skip tools and emit schema-valid placeholder nulls/empties or tool-free hallucinations. (Quantitative per-model breakdowns from arXiv:2606.25605v1 were unavailable in the source record, so this mechanism is treated qualitatively rather than extrapolated numerically.)

Ergonomic Comparison of Specialist Patterns for Qwen 7B–14B

Pattern	LLM Hops / Turn	Active Context & Tool Surface	Reliability on Qwen 7B–14B	Main Failure Modes	Verdict for Open Atlas
1. Root Orchestrator + Agent::as_tool (preserve_context: false)	≥ 2–4	Orchestrator holds 3–7 subagent specs; child loads separate prompt/tools	Low–Moderate. Compounding hop errors + VRAM/latency overhead; strands AgentDelegation cancels mixed tool batches	Routing mis-delegation, unbounded child returns (codex#40526), empty {} input errors (seen in Python strands#5037), lost detail across hops	Reject as primary router. Retain only as an opt-in, depth-1 quarantine worker for noisy text synthesis.
2. Deterministic Rust Triage → 1 Specialist / Mission	1	Minimal: 1 mission prompt + 2–5 coarse tools (~800–1,500 tokens)	Highest when intent is explicit; directly aligns with Anthropic's routing workflow guidance	Brittle on ambiguous free-form multi-intent user chat	Primary fast path (UI mission buttons, /slash commands, file drops, deterministic keyword rules).
3. Progressive SKILL.md Activation (1 Root Agent)	1–2	Startup: ~100 tokens/skill metadata; Active: 1 skill body (target <1.5K tokens for 7B–14B; spec ceiling <5K)	High once activated; avoids stuffing 7 specialist prompts into context	Small models occasionally miss auto-triggering (opencode#7418) or spend 1 extra turn calling activate_skill	Primary fallback path when deterministic triage returns None.

Architectural inference: Open Atlas should pair Pattern 2 (Deterministic Rust Triage) as its zero-overhead fast path with Pattern 3 (Progressive SKILL.md Activation) as its conversational fallback on one root agent:

1. Deterministic fast path (zero extra LLM turns): Clicking a mission UI button, typing a /slash command, or matching unambiguous domain markers inside DomainPlugin::triage() selects one mission_id, injects that mission's embedded SKILL.md body into the turn instructions, and restricts ToolRegistry to that mission's 2–5 coarse tools.

2. Progressive fallback: When triage() returns None, the root agent sees only its compact persona kernel (≤400 tokens), Level-1 name/description metadata for available skills (~60–100 tokens each), and an activate_skill(mission_id) tool that dynamically loads the playbook and exposes that mission's scoped tools on the next iteration of the same loop without spawning a second agent.

3. Quarantine escape hatch (Agent::as_tool, preserve_context: false, max_depth = 1): Only when a future plugin explicitly registers a SubagentSpec to isolate noisy unstructured text synthesis does core-harness expose a stateless child agent—capping its returned summary at max_return_tokens (e.g., 1,000 tokens, directly preventing the Codex #40526 10K-token parent spill bug).

Harness Defenses Against Ping-Pong, Schema Drift, NULL != 0, and <think> Leakage

Ping-pong handoffs and runaway loops (Architectural inference): Omitting peer-to-peer Swarm topologies eliminates handoff cycles structurally (and strands Rust 0.1.0 does not implement Graph or Swarm orchestration regardless). Hard InvokeLimits (turns: Some(6) for 7B–14B turns, plus total_tokens caps) bound runaway runs, while a duplicate tool-call breaker inside GuardianPolicy denies any identical (tool_name, canonical_args_hash) repeated twice in a turn—directly addressing MAST's #1 failure mode (Step Repetition). Mirroring OpenCode's steps mechanism, stripping tools on the final allowed turn forces a concise terminal summary rather than an abrupt tool-call cutoff.

Schema drift, malformed JSON, and NULL != 0 integrity: Applying Anthropic's poka-yoke Agent-Computer Interface (ACI) principle, Open Atlas should collapse multi-step low-level tool chains (read, patch, validate, backup, diff) into single coarse deterministic Rust tools with flat, minimal schemas (temperature <= 0.1 per Mistral's production card advice, and "parallel_tool_calls": false for local endpoints). Never enforce structured_output_schema on the same turn as open tool calling, which triggers Tool Suppression. To enforce NULL != 0 structurally rather than via soft prompt rules—since models routinely omit optional fields or substitute zeros/placeholders when pressured into strict schemas—forbid #[serde(default)] on domain metrics (price_divines, chaos_res, dps_delta), serialize every nullable Option<T> as a required nullable JSON Schema union ("type": ["number", "null"] listed in "required"), and validate all tool arguments deterministically in Rust with zero silent type coercion.

<think> tag leakage and local parser traps: Three verified 2025–2026 failures demonstrate why core-harness cannot trust local servers to handle reasoning tags cleanly. In LM Studio #1592 / #453, the server parser scanned inside <think>...</think> blocks for tool-call syntax; whenever Qwen3.5 or DeepSeek-R1 reasoned about tool syntax, the parser triggered a failed tool call, returned the error, and trapped the model in an infinite self-triggering loop—immediately cured by setting enable_thinking = false. In Ollama #10809 / #13154, passing think=False exhibited regressions on Qwen3 models where reasoning leaked directly into content while thinking returned None, and Qwen3.5 dropped support for Qwen3's /think and /no_think soft prompt switches. In NousResearch hermes-agent#129440, models leaving a tool call inside the reasoning channel caused "reasoning-only clean stop" logic to promote raw chain-of-thought into the user-visible answer. Architectural inference: core-harness should default local 7B–14B tool-calling turns to non-thinking mode where the endpoint supports it, and run a stateful streaming <think>...</think> scrubber inside AgentRuntime that routes reasoning deltas exclusively to an ephemeral HarnessEvent::ReasoningDelta UI stream, strips them from visible text and persisted SessionStore history (following agentai's HistoryPruning), distinguishes StopReason::MaxTokens truncation from empty null content, and rejects reasoning-only empty completions as retryable errors.

Wrapping Rust Strands 0.1.0 Behind an Anti-Corruption Layer

Disambiguating the Official Crate and Choosing strands Over strands-harness

Verified fact: Two separate Rust crates share the Strands name on crates.io: strands 0.1.0 (with lockstep strands-macros 0.1.0 and strands-harness 0.1.0) is AWS's official Rust developer preview in strands-agents/harness-sdk (released December 1, 2026; Rust Edition 2024, MSRV 1.96+), whereas strands-agents (0.1.0 / 0.2.0, peitaosu/strands-rs) is an independent community port.

Architectural inference: Open Atlas should wrap strands 0.1.0 directly—not strands-harness (create_harness()). strands-harness bundles coding-agent defaults (shell, write, read, web_search, a Monty Python sandbox for programmatic tool calling, and a background generalist subagent) that conflict with Open Atlas's zero-sidecar, narrow-surface desktop design. Configuring strands = { version = "0.1", default-features = false, features = ["openai", "anthropic"] } disables the default bedrock feature (omitting AWS Bedrock Converse provider crates) while retaining OpenAIModel—which targets OpenAI, OpenRouter, Groq, Ollama, and LM Studio via OpenAIClientConfig::builder().base_url(...) and OpenAIApi::Chat—and AnthropicModel for BYOK Claude.

Verified Capabilities in strands 0.1.0 and Cross-Ecosystem Rust SDK Patterns

Within the official strands 0.1.0 crate, tools can be authored via #[strands::tool], #[tools] impl blocks, or dynamically via FunctionTool::builder(name, desc).input_schema(...).callback(|input, ctx| ...) and the Tool trait (async-trait, Send + Sync + 'static). Wrapping every Arc<dyn DomainTool> inside a FunctionTool inside core-harness's private strands_adapter module keeps strands::* and strands-macros completely out of all plugin crates. Lifecycle interception is provided by 17 hook events, the Plugin trait (name, init_agent(&self, agent: &mut LocalAgent), get_tools), BeforeToolCallEvent::set_cancel("reason"), and InterventionHandler (HumanInTheLoop, plus optional cedar/dogwood authorization features). Execution streams via agent.stream(...) yield AgentStreamEvent (ModelStreamUpdate, BeforeToolCall, AfterToolCall, ToolResult, Interrupt, AgentResult), while agent.invoke_with(prompt, InvokeOptions) attaches InvokeLimits (turns, total_tokens, output_tokens, structured_output_attempts) and CancelSignal, and strands::testing::{MockModel, HookRecorder} enable offline unit testing.

Cross-checking peer Rust SDK architectures reinforces four boundary choices inside AgentRuntime. From rig v0.30 (0xPlaygrounds/rig#1351), returning structured ToolCallHookAction::Skip { reason } feedback instead of hard-killing the loop lets models self-correct on denied calls—the exact semantics strands's BeforeToolCallEvent::set_cancel(reason) provides. From rust-genai (jeremychone/rust-genai#400), streaming adapters must capture usage, stop reasons, tool calls, and reasoning content unconditionally so replay ledgers never miss accounting fields. From agentai, keeping conversation history owned outside the agent lets the harness run deterministic HistoryPruning between turns. Finally, from Goose / rmcp (aaif-goose/goose#7675), keeping first-party tools in-process Rust and leaving strands's mcp (rmcp) feature disabled for MVP avoids unnecessary transport and protocol surface.

Concrete Pitfalls When Wrapping strands 0.1.0 Behind AgentRuntime

All nine pitfalls below reflect verified facts from strands-rs source code, GitHub issues, schemars 1.0 release notes, or local runtime trackers, paired with concrete core-harness mitigations.

#	Verified Pitfall & Primary Source	Impact on Open Atlas	Required Anti-Corruption Mitigation in core-harness
1	No native Ollama provider (strandsagents.com/.../ollama/) + Parallel tool-call chunk drop in 0.1.0 (harness-sdk#6803, models/openai/chat.rs::map_delta, fixed Dec 15, 2026 in PR #7170 / 237c5f6)	Ollama/LM Studio must use OpenAIModel (OpenAIApi::Chat); on unpatched 0.1.0, multi-tool SSE chunks drop all calls except the last, causing silent hallucinations.	Route Ollama/LM Studio via OpenAIModel (base_url: "http://localhost:11434/v1"). Pin strands post-237c5f6 (or 0.1.1+) and pass "parallel_tool_calls": false in params for local 7B–14B profiles.
2	&mut Agent exclusivity vs. concurrent Tauri IPC (invoke/invoke_with/tool take &mut Agent)	Holding a Mutex<Agent> across an active stream blocks concurrent Tauri cancel_turn or approve_patch commands if they acquire the same lock.	Drive each active session inside a dedicated Tokio task while storing CancelHandle and pending HITL approval oneshots in separate lock-free maps keyed by SessionId.
3	Hooks via agent.add_hook() do NOT propagate to subagents (docs/user-guide/harness/configure/subagents/)	Subagents spawned via Agent::as_tool or delegation could bypass ad-hoc GuardianPolicy hooks attached post-build.	Package GuardianPolicy inside a strands::plugins::Plugin (Send + Sync + 'static) passed to .plugins([...]) on every root and child Agent::builder() created inside strands_adapter.
4	InvocationState is shared by reference across Rust Agent::as_tool (unlike Python, which passes a copy)	Mutating per-agent scratchpad (turn counts, duplicate-call trackers) inside InvocationState causes parent/child corruption.	Treat InvocationState as strictly immutable per-request context (SessionId, approval ledger handle); keep per-agent counters in plugin-local Arc<Mutex<HashMap<AgentInstanceId, ...>>> with PoisonError::into_inner recovery (as in agent_delegation.rs).
5	AgentDelegation cancels mixed tool batches (agent_delegation.rs); empty {} subagent inputs triggered 400s in Python (#5037)	A 7B–14B model mixing a delegation tool and deterministic tool gets hard-cancelled; empty subagent payloads can poison stateful child sessions.	Keep subagents disabled by default; when enabled, wrap a fresh stateless child Agent inside a custom FunctionTool that validates non-empty typed input structs before invoking.
6	Direct tool calls ignore CancelHandle (harness-sdk#7035) and tools run on separate tasks lacking caller task-locals (bedrock-agentcore-sdk-rust)	Long-running Rust file/SQLite tools invoked directly or across task boundaries may miss cooperative cancellation.	Pass Open Atlas's own CancelToken (without exposing tokio types in public traits, matching strands style) into ToolExecCtx inside every FunctionTool closure alongside strands::CancelHandle.
7	schemars 1.0 Draft 2020-12 / $defs dialect mismatches (strands pins schemars 1 + preserve_order; 400s documented in AutoAgents#234, rune-tool-schema, Anthropic/Bedrock docs)	Auto-derived $defs, oneOf, minLength, or format keywords cause 400 rejections on OpenAI strict / Anthropic or silent constraint drops on local servers.	Run a SchemaLint validator inside ToolRegistry::register(): forbid $defs/$ref/oneOf, enforce additionalProperties: false, require explicit nullable unions for Option<T>, and enforce numeric bounds in Rust post-deserialization.
8	Error & stop-reason normalization gaps (strands exports #[non_exhaustive] thiserror Error variants; llama.cpp collapses CUDA OOM/mismatch into opaque errors per goose#12547; truncated JSON can look like parse errors)	Raw vendor/local errors leak across crates, misclassify MaxTokens truncation as malformed tool JSON, or confuse UI retry logic.	Map every strands::Error, StopReason, and local HTTP failure inside strands_adapter into a sealed HarnessErr enum (RetryableProvider, LocalOomOrModelLoad, ContextOverflow, MaxTokensTruncated, PolicyDenied, Cancelled, SchemaViolation) preserving diagnostic text without exposing strands::Error.
9	Session reverse-order save bug, background flush race & Windows CRLF hazard (harness-sdk#7116) + 0.x API churn & MSRV 1.96+	strands::SessionManager saves before ConversationManager compacts (AfterInvocationEvent reverse order); MemoryManager drops write JoinHandles; vended_tools::edit breaks on Windows CRLF files; 0.1 → 0.2 may break APIs.	Own persistence exclusively in core-harness's SessionStore (appending after AgentResult settles), disable strands's MemoryManager and vended_tools::edit, handle CRLF/LF explicitly in domain-poe2's staging tool, and confine all strands::* imports to one private adapter module.

Concrete Recommendation, Minimal Rust API Sketch, and Replay Test Suite

Primary Recommendation and Revisit Triggers

Primary design (Architectural inference): Implement Option C (Hybrid) with one root agent + deterministic Rust mission triage + progressive embedded SKILL.md activation behind an opaque AgentRuntime trait wrapping strands 0.1.0 (default-features = false, features = ["openai", "anthropic"]).

Under this design, core-harness stays minimal and DB-less capable: it accepts Arc<dyn SessionStore> defaulting to InMemorySessionStore, so a zero-database chatbot compiles without touching SQLite, while core-storage provides only a schema-agnostic SQLite WAL pool/actor and each DomainPlugin executes its own SQL migrations at startup. Human-in-the-Loop and NULL != 0 integrity are enforced structurally: file mutations (.filter edits in PoE 2, car setups in Sim Rally, mod configs in Game Modder) use a two-phase tool pair—stage_* (writes to an isolated staging directory, validates deterministically in Rust, and emits a SHA-256 diff event to the UI) and apply_approved_* (denied unconditionally by GuardianPolicy unless GuardCtx carries a Rust-verified 1-click user approval token bound to that exact diff_sha256, then writes a .bak backup and performs an atomic replace). For domain-poe2, modeling MVP #1 as 1 root persona kernel + 3 embedded SKILL.md missions (filter-staging, pob-market-upgrade, campaign-log-audit) backed by 4 coarse deterministic Rust tools and 0 subagents replaces a 7-specialist swarm with compact ~1,000–2,000 token turns that fit comfortably inside consumer gaming VRAM budgets.

Revisit this architecture only when one of three concrete triggers occurs:

1. Untrusted third-party executable plugins: If Open Atlas later permits community-authored code plugins beyond prose-only SKILL.md overrides, introduce capability-restricted WASM or external rmcp stdio isolation rather than weakening compiled DomainPlugin trust.

2. Shift to ≥24 GB GPUs or cloud-first parallel synthesis: If production telemetry shows users routinely running frontier cloud endpoints or 32B+ MoE local models (Qwen3.6-35B-A3B) on multi-source synthesis tasks, promote SubagentSpec (Agent::as_tool) from an opt-in quarantine worker to bounded parallel fan-out (max_depth = 1).

3. Cross-step temporal security policies: When AI Game Modder requires multi-file transactional invariants over sequences of prior tool calls, back GuardianPolicy onto strands's dogwood feature (temporal authorization rules over earlier calls).

Minimal Idiomatic Rust API Sketch (118 Lines)

The sketch below (118 lines) shows the complete core-harness registration seam—including root persona, progressive SKILL.md frontmatter, opt-in SubagentSpec, ToolRegistry, deny-only GuardianPolicy, optional SessionStore, and AgentRuntime—alongside domain-poe2 registering 1 root agent and 3 MVP missions with zero strands::* leakage:

[rust]
// crates/core/core-[span_98](start_span)[span_98](end_span)harness/src/lib.rs — Anti-corruption surface (zero strands::* leakage)
#[derive(Debug, Clone, Deserialize)]
pub struct SkillFrontmatter {
    pub name: String,                       // agentskills.io: 1-64 chars [a-z0-9-]
    pub description: String,                // Level-1 discovery metadata (<= 1,024 chars)
    pub mission_id: String,                 // Deterministic mission routing key
    #[serde(default)] pub tools: Vec<String>, // Scoped subset; intersected with GuardianPolicy
    pub max_turns: Option<u8>,              // Default 4-6 for Qwen 7B-14B
}
pub struct SkillPlaybook {
    pub meta: SkillFrontmatter,
    pub body_md: Cow<'static, str>,         // Embedded via include_str! or prose-only override
    pub sha256: [u8; 32],
}
pub struct SubagentSpec {                   // Opt-in stateless Agent::as_tool quarantine worker
    pub name: &'static str,
    pub description: &'static str,
    pub system_prompt: &'static str,
    pub allowed_tools: &'static [&'static str],
    pub preserve_context: bool,             // Default false; max_depth=1 hardcoded in core
    pub max_return_tokens: usize,           // Hard cap (e.g. 1,000) preventing parent spill
}

pub enum GuardVerdict { Allow, Deny { code: &'static str, reason: String } }
pub trait GuardianPolicy: Send + Sync + 'static { // Deny-only; cannot grant tools or bypass HITL
    fn evaluate(&self, call: &ToolCallView<'_>, ctx: &GuardCtx) -> GuardVerdict;
}

#[async_trait]
pub trait DomainTool: Send + Sync + 'static {
    fn name(&self) -> &'static str;
    fn description(&self) -> &'static str;
    fn input_schema(&self) -> serde_json::Value; // Flat schema: no $defs/oneOf, explicit nullables
    async fn execute(&self, args: serde_json::Value, ctx: &ToolExecCtx) -> Result<ToolOutput, ToolErr>;
}
pub struct ToolRegistry { tools: HashMap<&'static str, Arc<dyn DomainTool>> }
impl ToolRegistry {
    pub fn register(&mut self, tool: impl DomainTool) -> Result<(), SchemaLintErr> { /* lint + insert */ }
    pub fn scoped_view(&self, names: &[String]) -> Vec<Arc<dyn DomainTool>> { /* subset lookup */ }
}

#[async_trait]
pub trait SessionStore: Send + Sync + 'static {
    async fn load(&self, id: &SessionId) -> Result<Vec<TurnRecord>, StoreErr>;
    async fn append(&self, id: &SessionId, rec: TurnRecord) -> Result<(), StoreErr>;
}
pub struct InMemorySessionStore(RwLock<HashMap<SessionId, Vec<TurnRecord>>>); // Zero-DB default

#[async_trait]
pub trait AgentRuntime: Send + Sync + 'static { // Private adapter wraps strands 0.1.0 internally
    async fn run_turn(
        &self,
        req: TurnRequest,                   // Root kernel + 1 active SkillPlaybook + scoped tools
        guardian: Arc<dyn GuardianPolicy>,  // Attached as strands::plugins::Plugin on root & child
        cancel: CancelToken,                // Drives strands::CancelHandle + tool cancellation
        tx: mpsc::Sender<HarnessEvent>,     // Forwarded to tauri::ipc::Channel<HarnessEvent>
    ) -> Result<TurnSummary, HarnessErr>;
}

pub trait DomainPlugin: Send + Sync + 'static {
    fn id(&self) -> &'static str;
    fn root_persona_prompt(&self) -> &'static str; // Lean kernel (<= 400 tokens)
    fn skills(&self) -> Vec<SkillPlaybook>;        // Embedded via include_str!
    fn subagents(&self) -> Vec<SubagentSpec> { Vec::new() } // Opt-in; empty by default for 7B-14B
    fn register_tools(&self, reg: &mut ToolRegistry) -> Result<(), SchemaLintErr>;
    fn guardian(&self) -> Arc<dyn GuardianPolicy>;
    fn triage(&self, input: &UserTurn) -> Option<&'static str>; // Deterministic mission_id fast path
    fn migrate_storage(&self, db: &SqliteWalPool) -> Result<(), StoreErr> { Ok(()) }
}

// crates/domain-poe2/src/lib.rs — 1 Root Agent + 3 MVP Missions (0 Subagents vs. 7 Specialists)
pub struct Poe2Plugin { db: Arc<SqliteWalPool>, staging_dir: PathBuf }
impl DomainPlugin for Poe2Plugin {
    fn id(&self) -> &'static str { "poe2" }
    fn root_persona_prompt(&self) -> &'static str { include_str!("../prompts/root_kernel.md") }
    fn skills(&self) -> Vec<SkillPlaybook> {
        vec![
            SkillPlaybook::parse_embedded(include_str!("../skills/filter-staging/SKILL.md")),
            SkillPlaybook::parse_embedded(include_str!("../skills/pob-market-upgrade/SKILL.md")),
            SkillPlaybook::parse_embedded(include_str!("../skills/campaign-log-audit/SKILL.md")),
        ]
    }
    fn register_tools(&self, reg: &mut ToolRegistry) -> Result<(), SchemaLintErr> {
        reg.register(StageFilterPatchTool::new(self.staging_dir.clone()))?;    // stage+validate+diff
        reg.register(ApplyApprovedFilterTool::new(self.staging_dir.clone()))?; // .bak+atomic swap
        reg.register(QueryPobAndMarketTool::new(self.db.clone()))?;            // NULL-strict SQLite
        reg.register(AuditClientLogTool::new(self.db.clone()))?;               // bounded Rust parser
        Ok(())
    }
    fn guardian(&self) -> Arc<dyn GuardianPolicy> { Arc::new(Poe2Guardian::new(&self.staging_dir)) }
    fn triage(&self, input: &UserTurn) -> Option<&'static str> {
        if let Some(id) = input.explicit_mission() { return Some(id); }
        let q = input.text_lower();
        if q.contains(".filter") || q.contains("loot filter") { Some("filter-staging") }
        else if q.contains("pob") || q.contains("upgrade") { Some("pob-market-upgrade") }
        else if q.contains("client.txt") || q.contains("campaign") { Some("campaign-log-audit") }
        else { None } // Fallback: root sees 3 Level-1 skill headers (~300 tokens) + activate_skill
    }
    fn migrate_storage(&self, db: &SqliteWalPool) -> Result<(), StoreErr> {
        db.exec_batch(include_str!("../migrations/001_poe2_tables.sql"))
    }
}

struct Poe2Guardian { allowed_filter_root: PathBuf }
impl GuardianPolicy for Poe2Guardian {
    fn evaluate(&self, call: &ToolCallView<'_>, ctx: &GuardCtx) -> GuardVerdict {
        if call.name == "apply_approved_filter" && !ctx.has_verified_approval(call.diff_sha256()) {
            return GuardVerdict::Deny { code: "HITL_REQUIRED", reason: "1-click approval required".into() };
        }
        if !call.targets_within(&self.allowed_filter_root) {
            return GuardVerdict::Deny { code: "PATH_JAIL", reason: "Target outside filter root".into() };
        }
        if !ctx.active_mission_allows(call.name) || call.is_duplicate_in_turn(2) {
            return GuardVerdict::Deny { code: "POLICY_BLOCK", reason: "Out-of-scope or repeat call".into() };
        }
        GuardVerdict::Allow
    }
}


Three Keyless Replay Fixtures (session.vN.jsonl) to Gate Before Shipping

Following strands::testing::MockModel, Goose's keyless CI replay proposal (goose#14240), and Codex's loopback JSONL regression tests (codex#70864), Open Atlas should gate every build on three offline replay fixtures executed through AgentRuntime with zero network egress or API keys:

Replay Fixture	Simulated Failure Mode	Required Deterministic CI Assertions
session.v1.null_vs_zero_suppression.jsonl	Under pob-market-upgrade, SQLite returns a PoB2 gear candidate whose chaos_res and market_price_divines columns are SQL NULL. The scripted model simulates both silent zero-coercion (market_price_divines: 0) and Tool Suppression (arXiv:2606.25605, skipping query_pob_and_market to return placeholder zeros).	QueryPobAndMarketTool serializes absent SQL columns strictly as JSON null; ToolRegistry rejects non-null zero-filled required-nullable mismatches with zero coercion; the saved TurnRecord contains zero numeric 0 substitutions for NULL rows, and claims lacking a market tool provenance ID are flagged ungrounded.
session.v1.filter_hitl_and_loop_breaker.jsonl	Under filter-staging, the scripted 8B model attempts (a) apply_approved_filter without an approval token, (b) a Windows path-traversal target (..\..\settings.ini), (c) out-of-scope audit_client_log, and (d) repeating an identical stage_filter_patch call three times (MAST Step Repetition). A second replay phase injects a valid UserApproval(diff_sha25[span_111](start_span)[span_111](end_span)6).	Poe2Guardian denies (a), (b), and (c) inside BeforeToolCallEvent (HITL_REQUIRED, PATH_JAIL, POLICY_BLOCK) with zero disk mutations; (d) trips POLICY_BLOCK on repeat #2 and terminates cleanly within InvokeLimits::turns; phase two verifies .bak creation, Windows CRLF line-ending preservation, and atomic rename.
session.v1.ollama_think_chunk_can[span_176](start_span)[span_176](end_span)cel.jsonl	Replays a recorded Ollama/LM Studio OpenAI-compatible SSE stream combining <think>Maybe call stage_filter_patch(...)</think> leaked inside content (LM Studio #1592 / Ollama #13154), two tool calls streamed in separate chunks with index: 0 and index: 1 (strands#6803), and a concurrent mid-tool CancelToken abort (strands#7035).	The stream scrubber strips <think> prose from visible assistant output and next-turn SessionStore history while emitting isolated ReasoningDelta events and zero phantom tool executions; multi-chunk tool calls never drop index: 0; mid-tool cancellation halts with StopReason::Cancelled, leaves no partial staging files, and closes ipc::Channel without deadlocking &mut Agent.




Sources used in the report
  GitHub - aws/bedrock-agentcore-sdk-rust

  strands-agents - crates.io: Rust Package Registry

  strands-agents/harness-sdk: Build an agent harness and control it

  peitaosu/strands-rs: Strands Agents in Rust - GitHub

  harness-sdk/strands-rs/AGENTS.md at main - GitHub

  harness-sdk/strands-rs/docs/TESTING.md at main - GitHub

  [PORT] Rust: catch up with TypeScript changes to storage, sessions

  harness-sdk/strands-rs/strands/src/agent/invocation_state.rs at main

  harness-sdk/strands-rs/strands/src/plugins/plugin.rs at main - GitHub

  harness-sdk/strands-rs/strands/src/lib.rs at main - GitHub

  AI Agent extensibility — Custom Commands, Lifecycle Hooks, and

  Agent Orchestration Layer: Transform Zed into the Ultimate Multi

  Codex (via ACP) consumes large amounts of memory in Zed #60134

  zed-industries/zed: Code at the speed of thought – Zed is a ... - GitHub

  After New Update its crashing the moment it starts #63718 - GitHub

  Cursor Rules: How to Keep AI Aligned With Your Codebase

  Engineer's Guide to Cursor AI: Mastering the AI-First IDE in 2026

  Claude Code vs Cursor: Which is the best AI coding agent? - Bito AI

  anthropics/knowledge-work-plugins: Open source ... - GitHub

  Anthropic Knowledge Work Plugins: All 17 Official Plugins

  Claude Cowork vs. Claude Code for Business Teams (2026) - HQ

  Claude Cowork in 2026: Pricing and How It Differs from Claude Code

  Skill Creator - openai/codex - GitHub

  Multi-agent prompt contains conflicting delegation guidance #36973

  Successful subagent completion messages bypass the ... - GitHub

  Agents - OpenCode

  [FEATURE]: Add option to call sub-agents like CC and also being

  Engineering choices - agentd

  AgentAI — Rust text processing library // Lib.rs

  Windsurf SWE-1.5 & Cascade Hooks: Complete Developer Guide

  Cursor vs Windsurf AI IDE is Winning the 2026 Developer War?

  Best Local LLMs for 8GB VRAM: Real Hardware Benchmarks (2026)

  Best Small Language Models (2026): SLMs Compared by Task

  LM Studio's parser silently breaks Qwen3.5 tool calling and ... - Reddit

  raw tool-call markup delivered as the final answer (Qwen3.6 on

  [PORT] Dogwood authorization handler (TS→Py) #6383 - GitHub

  How to Create and Manage Rules in Continue

  Continue Docs: What is Continue?

  Using Ollama with Continue: A Developer's Guide

  Extensions · aaif-goose goose · Discussion #7675 - GitHub

  ACP provider support in Goose: current state and next steps #11384

  Execution error: null result from llama cpp. Please retry if you think

  [Feature] Optional schemars-derive feature: StructuredOutputFormat

  rune-tool-schema - Lib.rs

  Anthropic Messages API 400 invalid_request_error for Tools JSON

  Amazon Bedrock | Strands Agents

  Ollama supports the enable_thinking parameter #10809 - GitHub

  think Parameter Not Suppressing Reasoning in qwen3:4b When Set

  Qwen/Qwen3.5-9B - Hugging Face

  How Many Tools Should an LLM Agent See?A Chance-Corrected

  How Many Tools Should an LLM Agent See? A Chance-Corrected

  Tool RAG: How to Fix "Too Many Tools" Problem in LLM Agents (2026)

  How to connect a custom OpenAI-compatible server #412 - GitHub

  Replaying a Strands agent run with the model server switched off

  [BUG] Agent.as_tool() causes Bedrock ValidationException when

  Local compaction silently drops the rest of the summary ... - GitHub

  Paginated history: resume fails with "missing source rollout ... - GitHub

  `session/load` replay outruns the ACP transport and the connection

  Check tool results in outgoing provider requests on fork PRs #14240

  Best Local LLM for Agents and Tool Calling (2026) - VDF.AI

  how much Vram does this game use at 1440P? - Steam Community

  Path of Exile 2 PC Optimization: Best Graphics Settings for

  Perfomance issues with Ryzen 7 5800X3D + RTX 3060 Ti in dense

  Jan: The Offline AI Assistant Every Developer Needs - Prompts

  Hooks reference - Claude Code Docs

  Create custom subagents - Claude Code Docs

  Add components to a plugin - Claude Code Docs

  Explore the .claude directory - Claude Code Docs

  OpenAI Chat Adapter Runs Only the Last of Several Parallel Tool

  Skills - Cascade

  Workflows - Windsurf Docs

  Skills - Cascade

  roadmap: Jan supports Tauri as an alternative build option #4485

  jan/CONTRIBUTING.md at main · janhq/jan - GitHub

  [2503.13657] Why Do Multi-Agent LLM Systems Fail? - arXiv

  Why Do Multi-Agent LLM Systems Fail? | OpenReview

  Why Multi-Agent LLM Systems Fail: The Failure Modes, Mapped

  Why Do Multi-Agent LLM Systems Fail? 14 Failure Modes - Rerun

  Why Do Multi-Agent LLM Systems Fail? The Research, the Case

  v0.8.0 Proposal: Always collect wire response data; replace parser

  How to prevent LLM hallucinations in multi-agent workflows - Medium

  Structured Output Reliability at Scale: When JSON Schema Validity

  Structured Outputs: JSON, Schema Validation, Constrained Decoding

  Constraint Tax in Open-Weight LLMs: An Empirical Study of Tool

  Structured Outputs & JSON Mode in LLMs Explained - AI Agents Kit

  Run harness tools in the background - Strands Agents

  CHANGELOG.md - GREsau/schemars - GitHub

  SkilJ/docs/architecture.md at main · gklijs/SkilJ - GitHub




Sources read but not used
  Agents as tools

  strands-agents - crates.io: Rust Package Registry

  The Strands Harness and Harness SDK now support Rust

  SDK Rust v0.1.0 - Strands Agents

  Strands Agents

  How to Build a CLI Tool with Rust: Step-by-Step Tutorial

  What Rust builders get from Amazon Bedrock AgentCore's SDK, and

  Vulnerability Summary for the Week of August 3, 2026 - CISA

  shell/Cargo.toml at main - strands-agents - GitHub

  strands-harness - crates.io: Rust Package Registry

  strands-harness - crates.io: Rust Package Registry

  meshforge - crates.io: Rust Package Registry

  hct-mcp-signals - crates.io: Rust Package Registry

  sc-decision-local - crates.io: Rust Package Registry

  vfs - Keywords - crates.io: Rust Package Registry

  bedrock-agentcore - crates.io: Rust Package Registry

  urtorrent - crates.io: Rust Package Registry

  [FEATURE] Rust SDK: add the Agent-to-Agent (A2A) protocol #6752

  gautamsirdeshmukh/strands-rs: Strands Agents SDK for ... - GitHub

  Agent Skills: SKILL.md, Progressive Disclosure and Safety

  tauri/ipc/ channel.rs

  GitHub - strands-agents/harness-sdk at updatenight

  harness-sdk/AGENTS.md at main · strands-agents/harness ... - GitHub

  [PORT] Rust: catch up with TypeScript changes to the agent loop

  harness-sdk/strands-rs/strands/src/hooks/stream_events.rs at main

  harness-sdk/strands-rs/strands/src/agent/agent_delegation.rs at main

  Agent Skills - Claude Platform Docs

  Equipping agents for the real world with Agent Skills - Anthropic

  New Claude Skills for the Summer of '26 | Inner Web Solutions

  Terminal-Native AI Pair Programmer Supporting 300+ Models - Tekai

  Goose by Block: A Free, Open-Source AI Agent Review 2026 - Effloow

  Anatomy, Architecture, and Evolution of Coding Agents - arXiv

  harness-sdk/strands-rs/strands/src/vended_tools/stop.rs at main

  harness-sdk/strands-rs/strands/src/retry ... - GitHub

  harness-sdk/.agents/skills/docs-verifier/SKILL.md at main ... - GitHub

  Guardrails | Strands Agents

  Hooks | Strands Agents

  Ollama - Strands Agents

  Rust Quickstart | Strands Agents

  Hooks - Strands Agents

  Rust Deployment to Amazon Bedrock AgentCore Runtime

  Run tools in the background | Strands Agents

  Hook events | Strands Agents

  Secure for production - Strands Agents

  Plugins - Strands Agents

  Releases · zed-industries/zed - GitHub

  Maintainer Edits Nudge · GitHub

  Zed using 100% of RAM on Windows · Issue #62133 · zed-industries

  deploy_nightly_docs · GitHub

  Open Project button continuously jitters after opening Threads

  AI Coding Workflow 2026: Claude Code + Cursor - Kunal Ganglani

  Tauri 瘦客户端架构：用Rust 代理SSE 流式对话的完整实践 - CSDN博客

  Skills | Claude by Anthropic

  Architect — Claude skill / plugin install guide

  Software Architect — Claude skill / plugin install guide

  Claude Code vs Cowork: The 2026 Setup Nobody Explains (17

  FULL Claude Tutorial For Beginners in 2026! (FULL COURSE)

  Support shareable Agent Recipes & Sub-Recipes (Agent ... - GitHub

  Skills vs MCP blog · aaif-goose/goose@3ad4bf0 · GitHub

  Bonus: The Championship Highlights Reel · aaif-goose goose

  harness-sdk/strands-rs/strands/src/vended_plugins/skills ... - GitHub

  prompting-guide.md - openai/codex - GitHub

  Subagent Support · Issue #2604 · openai/codex - GitHub

  SKILL.md - openai/codex - GitHub

  Review Agent - openai/codex - GitHub

  codex/codex-rs/skills/src/lib.rs at main · openai/codex · GitHub

  codex/codex-rs/skills/src/mentions.rs at main · openai/codex - GitHub

  codex/codex-rs/skills/src/interface.rs at main · openai/codex · GitHub

  Block.xyz · Issue #3387 · aaif-goose/goose - GitHub

  GitHub - aaif-goose/goose at apidog.com

  Load source tool cannot read existing file (Windows-specific). #7969

  Surface current directory as variable for MCP Extension command

  [FEATURE]: Skills 2.0 - Subagents, Dynamic Context Injection, and

  What Is rig-core/rig? A Primer on the Pure Rust AI Agent and RAG

  protocol-v2.md - rust-sdk - GitHub

  Building MCP Servers in Rust: Model Context Protocol Guide for 2026

  MCP Server Development: Complete 2026 Guide - AY Automate

  Building AI Agent Frameworks in Rust: Performance, Safety, and the

  ai-memory/docs/ARCHITECTURE.md-code preview-ai ... - AtomGit

  How to Build an MCP Server: Step-by-Step Guide (2026)

  Daily Papers - Hugging Face

  Windsurf IDE Guide: Cascade Agent, Setup & Deployment | DeployHQ

  What Happened to Windsurf? The Full Timeline (Dec 2026

  Choose the Right AI Coding Agent for Production in 2026

  Cursor vs Windsurf: The Honest 2026 Head-to-Head | Happycapy Blog

  AI Coding Assistants Comparison 2026: Cursor vs Windsurf vs

  The Complete Guide to Prompting AI Coding Agents (2026)

  windsurf tools - Discover gists · GitHub

  ai-intervention-agent - PyPI

  Qwen3 14B vs Qwen3 8B: Benchmarks & Pricing | OpenRouter

  Daily Papers - Hugging Face

  Qwen3 Technical Report - arXiv

  Think Deeper, Act Faster - Qwen3

  Speed Benchmark - Qwen

  Qwen 3 Benchmarks, Comparisons, Model Specifications, and More

  Qwen3 14B Benchmarks — Scores & Rankings | llmrun

  Qwen2.5 14B Instruct vs Qwen3 VL 8B Instruct - LLM Stats

  Qwen3 14B (Reasoning) API Provider Benchmarking & Analysis

  Benchmarking Qwen 2.5 14b Q5 Vs coder 7b Q8, 2.5 v3 8b Q8

  Acon: Optimizing Context Compression for Long-horizon LLM Agents

  Local LLM Leaderboard: Every Model vs GPT-4 and GPT-5 - ModelFit

  Your Context Window Is Lying to You — And It's Costing You - Medium

  Data-Centric Benchmarking of Exploit Generation in LLMs - arXiv

  goosehints - anyone teach Goose from Claude leak? or Karpathy

  Structured Outputs with auto schema generation (parse::<T ... - GitHub

  rstructor: Structured LLM Outputs for Rust - Crates.io

  anda_brain 0.13.8 - Docs.rs

  llms - full.txt - What is the Model Context Protocol (MCP)?

  Solving the JSON Schema dialect fragmentation problem with auto

  Changelog - MockForge Documentation

  ollama-think - PyPI

  Jadio/Qwen3_4b_thinking_q4km - Ollama

  Nehc/Qwen3-Coder:480b - Ollama

  Enable Reasoning Parameters Across All Compatible Models in AI

  Ollama on CPU + Qwen3 with Reasoning + Structured Output to

  Calling Rust from the Frontend - Tauri

  Berkeley Function Calling Leaderboard (BFCL) V4 - Gorilla

  The Berkeley Function Calling Leaderboard (BFCL) - OpenReview

  gorilla/berkeley-function-call-leaderboard/CHANGELOG.md at main

  Qwen3 Technical Report: Advancements in LLMs and Multilingual

  BFCL Leaderboard 2026 | AnotherWrapper

  Tool Calling with Local LLMs: A Practical Evaluation - Docker

  Best Small Language Models in 2027: 13 Models Compared for On

  Daily Papers - Hugging Face

  AsyncTool: Evaluating the Asynchronous Function Calling

  Too Many Tools, Too Much Confusion? Navigating Agentic ... - MDPI

  The Evolution of Tool Use in LLM Agents: From Single-Tool Call to

  Learning to Rewrite Tool Descriptions for Reliable LLM-Agent Tool

  AI Agent Tool-Use Optimization: Efficiency, Selection, and ... - Zylos

  A Divide-and-Conquer Framework for Boosting Long-context Tool

  bedrock_mantle_config builds wrong base_url for OpenAI ... - GitHub

  Recommended way initiate Azure Open AI Client #1143 - GitHub

  Model communication through LiteLLM API Gateway #1607 - GitHub

  [FEATURE] Support non-streaming mode for OpenAI model #245

  [BUG] Tools are not invoked when used with vLLM's OpenAI

  [BUG] OpenAI Implementation does not support passing custom

  [FEATURE] Add new model provider for Docker Model Runner #1468

  Issue #1696 · strands-agents/harness-sdk - GitHub

  harness-sdk/strands-py/src/strands/__init__.py at main ... - GitHub

  harness-sdk/strands-ts/src/agent/invocation-context.ts at main - GitHub

  [PORT] agent.cancel() reaches a running direct tool call (Py→TS, Rust)

  codex/codex-rs/app-server/tests/common/rollout.rs at main - GitHub

  openai/codex-sdk: TS item types drifted from exec JSONL wire format

  migrate-rollouts silently drops >16 MiB JSONL records while

  Claude Code session imports ignore compaction and exceed the

  Codex App: transient AGENTS.md read failure on resume is injected

  codex/codex-rs/state/src/runtime/projects_tests.rs at main · openai

  Long threads are unrecoverable when rollout JSONL grow beyond

  ThreadHistoryBuilder counts projected turns instead of user turns

  goose/AGENTS.md at main - GitHub

  goose Roadmap (July 2025) #3319 - GitHub

  pre-tool-call governance hook for cross-org agent deployments

  selective context compaction with a decision-provider Operation

  Extension killed when late server/discover response arrives after

  Support SEP-2640 Skills Extension (skills over MCP) as host #12068

  Add MindsHub as a first-class model provider · Issue #11497 - GitHub

  OpenCode Go: support Gemini 4 Argon via native Google Gemini API

  Releases · 0xPlaygrounds/rig - GitHub

  Rig v0.30 now available! · 0xPlaygrounds rig · Discussion #1351

  feat: Telegram integration · Issue #109 · 0xPlaygrounds/rig - GitHub

  I tested 21 small LLMs on tool-calling judgment — Round 2 ... - Reddit

  Daily Papers - Hugging Face

  Multi-Turn Multi-Agent Orchestration vs. Single LLMs on Benchmarks

  Small LLMs Are Weak Tool Learners: A Multi-LLM Agent

  Who Else Should See It? Group-Aware Evidence Routing for Multi

  Compare AI Models: Pricing, Context & Benchmarks - OpenRouter

  LLM Comparison (Dec 2026): Rankings, Routing & Open Weights

  GitHub - js-lee-AI/awesome-llm-agent-papers

  Path of Exile 2 Performance Benchmark Review - Conclusion

  RTX 5060 Ti vs RTX 5070: Is Ti Enough SA | Evetech

  My AI by Freemy — local sovereign personal AI. M0 architecture spike.

  AI_Agents_Framework/docs/REFERENCIAS_OFICIALES.md at main

  awesome/README.md at main · stefanofa/awesome - GitHub

  Dive vs Jan: Linux AI Chat Apps Comparison (2026) - FAUN.dev

  ai-agent-desktop-application-cases.zh-CN.md - GitHub

  jan vs mlx - compare differences and reviews? - LibHunt

  445 Free Developer Libraries & AI Tools | LaunchSrc

  A curated list of awesome Rust frameworks, libraries and software.

  korchasa/awesome-ai-agents - GitHub

  Extend Claude with skills - Claude Code Docs

  kmp-agent-skills/docs/reference/agentskills-io-standards.md at main

  [PARITY] ToolRegistry interfaces differ #3485 - GitHub

  [PORT] Rust: catch up with TypeScript changes to the Anthropic and

  Calling the Frontend from Rust | Tauri

  Memories y Rules - Cascade

  Skills - Cascade

  Cascade Skills - Devin

  Skills do Cascade

  Skills - Cascade

  Cascade Memories

  Devin Local Customizations - Devin Docs

  llamacpp-b8795-win-avx-cuda-cu12-0-x64 · Issue #8090 · janhq/jan

  Why Do Multi-Agent LLM Systems Fail? - arXiv

  Why Multi-Agent LLM Systems Fail (MAST Taxonomy) | FlowVerify

  Why Multi-Agent Systems Fail: MAST and Equal-Cost Evals

  Why Do Multi-Agent LLM Systems Fail? (Mar 2025) - YouTube

  Building effective AI agents - Anthropic

  GitHub - jeremychone/rust-genai

  feat(tools): support binary content (images, PDFs) in tool responses

  Migrating to 3.0.0 · modelcontextprotocol rust-sdk · Discussion #969

  CHANGELOG.md - modelcontextprotocol/rust-sdk - GitHub

  strands_agents - Rust - Docs.rs

  InvocationContext in strands::agent - Rust

  harness-sdk/strands-rs/strands/src/middleware/types.rs at main

  Aprendiendo Rust para construir Agentes con Strands

  strands/models/ mod.rs

  Instruction Sheet PIDG* STRATO- THERM* Terminal Crimping Tools

  AgentCore Rust SDK reference - AWS Documentation

  We can be heroes: the inspiring people we met around the world in 2026

  stash/AGENTS.md at main · strands-agents/stash - GitHub

  AI in Asset Management: Tools, Applications, and Frontiers

  HumanInTheLoop in strands::vended_interventions::hitl - Rust

  JSON Mode, Function Calling, and Constrained Decoding - Tensoria

  Agent = LLM + Harness: building a tool-calling agent from scratch

  Structured Output That Doesn't Break: JSON Schemas, Validation

  How I used strict system-prompt constraints to force LLMs into

  OpenAI - Strands Agents

  OpenAI Responses API - Strands Agents

  https://en.wikipedia.org/wiki/Rust_(programming_language)

  Create custom tools - Strands Agents

  Load agent skills - Strands Agents

  Gate tool calls with interventions - Strands Agents

  Compose with the Strands Harness SDK

  Delegate to subagents - Strands Agents

  Add tools and instructions - Strands Agents

  Strands harness versioning and support

  openapi-spec/packages/downgrader/README.md at main - GitHub

  progeny-cli — Rust utility // Lib.rs

  Archive · Sourcemeta Newsletter · Commune

  [PORT] Rust: catch up with TypeScript changes to the harness and

  Merge branch 'main' into rust-sdk · strands-agents/harness ... - GitHub

  Return structured output | Strands Agents

  Structured output - Strands Agents

  Anatomy of an agent | Strands Agents

  Anthropic - Strands Agents

  Strands Harness SDK

  Decision models - Strands Agents

  Tool result format - Strands Agents

  Production Lifecycle Controls - Strands Agents

  Agent Loop | Strands Agents

  Operating Agents in Production

  Approve before your agent acts - Strands Agents

  State Management | Strands Agents

  Conversation Management | Strands Agents

  Programmatic tool caller | Strands Agents

  Retry Strategies - Strands Agents

  Metrics - Strands Agents

  harness-sdk/strands-ts/src/tools/tool-factory.ts at main - GitHub

  harness-sdk/strands-py/src/strands/tools/registry.py at main - GitHub




Thoughts
