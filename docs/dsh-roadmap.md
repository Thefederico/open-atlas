# DeepSeek Harness (`dsh`) -> Open Atlas Future Roadmap

Saved for upcoming iterations after the current 100x baseline run.

## P0 (Core & Protocol & HITL)
- **Event-Sourced Session Log + Pure Projection:** Add `session_events (session_id, seq, kind, payload_json, ignorable, created_at)` in `src-tauri/src/db.rs` and `AtlasSessionEvent` enum + pure Rust fold (`MissionProjection`), replacing the monolithic `GuildMissionResult` blob.
- **Live Streaming + Watermarks + Cancellation:** Execute missions in a background Rust worker with `AtomicBool` cancellation (`cancel_mission`), emitting monotonic `seq` events via Tauri `app.emit("atlas:session-event", ...)` and SSE `GET /api/sessions/{id}/stream` in `preview_server.rs`.
- **HITL Approval Gate on Composer:** Add `AwaitingApproval { approval_id, kind, summary, diff_meta }` in `guild.rs` + `decide_approval(id, allow/deny/modify)` replacing `#missionForm` inline with Enter/Esc shortcuts.

## P1 (UI Cards, Monotonic Safety, Keyless QA)
- **Decoupled Tool Cards (`ui/cards/`):** Persist `presentation_meta` per event and render specialized cards via `cardRegistry[kind]` with safe fallback to `GenericStepCard`.
- **Monotonic Guardrails + Typed `AtlasError`:** Replace string errors with serializable `AtlasError { code, domain, message, recoverable }` and enforce deny-only `guardian_audit` before any staging/disk effect.
- **Keyless Session Replay Tests:** Add recorded `session.vN.jsonl` fixtures under `src-tauri/tests/snapshots/` verifying projections, vetos, `NULL != 0`, and `.filter` diffs without live API calls.

## P2 (UI Performance & Desktop Polish)
- **Density Modes + Incremental `rAF` Rendering:** Add `Compact / Standard / Verbose` step folding, `requestAnimationFrame` keyed row updates (no full `.innerHTML` rebuilds), and strict CSS selector hygiene (no ancestor `:has()`, no unkeyed `* + *`).
- **Deliverables Tail + Right-Pane Diff + Quit Inspection:** Attach turn-end Deliverables Card opening side-by-side `.filter` diff in the right pane alongside the character paper-doll, plus Tauri `on_window_event::CloseRequested` guard for active missions or unstaged/unapplied diffs.
