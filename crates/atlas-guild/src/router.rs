use std::collections::HashSet;

use serde::{Deserialize, Serialize};

/// All 8 agents defined in `docs/prompts-strands-poe2.md`:
/// `triage_mago` (entry orchestrator) + 7 PoE 2 specialists.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialistId {
    TriageMago,
    ClasesMecanicas,
    EarlyGame,
    MidGame,
    Endgame,
    ObjetosTasacion,
    MercadoTiempoReal,
    FiltrosBotin,
}

impl SpecialistId {
    pub const ALL_SPECIALISTS: &'static [SpecialistId] = &[
        Self::ClasesMecanicas,
        Self::EarlyGame,
        Self::MidGame,
        Self::Endgame,
        Self::ObjetosTasacion,
        Self::MercadoTiempoReal,
        Self::FiltrosBotin,
    ];

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::TriageMago => "triage_mago",
            Self::ClasesMecanicas => "clases_mecanicas",
            Self::EarlyGame => "early_game",
            Self::MidGame => "mid_game",
            Self::Endgame => "endgame",
            Self::ObjetosTasacion => "objetos_tasacion",
            Self::MercadoTiempoReal => "mercado_tiempo_real",
            Self::FiltrosBotin => "filtros_botin",
        }
    }

    pub fn parse_id(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "triage_mago" => Some(Self::TriageMago),
            "clases_mecanicas" => Some(Self::ClasesMecanicas),
            "early_game" => Some(Self::EarlyGame),
            "mid_game" => Some(Self::MidGame),
            "endgame" => Some(Self::Endgame),
            "objetos_tasacion" => Some(Self::ObjetosTasacion),
            "mercado_tiempo_real" => Some(Self::MercadoTiempoReal),
            "filtros_botin" => Some(Self::FiltrosBotin),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HandoffDenied {
    SelfHandoff,
    AlreadyVisited(SpecialistId),
    MaxHandoffsReached { max: u8 },
}

/// Bounded anti-ping-pong router compensating for missing `Swarm`/`Graph` in `strands 0.1.0`.
/// Enforces `max_handoffs = 2` and a strict `visited` set so specialists can never cycle.
#[derive(Debug, Clone)]
pub struct SpecialistRouter {
    pub max_handoffs: u8,
    pub handoffs_taken: u8,
    pub visited: HashSet<SpecialistId>,
}

impl Default for SpecialistRouter {
    fn default() -> Self {
        Self::new(2)
    }
}

impl SpecialistRouter {
    pub fn new(max_handoffs: u8) -> Self {
        Self {
            max_handoffs,
            handoffs_taken: 0,
            visited: HashSet::new(),
        }
    }

    pub fn mark_visited(&mut self, id: SpecialistId) {
        self.visited.insert(id);
    }

    pub fn try_handoff(
        &mut self,
        from: SpecialistId,
        to: SpecialistId,
    ) -> Result<u8, HandoffDenied> {
        self.visited.insert(from);
        if from == to {
            return Err(HandoffDenied::SelfHandoff);
        }
        if self.visited.contains(&to) {
            return Err(HandoffDenied::AlreadyVisited(to));
        }
        if self.handoffs_taken >= self.max_handoffs {
            return Err(HandoffDenied::MaxHandoffsReached {
                max: self.max_handoffs,
            });
        }
        self.visited.insert(to);
        self.handoffs_taken += 1;
        Ok(self.handoffs_taken)
    }
}

/// Structured handoff directive emitted by a specialist when delegating control.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpecialistResponse {
    pub status: String, // "resuelto" | "delegado" | "sin_datos"
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default)]
    pub verified_facts: Vec<String>,
    #[serde(default)]
    pub missing_data: Vec<String>,
    #[serde(default)]
    pub handoff_reason: Option<String>,
}

impl SpecialistResponse {
    pub fn try_parse_delegation(text: &str) -> Option<(SpecialistId, String, Vec<String>)> {
        let trimmed = text.trim();
        let json_str = if trimmed.starts_with('{') && trimmed.ends_with('}') {
            trimmed
        } else if let (Some(start), Some(end)) = (trimmed.find('{'), trimmed.rfind('}')) {
            if end > start {
                &trimmed[start..=end]
            } else {
                return None;
            }
        } else {
            return None;
        };
        let parsed: SpecialistResponse = serde_json::from_str(json_str).ok()?;
        if parsed.status.eq_ignore_ascii_case("delegado") {
            let target = SpecialistId::parse_id(parsed.target.as_deref()?)?;
            let reason = parsed
                .handoff_reason
                .unwrap_or_else(|| "Delegación especializada PoE 2".to_string());
            return Some((target, reason, parsed.verified_facts));
        }
        None
    }
}
