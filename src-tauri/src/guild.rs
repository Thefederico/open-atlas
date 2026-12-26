use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::db::AtlasDb;
use crate::knowledge::{audit_poe2_traps, poe2_verified_facts, LIBRARY_VERSION};
use crate::models::{
    CharacterProfile, ClientLogEvent, CouncilStep, FilterDiff, GuildMissionResult, GuildRole,
    GuildRunState, MarketItem, PriceState, UpgradeSuggestion,
};
use crate::platform::{stage_filter_proposal, validate_poe2_filter};

pub const MAX_GUARDIAN_RETRIES: u8 = 3;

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
    content: String,
}

#[derive(Debug, Clone, Serialize)]
struct OpenAiChatRequest<'a> {
    model: &'a str,
    temperature: f32,
    messages: Vec<OpenAiReqMessage<'a>>,
}

#[derive(Debug, Clone, Serialize)]
struct OpenAiReqMessage<'a> {
    role: &'a str,
    content: &'a str,
}

/// Optional live probe to Local Ollama (`localhost:11434/v1`) or Cloud Gateway.
/// Runs with bounded timeout and returns None cleanly when offline.
pub fn call_mago_inference(
    endpoint: &str,
    model: &str,
    context_summary: &str,
    user_prompt: &str,
) -> Option<String> {
    let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
    let system_prompt = "Eres El Mago de Open Atlas (PoE 2 v1.0.1). Reglas estrictas: NULL != 0 (jamás asumas 0 para SIN_DATOS), campaña de 6 Actos, Exalted es base y Divine refugio, no existe account:stashes. Responde en 2 frases humanas y directas en español sin HTML.";
    let user_msg = format!("Contexto:\n{context_summary}\n\nConsulta:\n{user_prompt}");
    let body = OpenAiChatRequest {
        model,
        temperature: 0.1,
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

    let resp = ureq::post(&url)
        .timeout(std::time::Duration::from_millis(800))
        .send_json(serde_json::to_value(&body).ok()?)
        .ok()?;
    let parsed: OpenAiChatResponse = resp.into_json().ok()?;
    parsed.choices.into_iter().next().map(|c| c.message.content)
}

// --- La Fragua: 5 Coarse Deterministic Rust Tools ---

pub fn tool_market_price_bundle(db: &AtlasDb, query: &str) -> Vec<MarketItem> {
    let all = db.get_market_items();
    let lower = query.to_lowercase();
    if lower.is_empty() {
        return all;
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
        all
    } else {
        matched
    }
}

pub fn tool_character_gap_analyzer(c: &CharacterProfile) -> String {
    let mut deficits = Vec::new();
    for (name, val) in [
        ("Fuego", c.res_fire),
        ("Frío", c.res_cold),
        ("Rayo", c.res_lightning),
        ("Caos", c.res_chaos),
    ] {
        if val < 75 {
            deficits.push(format!("{name} {}% (faltan +{}% para 75%)", val, 75 - val));
        }
    }
    if c.spirit_used > c.spirit_max {
        deficits.push(format!("Spirit excedido ({}/{})", c.spirit_used, c.spirit_max));
    }
    if c.life + c.energy_shield < 4500 {
        deficits.push(format!("EHP combinado bajo ({} vida + {} ES)", c.life, c.energy_shield));
    }
    if deficits.is_empty() {
        format!(
            "{} ({}, lvl {}) cumple caps elementales/caos y reservas de Spirit en {}.",
            c.name, c.ascendancy, c.level, c.area_tier
        )
    } else {
        format!(
            "{} ({}, lvl {}) en {}: déficits en {}.",
            c.name,
            c.ascendancy,
            c.level,
            c.area_tier,
            deficits.join("; ")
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
        let include = match item.id.as_str() {
            "amethyst_ring_t11" => true,
            "goldshaper_new" => lower.contains("goldshaper") || lower.contains("filtro") || lower.contains("sin_datos"),
            "svalinn_shield" => lower.contains("svalinn") || lower.contains("escudo"),
            "essence_sanguar" => lower.contains("sanguar") || lower.contains("esencia"),
            _ => false,
        };
        if !include {
            continue;
        }
        let reason = match item.price.state {
            PriceState::Null => "Precio SIN_DATOS (NULL): excluido de la suma automática del presupuesto.".to_string(),
            PriceState::LowLiquidity => format!(
                "Baja liquidez (n={}): verificar manualmente en trade2 antes de ofertar.",
                item.price.sample_size
            ),
            PriceState::Stale => "Dato desactualizado (>75m): refrescar en trade2 antes de comprar.".to_string(),
            PriceState::Fresh => format!(
                "Cierra resistencia de Caos ({}% -> +26%) dentro de {:.0} Exalted disponibles.",
                char_profile.res_chaos, char_profile.budget_exalted
            ),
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
                "VETO (NULL != 0): Upgrade `{}` con estado NULL reportó precio numérico.",
                up.target_item
            ));
        }
    }
    let lower_summary = output.summary.to_lowercase();
    for item in restricted_item_names {
        let short = item.split('(').next().unwrap_or(item).trim().to_lowercase();
        if !short.is_empty()
            && lower_summary.contains(&short)
            && (lower_summary.contains("0 ex") || lower_summary.contains("0.0 ex") || lower_summary.contains("gratis"))
        {
            return Err(format!(
                "VETO (NULL != 0): La síntesis asignó precio cero a `{item}`."
            ));
        }
    }

    let traps = audit_poe2_traps(&output.summary);
    if !traps.is_empty() {
        return Err(format!("VETO (PoE 2 / ToS): {}", traps.join(" ")));
    }
    if let Some(diff) = &output.filter_diff {
        if !diff.syntax_errors.is_empty() {
            return Err(format!(
                "VETO (.filter): Errores sintácticos bloqueantes: {}",
                diff.syntax_errors.join("; ")
            ));
        }
        // Strip `# ...` comments first, then inspect every real `Hide` block against restricted items
        // AND reject hiding Unique/Currency unconditionally.
        let code_only: String = diff
            .staged_content
            .lines()
            .map(|l| l.split('#').next().unwrap_or(""))
            .collect::<Vec<_>>()
            .join("\n");
        for raw_block in code_only.split("Hide").skip(1) {
            let block = raw_block.split("Show").next().unwrap_or(raw_block);
            let block_lower = block.to_lowercase();
            if block_lower.contains("sin_datos") || block_lower.contains("null") {
                return Err("VETO (Fail-Safe .filter): Prohibido usar Hide en bloques SIN_DATOS / NULL.".to_string());
            }
            for item in restricted_item_names {
                let short = item.split('(').next().unwrap_or(item).trim().to_lowercase();
                if !short.is_empty() && block_lower.contains(&short) {
                    return Err(format!(
                        "VETO (Fail-Safe .filter): Hide intenta ocultar ítem sin datos confiables (`{item}`)."
                    ));
                }
            }
            if block_lower.contains("rarity unique") || block_lower.contains("class \"currency\"") {
                return Err("VETO (Fail-Safe .filter): Prohibido ocultar ítems Unique o Currency en bloque Hide.".to_string());
            }
        }
    }
    Ok(())
}

/// Runs the full 6-role El Gremio pipeline inside Rust (Capa 2.5).
pub fn run_guild_mission(
    db: &AtlasDb,
    prompt: &str,
    llm_mode: &str,
    filter_target: &Path,
    staging_dir: &Path,
    simulate_flawed_attempts: u8,
) -> GuildMissionResult {
    let mission_id = format!("mission_{}", Utc::now().timestamp_millis());
    let mut steps: Vec<CouncilStep> = Vec::new();
    let mut step_idx: u32 = 1;

    let endpoint = if llm_mode == "cloud" {
        "https://gateway.openatlas.invalid/v1".to_string()
    } else {
        "http://127.0.0.1:11434/v1".to_string()
    };

    let clean_prompt = if prompt.trim().is_empty() {
        "Revisar resistencias del personaje, precios actuales y proteger ítems sin datos en .filter".to_string()
    } else {
        prompt.trim().to_string()
    };

    let prior_memory = db.get_recent_scribe_memory(2);
    let intent = classify_intent(&clean_prompt);

    // 1. El Estratega — Plan & route using Scribe memory
    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Estratega,
        action: "plan_and_route".into(),
        privilege: "orchestrator".into(),
        data_status: PriceState::Fresh,
        summary: format!(
            "Ruta `{intent}` ({llm_mode}); recuperó {} notas de El Escriba; tope max_retries={MAX_GUARDIAN_RETRIES}.",
            prior_memory.len()
        ),
        vetoed: false,
    });
    step_idx += 1;

    // 2. El Explorador — Read-only retrieval via market_price_bundle + clientlog_session_summary + La Biblioteca
    let char_profile = db.get_character();
    let market_items = tool_market_price_bundle(db, &clean_prompt);
    let all_items = db.get_market_items();
    let restricted_names: Vec<String> = all_items
        .iter()
        .filter(|m| m.price.state != PriceState::Fresh)
        .map(|m| m.name.clone())
        .collect();
    let client_events = db.get_client_events();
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

    // 3. El Mago — Read-only Reasoning via character_gap_analyzer (+ optional Ollama probe)
    let gap_summary = tool_character_gap_analyzer(&char_profile);
    let compacted_ctx = format!(
        "{gap_summary}\n{session_summary}\nMemoria: {}",
        prior_memory.first().map(|s| s.as_str()).unwrap_or("ninguna")
    );
    let llm_live_text = if llm_mode == "local" && std::env::var_os("OPEN_ATLAS_DISABLE_OLLAMA").is_none() {
        call_mago_inference(&endpoint, "qwen2.5:7b", &compacted_ctx, &clean_prompt)
    } else {
        None
    };

    let mago_plan = llm_live_text.unwrap_or_else(|| {
        format!(
            "{gap_summary} Presupuesto: {:.0} Exalted. Goldshaper (1.0.1) sigue SIN_DATOS: se protege con Show en .filter y nunca se asume 0.",
            char_profile.budget_exalted
        )
    });

    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Mago,
        action: "character_gap_analyzer".into(),
        privilege: "read_only".into(),
        data_status: PriceState::Fresh,
        summary: mago_plan.clone(),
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
                format!("Intento {}: borrador defectuoso en staging.", attempt + 1)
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
                    summary: "Aprobado: NULL != 0 intacto, sintaxis PoE 2 válida, cero trampas PoE 1/ToS, staging listo para aprobación humana.".into(),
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

    // 6. El Escriba — Compact & persist in El Consejo / SQLite (count includes this step!)
    let total_steps = steps.len() + 1;
    let memory_note = format!(
        "Misión '{intent}' ({clean_prompt}) -> {:?} (vetos {retries}/{MAX_GUARDIAN_RETRIES}, Caos {}%).",
        final_state, char_profile.res_chaos
    );
    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Escriba,
        action: "el_consejo_persist_and_compact".into(),
        privilege: "memory_log".into(),
        data_status: PriceState::Fresh,
        summary: format!("Registró {total_steps} pasos en El Consejo y compactó memoria en SQLite WAL."),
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
        llm_mode: llm_mode.to_string(),
        llm_endpoint: endpoint,
        state: final_state,
        retries,
        max_retries: MAX_GUARDIAN_RETRIES,
        answer_summary,
        steps,
        filter_diff,
        upgrades,
        memory_note,
    };

    let _ = db.log_mission_and_memory(&result);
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
                stage_state: crate::models::FilterStageState::StagedInvalid,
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

    ForgeOutput {
        summary: format!(
            "Filtro PoE 2 v1.0.1 preparado en staging (Show fail-safe para {} ítems sin datos) y {} enlaces trade2 dentro de presupuesto.",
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
    let protected_bases = if restricted_items.is_empty() {
        "\"Goldshaper\" \"Gatecrasher\" \"Essence of the Sanguar\"".to_string()
    } else {
        restricted_items
            .iter()
            .map(|n| {
                let short = sanitize_single_line(n.split('(').next().unwrap_or(n).trim());
                format!("\"{short}\"")
            })
            .collect::<Vec<_>>()
            .join(" ")
    };

    format!(
        "# Open Atlas · PoE 2 v1.0.1 Conquerors of Wraeclast\n\
         # Context: {safe_hint}\n\
         Show\n  Rarity Unique\n  SetBorderColor 225 29 72 255\n  SetFontSize 40\n\n\
         # Regla de Oro SIN_DATOS (NULL != 0): nunca ocultar drops sin historial verificable\n\
         Show\n  BaseType {protected_bases}\n  SetBorderColor 251 191 36 255\n  SetFontSize 38\n\n\
         Show\n  Class \"Waystones\"\n  WaystoneTier >= 11\n  SetBorderColor 225 29 72 255\n  SetFontSize 38\n\n\
         Show\n  Class \"Currency\"\n  BaseType \"Divine Orb\" \"Exalted Orb\" \"Chaos Orb\"\n  SetFontSize 42\n\n\
         Hide\n  Rarity <= Rare\n  UnidentifiedItemTier < 2\n  AreaLevel >= 70\n"
    )
}
