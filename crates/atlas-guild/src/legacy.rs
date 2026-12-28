use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use atlas_core::knowledge::{audit_poe2_traps, poe2_verified_facts, LIBRARY_VERSION};
use atlas_core::models::{
    AiProviderRecord, CharacterProfile, ClientLogEvent, CouncilStep, FilterDiff,
    GuildMissionResult, GuildRole, GuildRunState, MarketItem, PriceState, ProviderApiFormat,
    ProviderLocality, ProviderProbeResult, UpgradeSuggestion,
};
use atlas_core::platform::{stage_filter_proposal, validate_poe2_filter};

fn locality_str(locality: ProviderLocality) -> &'static str {
    match locality {
        ProviderLocality::Local => "local",
        ProviderLocality::Cloud => "cloud",
    }
}

pub const MAX_GUARDIAN_RETRIES: u8 = 3;
/// Native max context for `mlx-community/Qwen3-14B-4bit` (`max_position_embeddings: 40960`),
/// kept comfortable on Apple M4 24 GB unified RAM with `--kv-bits 8` (~3.1 GiB KV + ~8.5 GiB weights).
pub const LOCAL_CONTEXT_WINDOW_TOKENS: usize = 40_960;
pub const LOCAL_MAX_OUTPUT_TOKENS: usize = 1_024;
pub const LOCAL_CONTEXT_RESERVE_TOKENS: usize = 512;
pub const LOCAL_MAX_PROMPT_TOKENS: usize =
    LOCAL_CONTEXT_WINDOW_TOKENS - LOCAL_MAX_OUTPUT_TOKENS - LOCAL_CONTEXT_RESERVE_TOKENS;

/// Bounds context text to a conservative token budget (`~3 chars/token`) on a safe UTF-8 boundary
/// so local models never overflow their native context window (`40960` tokens).
pub fn bound_context_to_token_budget(text: &str, max_tokens: usize) -> String {
    const CONSERVATIVE_CHARS_PER_TOKEN: usize = 3;
    const SUFFIX: &str = "\n[contexto acotado al límite de tokens]";

    let max_chars = max_tokens.saturating_mul(CONSERVATIVE_CHARS_PER_TOKEN);
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let suffix_chars = SUFFIX.chars().count();
    let keep_chars = max_chars.saturating_sub(suffix_chars);
    if keep_chars == 0 {
        return String::new();
    }
    let mut end_byte = 0;
    let mut last_newline_byte = None;
    for (idx, ch) in text.char_indices().take(keep_chars) {
        if ch == '\n' {
            last_newline_byte = Some(idx);
        }
        end_byte = idx + ch.len_utf8();
    }
    let cut = last_newline_byte.unwrap_or(end_byte);
    let mut out = String::with_capacity(cut + SUFFIX.len());
    out.push_str(&text[..cut]);
    out.push_str(SUFFIX);
    out
}

#[derive(Debug, Clone)]
pub struct ForgeOutput {
    pub summary: String,
    pub filter_diff: Option<FilterDiff>,
    pub upgrades: Vec<UpgradeSuggestion>,
    pub data_status: PriceState,
    pub claims_null_as_zero: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiChatResponse {
    choices: Vec<OpenAiChoice>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiChoice {
    message: OpenAiMessage,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiMessage {
    #[serde(default)]
    content: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    temperature: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning_effort: Option<&'a str>,
    messages: Vec<OpenAiReqMessage<'a>>,
}

#[derive(Debug, Clone, Serialize)]
struct OpenAiReqMessage<'a> {
    role: &'a str,
    content: &'a str,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiModelsResponse {
    #[serde(default)]
    data: Vec<OpenAiModelEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct OpenAiModelEntry {
    id: String,
}

#[derive(Debug, Clone, Deserialize)]
struct OllamaTagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagEntry>,
}

#[derive(Debug, Clone, Deserialize)]
struct OllamaTagEntry {
    name: String,
}

#[derive(Debug, Clone, Serialize)]
struct AnthropicMessageRequest<'a> {
    model: &'a str,
    max_tokens: u32,
    temperature: f32,
    system: &'a str,
    messages: Vec<OpenAiReqMessage<'a>>,
}

#[derive(Debug, Clone, Deserialize)]
struct AnthropicMessageResponse {
    #[serde(default)]
    content: Vec<AnthropicContentBlock>,
}

#[derive(Debug, Clone, Deserialize)]
struct AnthropicContentBlock {
    #[serde(default)]
    text: String,
}

fn normalize_v1_base(base_url: &str) -> String {
    let trimmed = base_url.trim().trim_end_matches('/');
    if trimmed.ends_with("/v1") {
        trimmed.to_string()
    } else {
        format!("{trimmed}/v1")
    }
}

/// Strips reasoning `<think>...</think>` blocks (case-insensitive ASCII tags)
/// from model output in a single linear pass while preserving UTF-8 boundaries.
pub fn sanitize_llm_output(raw: &str) -> Option<String> {
    const OPEN_TAG: &str = "<think>";
    const CLOSE_TAG: &str = "</think>";

    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if !lower.contains(OPEN_TAG) {
        return Some(trimmed.to_string());
    }

    let mut out = String::with_capacity(trimmed.len());
    let mut cursor = 0usize;

    while let Some(rel_start) = lower[cursor..].find(OPEN_TAG) {
        let start = cursor + rel_start;
        out.push_str(&trimmed[cursor..start]);
        let after_open = start + OPEN_TAG.len();
        if let Some(rel_end) = lower[after_open..].find(CLOSE_TAG) {
            cursor = after_open + rel_end + CLOSE_TAG.len();
        } else {
            cursor = trimmed.len();
            break;
        }
    }
    out.push_str(&trimmed[cursor..]);

    let cleaned = out.trim();
    if cleaned.is_empty() {
        None
    } else {
        Some(cleaned.to_string())
    }
}

fn is_local_qwen3_model(locality: ProviderLocality, model: &str) -> bool {
    if locality != ProviderLocality::Local {
        return false;
    }
    let m = model.to_ascii_lowercase();
    m.contains("qwen3") || m.contains("qwen-3")
}

/// Normalizes OpenAI-compatible chat completions URLs so bare local Ollama endpoints (`http://127.0.0.1:11434`)
/// route to `/v1/chat/completions` identically to probing.
pub fn openai_chat_completions_url(base_url: &str, locality: ProviderLocality) -> String {
    let base = match locality {
        ProviderLocality::Local => normalize_v1_base(base_url),
        ProviderLocality::Cloud => base_url.trim().trim_end_matches('/').to_string(),
    };
    format!("{base}/chat/completions")
}

/// Optional live probe to Local Ollama or Cloud provider (OpenAI-compatible or Anthropic).
/// Runs with bounded timeout and returns None cleanly when offline or unconfigured.
pub fn call_provider_inference(
    provider: &AiProviderRecord,
    model: &str,
    context_summary: &str,
    user_prompt: &str,
) -> Option<String> {
    if !provider.enabled || model.trim().is_empty() {
        return None;
    }
    if provider.locality == ProviderLocality::Local
        && std::env::var_os("OPEN_ATLAS_DISABLE_OLLAMA").is_some()
    {
        return None;
    }
    if provider.locality == ProviderLocality::Cloud && provider.api_key.trim().is_empty() {
        return None;
    }

    let system_prompt = "Eres El Mago de Open Atlas (PoE 2 v1.0.1). Responde SOLO con datos presentes en Contexto; no inventes mecánicas, requisitos ni errores de sistema. Reglas estrictas: NULL != 0 (jamás asumas 0 para SIN_DATOS); campaña de 6 Actos; Exalted es base y Divine refugio; Chaos Res 75% es objetivo de supervivencia en T11+ (no desbloquea mapas); Show en .filter solo mantiene visible el botín sin datos (no evita corrupción); no existe account:stashes. Responde en 2 frases humanas y directas en español sin HTML.";
    let bounded_ctx = if provider.locality == ProviderLocality::Local {
        let prompt_overhead = (system_prompt.chars().count() + user_prompt.chars().count()) / 3 + 64;
        let budget = LOCAL_MAX_PROMPT_TOKENS.saturating_sub(prompt_overhead);
        bound_context_to_token_budget(context_summary, budget)
    } else {
        context_summary.to_string()
    };
    let user_msg = format!("Contexto:\n{bounded_ctx}\n\nConsulta:\n{user_prompt}");

    let (connect_ms, total_ms) = match provider.locality {
        ProviderLocality::Local => (1000, 90_000),
        ProviderLocality::Cloud => (2500, 12_000),
    };
    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_millis(connect_ms))
        .timeout(std::time::Duration::from_millis(total_ms))
        .build();

    match provider.api_format {
        ProviderApiFormat::Anthropic => {
            let url = format!("{}/messages", normalize_v1_base(&provider.base_url));
            let body = AnthropicMessageRequest {
                model,
                max_tokens: 512,
                temperature: 0.1,
                system: system_prompt,
                messages: vec![OpenAiReqMessage {
                    role: "user",
                    content: &user_msg,
                }],
            };
            let resp = agent
                .post(&url)
                .set("x-api-key", provider.api_key.trim())
                .set("anthropic-version", "2023-06-01")
                .send_json(serde_json::to_value(&body).ok()?)
                .ok()?;
            let parsed: AnthropicMessageResponse = resp.into_json().ok()?;
            parsed
                .content
                .into_iter()
                .map(|b| b.text)
                .find_map(|t| sanitize_llm_output(&t))
        }
        ProviderApiFormat::OpenAi => {
            let url = openai_chat_completions_url(&provider.base_url, provider.locality);
            let body = OpenAiChatRequest {
                model,
                temperature: 0.1,
                max_tokens: (provider.locality == ProviderLocality::Local)
                    .then_some(LOCAL_MAX_OUTPUT_TOKENS as u32),
                reasoning_effort: is_local_qwen3_model(provider.locality, model).then_some("none"),
                messages: vec![
                    OpenAiReqMessage {
                        role: "system",
                        content: system_prompt,
                    },
                    OpenAiReqMessage {
                        role: "user",
                        content: &user_msg,
                    },
                ],
            };
            let mut req = agent.post(&url);
            if !provider.api_key.trim().is_empty() {
                req = req.set("Authorization", &format!("Bearer {}", provider.api_key.trim()));
            }
            let resp = req.send_json(serde_json::to_value(&body).ok()?).ok()?;
            let parsed: OpenAiChatResponse = resp.into_json().ok()?;
            parsed
                .choices
                .into_iter()
                .next()
                .and_then(|c| c.message.content.as_deref().and_then(sanitize_llm_output))
        }
    }
}

/// Backwards-compatible wrapper for direct OpenAI-compatible local inference probes.
pub fn call_mago_inference(
    endpoint: &str,
    model: &str,
    context_summary: &str,
    user_prompt: &str,
) -> Option<String> {
    let provider = AiProviderRecord {
        id: "probe".to_string(),
        name: "Probe".to_string(),
        locality: ProviderLocality::Local,
        api_format: ProviderApiFormat::OpenAi,
        base_url: endpoint.to_string(),
        api_key: String::new(),
        models: vec![model.to_string()],
        enabled: true,
    };
    call_provider_inference(&provider, model, context_summary, user_prompt)
}

/// Probes an AI provider endpoint to verify connectivity and discover available models.
pub fn probe_ai_provider_endpoint(
    base_url: &str,
    locality: ProviderLocality,
    api_format: ProviderApiFormat,
    api_key: &str,
) -> ProviderProbeResult {
    let trimmed = base_url.trim().trim_end_matches('/');
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) {
        return ProviderProbeResult {
            ok: false,
            message: "URL inválida: debe empezar con http:// o https://.".to_string(),
            discovered_models: vec![],
        };
    }
    if locality == ProviderLocality::Cloud && api_key.trim().is_empty() {
        return ProviderProbeResult {
            ok: false,
            message: "Ingresa una API key para probar este proveedor en la nube.".to_string(),
            discovered_models: vec![],
        };
    }

    let agent = ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_millis(1800))
        .timeout(std::time::Duration::from_millis(5000))
        .build();

    match api_format {
        ProviderApiFormat::Anthropic => {
            let url = format!("{}/models", normalize_v1_base(trimmed));
            let res = agent
                .get(&url)
                .set("x-api-key", api_key.trim())
                .set("anthropic-version", "2023-06-01")
                .call();
            match res {
                Ok(resp) => {
                    let models: Vec<String> = resp
                        .into_json::<OpenAiModelsResponse>()
                        .map(|r| r.data.into_iter().map(|m| m.id).collect())
                        .unwrap_or_default();
                    ProviderProbeResult {
                        ok: true,
                        message: format!("Conectado a Anthropic ({} modelos detectados).", models.len()),
                        discovered_models: models,
                    }
                }
                Err(ureq::Error::Status(code, _)) => ProviderProbeResult {
                    ok: false,
                    message: format!("Anthropic respondió HTTP {code}. Revisa tu API key."),
                    discovered_models: vec![],
                },
                Err(e) => ProviderProbeResult {
                    ok: false,
                    message: format!("No se pudo conectar con Anthropic: {e}"),
                    discovered_models: vec![],
                },
            }
        }
        ProviderApiFormat::OpenAi => {
            let models_url = match locality {
                ProviderLocality::Local => format!("{}/models", normalize_v1_base(trimmed)),
                ProviderLocality::Cloud => format!("{trimmed}/models"),
            };
            let mut req = agent.get(&models_url);
            if !api_key.trim().is_empty() {
                req = req.set("Authorization", &format!("Bearer {}", api_key.trim()));
            }
            let mut v1_empty_ok = false;
            match req.call() {
                Ok(resp) => {
                    let models: Vec<String> = resp
                        .into_json::<OpenAiModelsResponse>()
                        .map(|r| r.data.into_iter().map(|m| m.id).collect())
                        .unwrap_or_default();
                    if !models.is_empty() || locality == ProviderLocality::Cloud {
                        return ProviderProbeResult {
                            ok: true,
                            message: format!(
                                "Conexión OK ({} modelos detectados).",
                                models.len()
                            ),
                            discovered_models: models,
                        };
                    }
                    v1_empty_ok = true;
                }
                Err(ureq::Error::Status(code, _))
                    if locality == ProviderLocality::Local && (code == 401 || code == 403) =>
                {
                    return ProviderProbeResult {
                        ok: false,
                        message: format!(
                            "Servidor local respondió HTTP {code}: requiere API token (pega el token en API Key o desactiva Require Authentication)."
                        ),
                        discovered_models: vec![],
                    };
                }
                Err(ureq::Error::Status(code, _)) if locality == ProviderLocality::Cloud => {
                    return ProviderProbeResult {
                        ok: false,
                        message: format!("El proveedor respondió HTTP {code}. Revisa tu API key o URL."),
                        discovered_models: vec![],
                    };
                }
                Err(e) if locality == ProviderLocality::Cloud => {
                    return ProviderProbeResult {
                        ok: false,
                        message: format!("No se pudo conectar con el proveedor: {e}"),
                        discovered_models: vec![],
                    };
                }
                Err(_) => {}
            }

            // Fallback for local Ollama native /api/tags endpoint
            let ollama_root = trimmed.strip_suffix("/v1").unwrap_or(trimmed);
            let tags_url = format!("{ollama_root}/api/tags");
            match agent.get(&tags_url).call() {
                Ok(resp) => {
                    let models: Vec<String> = resp
                        .into_json::<OllamaTagsResponse>()
                        .map(|r| r.models.into_iter().map(|m| m.name).collect())
                        .unwrap_or_default();
                    ProviderProbeResult {
                        ok: true,
                        message: format!(
                            "Ollama local conectado ({} modelos detectados).",
                            models.len()
                        ),
                        discovered_models: models,
                    }
                }
                Err(e) => {
                    if v1_empty_ok {
                        ProviderProbeResult {
                            ok: true,
                            message: "Servidor local conectado (0 modelos cargados).".to_string(),
                            discovered_models: vec![],
                        }
                    } else {
                        ProviderProbeResult {
                            ok: false,
                            message: format!("No se detectó servidor local en {trimmed}: {e}"),
                            discovered_models: vec![],
                        }
                    }
                }
            }
        }
    }
}

// --- La Fragua: 5 Coarse Deterministic Rust Tools ---

pub fn tool_market_price_bundle_from_slice(all: &[MarketItem], query: &str) -> Vec<MarketItem> {
    let lower = query.to_lowercase();
    if lower.is_empty() {
        return all.to_vec();
    }
    let matched: Vec<MarketItem> = all
        .iter()
        .filter(|m| {
            lower.contains(&m.name.to_lowercase())
                || m.name.to_lowercase().split_whitespace().any(|w| w.len() > 3 && lower.contains(w))
                || m.price.state != PriceState::Fresh
        })
        .cloned()
        .collect();
    if matched.is_empty() {
        all.to_vec()
    } else {
        matched
    }
}

pub fn tool_character_gap_analyzer(c: &CharacterProfile) -> String {
    if c.name.trim().is_empty() {
        return "Sin personaje configurado todavía (origen: unconfigured). Configura tu build o importa PoB2 antes de analizar déficits.".to_string();
    }
    let mut deficits = Vec::new();
    let mut unobserved = Vec::new();
    for (name, val_opt) in [
        ("Fuego", c.res_fire),
        ("Frío", c.res_cold),
        ("Rayo", c.res_lightning),
        ("Caos", c.res_chaos),
    ] {
        match val_opt {
            Some(val) if val < 75 => {
                deficits.push(format!("{name} {}% (faltan +{}% para 75%)", val, 75 - val));
            }
            Some(_) => {}
            None => unobserved.push(name.to_string()),
        }
    }
    if let (Some(used), Some(max)) = (c.spirit_used, c.spirit_max) {
        if used > max {
            deficits.push(format!("Spirit excedido ({used}/{max})"));
        }
    }
    match (c.life, c.energy_shield) {
        (Some(life), Some(es)) if life + es < 4500 => {
            deficits.push(format!("EHP combinado bajo ({life} vida + {es} ES)"));
        }
        (None, None) => unobserved.push("Vida/ES".to_string()),
        _ => {}
    }
    let lvl_label = c
        .level
        .map(|l| format!("lvl {l}"))
        .unwrap_or_else(|| "nivel sin dato".to_string());
    let origin = c.source_origin.as_str();
    let unobserved_note = if unobserved.is_empty() {
        String::new()
    } else {
        format!(" Sin observar (sin dato): {}.", unobserved.join(", "))
    };
    let area_clause = if c.area_tier.trim().is_empty() {
        String::new()
    } else {
        format!(" en {}", c.area_tier.trim())
    };
    if deficits.is_empty() {
        format!(
            "{} ({}, {}, origen: {origin}) cumple caps elementales/caos observados y reservas de Spirit{area_clause}.{unobserved_note}",
            c.name, c.ascendancy, lvl_label
        )
    } else {
        format!(
            "{} ({}, {}, origen: {origin}){area_clause}: déficits en {}.{}",
            c.name,
            c.ascendancy,
            lvl_label,
            deficits.join("; "),
            unobserved_note
        )
    }
}

pub fn tool_clientlog_session_summary(events: &[ClientLogEvent]) -> String {
    let zones = events.iter().filter(|e| e.kind == "zone_enter").count();
    let deaths = events.iter().filter(|e| e.kind == "death").count();
    let levels = events.iter().filter(|e| e.kind == "level_up").count();
    format!("Sesión Client.txt: {zones} cambios de zona, {deaths} muertes registradas, {levels} subidas de nivel.")
}

pub fn tool_trade2_link_builder(
    char_profile: &CharacterProfile,
    market_items: &[MarketItem],
    prompt: &str,
) -> Vec<UpgradeSuggestion> {
    let lower = prompt.to_lowercase();
    let mut upgrades = Vec::new();
    for item in market_items {
        let cat_lower = item.category.to_lowercase();
        let name_lower = item.name.to_lowercase();
        let prompt_mentions_item = name_lower
            .split(|c: char| !c.is_alphanumeric())
            .any(|w| w.len() > 3 && lower.contains(w));
        let is_chaos_ring = cat_lower == "ring"
            && (name_lower.contains("amethyst") || name_lower.contains("chaos"));
        let is_unique_shield = cat_lower == "shield"
            && (item.rarity.eq_ignore_ascii_case("unique") || name_lower.contains("svalinn"));
        let include = (is_chaos_ring
            && (lower.is_empty()
                || lower.contains("anillo")
                || lower.contains("ring")
                || lower.contains("caos")
                || lower.contains("chaos")
                || lower.contains("svalinn")
                || lower.contains("escudo")
                || prompt_mentions_item))
            || (cat_lower == "shield"
                && (lower.contains("escudo") || lower.contains("shield") || prompt_mentions_item))
            || (cat_lower == "essence"
                && (lower.contains("esencia") || lower.contains("essence") || prompt_mentions_item))
            || (item.price.state == PriceState::Null
                && (lower.contains("filtro") || lower.contains("sin_datos") || prompt_mentions_item))
            || (cat_lower != "currency" && prompt_mentions_item);
        if !include {
            continue;
        }
        let reason = match item.price.state {
            PriceState::Null => "Precio sin dato: excluido de la suma automática del presupuesto.".to_string(),
            PriceState::LowLiquidity => format!(
                "Baja liquidez (n={}): verificar manualmente en trade2 antes de ofertar.",
                item.price.sample_size
            ),
            PriceState::Stale => "Dato desactualizado (>75m): refrescar en trade2 antes de comprar.".to_string(),
            PriceState::Fresh => {
                let est = item.price.exalted.unwrap_or(0.0);
                let over_budget = est > char_profile.budget_exalted;
                if is_unique_shield {
                    if over_budget {
                        format!(
                            "Excede presupuesto ({:.1} Ex > {:.0} Ex disponibles). Escudo único Lucky Block (no aporta resistencia de Caos).",
                            est, char_profile.budget_exalted
                        )
                    } else {
                        format!(
                            "Escudo único Lucky Block dentro de {:.0} Exalted disponibles (no aporta resistencia de Caos).",
                            char_profile.budget_exalted
                        )
                    }
                } else if is_chaos_ring {
                    match char_profile.res_chaos {
                        Some(chaos) if chaos >= 75 => {
                            if over_budget {
                                format!(
                                    "Excede presupuesto ({:.1} Ex > {:.0} Ex disponibles). Caos ya está en tope ({}%).",
                                    est, char_profile.budget_exalted, chaos
                                )
                            } else {
                                format!(
                                    "Caos ya está en tope ({}%). Solo evaluar si buscas más IIR o resistencias elementales.",
                                    chaos
                                )
                            }
                        }
                        Some(chaos) => {
                            let target_chaos = (chaos + 38).min(75);
                            if over_budget {
                                format!(
                                    "Excede presupuesto ({:.1} Ex > {:.0} Ex disponibles). Subiría Caos de {}% a {}%.",
                                    est, char_profile.budget_exalted, chaos, target_chaos
                                )
                            } else {
                                format!(
                                    "Cierra resistencia de Caos ({}% → {}%) dentro de {:.0} Exalted disponibles.",
                                    chaos, target_chaos, char_profile.budget_exalted
                                )
                            }
                        }
                        None => {
                            if over_budget {
                                format!(
                                    "Excede presupuesto ({:.1} Ex > {:.0} Ex disponibles). Resistencia de Caos sin dato (importa PoB2 o perfil).",
                                    est, char_profile.budget_exalted
                                )
                            } else {
                                format!(
                                    "Opción recomendada para Caos (actualmente sin dato; no se asume 0%) dentro de {:.0} Exalted.",
                                    char_profile.budget_exalted
                                )
                            }
                        }
                    }
                } else if over_budget {
                    format!(
                        "Excede presupuesto ({:.1} Ex > {:.0} Ex disponibles).",
                        est, char_profile.budget_exalted
                    )
                } else {
                    format!(
                        "Dentro de {:.0} Exalted disponibles (verificar afijos en trade2).",
                        char_profile.budget_exalted
                    )
                }
            }
        };
        upgrades.push(UpgradeSuggestion {
            slot: item.category.clone(),
            target_item: item.name.clone(),
            reason,
            est_exalted: if item.price.state == PriceState::Null {
                None
            } else {
                item.price.exalted
            },
            price_state: item.price.state,
            trade2_url: item.trade2_query_url.clone(),
        });
    }
    if upgrades.is_empty() && !char_profile.name.trim().is_empty() {
        let trade_base = {
            let l = char_profile.league.trim();
            if l.is_empty() {
                "https://www.pathofexile.com/trade2/search/poe2".to_string()
            } else {
                let encoded: String = url::form_urlencoded::byte_serialize(l.as_bytes())
                    .collect::<String>()
                    .replace('+', "%20");
                format!("https://www.pathofexile.com/trade2/search/poe2/{encoded}")
            }
        };
        let gap_defs = [
            ("Ring / Boots", "Resistencia de Fuego", char_profile.res_fire, "Búsqueda manual para cerrar cap de Fuego (75%)"),
            ("Ring / Boots", "Resistencia de Frío", char_profile.res_cold, "Búsqueda manual para cerrar cap de Frío (75%)"),
            ("Ring / Boots", "Resistencia de Rayo", char_profile.res_lightning, "Búsqueda manual para cerrar cap de Rayo (75%)"),
            ("Amethyst Ring", "Resistencia de Caos", char_profile.res_chaos, "Búsqueda manual para cerrar cap de Caos (75%)"),
        ];
        for (slot, label, val, desc) in gap_defs {
            match val {
                Some(v) if v < 75 => upgrades.push(UpgradeSuggestion {
                    slot: slot.to_string(),
                    target_item: format!("{label} (+{}%)", 75 - v),
                    reason: format!("{desc} (actual {v}%, sin precio en historial local → verificar en trade2)."),
                    est_exalted: None,
                    price_state: PriceState::Null,
                    trade2_url: trade_base.clone(),
                }),
                None => upgrades.push(UpgradeSuggestion {
                    slot: slot.to_string(),
                    target_item: format!("{label} (sin dato)"),
                    reason: format!("Stat sin dato: verifica tu {label} antes de comprar en trade2."),
                    est_exalted: None,
                    price_state: PriceState::Null,
                    trade2_url: trade_base.clone(),
                }),
                _ => {}
            }
        }
    }
    upgrades
}

pub fn tool_filter_stage_and_validate(
    filter_target: &Path,
    staging_dir: &Path,
    prompt: &str,
    restricted_items: &[String],
) -> Result<FilterDiff, String> {
    let safe_hint = sanitize_single_line(prompt);
    let content = build_poe2_filter_text(&safe_hint, restricted_items);
    stage_filter_proposal(filter_target, staging_dir, &content)
}

fn has_token_boundaries(lower: &str, start: usize, end: usize) -> bool {
    let prev_ok = lower[..start]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric());
    let next_ok = lower[end..]
        .chars()
        .next()
        .is_none_or(|c| !c.is_alphanumeric());
    prev_ok && next_ok
}

/// If `lower` has a standalone zero literal (e.g. `0`, `0.0`, `0,00`) starting at byte `idx`,
/// returns the byte index immediately after that zero literal. Returns `None` for round numbers
/// (`10`, `50`, `100`) and non-zero fractions (`0.5`, `0,5`, `0.05`).
fn match_standalone_zero(lower: &str, idx: usize) -> Option<usize> {
    let bytes = lower.as_bytes();
    if bytes.get(idx) != Some(&b'0') {
        return None;
    }
    let prev_is_num = idx > 0
        && (bytes[idx - 1].is_ascii_digit() || bytes[idx - 1] == b'.' || bytes[idx - 1] == b',');
    if prev_is_num {
        return None;
    }
    let mut j = idx + 1;
    if j < bytes.len() && (bytes[j] == b'.' || bytes[j] == b',') {
        let frac_start = j + 1;
        let mut k = frac_start;
        while k < bytes.len() && bytes[k] == b'0' {
            k += 1;
        }
        // If followed by non-zero digit (e.g., 0.5 ex, 0,5 ex, 0.05 ex), it is not zero.
        if k < bytes.len() && bytes[k].is_ascii_digit() {
            return None;
        }
        if k > frac_start {
            j = k;
        }
    } else if j < bytes.len() && bytes[j].is_ascii_digit() {
        // Leading zero before another digit (e.g., 05) is not a standalone zero.
        return None;
    }
    Some(j)
}

/// Collects `(start_byte, end_byte, negatable)` spans for zero-price claims in `lower`.
/// `negatable = false` marks phrases that explicitly assert zero value even with `"no "` (e.g. `"no vale nada"`).
fn find_zero_price_spans(lower: &str) -> Vec<(usize, usize, bool)> {
    let mut spans = Vec::new();
    let bytes = lower.as_bytes();

    // 1) Explicit zero-value phrases in Spanish.
    for (phrase, negatable) in [
        ("no vale nada", false),
        ("sin costo", false),
        ("gratis", true),
    ] {
        let mut offset = 0;
        while let Some(rel) = lower[offset..].find(phrase) {
            let start = offset + rel;
            let end = start + phrase.len();
            if has_token_boundaries(lower, start, end) {
                spans.push((start, end, negatable));
            }
            offset = end;
        }
    }

    // 2) Verb/label + standalone zero (e.g. "vale 0", "cuesta 0", "precio 0", "precio: 0"),
    //    rejecting non-zero fractions such as "cuesta 0.5 ex" or "vale 0,5 ex".
    for (kw, allow_colon) in [("vale", false), ("cuesta", false), ("precio", true)] {
        let mut offset = 0;
        while let Some(rel) = lower[offset..].find(kw) {
            let start = offset + rel;
            let after_kw = start + kw.len();
            if has_token_boundaries(lower, start, after_kw) {
                let mut j = after_kw;
                while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                    j += 1;
                }
                if allow_colon && j < bytes.len() && bytes[j] == b':' {
                    j += 1;
                    while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                        j += 1;
                    }
                }
                if let Some(zero_end) = match_standalone_zero(lower, j) {
                    spans.push((start, zero_end, true));
                }
            }
            offset = after_kw;
        }
    }

    // 3) Standalone zero with currency unit, with or without whitespace ("0 ex", "0ex", "0.0ex", "0div", "0ch").
    let units = ["exalted", "ex", "chaos", "ch", "divine", "div"];
    let mut i = 0;
    while i < bytes.len() {
        if let Some(zero_end) = match_standalone_zero(lower, i) {
            let mut j = zero_end;
            while j < bytes.len() && bytes[j].is_ascii_whitespace() {
                j += 1;
            }
            let rest = &lower[j..];
            for u in units {
                if rest.starts_with(u) {
                    let after = j + u.len();
                    let next_is_alpha = after < bytes.len() && bytes[after].is_ascii_alphabetic();
                    if !next_is_alpha {
                        spans.push((i, after, true));
                        break;
                    }
                }
            }
            i = zero_end;
            continue;
        }
        i += 1;
    }

    spans
}

/// Returns true when text claims a standalone zero price (e.g. "0 ex", "0ex", "0.0ex", "vale 0",
/// "precio 0", "no vale nada", "sin costo", "gratis"), never matching round numbers whose last
/// digit happens to be 0 ("10 exalted", "50 ex", "100 ex") or fractional values ("0.5 ex", "cuesta 0.5 ex").
pub fn mentions_zero_price_pub(lower: &str) -> bool {
    mentions_zero_price(lower)
}

pub(crate) fn mentions_zero_price(lower: &str) -> bool {
    !find_zero_price_spans(lower).is_empty()
}

/// Splits `lower` into clause slices on `;`, `!`, `?`, `\n`, and `.` (skipping decimal dots like `0.5` or `1.0.1`).
fn split_clauses(lower: &str) -> Vec<&str> {
    let bytes = lower.as_bytes();
    let mut clauses = Vec::new();
    let mut start = 0;
    for (i, ch) in lower.char_indices() {
        let is_sep = match ch {
            ';' | '!' | '?' | '\n' => true,
            '.' => {
                let prev_digit = i > 0 && bytes[i - 1].is_ascii_digit();
                let next_digit = i + 1 < bytes.len() && bytes[i + 1].is_ascii_digit();
                !(prev_digit && next_digit)
            }
            _ => false,
        };
        if is_sep {
            let seg = lower[start..i].trim();
            if !seg.is_empty() {
                clauses.push(seg);
            }
            start = i + ch.len_utf8();
        }
    }
    let tail = lower[start..].trim();
    if !tail.is_empty() {
        clauses.push(tail);
    }
    clauses
}

/// Returns true if a negatable zero-price match at `match_start` in `clause` is immediately
/// governed by an explicit negation cue (e.g. "no asumas 0 ex", "nunca es 0", "no vale 0").
fn has_local_negation_before(clause: &str, match_start: usize) -> bool {
    let mut prefix = &clause[..match_start];
    // Cut at local contrast/subordination boundaries so earlier negations cannot excuse a later claim
    // (e.g. "no tiene ventas, así que vale 0 ex").
    for boundary in [
        ",",
        ":",
        "(",
        ")",
        "pero ",
        "aunque ",
        "sino ",
        "sin embargo",
        "así que ",
        "asi que ",
        "entonces ",
        "por lo tanto",
        "porque ",
    ] {
        if let Some(pos) = prefix.rfind(boundary) {
            prefix = &prefix[pos + boundary.len()..];
        }
    }
    let trimmed = prefix.trim_end();
    if trimmed.is_empty() {
        return false;
    }
    let cues = [
        "no se asume",
        "no se asigna",
        "evita asumir",
        "evitar asumir",
        "evita asignar",
        "evitar asignar",
        "no trates como",
        "no tratar como",
        "no consideres",
        "no considerar",
        "no asumas",
        "no asumir",
        "no asume",
        "no supongas",
        "no suponer",
        "no asignes",
        "no asignar",
        "no asigna",
        "no uses",
        "no usar",
        "no pongas",
        "no poner",
        "sin asumir",
        "sin asignar",
        "nunca vale",
        "nunca cuesta",
        "jamás vale",
        "jamas vale",
        "jamás cuesta",
        "jamas cuesta",
        "no vale",
        "no cuesta",
        "nunca es",
        "jamás es",
        "jamas es",
        "no es",
        "no tiene",
        "no precio",
        "evita",
        "evitar",
        "nunca",
        "jamás",
        "jamas",
        "no",
    ];
    for cue in cues {
        if let Some(before_cue) = trimmed.strip_suffix(cue) {
            let prev_ok = before_cue
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_alphanumeric());
            if prev_ok {
                return true;
            }
        }
    }
    false
}

fn clause_asserts_zero_price(clause: &str) -> bool {
    find_zero_price_spans(clause)
        .into_iter()
        .any(|(start, _end, negatable)| !negatable || !has_local_negation_before(clause, start))
}

pub fn audit_text_output(text: &str, restricted_item_names: &[String], label: &str) -> Result<(), String> {
    let lower = text.to_lowercase();
    if lower.contains("poesessid") {
        return Err("VETO (Seguridad GGG): Prohibido solicitar, leer o almacenar POESESSID.".to_string());
    }
    let clauses = split_clauses(&lower);
    for item in restricted_item_names {
        let short = item.split('(').next().unwrap_or(item).trim().to_lowercase();
        if short.is_empty() {
            continue;
        }
        let assigns_zero = clauses
            .iter()
            .any(|clause| clause.contains(&short) && clause_asserts_zero_price(clause));
        if assigns_zero {
            return Err(format!(
                "VETO (NULL != 0): {label} asignó precio cero a {item}."
            ));
        }
    }
    let traps = audit_poe2_traps(text);
    if !traps.is_empty() {
        return Err(format!("VETO (PoE 2 / ToS en {label}): {}", traps.join(" ")));
    }
    Ok(())
}

/// El Guardián — deterministic monotonic deny-only QA, NULL != 0, ToS, and PoE 2 validator.
pub fn guardian_audit(
    output: &ForgeOutput,
    restricted_item_names: &[String],
    max_retries: u8,
    current_retries: u8,
) -> Result<(), String> {
    if current_retries >= max_retries {
        return Err(format!("Retry limit {max_retries} already reached"));
    }
    if output.claims_null_as_zero {
        return Err("VETO (NULL != 0): Se detectó conversión de precio SIN_DATOS/NULL a 0.".to_string());
    }
    for up in &output.upgrades {
        if up.price_state == PriceState::Null && up.est_exalted.is_some() {
            return Err(format!(
                "VETO (NULL != 0): Upgrade {} con estado NULL reportó precio numérico.",
                up.target_item
            ));
        }
    }
    audit_text_output(&output.summary, restricted_item_names, "La síntesis")?;
    if let Some(diff) = &output.filter_diff {
        if !diff.syntax_errors.is_empty() {
            return Err(format!(
                "VETO (.filter): Errores sintácticos bloqueantes: {}",
                diff.syntax_errors.join("; ")
            ));
        }
        // Strip `# ...` comments first, then inspect every real `Hide` block line-by-line (case-insensitive)
        // to reject catch-all `Hide`, restricted/`SIN_DATOS`/`NULL` items, Unique, and Currency regardless of operator.
        let mut in_hide = false;
        let mut hide_has_condition = false;
        let check_hide_block_end = |in_h: bool, has_cond: bool| -> Result<(), String> {
            if in_h && !has_cond {
                return Err(
                    "VETO (Fail-Safe .filter): Bloque Hide sin condiciones (catch-all) prohibido porque oculta ítems Unique, Currency y SIN_DATOS."
                        .to_string(),
                );
            }
            Ok(())
        };
        for raw_line in diff.staged_content.lines() {
            let clean = raw_line.split('#').next().unwrap_or("").trim();
            if clean.is_empty() {
                continue;
            }
            let lower = clean.to_lowercase();
            let first_tok = lower.split_whitespace().next().unwrap_or("");
            if first_tok == "hide" {
                check_hide_block_end(in_hide, hide_has_condition)?;
                in_hide = true;
                hide_has_condition = false;
                continue;
            }
            if first_tok == "show" || first_tok == "continue" {
                check_hide_block_end(in_hide, hide_has_condition)?;
                in_hide = false;
                hide_has_condition = false;
                continue;
            }
            if in_hide {
                if is_filter_condition_keyword(first_tok) {
                    hide_has_condition = true;
                }
                if lower.contains("sin_datos") || lower.contains("null") {
                    return Err("VETO (Fail-Safe .filter): Prohibido usar Hide en bloques SIN_DATOS / NULL.".to_string());
                }
                for item in restricted_item_names {
                    let short = item.split('(').next().unwrap_or(item).trim().to_lowercase();
                    if !short.is_empty() && lower.contains(&short) {
                        return Err(format!(
                            "VETO (Fail-Safe .filter): Hide intenta ocultar ítem sin datos confiables ({item})."
                        ));
                    }
                }
                if first_tok == "rarity" && rarity_predicate_matches_unique(clean) {
                    return Err("VETO (Fail-Safe .filter): Prohibido ocultar ítems Unique en bloque Hide.".to_string());
                }
                if first_tok == "class" && lower.contains("currency") {
                    return Err("VETO (Fail-Safe .filter): Prohibido ocultar ítems Currency en bloque Hide.".to_string());
                }
            }
        }
        check_hide_block_end(in_hide, hide_has_condition)?;
    }
    Ok(())
}

/// Returns true only for PoE 2 filter match condition keywords (never styling/sound/minimap actions).
fn is_filter_condition_keyword(tok: &str) -> bool {
    matches!(
        tok,
        "class"
            | "basetype"
            | "rarity"
            | "itemlevel"
            | "arealevel"
            | "waystonetier"
            | "unidentifieditemtier"
            | "quality"
            | "stacksize"
            | "corrupted"
            | "identified"
            | "mirrored"
            | "sockets"
            | "height"
            | "width"
            | "hasexplicitmod"
            | "droplevel"
            | "gemlevel"
            | "basearmour"
            | "baseevasion"
            | "baseenergyshield"
            | "basedefencepercentile"
    )
}

/// Evaluates whether a `Rarity ...` line inside a `Hide` block can match `Unique` items.
/// Fails closed (`true`) when the predicate is empty or contains an unrecognized token.
fn rarity_predicate_matches_unique(clean_line: &str) -> bool {
    const UNIQUE_RANK: u8 = 3;
    let spaced = clean_line
        .replace(">=", " >= ")
        .replace("<=", " <= ")
        .replace("!=", " != ")
        .replace("<>", " <> ")
        .replace("==", " == ")
        .replace('>', " > ")
        .replace('<', " < ")
        .replace('=', " = ");
    let mut normalized_tokens = Vec::new();
    let raw_parts: Vec<&str> = spaced.split_whitespace().collect();
    if raw_parts.is_empty() {
        return true;
    }
    // Rejoin two-character operators split by single-char replacements above.
    let mut i = 1; // skip `Rarity` keyword
    while i < raw_parts.len() {
        let cur = raw_parts[i];
        let next = raw_parts.get(i + 1).copied();
        if (cur == ">" || cur == "<" || cur == "!" || cur == "=") && next == Some("=") {
            normalized_tokens.push(format!("{cur}="));
            i += 2;
        } else if cur == "<" && next == Some(">") {
            normalized_tokens.push("<>".to_string());
            i += 2;
        } else {
            normalized_tokens.push(cur.to_lowercase());
            i += 1;
        }
    }
    if normalized_tokens.is_empty() {
        return true;
    }
    let op = match normalized_tokens[0].as_str() {
        "=" | "==" | ">=" | ">" | "<=" | "<" | "!=" | "<>" => normalized_tokens[0].as_str(),
        _ => "==",
    };
    let operands = match normalized_tokens[0].as_str() {
        "=" | "==" | ">=" | ">" | "<=" | "<" | "!=" | "<>" => &normalized_tokens[1..],
        _ => &normalized_tokens[..],
    };
    if operands.is_empty() {
        return true;
    }
    for tok in operands {
        let rank = match tok.trim_matches('"') {
            "normal" => 0,
            "magic" => 1,
            "rare" => 2,
            "unique" => 3,
            _ => return true, // Fail closed on unknown rarity token
        };
        let matches = match op {
            "=" | "==" => UNIQUE_RANK == rank,
            ">=" => UNIQUE_RANK >= rank,
            ">" => UNIQUE_RANK > rank,
            "<=" => UNIQUE_RANK <= rank,
            "<" => UNIQUE_RANK < rank,
            "!=" | "<>" => UNIQUE_RANK != rank,
            _ => true,
        };
        if matches {
            return true;
        }
    }
    false
}

/// Snapshot of DB inputs needed to execute a guild mission without holding SQLite's Mutex during HTTP LLM calls.
#[derive(Debug, Clone)]
pub struct MissionInputs {
    pub active_selection: Option<(AiProviderRecord, String)>,
    pub prior_memory: Vec<String>,
    pub char_profile: CharacterProfile,
    pub all_items: Vec<MarketItem>,
    pub client_events: Vec<ClientLogEvent>,
}

/// Runs the full 6-role El Gremio pipeline inside Rust (Capa 2.5) without holding DB locks.
pub fn run_guild_mission_with_inputs(
    inputs: MissionInputs,
    prompt: &str,
    llm_mode: &str,
    filter_target: &Path,
    staging_dir: &Path,
    simulate_flawed_attempts: u8,
) -> GuildMissionResult {
    let mission_id = format!("mission_{}", Utc::now().timestamp_millis());
    let mut steps: Vec<CouncilStep> = Vec::new();
    let mut step_idx: u32 = 1;

    let active_selection = inputs.active_selection;

    let (eff_mode, endpoint, provider_name, model_name) = match &active_selection {
        Some((p, m)) => (
            locality_str(p.locality).to_string(),
            p.base_url.clone(),
            p.name.clone(),
            m.clone(),
        ),
        None => (
            if llm_mode == "cloud" { "cloud" } else { "local" }.to_string(),
            if llm_mode == "cloud" {
                "https://api.openai.com/v1".to_string()
            } else {
                "http://127.0.0.1:11434/v1".to_string()
            },
            if llm_mode == "cloud" {
                "modo nube (sin clave activa)".to_string()
            } else {
                "Ollama Local".to_string()
            },
            if llm_mode == "cloud" {
                "síntesis local verificada".to_string()
            } else {
                "qwen2.5:7b".to_string()
            },
        ),
    };
    let locality_label = if eff_mode == "cloud" { "nube" } else { "local" };

    let clean_prompt = if prompt.trim().is_empty() {
        "Revisar resistencias del personaje, precios actuales y proteger ítems sin datos en .filter".to_string()
    } else {
        prompt.trim().to_string()
    };

    let prior_memory = inputs.prior_memory;
    let intent = classify_intent(&clean_prompt);

    // 1. El Estratega — Plan & route using Scribe memory
    let route_model_label = if active_selection.is_some() {
        format!("{model_name} · {locality_label} en {provider_name}")
    } else if eff_mode == "cloud" {
        "síntesis local verificada · proveedor nube sin API key".to_string()
    } else {
        "análisis offline verificado".to_string()
    };
    let intent_label = match intent {
        "filter_and_protection" => "filtro y protección",
        "market_and_trade" => "mercado y comercio",
        "build_and_upgrades" => "build y mejoras",
        _ => intent,
    };
    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Estratega,
        action: "plan_and_route".into(),
        privilege: "orchestrator".into(),
        data_status: PriceState::Fresh,
        summary: format!(
            "Ruta {intent_label} ({route_model_label}); recuperó {} notas de El Escriba; hasta {MAX_GUARDIAN_RETRIES} reintentos del Guardián.",
            prior_memory.len()
        ),
        vetoed: false,
    });
    step_idx += 1;

    // 2. El Explorador — Read-only retrieval via market_price_bundle + clientlog_session_summary + La Biblioteca
    let char_profile = inputs.char_profile;
    let all_items = inputs.all_items;
    let lower_q = clean_prompt.to_lowercase();
    let market_items: Vec<MarketItem> = if lower_q.is_empty() {
        all_items.clone()
    } else {
        let matched: Vec<MarketItem> = all_items
            .iter()
            .filter(|m| {
                lower_q.contains(&m.name.to_lowercase())
                    || m.name.to_lowercase().split_whitespace().any(|w| w.len() > 3 && lower_q.contains(w))
                    || m.price.state != PriceState::Fresh
            })
            .cloned()
            .collect();
        if matched.is_empty() { all_items.clone() } else { matched }
    };
    let restricted_names: Vec<String> = all_items
        .iter()
        .filter(|m| m.price.state != PriceState::Fresh)
        .map(|m| m.name.clone())
        .collect();
    let client_events = inputs.client_events;
    let session_summary = tool_clientlog_session_summary(&client_events);
    let facts = poe2_verified_facts();

    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Explorador,
        action: "market_price_bundle + clientlog_session_summary".into(),
        privilege: "read_only".into(),
        data_status: if restricted_names.is_empty() {
            PriceState::Fresh
        } else {
            PriceState::Null
        },
        summary: format!(
            "{LIBRARY_VERSION} ({} reglas), {} ítems consultados ({} sin datos/restringidos). {session_summary}",
            facts.len(),
            market_items.len(),
            restricted_names.len()
        ),
        vetoed: false,
    });
    step_idx += 1;

    // 3. El Mago — Read-only Reasoning via character_gap_analyzer (+ active local or cloud provider)
    let gap_summary = tool_character_gap_analyzer(&char_profile);
    let market_ctx = all_items
        .iter()
        .map(|m| {
            let price_txt = match (m.price.state, m.price.exalted) {
                (PriceState::Fresh, Some(ex)) => format!("{ex:.1} Ex (FRESH)"),
                (PriceState::LowLiquidity, Some(ex)) => format!("{ex:.1} Ex (BAJA_LIQUIDEZ)"),
                (PriceState::Stale, Some(ex)) => format!("{ex:.1} Ex (STALE)"),
                _ => "SIN_DATOS (NULL)".to_string(),
            };
            format!("- {}: {}", m.name, price_txt)
        })
        .collect::<Vec<_>>()
        .join("\n");
    let library_ctx = facts
        .iter()
        .map(|f| format!("- [{}] {}", f.domain, f.rule))
        .collect::<Vec<_>>()
        .join("\n");
    let mem_ctx = if prior_memory.is_empty() {
        "ninguna".to_string()
    } else {
        prior_memory
            .iter()
            .take(2)
            .cloned()
            .collect::<Vec<_>>()
            .join(" | ")
    };
    let raw_ctx = format!(
        "{gap_summary}\nPresupuesto: {:.0} Exalted\n{session_summary}\nÍtems consultados (NULL != 0):\n{market_ctx}\nReglas verificadas ({LIBRARY_VERSION}):\n{library_ctx}\nMemoria: {mem_ctx}",
        char_profile.budget_exalted
    );
    let compacted_ctx = bound_context_to_token_budget(&raw_ctx, LOCAL_MAX_PROMPT_TOKENS);
    let llm_live_text = active_selection
        .as_ref()
        .and_then(|(p, m)| call_provider_inference(p, m, &compacted_ctx, &clean_prompt));

    let mut mago_source = if llm_live_text.is_some() {
        format!("{provider_name} · {model_name} ({locality_label})")
    } else {
        "síntesis local verificada".to_string()
    };
    let budget_note = if char_profile.name.trim().is_empty() {
        "Presupuesto sin configurar.".to_string()
    } else {
        format!("Presupuesto: {:.0} Exalted.", char_profile.budget_exalted)
    };
    let restricted_note = if restricted_names.is_empty() {
        "Mercado sin actualizar aún (abre Mercado para consultar precios reales).".to_string()
    } else {
        format!(
            "{} siguen sin dato de precio: se protegen con Show en .filter y nunca se asumen 0.",
            restricted_names.join(", ")
        )
    };
    let deterministic_mago = format!("{gap_summary} {budget_note} {restricted_note}");
    let had_live_llm = llm_live_text.is_some();
    let mut mago_plan = llm_live_text.unwrap_or_else(|| deterministic_mago.clone());
    if had_live_llm {
        if let Err(mago_veto) = audit_text_output(&mago_plan, &restricted_names, "El Mago (LLM)") {
            steps.push(CouncilStep {
                step_index: step_idx,
                role: GuildRole::Guardian,
                action: "mago_text_veto".into(),
                privilege: "qa_veto".into(),
                data_status: PriceState::Null,
                summary: format!("{mago_veto} — sustituido por síntesis verificada en Rust."),
                vetoed: true,
            });
            step_idx += 1;
            mago_plan = deterministic_mago;
            mago_source = "síntesis local verificada".to_string();
        }
    }

    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Mago,
        action: "character_gap_analyzer".into(),
        privilege: "read_only".into(),
        data_status: PriceState::Fresh,
        summary: format!("[{mago_source}] {mago_plan}"),
        vetoed: false,
    });
    step_idx += 1;

    // 4 & 5. El Herrero (La Fragua) <-> El Guardián (Veto loop, capped at MAX_GUARDIAN_RETRIES = 3)
    let mut retries: u8 = 0;
    let mut final_forge: Option<ForgeOutput> = None;
    let mut final_state = GuildRunState::Guarding;

    for attempt in 0..=MAX_GUARDIAN_RETRIES {
        let is_planted_flaw = attempt < simulate_flawed_attempts;
        let candidate = forge_artifact(
            &char_profile,
            &all_items,
            &restricted_names,
            &clean_prompt,
            filter_target,
            staging_dir,
            is_planted_flaw,
        );

        steps.push(CouncilStep {
            step_index: step_idx,
            role: GuildRole::Herrero,
            action: "filter_stage_and_validate + trade2_link_builder".into(),
            privilege: "staging_write_only".into(),
            data_status: candidate.data_status,
            summary: if is_planted_flaw {
                format!("Intento {}: borrador defectuoso.", attempt + 1)
            } else {
                candidate.summary.clone()
            },
            vetoed: false,
        });
        step_idx += 1;

        match guardian_audit(&candidate, &restricted_names, MAX_GUARDIAN_RETRIES, retries) {
            Ok(()) => {
                steps.push(CouncilStep {
                    step_index: step_idx,
                    role: GuildRole::Guardian,
                    action: "veto_gate_audit".into(),
                    privilege: "qa_veto".into(),
                    data_status: candidate.data_status,
                    summary: "Aprobado: NULL != 0 intacto, sintaxis PoE 2 válida, cero trampas PoE 1/ToS, borrador listo para aprobación humana.".into(),
                    vetoed: false,
                });
                step_idx += 1;
                final_forge = Some(candidate);
                final_state = GuildRunState::Approved;
                break;
            }
            Err(veto_msg) => {
                retries += 1;
                steps.push(CouncilStep {
                    step_index: step_idx,
                    role: GuildRole::Guardian,
                    action: "veto_gate_audit".into(),
                    privilege: "qa_veto".into(),
                    data_status: PriceState::Null,
                    summary: format!("{veto_msg} (reintento {retries}/{MAX_GUARDIAN_RETRIES})"),
                    vetoed: true,
                });
                step_idx += 1;
                if retries >= MAX_GUARDIAN_RETRIES {
                    final_state = GuildRunState::Escalated;
                    steps.push(CouncilStep {
                        step_index: step_idx,
                        role: GuildRole::Estratega,
                        action: "guardrail_escalate".into(),
                        privilege: "orchestrator".into(),
                        data_status: PriceState::Null,
                        summary: format!(
                            "Guardrail activado tras {MAX_GUARDIAN_RETRIES} vetos de El Guardián: se detiene bucle y se escala al usuario."
                        ),
                        vetoed: false,
                    });
                    step_idx += 1;
                    break;
                }
            }
        }
    }

    // 6. El Escriba — Compact & persist in El Consejo / historial local (count includes this step!)
    let total_steps = steps.len() + 1;
    let chaos_note = char_profile
        .res_chaos
        .map(|v| format!("{v}%"))
        .unwrap_or_else(|| "sin dato".to_string());
    let state_label = match final_state {
        GuildRunState::Approved => "aprobado",
        GuildRunState::AwaitingApproval => "pendiente de aprobación",
        GuildRunState::Escalated => "escalado",
        GuildRunState::Cancelled => "cancelado",
        GuildRunState::Pending => "pendiente",
        GuildRunState::Exploring => "explorando",
        GuildRunState::Reasoning => "razonando",
        GuildRunState::Forging => "forjando",
        GuildRunState::Guarding => "auditando",
        GuildRunState::Failed => "fallido",
    };
    let memory_note = format!(
        "Misión '{intent}' ({clean_prompt}) -> {state_label} (vetos {retries}/{MAX_GUARDIAN_RETRIES}, Caos {chaos_note})."
    );
    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Escriba,
        action: "el_consejo_persist_and_compact".into(),
        privilege: "memory_log".into(),
        data_status: PriceState::Fresh,
        summary: format!("Registró {total_steps} pasos en El Consejo y compactó memoria en historial local."),
        vetoed: false,
    });

    let (answer_summary, filter_diff, upgrades) = match final_forge {
        Some(f) => (format!("{mago_plan} {}", f.summary), f.filter_diff, f.upgrades),
        None => (
            format!(
                "El Estratega detuvo la ejecución tras {retries} rechazos de El Guardián para proteger tu .filter y los datos NULL != 0."
            ),
            None,
            vec![],
        ),
    };

    let result = GuildMissionResult {
        mission_id,
        prompt: clean_prompt,
        llm_mode: eff_mode,
        llm_endpoint: endpoint,
        llm_provider_name: provider_name,
        llm_model: model_name,
        state: final_state,
        retries,
        max_retries: MAX_GUARDIAN_RETRIES,
        answer_summary,
        steps,
        filter_diff,
        upgrades,
        memory_note,
    };

    result
}

fn classify_intent(prompt: &str) -> &'static str {
    let l = prompt.to_lowercase();
    if l.contains("filtro") || l.contains("filter") || l.contains("goldshaper") {
        "filter_and_protection"
    } else if l.contains("muerte") || l.contains("campa") || l.contains("client") {
        "campaign_audit"
    } else {
        "upgrade_and_market"
    }
}

pub fn sanitize_single_line(s: &str) -> String {
    s.chars()
        .map(|c| if c == '\r' || c == '\n' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .chars()
        .take(160)
        .collect()
}

pub fn analyze_character_gaps(c: &CharacterProfile) -> String {
    tool_character_gap_analyzer(c)
}

fn forge_artifact(
    char_profile: &CharacterProfile,
    market_items: &[MarketItem],
    restricted_items: &[String],
    prompt: &str,
    filter_target: &Path,
    staging_dir: &Path,
    planted_flaw: bool,
) -> ForgeOutput {
    if planted_flaw {
        let bad_filter = "Hide\n  BaseType \"Goldshaper\"\n  MapTier < 5 # SIN_DATOS coerced to 0\n";
        let (errs, warns, count) = validate_poe2_filter(bad_filter);
        return ForgeOutput {
            summary: "Borrador defectuoso: convirtió SIN_DATOS en 0 y usó MapTier de PoE 1.".into(),
            filter_diff: Some(FilterDiff {
                target_path: filter_target.display().to_string(),
                staged_path: staging_dir.join("candidate.filter").display().to_string(),
                backup_path: None,
                stage_state: atlas_core::models::FilterStageState::StagedInvalid,
                affected_rules: count,
                syntax_errors: errs,
                shadowed_warnings: warns,
                diff_lines: vec![],
                staged_content: bad_filter.to_string(),
            }),
            upgrades: vec![],
            data_status: PriceState::Null,
            claims_null_as_zero: true,
        };
    }

    let diff = tool_filter_stage_and_validate(filter_target, staging_dir, prompt, restricted_items).ok();
    let upgrades = tool_trade2_link_builder(char_profile, market_items, prompt);
    let in_budget = upgrades
        .iter()
        .filter(|u| {
            u.price_state != PriceState::Null
                && u.est_exalted.is_some_and(|v| v <= char_profile.budget_exalted)
        })
        .count();

    ForgeOutput {
        summary: format!(
            "Borrador de filtro PoE 2 v1.0.1 listo para revisar (Show fail-safe para {} ítems sin dato) y {in_budget} de {} enlaces trade2 dentro de presupuesto.",
            restricted_items.len(),
            upgrades.len()
        ),
        filter_diff: diff,
        upgrades,
        data_status: PriceState::Fresh,
        claims_null_as_zero: false,
    }
}

pub fn build_poe2_filter_text(focus_hint: &str, restricted_items: &[String]) -> String {
    let safe_hint = sanitize_single_line(focus_hint);
    let lower = safe_hint.to_lowercase();
    let waystone_tier = if lower.contains("t15") || lower.contains("15") {
        15
    } else if lower.contains("t14") {
        14
    } else if lower.contains("t8") {
        8
    } else {
        11
    };
    let extra_focus_block = if lower.contains("svalinn") || lower.contains("escudo") {
        "\nShow\n  BaseType \"Svalinn\"\n  SetBorderColor 244 63 94 255\n  SetFontSize 42\n"
    } else if lower.contains("caos") || lower.contains("anillo") || lower.contains("ring") {
        "\nShow\n  BaseType \"Amethyst Ring\"\n  ItemLevel >= 75\n  SetBorderColor 251 191 36 255\n  SetFontSize 38\n"
    } else {
        ""
    };
    let protected_section = if restricted_items.is_empty() {
        "# Regla de Oro SIN_DATOS (NULL != 0): sin ítems restringidos cargados todavía en el historial local.\n".to_string()
    } else {
        let protected_bases = restricted_items
            .iter()
            .map(|n| {
                let short = sanitize_single_line(n.split('(').next().unwrap_or(n).trim());
                format!("\"{short}\"")
            })
            .collect::<Vec<_>>()
            .join(" ");
        format!(
            "# Regla de Oro SIN_DATOS (NULL != 0): nunca ocultar drops sin historial verificable\n\
             Show\n  BaseType {protected_bases}\n  SetBorderColor 251 191 36 255\n  SetFontSize 38\n"
        )
    };

    format!(
        "# Open Atlas · PoE 2 v1.0.1\n\
         # Context: {safe_hint}\n\
         Show\n  Rarity Unique\n  SetBorderColor 225 29 72 255\n  SetFontSize 40\n\n\
         {protected_section}\n\
         Show\n  Class \"Waystones\"\n  WaystoneTier >= {waystone_tier}\n  SetBorderColor 225 29 72 255\n  SetFontSize 38\n\n\
         Show\n  Class \"Currency\"\n  BaseType \"Divine Orb\" \"Exalted Orb\" \"Chaos Orb\"\n  SetFontSize 42\n{extra_focus_block}\n\
         Hide\n  Rarity <= Rare\n  UnidentifiedItemTier < 2\n  AreaLevel >= 70\n"
    )
}
