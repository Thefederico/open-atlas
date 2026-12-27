# ADR-001: Adopción Híbrida de Strands Rust SDK (`strands`) y Migración a Cargo Workspace

- **Estado:** Propuesto (respaldado por spike técnico aislado)
- **Fecha:** 2026-12-27
- **Rama evaluada:** `100x/zero-config-oauth-clerk` (`HEAD` `b1791e1` + diff local sin commitear en `guild.rs`/`tests.rs`/`index.html`)
- **Referencias:** [dsh-roadmap.md](dsh-roadmap.md), [oauth-clerk-architecture.md](oauth-clerk-architecture.md), [prompts-strands-poe2.md](prompts-strands-poe2.md)

## 1. Contexto y Problema

Open Atlas es hoy un único crate Rust (`src-tauri/Cargo.toml`, ~8,837 LOC en `src-tauri/src/` y ~4,058 LOC en `ui/`) que mezcla dominio, SQLite WAL, ingesta HTTP, harness de agentes, autenticación y shell Tauri v2. Al evaluar su escalamiento surgieron tres fricciones concretas:

1. **Concurrencia síncrona y sin streaming/cancelación:** Todo el I/O HTTP y local corre con `ureq` 2 + `tiny_http` 0.12 sin runtime `tokio` propio. Con el timeout local elevado a `45s` (`src-tauri/src/guild.rs`), cada misión bloquea el hilo hasta concluir y devuelve un `GuildMissionResult` monolítico, impidiendo streaming incremental, cancelación (`cancel_mission`) y pausas HITL reales.
2. **Contención de estado en `AppState`:** `src-tauri/src/commands.rs` coordina 9 `std::sync::Mutex` independientes alrededor de una única conexión `Mutex<AtlasDb>` (`src-tauri/src/db.rs`), y duplica ~27 endpoints entre Tauri IPC y `src-tauri/src/bin/preview_server.rs`.
3. **Dilema del motor multi-agente:** `docs/dsh-roadmap.md` propone event-sourcing (`session_events` + SSE) y `docs/prompts-strands-poe2.md` diseña 8 agentes (`triage_mago` + 7 especialistas PoE 2) originalmente pensados para `@strands-agents/sdk` (TS/Python). Introducir un sidecar Node/Python rompería la promesa de binario único y degradaría la postura de seguridad.

La verificación de `https://strandsagents.com/docs/user-guide/sdk/quickstart/rust/` confirmó la existencia de un SDK oficial de Strands en Rust. Este ADR documenta los resultados medidos del spike aislado y define la arquitectura objetivo.

## 2. Resultados Medidos del Spike (`strands v0.1.0`)

El spike se ejecutó fuera del repositorio en un crate temporal (`edition = "2021"`, `rustc 1.99.0` / `cargo 1.99.0` en macOS arm64), usando exclusivamente tests offline con `MockModel`.

### Identificación del crate oficial (evitar colisión de nombre)

| Crate en crates.io | Versión | Repositorio | Licencia | MSRV | Estado |
|---|---|---|---|---|---|
| **`strands`** (con `strands-macros` en lockstep) | `0.1.0` | `https://github.com/strands-agents/harness-sdk` | Apache-2.0 | `1.96` | **Oficial** (`homepage: strandsagents.com`, developer preview) |
| `strands-agents` | `0.2.0` | `https://github.com/peitaosu/strands-rs` | MIT | unknown | **Terceros** (no usar) |

> **Nota crítica:** La feature por defecto de `strands` es `default = ["bedrock"]` (`aws-sdk-bedrockruntime`, `aws-config`, `aws-smithy-*`). Debe desactivarse siempre con `default-features = false`.

### Métricas medidas del spike

| Métrica | Valor medido |
|---|---|
| Dependencia exacta | `strands = { version = "0.1.0", default-features = false, features = ["openai", "anthropic"] }` |
| Compatibilidad con `edition = "2021"` | Compila sin cambios (`strands` usa `edition = "2024"` internamente) |
| Crates únicos en `cargo tree` | `220` |
| Crates AWS SDK / Bedrock | **`0`** (solo `aws-lc-rs v1.20.0` + `aws-lc-sys v0.48.0`, transitivos de `rustls v0.23.49` vía `reqwest v0.13.5`) |
| Compilación inicial `debug` (sandbox) | `31s` (incremental posterior: `0.85s`) |
| Compilación `release` desde cero | `50.98s` wall-clock (`cargo`: `50.96s`) |
| Tamaño binario `release` (arm64, sin strip) | `6.5M` |
| Resultado tests offline (`MockModel`) | **`4/4 passed`** en `0.03s` |

### Matriz de APIs verificadas en el código fuente de `strands-0.1.0`

| Capacidad | Estado en `strands v0.1.0` | Evidencia verificada |
|---|---|---|
| OpenAI-compatible con `base_url` custom (Ollama / LM Studio / OpenRouter / Groq) | **Soportado** | `OpenAIModel::builder().api(OpenAIApi::Chat).params(json!({"stream_options": null})).client_config(OpenAIClientConfig::builder().base_url(...).timeout(...))` |
| Resolución dinámica de API key | **Soportado** | `ApiKey::setter(...)` (ideal para leer desde `SecretVault` por petición) |
| Anthropic Messages API con `base_url` custom | **Soportado** | `AnthropicModel::builder().client_config(AnthropicClientConfig::builder().base_url(...).timeout(...))` |
| Tools tipadas (`#[tool]` / `#[tools]`) | **Soportado** | Re-exportadas desde `strands`; requieren `schemars` **v1** (`1.2.3`), no `0.8` |
| Streaming async + `MockModel` offline | **Soportado** | `agent.stream(...)` + `AgentStreamEvent::ModelStreamUpdate` + `strands::testing::{MockModel, MockTurn}` |
| Hooks de ciclo de vida (17 eventos) | **Soportado** | `BeforeToolCallEvent::set_cancel(...)`, `AfterModelCallEvent::set_retry(bool)` + `attempt_count()` |
| Cancelación cooperativa | **Soportado** | `agent.cancel_handle()` (`CancelHandle` / `CancelOptions` sobre `tokio_util::CancellationToken`) |
| Agents as Tools (especialistas aislados) | **Soportado** | `Agent::as_tool(AgentAsToolOptions)` con `preserve_context` y `delegate` |
| HITL / Interrupts (tool y hook) | **Soportado** | `HumanInTheLoop` (`vended_interventions::hitl`) + `BeforeToolsEvent::interrupt` / `BeforeToolCallEvent::interrupt` (`StopReason::Interrupt`) |
| **`Swarm`** (handoffs autónomos entre pares) | **NO implementado** | Comentario en `src/multiagent/mod.rs`: *"Graph and Swarm come in a later release"* |
| **`Graph`** (orquestación DAG) | **NO implementado** | Ídem (`src/multiagent/mod.rs`) |

### Fricciones menores observadas en el developer preview
- `schemars` v1 es parte de la API pública de `strands` (`#[tool]` y structured output).
- `ToolError::new(...)` exige `impl StdError + Send + Sync + 'static` (no acepta `String` directamente).
- `ToolUseBlock` es `#[non_exhaustive]` y se construye con `ToolUseBlock::new(name, id, input)`.
- `AgentResult::stop_reason()` devuelve `StopReason` por valor (no referencia) y `interrupts()` es método, no campo.
- El proveedor OpenAI-compatible no elimina bloques `<think>...</think>` en respuestas de modelos locales de razonamiento; el sanitizador actual de `src-tauri/src/guild.rs` debe preservarse en nuestra capa.

## 3. Decisión Arquitectónica: Híbrido detrás de un Anti-Corruption Layer

Se decide **mantener Open Atlas 100% Rust (sin sidecar Node/Python)** y adoptar `strands v0.1.0` (`default-features = false, features = ["openai", "anthropic"]`) **encapsulado tras un trait propio `AgentRuntime` en `crates/atlas-guild`**.

### Qué se delega a `strands`
- Loop de razonamiento, *tool-calling* tipado (`#[tool]`) y structured output para *La Fragua*.
- Streaming unificado y clientes HTTP async para proveedores OpenAI-compatible (Ollama, LM Studio, OpenRouter, Groq, Custom) y Anthropic.
- Resolución perezosa de claves (`ApiKey::setter`) conectada directamente a `SecretVault`.
- Ejecución de los **7 especialistas PoE 2** (`clases_mecanicas`, `early_game`, `mid_game`, `endgame`, `objetos_tasacion`, `mercado_tiempo_real`, `filtros_botin`) como **Agents as Tools** con contexto aislado.
- Cancelación cooperativa (`CancelHandle`), hooks de intercepción y tests offline/keyless con `MockModel`.

### Qué permanece en Rust propio (invariantes de Open Atlas)
- **Flujo determinista + Gate HITL de `.filter`/`.bak`:** `consulta/hotkey -> tasación -> Guardián -> staging .filter -> AwaitingApproval -> .bak + rename atómico`. Aunque `strands` incluye `HumanInTheLoop` para tool calls, la máquina de estados de staging/diff/rollback y la aprobación explícita desde la UI (`decide_approval`) siguen siendo propiedad de Open Atlas.
- **Router acotado anti-ping-pong (suple a `Swarm`):** Cuando un especialista devuelve `{ status: "delegado", target, verified_facts }`, un dispatcher en Rust aplica el handoff con `max_handoffs = 2` y un conjunto `visited: HashSet<SpecialistId>` que impide ciclos.
- **Event Log propio (`session_events`):** El stream de `strands` se traduce a `AtlasSessionEvent` (enum propio de dominio) antes de persistirse en SQLite y proyectarse con un fold puro (`MissionProjection`) hacia Tauri IPC y SSE. Ningún tipo de `strands` cruza al frontend ni a `atlas-core`.
- **`El Guardián` monotónico (deny-only):** Registrado vía hooks (`BeforeToolCallEvent` + `AfterModelCallEvent` con tope `max_retries = 3`) y además aplicado como post-filtro sobre texto y artefactos de *La Fragua*: invariante `NULL != 0`, trampas PoE 1 vs PoE 2, bloqueo estricto de `POESESSID` y sanitización de `<think>...</think>`.

## 4. Arquitectura Objetivo: Cargo Workspace

```mermaid
flowchart TD
  UI["ui/ (WebView / SSE)"] --> TAURI["src-tauri (Shell Tauri v2, tray, overlays)"]
  UI --> PREVIEW["crates/atlas-preview (axum + SSE)"]
  TAURI --> SVC["AtlasService (fachada única)"]
  PREVIEW --> SVC
  SVC --> GUILD["crates/atlas-guild (AgentRuntime + adaptador strands)"]
  SVC --> INGEST["crates/atlas-ingest (TokenBucket 80%, CB, poe.ninja, pob2, Client.txt)"]
  SVC --> AUTH["crates/atlas-auth (Clerk, GGG OAuth 2.1, SecretVault)"]
  SVC --> STORE["crates/atlas-storage (SQLite WAL, session_events, writer actor)"]
  GUILD --> CORE["crates/atlas-core (modelos, AtlasError, La Biblioteca, NULL!=0)"]
  INGEST --> CORE
  AUTH --> CORE
  STORE --> CORE
```

### Reglas de concurrencia y seguridad del workspace
- **Runtime `tokio` sin bloqueos:** `rusqlite::Connection` nunca se invoca en hilos async. `atlas-storage` encapsula un **actor escritor dedicado** (canal `mpsc` acotado) + lecturas WAL vía `spawn_blocking` (o pool de solo lectura), eliminando la contención del actual `Mutex<AtlasDb>`.
- **Fachada única `AtlasService`:** Tanto los comandos Tauri (`src-tauri`) como `atlas-preview` (migrado de `tiny_http` a `axum` para soportar SSE `GET /api/sessions/{id}/stream`) delegan en la misma API, eliminando la duplicación de ~27 endpoints.
- **Unificación de secretos:** Migrar las `api_key` BYOK de SQLite `user_config` (`0600`) al `SecretVault` existente en `atlas-auth` (`Keychain` / Win32 CredMan), inyectándolas en `strands` mediante `ApiKey::setter`.
- **Errores tipados:** Reemplazar `Result<T, String>` por `AtlasError { code, domain, message, recoverable }` serializable (`thiserror` + `serde`).

## 5. Plan de Migración Incremental

| Fase | Alcance | Criterio de aceptación |
|---|---|---|
| **P0 — Cimientos & Workspace** | Crear `Cargo.toml` raíz (`[workspace] resolver = "2"`), extraer `atlas-core`, `atlas-storage`, `atlas-auth` (con migración de BYOK `api_key` a `SecretVault`), `atlas-ingest` y `AtlasError`. Mantener `src-tauri` usando el `guild.rs` actual sin cambiar comportamiento. | `cargo test --workspace` verde y las 6 propiedades formales de `verify/ledger.tsv` siguen pasando sin regresiones. |
| **P1 — Event Log + Adaptador `strands`** | Añadir tabla `session_events`, `AtlasSessionEvent` + `MissionProjection`, e implementar `StrandsRuntime` en `crates/atlas-guild` (con `AgentRuntime`, hooks de `El Guardián`, router anti-ping-pong, sanitizador `<think>` y `CancelHandle`). Migrar `preview_server` a `axum` + SSE y emitir `atlas:session-event` en Tauri. | Tests offline/keyless con `MockModel` y fixtures `session.vN.jsonl` cubren: veto `NULL != 0`, bloqueo `POESESSID`, 3 reintentos + escalación, cancelación cooperativa y HITL de `.filter`/`.bak`. Smoke test real contra Ollama/LM Studio local. |
| **P2 — UI Streaming & Especialistas PoE 2** | Integrar los 7 especialistas de `prompts-strands-poe2.md` como `Agent::as_tool`, añadir tarjetas desacopladas (`ui/cards/`), render incremental con `rAF`, aprobación HITL en el composer y CI Windows para `platform.rs` (Win32 `WS_EX_NOACTIVATE` / WGC+OCR). | Streaming token-a-token fluido en UI sin reconstrucción total de `.innerHTML`, `0 broken / 0 weak` en capturas y build Windows validado en CI. |

## 6. Riesgos y Mitigación

| Riesgo | Mitigación |
|---|---|
| **API churn pre-1.0 en `strands v0.1.0`** | Aislado detrás de `AgentRuntime` y `AtlasSessionEvent` en un único módulo (`crates/atlas-guild/src/strands_adapter.rs`). Versión fijada en `Cargo.lock`; si una futura `0.x` rompe compatibilidad o se abandona, se sustituye solo el adaptador. |
| **Bloques `<think>` y `stream_options` en modelos locales** | Mantener `params: json!({"stream_options": null})` configurable por proveedor y aplicar `sanitize_llm_output` antes de emitir texto final y de pasarlo a `El Guardián`. |
| **Crecimiento de `aws-lc-sys` en CI Windows** | `aws-lc-sys` requiere CMake/NASM en algunos entornos Windows al compilar `rustls`. Verificar tempranamente en CI Windows (o evaluar `native-tls` si `reqwest`/Strands lo permite). |
| **Desbordamiento de contexto con 7 especialistas** | Cada especialista corre como `Agent::as_tool` con `preserve_context: false` por defecto, devolviendo solo hechos verificados al orquestador. |
| **Cambio de comportamiento en `verify/ledger.tsv`** | Ninguna fase migra a la siguiente si alguna propiedad formal (`NULL != 0`, Token Bucket 80%, Guardián 3-retry veto, `.filter`/`.bak`) deja de sostenerse. |
