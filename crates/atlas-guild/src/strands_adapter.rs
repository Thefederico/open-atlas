use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use atlas_auth::{load_provider_api_key, SecretVault};
use atlas_core::error::AtlasError;
use atlas_core::knowledge::audit_poe2_traps;
use atlas_core::models::{
    AiProviderRecord, AtlasSessionEvent, CharacterProfile, ClientLogEvent, CouncilStep,
    FilterDiff, FilterStageState, GuildMissionResult, GuildRole, GuildRunState, MarketItem,
    PriceState, ProviderApiFormat, ProviderLocality,
};
use atlas_core::platform::stage_filter_proposal;
use atlas_core::security::assert_no_poesessid;
use async_trait::async_trait;
use futures::StreamExt;
use serde_json::json;
use strands::agent::AgentAsToolOptions;
use strands::hooks::{AfterModelCallEvent, AgentStreamEvent, BeforeToolCallEvent};
use strands::models::anthropic::{AnthropicClientConfig, AnthropicModel};
use strands::models::openai::{ApiKey, OpenAIApi, OpenAIClientConfig, OpenAIModel};
use strands::models::Model;
use strands::tools::{FunctionTool, ToolSource};
use strands::{Agent, CancelOptions, ToolError};
use tokio::sync::mpsc;

use crate::guardian::{
    check_tool_call_policy, should_retry_after_veto, GuardianHookState, MAX_GUARDIAN_RETRIES,
};
use crate::legacy::{
    audit_text_output, bound_context_to_token_budget, build_poe2_filter_text,
    run_guild_mission_with_inputs, sanitize_llm_output, tool_character_gap_analyzer,
    tool_clientlog_session_summary, tool_trade2_link_builder, MissionInputs,
    LOCAL_MAX_PROMPT_TOKENS,
};
use crate::router::{SpecialistId, SpecialistRouter};
use crate::runtime::{AgentRuntime, GuildMissionRequest, GuildRuntimeOutcome, MissionCancelToken};
use crate::specialists::{all_specialists, infer_primary_specialist};

fn tool_err(msg: impl Into<String>) -> ToolError {
    ToolError::new(std::io::Error::other(msg.into()))
}

fn normalize_v1_base(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

fn parse_host_port(base_url: &str) -> Option<(String, u16)> {
    let trimmed = base_url.trim();
    let (default_port, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        (443u16, r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        (80u16, r)
    } else {
        (80u16, trimmed)
    };
    let authority = rest.split('/').next()?.split('?').next()?.split('#').next()?;
    let host_port = authority.rsplit('@').next()?;
    if let Some(after_bracket) = host_port.strip_prefix('[') {
        let (ipv6, tail) = after_bracket.split_once(']')?;
        let port = if let Some(p_str) = tail.strip_prefix(':') {
            p_str.parse::<u16>().ok()?
        } else {
            default_port
        };
        if ipv6.is_empty() {
            return None;
        }
        return Some((ipv6.to_string(), port));
    }
    if let Some((host, p_str)) = host_port.rsplit_once(':') {
        let port = p_str.parse::<u16>().ok()?;
        if host.is_empty() {
            return None;
        }
        return Some((host.to_string(), port));
    }
    if host_port.is_empty() {
        return None;
    }
    Some((host_port.to_string(), default_port))
}

async fn probe_local_tcp(base_url: &str) -> Result<(), String> {
    let (host, port) = parse_host_port(base_url)
        .ok_or_else(|| base_url.trim().to_string())?;
    let addr = format!("{host}:{port}");
    match tokio::time::timeout(
        Duration::from_millis(250),
        tokio::net::TcpStream::connect((host.as_str(), port)),
    )
    .await
    {
        Ok(Ok(_stream)) => Ok(()),
        _ => Err(addr),
    }
}

fn specialist_display_label(id: SpecialistId) -> &'static str {
    match id {
        SpecialistId::TriageMago => "Triaje Mago",
        SpecialistId::ClasesMecanicas => "Clases y Mecánicas",
        SpecialistId::EarlyGame => "Early Game",
        SpecialistId::MidGame => "Mid Game",
        SpecialistId::Endgame => "Endgame",
        SpecialistId::ObjetosTasacion => "Objetos y Tasación",
        SpecialistId::MercadoTiempoReal => "Mercado",
        SpecialistId::FiltrosBotin => "Filtros .filter",
    }
}

/// Shared read-only context for La Fragua typed tools.
struct MissionToolContext {
    prompt: String,
    character: CharacterProfile,
    market: Vec<MarketItem>,
    events: Vec<ClientLogEvent>,
    filter_target: PathBuf,
    staging_dir: PathBuf,
    staged_diff: Mutex<Option<FilterDiff>>,
}

/// Builds the OpenAI-compatible `strands::models::openai::OpenAIModel` configured with:
/// - `OpenAIApi::Chat`
/// - `params: json!({"stream_options": null})` for Ollama/LM Studio/OpenRouter/Groq compatibility
/// - `ApiKey::setter` resolving secrets dynamically from `SecretVault` per request.
pub fn build_openai_compatible_model(
    provider: &AiProviderRecord,
    model_id: &str,
    vault: Arc<dyn SecretVault>,
) -> Result<OpenAIModel, AtlasError> {
    let base_url = match provider.locality {
        ProviderLocality::Local => normalize_v1_base(&provider.base_url),
        ProviderLocality::Cloud => provider.base_url.trim().trim_end_matches('/').to_string(),
    };
    let timeout = match provider.locality {
        ProviderLocality::Local => Duration::from_secs(45),
        ProviderLocality::Cloud => Duration::from_secs(30),
    };
    let max_retries = match provider.locality {
        ProviderLocality::Local => 0,
        ProviderLocality::Cloud => 1,
    };
    let provider_id = provider.id.clone();
    let is_local = provider.locality == ProviderLocality::Local;
    let fallback_key = provider.api_key.clone();

    let api_key = ApiKey::setter(move || {
        let vault = Arc::clone(&vault);
        let pid = provider_id.clone();
        let fallback = fallback_key.clone();
        async move {
            match load_provider_api_key(vault.as_ref(), &pid) {
                Ok(Some(secret)) if !secret.trim().is_empty() => Ok(secret),
                _ if !fallback.trim().is_empty() => Ok(fallback),
                _ if is_local => Ok("ollama-local".to_string()),
                _ => Err(Box::new(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("API key missing in SecretVault for provider `{pid}`"),
                )) as Box<dyn std::error::Error + Send + Sync>),
            }
        }
    });

    OpenAIModel::builder()
        .api(OpenAIApi::Chat)
        .model_id(model_id.to_string())
        .api_key(api_key)
        .params(json!({ "stream_options": null }))
        .client_config(
            OpenAIClientConfig::builder()
                .base_url(base_url)
                .timeout(timeout)
                .max_retries(max_retries)
                .build(),
        )
        .build()
        .map_err(|e| AtlasError::guild("STRANDS_MODEL_INIT", format!("OpenAIModel build failed: {e}"), true))
}

/// Builds `strands::models::anthropic::AnthropicModel` with custom `base_url` and Vault-resolved key.
pub fn build_anthropic_model(
    provider: &AiProviderRecord,
    model_id: &str,
    vault: Arc<dyn SecretVault>,
) -> Result<AnthropicModel, AtlasError> {
    let base_url = provider.base_url.trim().trim_end_matches('/').to_string();
    let key = load_provider_api_key(vault.as_ref(), &provider.id)
        .ok()
        .flatten()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            let t = provider.api_key.trim();
            if t.is_empty() { None } else { Some(t.to_string()) }
        })
        .ok_or_else(|| {
            AtlasError::auth(format!(
                "API key missing in SecretVault for Anthropic provider `{}`",
                provider.id
            ))
        })?;
    assert_no_poesessid(&key, "Anthropic api_key").map_err(AtlasError::from)?;

    AnthropicModel::builder()
        .model_id(model_id.to_string())
        .max_tokens(1024)
        .api_key(key)
        .client_config(
            AnthropicClientConfig::builder()
                .base_url(base_url)
                .timeout(Duration::from_secs(30))
                .build(),
        )
        .build()
        .map_err(|e| AtlasError::guild("STRANDS_MODEL_INIT", format!("AnthropicModel build failed: {e}"), true))
}

/// Extracts all text blocks from a `strands` Message.
fn extract_message_text(msg: &strands::Message) -> String {
    msg.content
        .iter()
        .filter_map(|b| b.as_text())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Registers `El Guardián` monotonic deny-only hooks (and optional `SpecialistRouter`
/// anti-ping-pong enforcement) directly on a built `strands::Agent`.
pub fn register_guardian_hooks(
    agent: &Agent,
    state: Arc<GuardianHookState>,
    restricted_items: Vec<String>,
    router_state: Option<(Arc<Mutex<SpecialistRouter>>, Arc<Mutex<SpecialistId>>)>,
) {
    let state_tool = Arc::clone(&state);
    agent.add_hook(move |event: &mut BeforeToolCallEvent| {
        let name = event.tool_use().name.clone();
        let input_json = serde_json::to_string(&event.tool_use().input).unwrap_or_default();
        if let Err(reason) = check_tool_call_policy(&name, &input_json) {
            state_tool.record_tool_cancel(reason.clone());
            event.set_cancel(reason);
            return;
        }
        if let (Some(target), Some((router, current))) =
            (SpecialistId::parse_id(&name), router_state.as_ref())
        {
            if let (Ok(mut r), Ok(mut cur)) = (router.lock(), current.lock()) {
                match r.try_handoff(*cur, target) {
                    Ok(_hop) => {
                        *cur = target;
                    }
                    Err(denied) => {
                        let msg = format!("{denied:?}");
                        state_tool.record_tool_cancel(msg.clone());
                        event.set_cancel(msg);
                    }
                }
            }
        }
    });

    let state_model = Arc::clone(&state);
    agent.add_hook(move |event: &mut AfterModelCallEvent| {
        let Some(stop) = event.stop_data() else {
            return;
        };
        let raw_text = extract_message_text(&stop.message);
        if raw_text.trim().is_empty() {
            return;
        }
        let cleaned = sanitize_llm_output(&raw_text).unwrap_or_default();
        let mut violations = Vec::new();
        if let Err(msg) = audit_text_output(&cleaned, &restricted_items, "El Mago") {
            violations.push(msg);
        }
        violations.extend(audit_poe2_traps(&cleaned));
        if !violations.is_empty() {
            let attempt = event.attempt_count();
            if should_retry_after_veto(&state_model, attempt, violations) {
                event.set_retry(true);
            }
        }
    });
}

fn build_la_fragua_tools(
    ctx: Arc<MissionToolContext>,
    restricted_items: Vec<String>,
    allowed: Option<&[&str]>,
) -> Vec<ToolSource> {
    let want = |name: &str| match allowed {
        Some(list) => list.contains(&name),
        None => true,
    };
    let mut out: Vec<ToolSource> = Vec::new();

    if want("market_price_bundle") {
        let market_tool = FunctionTool::builder(
            "market_price_bundle",
            "Devuelve precios verificados en SQLite WAL preservando NULL/SIN_DATOS (nunca 0).",
        )
        .input_schema(json!({
            "type": "object",
            "properties": {
                "query": { "type": "string", "description": "Filtro opcional de ítem." }
            }
        }))
        .callback({
            let ctx_m = Arc::clone(&ctx);
            move |input: serde_json::Value, _tctx| {
                let ctx_m = Arc::clone(&ctx_m);
                async move {
                    let q = input
                        .get("query")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_lowercase();
                    let matches: Vec<&MarketItem> = if q.is_empty() {
                        ctx_m.market.iter().take(12).collect()
                    } else {
                        ctx_m
                            .market
                            .iter()
                            .filter(|i| {
                                i.name.to_lowercase().contains(&q)
                                    || i.category.to_lowercase().contains(&q)
                            })
                            .take(12)
                            .collect()
                    };
                    let s = serde_json::to_string(&matches)
                        .map_err(|e| tool_err(format!("serialize market failed: {e}")))?;
                    Ok(serde_json::Value::String(s))
                }
            }
        });
        out.push(ToolSource::from(market_tool));
    }

    if want("character_gap_analyzer") {
        let gap_tool = FunctionTool::builder(
            "character_gap_analyzer",
            "Analiza brechas de resistencias, Spirit y nivel del personaje preservando NULL != 0.",
        )
        .input_schema(json!({ "type": "object", "properties": {} }))
        .callback({
            let ctx_c = Arc::clone(&ctx);
            move |_input: serde_json::Value, _tctx| {
                let c = ctx_c.character.clone();
                async move { Ok(serde_json::Value::String(tool_character_gap_analyzer(&c))) }
            }
        });
        out.push(ToolSource::from(gap_tool));
    }

    if want("clientlog_session_summary") {
        let log_tool = FunctionTool::builder(
            "clientlog_session_summary",
            "Resume eventos recientes de Client.txt (solo lectura).",
        )
        .input_schema(json!({ "type": "object", "properties": {} }))
        .callback({
            let ctx_l = Arc::clone(&ctx);
            move |_input: serde_json::Value, _tctx| {
                let ev = ctx_l.events.clone();
                async move { Ok(serde_json::Value::String(tool_clientlog_session_summary(&ev))) }
            }
        });
        out.push(ToolSource::from(log_tool));
    }

    if want("trade2_link_builder") {
        let trade_tool = FunctionTool::builder(
            "trade2_link_builder",
            "Genera enlaces seguros de trade2 y sugerencias de mejora sin asumir precio 0 para NULL.",
        )
        .input_schema(json!({ "type": "object", "properties": {} }))
        .callback({
            let ctx_t = Arc::clone(&ctx);
            move |_input: serde_json::Value, _tctx| {
                let ctx_t = Arc::clone(&ctx_t);
                async move {
                    let upgrades = tool_trade2_link_builder(
                        &ctx_t.character,
                        &ctx_t.market,
                        &ctx_t.prompt,
                    );
                    let s = serde_json::to_string(&upgrades)
                        .map_err(|e| tool_err(format!("serialize upgrades failed: {e}")))?;
                    Ok(serde_json::Value::String(s))
                }
            }
        });
        out.push(ToolSource::from(trade_tool));
    }

    if want("filter_stage_and_validate") {
        let filter_tool = FunctionTool::builder(
            "filter_stage_and_validate",
            "Genera un .filter en staging aislado y valida sintaxis PoE 2 sin tocar el archivo final.",
        )
        .input_schema(json!({
            "type": "object",
            "properties": {
                "focus_hint": { "type": "string", "description": "Foco del filtro." }
            }
        }))
        .callback({
            let ctx_f = Arc::clone(&ctx);
            let restricted = restricted_items;
            move |input: serde_json::Value, _tctx| {
                let ctx_f = Arc::clone(&ctx_f);
                let restricted = restricted.clone();
                async move {
                    let hint = input
                        .get("focus_hint")
                        .and_then(|v| v.as_str())
                        .unwrap_or("Waystones y divisas PoE 2");
                    let content = build_poe2_filter_text(hint, &restricted);
                    let diff =
                        stage_filter_proposal(&ctx_f.filter_target, &ctx_f.staging_dir, &content)
                            .map_err(tool_err)?;
                    let summary = format!(
                        "Staged {:?}: {} reglas, {} errores sintaxis.",
                        diff.stage_state,
                        diff.affected_rules,
                        diff.syntax_errors.len()
                    );
                    if let Ok(mut slot) = ctx_f.staged_diff.lock() {
                        *slot = Some(diff);
                    }
                    Ok(serde_json::Value::String(summary))
                }
            }
        });
        out.push(ToolSource::from(filter_tool));
    }

    out
}

/// Builds the 5 La Fragua tools and 7 PoE 2 specialists (`Agent::as_tool`, `preserve_context: false`)
/// and attaches them to a `triage_mago` orchestrator `Agent`.
fn build_orchestrator_agent(
    model: Arc<dyn Model>,
    ctx: Arc<MissionToolContext>,
    guardian_state: Arc<GuardianHookState>,
    restricted_items: Vec<String>,
    router: Arc<Mutex<SpecialistRouter>>,
    current_agent: Arc<Mutex<SpecialistId>>,
) -> Result<Agent, AtlasError> {
    let mut tools_list = build_la_fragua_tools(Arc::clone(&ctx), restricted_items.clone(), None);

    // Register all 7 PoE 2 specialists from docs/prompts-strands-poe2.md as Agent::as_tool
    // with preserve_context: false and each specialist's declared La Fragua tools.
    for spec in all_specialists() {
        let spec_tools =
            build_la_fragua_tools(Arc::clone(&ctx), restricted_items.clone(), Some(spec.allowed_tools));
        let specialist_agent = Agent::builder()
            .model(Arc::clone(&model))
            .name(spec.id.as_str())
            .description(spec.description)
            .system_prompt(spec.system_prompt)
            .tools(spec_tools)
            .printer(false)
            .build()
            .map_err(|e| AtlasError::guild("STRANDS_SPECIALIST_BUILD", format!("{}: {e}", spec.id.as_str()), true))?;
        register_guardian_hooks(
            &specialist_agent,
            Arc::clone(&guardian_state),
            restricted_items.clone(),
            Some((Arc::clone(&router), Arc::clone(&current_agent))),
        );
        let wrapped = specialist_agent.as_tool(
            AgentAsToolOptions::builder()
                .name(spec.id.as_str())
                .description(spec.description)
                .preserve_context(false)
                .build(),
        );
        tools_list.push(ToolSource::from(wrapped));
    }

    let agent = Agent::builder()
        .model(model)
        .name("triage_mago")
        .description("Orquestador principal de Open Atlas (El Gremio PoE 2)")
        .system_prompt(
            "Eres `triage_mago` de Open Atlas (PoE 2 v1.0.1 Conquerors of Wraeclast). \
             Delega en los 7 especialistas (`clases_mecanicas`, `early_game`, `mid_game`, `endgame`, \
             `objetos_tasacion`, `mercado_tiempo_real`, `filtros_botin`) y en las herramientas de La Fragua. \
             Reglas innegociables: NULL != 0 (nunca conviertas SIN_DATOS en 0), 6 Actos sin Cruel, \
             sin 6-link en armadura, sin MapTier, sin account:stashes, prohibido POESESSID. \
             Responde en español humano y conciso sin HTML.",
        )
        .tools(tools_list)
        .printer(false)
        .build()
        .map_err(|e| AtlasError::guild("STRANDS_AGENT_BUILD", format!("Orchestrator build failed: {e}"), true))?;
    register_guardian_hooks(
        &agent,
        guardian_state,
        restricted_items,
        Some((router, current_agent)),
    );
    Ok(agent)
}

/// Incremental `<think>...</think>` streaming filter so reasoning blocks never leak token-by-token.
struct ThinkStreamFilter {
    in_think: bool,
    carry: String,
}

impl ThinkStreamFilter {
    fn new() -> Self {
        Self {
            in_think: false,
            carry: String::new(),
        }
    }

    fn push(&mut self, chunk: &str) -> String {
        self.carry.push_str(chunk);
        let mut out = String::new();
        loop {
            let lower = self.carry.to_ascii_lowercase();
            if self.in_think {
                if let Some(pos) = lower.find("</think>") {
                    self.carry = self.carry[pos + "</think>".len()..].to_string();
                    self.in_think = false;
                    continue;
                } else {
                    // Keep only possible partial closing tag tail.
                    if self.carry.len() > 8 {
                        let keep_from = self.carry.len() - 8;
                        self.carry = self.carry[self.safe_char_boundary(keep_from)..].to_string();
                    }
                    break;
                }
            } else if let Some(pos) = lower.find("<think>") {
                out.push_str(&self.carry[..pos]);
                self.carry = self.carry[pos + "<think>".len()..].to_string();
                self.in_think = true;
                continue;
            } else {
                // Flush everything except a possible prefix of `<think>`.
                let hold = self.carry.len().min(6);
                let flush_end = self.safe_char_boundary(self.carry.len() - hold);
                out.push_str(&self.carry[..flush_end]);
                self.carry = self.carry[flush_end..].to_string();
                break;
            }
        }
        out
    }

    fn finish(self) -> String {
        if self.in_think {
            String::new()
        } else {
            self.carry
        }
    }

    fn safe_char_boundary(&self, mut idx: usize) -> usize {
        while idx < self.carry.len() && !self.carry.is_char_boundary(idx) {
            idx += 1;
        }
        idx
    }
}

/// Official `strands v0.1.0` runtime wrapped behind `AgentRuntime`.
/// Supports live OpenAI-compatible/Anthropic streaming, injected `MockModel` for keyless QA,
/// and deterministic offline fallback when no LLM server is reachable.
pub struct StrandsRuntime {
    vault: Arc<dyn SecretVault>,
    test_model: Option<Arc<dyn Model>>,
}

impl StrandsRuntime {
    pub fn new(vault: Arc<dyn SecretVault>) -> Self {
        Self {
            vault,
            test_model: None,
        }
    }

    /// Creates a runtime backed by an injected `strands::models::Model` (e.g., `MockModel`).
    pub fn with_test_model(vault: Arc<dyn SecretVault>, model: impl Model + 'static) -> Self {
        Self {
            vault,
            test_model: Some(Arc::new(model)),
        }
    }

    fn resolve_model(
        &self,
        provider: &AiProviderRecord,
        model_id: &str,
    ) -> Result<Option<Arc<dyn Model>>, AtlasError> {
        if let Some(ref m) = self.test_model {
            return Ok(Some(Arc::clone(m)));
        }
        if provider.locality == ProviderLocality::Local
            && std::env::var_os("OPEN_ATLAS_DISABLE_OLLAMA").is_some()
        {
            return Ok(None);
        }
        if !provider.enabled || model_id.trim().is_empty() {
            return Ok(None);
        }
        match provider.api_format {
            ProviderApiFormat::OpenAi => {
                if provider.locality == ProviderLocality::Cloud {
                    let has_key = load_provider_api_key(self.vault.as_ref(), &provider.id)
                        .ok()
                        .flatten()
                        .is_some_and(|k| !k.trim().is_empty())
                        || !provider.api_key.trim().is_empty();
                    if !has_key {
                        return Ok(None);
                    }
                }
                let model = build_openai_compatible_model(provider, model_id, Arc::clone(&self.vault))?;
                Ok(Some(Arc::new(model)))
            }
            ProviderApiFormat::Anthropic => {
                let has_key = load_provider_api_key(self.vault.as_ref(), &provider.id)
                    .ok()
                    .flatten()
                    .is_some_and(|k| !k.trim().is_empty())
                    || !provider.api_key.trim().is_empty();
                if !has_key {
                    return Ok(None);
                }
                let model = build_anthropic_model(provider, model_id, Arc::clone(&self.vault))?;
                Ok(Some(Arc::new(model)))
            }
        }
    }

    async fn emit(tx: &mpsc::Sender<AtlasSessionEvent>, ev: AtlasSessionEvent) {
        let _ = tx.send(ev).await;
    }

    fn build_bounded_prompt(req: &GuildMissionRequest) -> String {
        let gap_summary = tool_character_gap_analyzer(&req.character);
        let log_summary = tool_clientlog_session_summary(&req.events);
        let market_lines: Vec<String> = req
            .market
            .iter()
            .take(12)
            .map(|item| {
                let ex = item
                    .price
                    .exalted
                    .map(|v| format!("{v:.2} ex"))
                    .unwrap_or_else(|| "NULL".to_string());
                format!("- {} ({}): {} [{:?}]", item.name, item.category, ex, item.price.state)
            })
            .collect();
        let raw_ctx = format!(
            "Personaje:\n{gap_summary}\n\nClient.txt:\n{log_summary}\n\nMercado (NULL != 0):\n{}\n",
            if market_lines.is_empty() {
                "SIN_DATOS (mercado vacío)".to_string()
            } else {
                market_lines.join("\n")
            }
        );
        let bounded = bound_context_to_token_budget(&raw_ctx, LOCAL_MAX_PROMPT_TOKENS);
        format!("Contexto verificado:\n{bounded}\n\nConsulta del jugador:\n{}", req.prompt)
    }

    /// Runs the deterministic offline pipeline and translates steps into `AtlasSessionEvent`.
    async fn run_offline_fallback(
        &self,
        req: &GuildMissionRequest,
        cancel: &MissionCancelToken,
        event_tx: &mpsc::Sender<AtlasSessionEvent>,
        note_prefix: Option<&str>,
    ) -> Result<GuildRuntimeOutcome, AtlasError> {
        let primary_specialist = infer_primary_specialist(&req.prompt);
        let inputs = MissionInputs {
            active_selection: None, // Force deterministic offline synthesis
            prior_memory: vec![],
            char_profile: req.character.clone(),
            all_items: req.market.clone(),
            client_events: req.events.clone(),
        };
        let llm_mode = req
            .active_provider
            .as_ref()
            .map(|(p, _)| if p.locality == ProviderLocality::Cloud { "cloud" } else { "local" })
            .unwrap_or("local");

        let mut res = run_guild_mission_with_inputs(
            inputs,
            &req.prompt,
            llm_mode,
            &req.filter_target,
            &req.staging_dir,
            if req.simulate_flaw_first { 1 } else { 0 },
        );
        res.llm_provider_name = "Análisis offline verificado".to_string();
        res.llm_model = "motor local Rust".to_string();
        if let Some((ref prov, _)) = req.active_provider {
            res.llm_endpoint = prov.base_url.clone();
        }
        if let Some(prefix) = note_prefix {
            res.memory_note = format!("{prefix} {}", res.memory_note);
            if prefix.contains("no responde") || prefix.contains("no respondió") {
                res.answer_summary = format!("{prefix} {}", res.answer_summary);
            }
            if let Some(est) = res.steps.iter_mut().find(|s| s.role == GuildRole::Estratega) {
                est.summary = format!("{prefix} {}", est.summary);
            }
        }

        if cancel.is_cancelled() {
            Self::emit(
                event_tx,
                AtlasSessionEvent::MissionCompleted {
                    state: GuildRunState::Cancelled,
                    answer_summary: "Misión cancelada cooperativamente antes de completar.".to_string(),
                    retries: res.retries,
                    cancelled: true,
                },
            )
            .await;
            return Ok(GuildRuntimeOutcome {
                result: GuildMissionResult {
                    state: GuildRunState::Cancelled,
                    ..res
                },
                staged_diff: None,
                upgrades: vec![],
                final_state: GuildRunState::Cancelled,
                cancelled: true,
            });
        }

        // Emit bounded anti-ping-pong specialist routing event
        let mut router = SpecialistRouter::new(2);
        if let Ok(hop) = router.try_handoff(SpecialistId::TriageMago, primary_specialist) {
            Self::emit(
                event_tx,
                AtlasSessionEvent::SpecialistDelegated {
                    from: SpecialistId::TriageMago.as_str().to_string(),
                    to: primary_specialist.as_str().to_string(),
                    hop,
                    reason: format!("Triaje determinista hacia {}", specialist_display_label(primary_specialist)),
                },
            )
            .await;
        }

        let mut veto_attempt: u8 = 0;
        for step in &res.steps {
            if cancel.is_cancelled() {
                Self::emit(
                    event_tx,
                    AtlasSessionEvent::MissionCompleted {
                        state: GuildRunState::Cancelled,
                        answer_summary: "Misión cancelada por el usuario.".to_string(),
                        retries: res.retries,
                        cancelled: true,
                    },
                )
                .await;
                return Ok(GuildRuntimeOutcome {
                    result: GuildMissionResult {
                        state: GuildRunState::Cancelled,
                        ..res
                    },
                    staged_diff: None,
                    upgrades: vec![],
                    final_state: GuildRunState::Cancelled,
                    cancelled: true,
                });
            }
            if step.vetoed {
                veto_attempt = veto_attempt.saturating_add(1).min(MAX_GUARDIAN_RETRIES);
                Self::emit(
                    event_tx,
                    AtlasSessionEvent::GuardianVeto {
                        attempt: veto_attempt,
                        max_retries: MAX_GUARDIAN_RETRIES,
                        reasons: vec![step.summary.clone()],
                    },
                )
                .await;
            }
            let card_kind = if step.vetoed {
                "guardian_veto"
            } else if step.role == GuildRole::Guardian {
                "guardian_audit"
            } else if step.role == GuildRole::Herrero {
                "filter_forge"
            } else {
                "generic_step"
            };
            Self::emit(
                event_tx,
                AtlasSessionEvent::StepRecorded {
                    step: step.clone(),
                    presentation_meta: json!({
                        "card_kind": card_kind,
                        "specialist": primary_specialist.as_str(),
                        "role": format!("{:?}", step.role).to_lowercase(),
                    }),
                },
            )
            .await;
        }

        // Stream final answer summary in UTF-8 character-safe chunks (never slice mid-codepoint).
        let chars: Vec<char> = res.answer_summary.chars().collect();
        for chunk in chars.chunks(36) {
            if cancel.is_cancelled() {
                break;
            }
            let text: String = chunk.iter().collect();
            Self::emit(event_tx, AtlasSessionEvent::TokenDelta { text }).await;
        }

        let staged_diff = res.filter_diff.clone();
        let upgrades = res.upgrades.clone();
        let final_state = if cancel.is_cancelled() {
            GuildRunState::Cancelled
        } else if staged_diff
            .as_ref()
            .is_some_and(|d| d.stage_state == FilterStageState::StagedValid)
            && res.state == GuildRunState::Approved
        {
            GuildRunState::AwaitingApproval
        } else {
            res.state
        };
        let mut res = res;
        res.state = final_state;
        if final_state == GuildRunState::AwaitingApproval {
            res.memory_note = res
                .memory_note
                .replace("-> Approved", "-> pendiente de aprobación")
                .replace("-> aprobado", "-> pendiente de aprobación");
        }

        Ok(GuildRuntimeOutcome {
            result: res,
            staged_diff,
            upgrades,
            final_state,
            cancelled: cancel.is_cancelled(),
        })
    }
}

#[async_trait]
impl AgentRuntime for StrandsRuntime {
    async fn run_mission_stream(
        &self,
        request: GuildMissionRequest,
        cancel: MissionCancelToken,
        event_tx: mpsc::Sender<AtlasSessionEvent>,
    ) -> Result<GuildRuntimeOutcome, AtlasError> {
        let primary_specialist = infer_primary_specialist(&request.prompt);

        // Fast reachability check for local providers (<= 250ms) so an unreachable Ollama/LM Studio
        // never stalls the first mission on HTTP retries/timeouts.
        let unreachable_local_note: Option<String> = if self.test_model.is_none()
            && !request.simulate_flaw_first
            && std::env::var_os("OPEN_ATLAS_DISABLE_OLLAMA").is_none()
        {
            if let Some((ref prov, _)) = request.active_provider {
                if prov.locality == ProviderLocality::Local && prov.enabled {
                    match probe_local_tcp(&prov.base_url).await {
                        Ok(()) => None,
                        Err(addr) => Some(format!(
                            "{} no responde en {addr} — análisis offline verificado.",
                            prov.name
                        )),
                    }
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let (provider_name, model_name) = if unreachable_local_note.is_some() {
            (
                "Análisis offline verificado".to_string(),
                "motor local Rust".to_string(),
            )
        } else {
            request
                .active_provider
                .as_ref()
                .map(|(p, m)| (p.name.clone(), m.clone()))
                .unwrap_or_else(|| ("Análisis offline verificado".to_string(), "motor local Rust".to_string()))
        };

        Self::emit(
            &event_tx,
            AtlasSessionEvent::MissionStarted {
                session_id: request.session_id.clone(),
                prompt: request.prompt.clone(),
                provider_name: provider_name.clone(),
                model: model_name.clone(),
                specialist_hint: Some(primary_specialist.as_str().to_string()),
            },
        )
        .await;

        if let Some(ref note) = unreachable_local_note {
            return self
                .run_offline_fallback(&request, &cancel, &event_tx, Some(note))
                .await;
        }

        // If `simulate_flaw_first` is requested without an explicit test model, use the deterministic
        // Guardián veto demo path so the UI veto showcase always behaves identically.
        if request.simulate_flaw_first && self.test_model.is_none() {
            return self
                .run_offline_fallback(&request, &cancel, &event_tx, Some("Simulación de veto del Guardián."))
                .await;
        }

        let maybe_model = if let Some(ref m) = self.test_model {
            Some(Arc::clone(m))
        } else if let Some((ref prov, ref mdl)) = request.active_provider {
            match self.resolve_model(prov, mdl) {
                Ok(m) => m,
                Err(_) => None,
            }
        } else {
            None
        };

        let Some(model) = maybe_model else {
            return self
                .run_offline_fallback(
                    &request,
                    &cancel,
                    &event_tx,
                    Some("Sin proveedor LLM activo/alcanzable; síntesis determinista verificada."),
                )
                .await;
        };

        let restricted_items: Vec<String> = request
            .market
            .iter()
            .filter(|i| matches!(i.price.state, PriceState::Null | PriceState::Stale | PriceState::LowLiquidity))
            .map(|i| i.name.clone())
            .collect();

        let tool_ctx = Arc::new(MissionToolContext {
            prompt: request.prompt.clone(),
            character: request.character.clone(),
            market: request.market.clone(),
            events: request.events.clone(),
            filter_target: request.filter_target.clone(),
            staging_dir: request.staging_dir.clone(),
            staged_diff: Mutex::new(None),
        });
        let guardian_state = Arc::new(GuardianHookState::new());
        let router = Arc::new(Mutex::new(SpecialistRouter::new(2)));
        let current_agent = Arc::new(Mutex::new(SpecialistId::TriageMago));

        let mut agent = build_orchestrator_agent(
            model,
            Arc::clone(&tool_ctx),
            Arc::clone(&guardian_state),
            restricted_items.clone(),
            Arc::clone(&router),
            Arc::clone(&current_agent),
        )?;

        // Wire cooperative CancelHandle without exposing strands types publicly.
        let handle = agent.cancel_handle();
        cancel.attach_callback(move |msg| {
            handle.cancel(CancelOptions {
                message: Some(msg),
                after_current_tools: false,
                cancel_background_tasks: true,
            });
        });

        let bounded_prompt = Self::build_bounded_prompt(&request);
        let mut steps: Vec<CouncilStep> = Vec::new();
        let mut step_index: u32 = 1;
        let mut final_turn_text = String::new();
        let mut turn_visible_buffer = String::new();
        let mut think_filter = ThinkStreamFilter::new();
        let mut emitted_vetos: usize = 0;
        let mut emitted_delegations: u8 = 0;
        let mut had_model_error = false;
        let mut model_error_msg = String::new();

        {
            let mut stream = agent.stream(bounded_prompt.as_str());
            while let Some(item) = stream.next().await {
                if cancel.is_cancelled() {
                    break;
                }
                match item {
                    Ok(ev) => match ev {
                        AgentStreamEvent::ModelStreamUpdate(update) => {
                            if let Some(delta) = update.text_delta() {
                                final_turn_text.push_str(delta);
                                let visible = think_filter.push(delta);
                                if !visible.is_empty() {
                                    // Buffer turn tokens until AfterModelCall confirms El Guardián approval.
                                    turn_visible_buffer.push_str(&visible);
                                }
                            }
                        }
                        AgentStreamEvent::AfterModelCall(am) => {
                            let tail = std::mem::replace(&mut think_filter, ThinkStreamFilter::new()).finish();
                            if !tail.is_empty() {
                                turn_visible_buffer.push_str(&tail);
                            }
                            let vetos_now = guardian_state.snapshot_vetos();
                            if vetos_now.len() > emitted_vetos {
                                // Discard un-audited/vetoed turn tokens so forbidden text never streams out.
                                turn_visible_buffer.clear();
                                for veto in &vetos_now[emitted_vetos..] {
                                    Self::emit(
                                        &event_tx,
                                        AtlasSessionEvent::GuardianVeto {
                                            attempt: veto.attempt,
                                            max_retries: MAX_GUARDIAN_RETRIES,
                                            reasons: veto.reasons.clone(),
                                        },
                                    )
                                    .await;
                                    let step = CouncilStep {
                                        step_index,
                                        role: GuildRole::Guardian,
                                        action: format!("guardian_veto_{}", veto.attempt),
                                        privilege: "deny_only".to_string(),
                                        data_status: PriceState::Null,
                                        summary: veto.reasons.join(" | "),
                                        vetoed: true,
                                    };
                                    step_index += 1;
                                    Self::emit(
                                        &event_tx,
                                        AtlasSessionEvent::StepRecorded {
                                            step: step.clone(),
                                            presentation_meta: json!({ "card_kind": "guardian_veto", "attempt": veto.attempt }),
                                        },
                                    )
                                    .await;
                                    steps.push(step);
                                }
                                emitted_vetos = vetos_now.len();
                            } else {
                                if let Some(stop) = am.stop_data.as_ref() {
                                    let txt = extract_message_text(&stop.message);
                                    if !txt.trim().is_empty() {
                                        final_turn_text = txt;
                                    }
                                }
                                if !turn_visible_buffer.is_empty() {
                                    Self::emit(
                                        &event_tx,
                                        AtlasSessionEvent::TokenDelta {
                                            text: std::mem::take(&mut turn_visible_buffer),
                                        },
                                    )
                                    .await;
                                }
                            }
                        }
                        AgentStreamEvent::BeforeToolCall(bt) => {
                            let tname = bt.tool_use.name.clone();
                            if let Some(spec_id) = SpecialistId::parse_id(&tname) {
                                let taken = router.lock().ok().map(|r| r.handoffs_taken).unwrap_or(0);
                                if taken > emitted_delegations {
                                    let from = emitted_delegations;
                                    let _ = from;
                                    Self::emit(
                                        &event_tx,
                                        AtlasSessionEvent::SpecialistDelegated {
                                            from: SpecialistId::TriageMago.as_str().to_string(),
                                            to: spec_id.as_str().to_string(),
                                            hop: taken,
                                            reason: format!("Consulta aislada a {}", specialist_display_label(spec_id)),
                                        },
                                    )
                                    .await;
                                    emitted_delegations = taken;
                                }
                            }
                        }
                        AgentStreamEvent::AfterToolCall(at) => {
                            let tname = at.tool_use.name.clone();
                            let is_err = at.error.is_some();
                            let step = CouncilStep {
                                step_index,
                                role: if tname == "filter_stage_and_validate" {
                                    GuildRole::Herrero
                                } else {
                                    GuildRole::Explorador
                                },
                                action: tname.clone(),
                                privilege: "read_only_or_staging".to_string(),
                                data_status: if is_err { PriceState::Null } else { PriceState::Fresh },
                                summary: if is_err {
                                    format!("Herramienta `{tname}` bloqueada o con error.")
                                } else {
                                    format!("Herramienta `{tname}` ejecutada en contexto aislado.")
                                },
                                vetoed: is_err,
                            };
                            step_index += 1;
                            Self::emit(
                                &event_tx,
                                AtlasSessionEvent::StepRecorded {
                                    step: step.clone(),
                                    presentation_meta: json!({
                                        "card_kind": if is_err { "guardian_veto" } else if SpecialistId::parse_id(&tname).is_some() { "specialist_delegation" } else { "generic_step" },
                                        "tool": tname,
                                    }),
                                },
                            )
                            .await;
                            steps.push(step);
                        }
                        _ => {}
                    },
                    Err(err) => {
                        had_model_error = true;
                        model_error_msg = err.to_string();
                        break;
                    }
                }
            }
        }

        // Flush any remaining buffered text only if no un-emitted veto fired.
        let tail = think_filter.finish();
        if !tail.is_empty() {
            turn_visible_buffer.push_str(&tail);
        }
        let all_vetos = guardian_state.snapshot_vetos();
        if all_vetos.len() == emitted_vetos
            && !turn_visible_buffer.is_empty()
            && !cancel.is_cancelled()
            && !had_model_error
        {
            Self::emit(
                &event_tx,
                AtlasSessionEvent::TokenDelta {
                    text: std::mem::take(&mut turn_visible_buffer),
                },
            )
            .await;
        } else {
            turn_visible_buffer.clear();
        }

        let _ = agent.shutdown().await;

        if cancel.is_cancelled() {
            let summary = "Misión cancelada cooperativamente.".to_string();
            return Ok(GuildRuntimeOutcome {
                result: GuildMissionResult {
                    mission_id: request.session_id,
                    prompt: request.prompt,
                    llm_mode: if request.active_provider.as_ref().is_some_and(|(p, _)| p.locality == ProviderLocality::Cloud) {
                        "cloud"
                    } else {
                        "local"
                    }
                    .to_string(),
                    llm_endpoint: request
                        .active_provider
                        .as_ref()
                        .map(|(p, _)| p.base_url.clone())
                        .unwrap_or_default(),
                    llm_provider_name: provider_name,
                    llm_model: model_name,
                    state: GuildRunState::Cancelled,
                    retries: guardian_state.veto_count().min(u8::MAX as usize) as u8,
                    max_retries: MAX_GUARDIAN_RETRIES,
                    answer_summary: summary,
                    steps,
                    filter_diff: None,
                    upgrades: vec![],
                    memory_note: "Cancelación cooperativa completada vía CancelHandle.".to_string(),
                },
                staged_diff: None,
                upgrades: vec![],
                final_state: GuildRunState::Cancelled,
                cancelled: true,
            });
        }

        // If a live LLM endpoint is unreachable (not a MockModel test), fall back honestly.
        if had_model_error && self.test_model.is_none() {
            return self
                .run_offline_fallback(
                    &request,
                    &cancel,
                    &event_tx,
                    Some(&format!(
                        "Proveedor LLM no respondió ({model_error_msg}); síntesis determinista verificada."
                    )),
                )
                .await;
        }

        // Emit any Guardián veto events captured after the last AfterModelCall stream event.
        for veto in all_vetos.iter().skip(emitted_vetos) {
            Self::emit(
                &event_tx,
                AtlasSessionEvent::GuardianVeto {
                    attempt: veto.attempt,
                    max_retries: MAX_GUARDIAN_RETRIES,
                    reasons: veto.reasons.clone(),
                },
            )
            .await;
            let step = CouncilStep {
                step_index,
                role: GuildRole::Guardian,
                action: format!("guardian_veto_{}", veto.attempt),
                privilege: "deny_only".to_string(),
                data_status: PriceState::Null,
                summary: veto.reasons.join(" | "),
                vetoed: true,
            };
            step_index += 1;
            Self::emit(
                &event_tx,
                AtlasSessionEvent::StepRecorded {
                    step: step.clone(),
                    presentation_meta: json!({ "card_kind": "guardian_veto", "attempt": veto.attempt }),
                },
            )
            .await;
            steps.push(step);
        }

        for cancel_msg in guardian_state.snapshot_tool_cancels() {
            let step = CouncilStep {
                step_index,
                role: GuildRole::Guardian,
                action: "tool_blocked".to_string(),
                privilege: "deny_only".to_string(),
                data_status: PriceState::Null,
                summary: cancel_msg,
                vetoed: true,
            };
            step_index += 1;
            Self::emit(
                &event_tx,
                AtlasSessionEvent::StepRecorded {
                    step: step.clone(),
                    presentation_meta: json!({ "card_kind": "guardian_veto" }),
                },
            )
            .await;
            steps.push(step);
        }

        // Final monotonic post-filter over the final accepted model turn + artifacts.
        let sanitized = sanitize_llm_output(&final_turn_text).unwrap_or_default();
        let mut escalated = guardian_state.is_escalated();
        let final_answer = if escalated || had_model_error {
            escalated = true;
            format!(
                "El Guardián escaló la misión tras {} reintentos (máx {}). No se aplicó ningún cambio al disco.",
                guardian_state.veto_count(),
                MAX_GUARDIAN_RETRIES
            )
        } else if audit_text_output(&sanitized, &restricted_items, "El Mago").is_err()
            || !audit_poe2_traps(&sanitized).is_empty()
        {
            escalated = true;
            "El Guardián bloqueó la salida final por violar las reglas de seguridad PoE 2 / POESESSID / NULL!=0.".to_string()
        } else if sanitized.is_empty() {
            "Sin salida textual del modelo; consulta completada sin cambios en disco.".to_string()
        } else {
            sanitized
        };

        let staged_diff = tool_ctx.staged_diff.lock().ok().and_then(|g| g.clone());
        let upgrades = tool_trade2_link_builder(
            &request.character,
            &request.market,
            &request.prompt,
        );
        let retries = guardian_state.veto_count().min(u8::MAX as usize) as u8;
        let final_state = if escalated {
            GuildRunState::Escalated
        } else if staged_diff
            .as_ref()
            .is_some_and(|d| d.stage_state == FilterStageState::StagedValid)
        {
            GuildRunState::AwaitingApproval
        } else {
            GuildRunState::Approved
        };

        let guardian_step = CouncilStep {
            step_index,
            role: GuildRole::Guardian,
            action: "guardian_final_audit".to_string(),
            privilege: "deny_only".to_string(),
            data_status: if escalated { PriceState::Null } else { PriceState::Fresh },
            summary: if escalated {
                "Escalado sin mutaciones en disco.".to_string()
            } else {
                "Salida verificada (NULL != 0, PoE 2, sin POESESSID).".to_string()
            },
            vetoed: escalated,
        };
        Self::emit(
            &event_tx,
            AtlasSessionEvent::StepRecorded {
                step: guardian_step.clone(),
                presentation_meta: json!({
                    "card_kind": if escalated { "guardian_veto" } else { "guardian_audit" }
                }),
            },
        )
        .await;
        steps.push(guardian_step);

        Ok(GuildRuntimeOutcome {
            result: GuildMissionResult {
                mission_id: request.session_id,
                prompt: request.prompt,
                llm_mode: if request.active_provider.as_ref().is_some_and(|(p, _)| p.locality == ProviderLocality::Cloud) {
                    "cloud"
                } else {
                    "local"
                }
                .to_string(),
                llm_endpoint: request
                    .active_provider
                    .as_ref()
                    .map(|(p, _)| p.base_url.clone())
                    .unwrap_or_default(),
                llm_provider_name: provider_name,
                llm_model: model_name,
                state: final_state,
                retries,
                max_retries: MAX_GUARDIAN_RETRIES,
                answer_summary: final_answer,
                steps,
                filter_diff: staged_diff.clone(),
                upgrades: upgrades.clone(),
                memory_note: "Ejecución completada vía StrandsRuntime (strands 0.1.0).".to_string(),
            },
            staged_diff,
            upgrades,
            final_state,
            cancelled: false,
        })
    }
}
