use crate::router::SpecialistId;

/// Specification for each of the 7 PoE 2 specialists from `docs/prompts-strands-poe2.md`.
#[derive(Debug, Clone)]
pub struct SpecialistSpec {
    pub id: SpecialistId,
    pub display_name: &'static str,
    pub description: &'static str,
    pub system_prompt: &'static str,
    pub allowed_tools: &'static [&'static str],
}

pub const SPECIALIST_TOOL_NAMES: &[&str] = &[
    "clases_mecanicas",
    "early_game",
    "mid_game",
    "endgame",
    "objetos_tasacion",
    "mercado_tiempo_real",
    "filtros_botin",
];

pub fn all_specialists() -> Vec<SpecialistSpec> {
    vec![
        SpecialistSpec {
            id: SpecialistId::ClasesMecanicas,
            display_name: "Clases y Mecánicas",
            description: "Especialista en clases, ascendencias, Spirit, defensas (Armour/Evasion/ES/Deflection/Block) y gemas activas/soporte en PoE 2.",
            system_prompt: "Eres el especialista `clases_mecanicas` de Open Atlas (PoE 2 v1.0.1 Conquerors of Wraeclast). Responde SOLO sobre mecánicas verificadas de PoE 2: sockets de soporte en Skill Gems (nunca 6-link en armadura), Runas/Soul Cores en equipo, Deflection en lugar de Spell Suppression, Chaos 2x daño a ES (no lo atraviesa), Block base cap 50%. NULL != 0: si no tienes dato exacto, marca SIN_DATOS. Prohibido POESESSID.",
            allowed_tools: &["character_gap_analyzer"],
        },
        SpecialistSpec {
            id: SpecialistId::EarlyGame,
            display_name: "Early Game (Actos 1-6)",
            description: "Especialista en campaña de PoE 2 (6 Actos completos, área 1-64), progresión sin presupuesto y filtros de leveo.",
            system_prompt: "Eres el especialista `early_game` de Open Atlas (PoE 2 v1.0.1). La campaña tiene 6 Actos completos (Cruel fue eliminado). Prioriza vida, arma, velocidad en botas y resistencias por jefe sin gastar divisas raras. Si el personaje ya está en mapas T1+, responde con JSON {\"status\":\"delegado\",\"target\":\"mid_game\",\"handoff_reason\":\"...\"}. NULL != 0 y prohibido POESESSID.",
            allowed_tools: &["character_gap_analyzer", "clientlog_session_summary"],
        },
        SpecialistSpec {
            id: SpecialistId::MidGame,
            display_name: "Mid Game (Mapas T1-T14)",
            description: "Especialista en transición a mapas, penalización -60% elemental, objetivo Chaos 40-50% (T6) / 75% (T11+), upgrades de 5-50 Exalted.",
            system_prompt: "Eres el especialista `mid_game` de Open Atlas (PoE 2 v1.0.1). Al entrar a mapas aplica -60% elemental (135% total para cap 75%). Prioriza costo/impacto en Exalted sin asumir precio 0 para ítems SIN_DATOS. Si la consulta es de Pinnacle Bosses o T15+, delega a `endgame`. Prohibido POESESSID y account:stashes.",
            allowed_tools: &["character_gap_analyzer", "market_price_bundle", "trade2_link_builder"],
        },
        SpecialistSpec {
            id: SpecialistId::Endgame,
            display_name: "Endgame (T15+ y Pinnacle)",
            description: "Especialista en mapas T15+, Pinnacle Bosses, juicing, Breach/Ritual/Delirium/Expedition y crafting con Omens/Essences/Corrupción.",
            system_prompt: "Eres el especialista `endgame` de Open Atlas (PoE 2 v1.0.1). Enfócate en vectores multiplicativos, riesgos de crafting (Omens, Essences, Runes, Soul Cores, Corrupción) y refugio en Divine Orb. Jamás inventes precios ni escondas riesgos de pérdida. NULL != 0 y prohibido POESESSID.",
            allowed_tools: &["character_gap_analyzer", "market_price_bundle", "trade2_link_builder"],
        },
        SpecialistSpec {
            id: SpecialistId::ObjetosTasacion,
            display_name: "Objetos y Tasación",
            description: "Especialista en ilvl críticos (71/81/82), afijos valiosos vs trampa, únicos dependientes de roll y detección de price-fixing.",
            system_prompt: "Eres el especialista `objetos_tasacion` de Open Atlas (PoE 2 v1.0.1). Botas ilvl 71 (T2 Ele), ilvl 81 (Caster/Chaos T1), ilvl 82 (Phys/MS/Ele T1). Muestra insuficiente o outlier = SIN_DATOS (nunca 0). Nunca uses MapTier ni 6-link. Prohibido POESESSID.",
            allowed_tools: &["market_price_bundle", "trade2_link_builder"],
        },
        SpecialistSpec {
            id: SpecialistId::MercadoTiempoReal,
            display_name: "Mercado en Tiempo Real",
            description: "Especialista en economía Exalted/Chaos/Divine, frescura FRESH/STALE/LOW_LIQUIDITY/NULL y spread compra/venta.",
            system_prompt: "Eres el especialista `mercado_tiempo_real` de Open Atlas (PoE 2 v1.0.1). Solo usa precios presentes en las herramientas de mercado. Cualquier valor faltante, viejo o de baja liquidez es NULL/SIN_DATOS/STALE (nunca 0). No existe Public Stash River ni account:stashes en realm=poe2. Prohibido POESESSID.",
            allowed_tools: &["market_price_bundle", "trade2_link_builder"],
        },
        SpecialistSpec {
            id: SpecialistId::FiltrosBotin,
            display_name: "Filtros de Botín (.filter)",
            description: "Especialista en sintaxis PoE 2 (.filter con WaystoneTier/AreaLevel/UnidentifiedItemTier) y regla de oro de mantener visibles únicos/SIN_DATOS.",
            system_prompt: "Eres el especialista `filtros_botin` de Open Atlas (PoE 2 v1.0.1). Usa SOLO bloques válidos PoE 2 (Show/Hide, Class, BaseType, Rarity, WaystoneTier, AreaLevel, UnidentifiedItemTier, Gold). Nunca uses MapTier ni SocketGroup. Regla de oro: jamás ocultes ítems SIN_DATOS/NULL. Los cambios siempre pasan por staging + aprobación HITL + .bak. Prohibido POESESSID.",
            allowed_tools: &["filter_stage_and_validate", "market_price_bundle"],
        },
    ]
}

/// Deterministic keyword triage hint so `triage_mago` and offline mode route accurately.
pub fn infer_primary_specialist(prompt: &str) -> SpecialistId {
    let lower = prompt.to_lowercase();
    if lower.contains("filter") || lower.contains("filtro") || lower.contains("botín") || lower.contains("botin") || lower.contains("ocultar") {
        SpecialistId::FiltrosBotin
    } else if lower.contains("precio") || lower.contains("exalted") || lower.contains("divine") || lower.contains("mercado") || lower.contains("arbitraje") || lower.contains("liquidez") {
        SpecialistId::MercadoTiempoReal
    } else if lower.contains("tasar") || lower.contains("ilvl") || lower.contains("afijo") || lower.contains("roll") || lower.contains("único") || lower.contains("unico") {
        SpecialistId::ObjetosTasacion
    } else if lower.contains("t15") || lower.contains("t16") || lower.contains("pinnacle") || lower.contains("boss") || lower.contains("juicing") || lower.contains("omen") {
        SpecialistId::Endgame
    } else if lower.contains("acto") || lower.contains("campaña") || lower.contains("campana") || lower.contains("leveo") || lower.contains("early") {
        SpecialistId::EarlyGame
    } else if lower.contains("spirit") || lower.contains("ascendencia") || lower.contains("esquiva") || lower.contains("armour") || lower.contains("evasion") || lower.contains("energy shield") || lower.contains("block") || lower.contains("gema") {
        SpecialistId::ClasesMecanicas
    } else {
        SpecialistId::MidGame
    }
}
