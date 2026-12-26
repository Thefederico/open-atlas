use std::path::Path;

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::db::AtlasDb;
use crate::knowledge::{audit_poe2_traps, poe2_verified_facts, LIBRARY_VERSION};
use crate::models::{
    CharacterProfile, CouncilStep, FilterDiff, GuildMissionResult, GuildRole, GuildRunState,
    MarketItem, PriceState, UpgradeSuggestion,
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
/// Falls back cleanly to deterministic Rust synthesis when offline or unconfigured.
pub fn call_mago_inference(
    endpoint: &str,
    model: &str,
    context_summary: &str,
    user_prompt: &str,
) -> Option<String> {
    let url = format!("{}/chat/completions", endpoint.trim_end_matches('/'));
    let system_prompt = "Eres El Mago de Open Atlas (PoE 2 v1.0.1). Reglas estrictas: NULL != 0 (jamás asumas 0 para SIN_DATOS), campaña de 6 Actos, Exalted es base y Divine refugio, no existe account:stashes. Responde en 2 frases humanas y directas en español.";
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
        .timeout(std::time::Duration::from_millis(1200))
        .send_json(serde_json::to_value(&body).ok()?)
        .ok()?;
    let parsed: OpenAiChatResponse = resp.into_json().ok()?;
    parsed.choices.into_iter().next().map(|c| c.message.content)
}

/// El Guardián — deterministic QA, NULL != 0, ToS, and PoE 2 trap validator with veto.
pub fn guardian_audit(output: &ForgeOutput, max_retries: u8, current_retries: u8) -> Result<(), String> {
    if current_retries >= max_retries {
        return Err(format!("Retry limit {max_retries} already reached"));
    }
    if output.claims_null_as_zero {
        return Err("VETO (NULL != 0): Se detectó conversión de precio SIN_DATOS/NULL a 0.".to_string());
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
        // Fail-safe rule: never emit Hide on SIN_DATOS / NULL blocks
        let hides_null = diff
            .staged_content
            .split("Hide")
            .skip(1)
            .any(|block| {
                let head = block.split("Show").next().unwrap_or(block);
                head.contains("SIN_DATOS") || head.contains("NULL")
            });
        if hides_null {
            return Err("VETO (Fail-Safe .filter): Prohibido usar Hide en ítems SIN_DATOS / NULL.".to_string());
        }
    }
    Ok(())
}

/// Runs the full 6-role El Gremio pipeline inside Rust (Capa 2.5).
/// When `simulate_flawed_first_attempt` is true (used in planted proof tests & demo),
/// El Herrero emits an invalid/NULL-coerced draft on attempt 1 so El Guardián exercises
/// its real veto + feedback loop before El Herrero corrects it.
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

    // 1. El Estratega — Plan & route
    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Estratega,
        action: "plan_and_route".into(),
        privilege: "orchestrator".into(),
        data_status: PriceState::Fresh,
        summary: format!(
            "Descompone la misión en 5 fases (modo {llm_mode}); asigna tope max_retries={MAX_GUARDIAN_RETRIES}."
        ),
        vetoed: false,
    });
    step_idx += 1;

    // 2. El Explorador — Read-only retrieval from La Biblioteca (docs/db.md) + SQLite WAL
    let char_profile = db.get_character();
    let market_items = db.get_market_items();
    let facts = poe2_verified_facts();
    let null_items: Vec<&MarketItem> = market_items
        .iter()
        .filter(|m| m.price.state == PriceState::Null || m.price.state == PriceState::LowLiquidity)
        .collect();

    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Explorador,
        action: "market_price_bundle + library_rag".into(),
        privilege: "read_only".into(),
        data_status: if null_items.is_empty() {
            PriceState::Fresh
        } else {
            PriceState::Null
        },
        summary: format!(
            "Consultó {LIBRARY_VERSION} ({} reglas) y {} ítems en SQLite WAL; {} marcados SIN_DATOS/baja liquidez (nunca 0).",
            facts.len(),
            market_items.len(),
            null_items.len()
        ),
        vetoed: false,
    });
    step_idx += 1;

    // 3. El Mago — Deep Reasoning (Read-only)
    let gap_summary = analyze_character_gaps(&char_profile);
    let llm_live_text = if llm_mode == "local" {
        call_mago_inference(&endpoint, "qwen2.5:7b", &gap_summary, prompt)
    } else {
        None
    };

    let mago_plan = llm_live_text.unwrap_or_else(|| {
        format!(
            "{gap_summary} Presupuesto: {:.0} Exalted. Goldshaper (1.0.1) sigue SIN_DATOS (NULL): se protege con Show fail-safe.",
            char_profile.budget_exalted
        )
    });

    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Mago,
        action: "character_gap_reasoning".into(),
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
            &market_items,
            prompt,
            filter_target,
            staging_dir,
            is_planted_flaw,
        );

        steps.push(CouncilStep {
            step_index: step_idx,
            role: GuildRole::Herrero,
            action: "la_fragua: stage_filter + trade2_links".into(),
            privilege: "staging_write_only".into(),
            data_status: candidate.data_status,
            summary: if is_planted_flaw {
                format!("Intento {}: generó borrador con anomalía de integridad/sintaxis en staging.", attempt + 1)
            } else {
                candidate.summary.clone()
            },
            vetoed: false,
        });
        step_idx += 1;

        match guardian_audit(&candidate, MAX_GUARDIAN_RETRIES, retries) {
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

    // 6. El Escriba — Compact & persist in El Consejo / SQLite
    let memory_note = format!(
        "Misión '{prompt}' finalizó en estado {:?} (reintentos {retries}/{MAX_GUARDIAN_RETRIES}). Caos personaje: {}%.",
        final_state, char_profile.res_chaos
    );
    steps.push(CouncilStep {
        step_index: step_idx,
        role: GuildRole::Escriba,
        action: "el_consejo_persist_and_compact".into(),
        privilege: "memory_log".into(),
        data_status: PriceState::Fresh,
        summary: format!("Registró {} pasos en El Consejo y compactó aprendizaje en SQLite WAL.", steps.len()),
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
        prompt: prompt.to_string(),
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

pub fn analyze_character_gaps(c: &CharacterProfile) -> String {
    let chaos_gap = 75_i16 - c.res_chaos;
    if chaos_gap > 0 {
        format!(
            "{} ({}, lvl {}) en {} tiene Caos en {}% (brecha de -{}% para el objetivo T11 de 75%).",
            c.name, c.ascendancy, c.level, c.area_tier, c.res_chaos, chaos_gap
        )
    } else {
        format!(
            "{} ({}, lvl {}) cumple el cap de Caos ({}%) en {}.",
            c.name, c.ascendancy, c.level, c.res_chaos, c.area_tier
        )
    }
}

fn forge_artifact(
    char_profile: &CharacterProfile,
    market_items: &[MarketItem],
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

    let filter_content = build_poe2_filter_text(prompt);
    let diff = stage_filter_proposal(filter_target, staging_dir, &filter_content).ok();

    let mut upgrades = Vec::new();
    for item in market_items {
        if item.id == "amethyst_ring_t11" {
            upgrades.push(UpgradeSuggestion {
                slot: "Ring 2".into(),
                target_item: item.name.clone(),
                reason: format!(
                    "Cierra +49% Caos total (saca al personaje de {}% hacia +37%) manteniendo presupuesto de {:.0} Ex.",
                    char_profile.res_chaos, char_profile.budget_exalted
                ),
                est_exalted: item.price.exalted,
                price_state: item.price.state,
                trade2_url: item.trade2_query_url.clone(),
            });
        } else if item.id == "goldshaper_new" {
            upgrades.push(UpgradeSuggestion {
                slot: "Belt (Verificación Manual)".into(),
                target_item: item.name.clone(),
                reason: "Precio SIN_DATOS (NULL): excluido de la suma automática del presupuesto.".into(),
                est_exalted: None,
                price_state: PriceState::Null,
                trade2_url: item.trade2_query_url.clone(),
            });
        }
    }

    ForgeOutput {
        summary: "Filtro PoE 2 v1.0.1 preparado en staging (con protección Show para Goldshaper SIN_DATOS) y enlace Amethyst Ring dentro de presupuesto."
            .into(),
        filter_diff: diff,
        upgrades,
        data_status: PriceState::Fresh,
        claims_null_as_zero: false,
    }
}

pub fn build_poe2_filter_text(focus_hint: &str) -> String {
    format!(
        "# Open Atlas · PoE 2 v1.0.1 Conquerors of Wraeclast\n\
         # Context: {focus_hint}\n\
         Show\n  Rarity Unique\n  SetBorderColor 225 29 72 255\n  SetFontSize 40\n\n\
         # Regla de Oro SIN_DATOS (NULL != 0): nunca ocultar drops nuevos 1.0.1 sin historial\n\
         Show\n  BaseType \"Goldshaper\" \"Gatecrasher\" \"Essence of the Sanguar\"\n  SetBorderColor 251 191 36 255\n  SetFontSize 38\n\n\
         Show\n  Class \"Waystones\"\n  WaystoneTier >= 11\n  SetBorderColor 225 29 72 255\n  SetFontSize 38\n\n\
         Show\n  Class \"Currency\"\n  BaseType \"Divine Orb\" \"Exalted Orb\" \"Chaos Orb\"\n  SetFontSize 42\n\n\
         Hide\n  Rarity <= Rare\n  UnidentifiedItemTier < 2\n  AreaLevel >= 70\n"
    )
}
