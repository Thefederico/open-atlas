use serde::{Deserialize, Serialize};

use crate::error::AtlasError;
use crate::models::{
    CouncilStep, FilterDiff, GuildRunState, PendingApproval, SessionEventEnvelope,
    UpgradeSuggestion,
};

/// Pure event-sourced fold over `session_events` for a single mission.
/// Zero side effects, zero I/O, zero `strands` SDK types.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissionProjection {
    pub session_id: String,
    pub prompt: String,
    pub provider_name: String,
    pub model: String,
    pub specialist_hint: Option<String>,
    pub state: GuildRunState,
    pub retries: u8,
    pub max_retries: u8,
    pub streamed_text: String,
    pub answer_summary: String,
    pub steps: Vec<ProjectedStep>,
    pub handoffs: Vec<SpecialistHandoffRecord>,
    pub guardian_vetos: Vec<GuardianVetoRecord>,
    pub pending_approval: Option<PendingApproval>,
    pub approval_history: Vec<ApprovalHistoryRecord>,
    pub filter_diff: Option<FilterDiff>,
    pub upgrades: Vec<UpgradeSuggestion>,
    pub memory_note: String,
    pub last_seq: i64,
    pub cancelled: bool,
    pub last_error: Option<AtlasError>,
    pub event_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProjectedStep {
    pub seq: i64,
    pub step: CouncilStep,
    pub presentation_meta: serde_json::Value,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpecialistHandoffRecord {
    pub seq: i64,
    pub from: String,
    pub to: String,
    pub hop: u8,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuardianVetoRecord {
    pub seq: i64,
    pub attempt: u8,
    pub max_retries: u8,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalHistoryRecord {
    pub seq: i64,
    pub approval_id: String,
    pub decision: String,
    pub note: String,
}

impl Default for MissionProjection {
    fn default() -> Self {
        Self {
            session_id: String::new(),
            prompt: String::new(),
            provider_name: String::new(),
            model: String::new(),
            specialist_hint: None,
            state: GuildRunState::Pending,
            retries: 0,
            max_retries: 3,
            streamed_text: String::new(),
            answer_summary: String::new(),
            steps: Vec::new(),
            handoffs: Vec::new(),
            guardian_vetos: Vec::new(),
            pending_approval: None,
            approval_history: Vec::new(),
            filter_diff: None,
            upgrades: Vec::new(),
            memory_note: String::new(),
            last_seq: 0,
            cancelled: false,
            last_error: None,
            event_count: 0,
        }
    }
}

impl MissionProjection {
    pub fn new(session_id: impl Into<String>) -> Self {
        Self {
            session_id: session_id.into(),
            ..Self::default()
        }
    }

    pub fn from_events(events: &[SessionEventEnvelope]) -> Self {
        let mut proj = Self::default();
        for env in events {
            proj.apply(env);
        }
        proj
    }

    /// Replays a single event envelope if its sequence number is strictly newer
    /// and it is not flagged `ignorable`.
    pub fn apply(&mut self, env: &SessionEventEnvelope) {
        if env.ignorable || env.seq <= self.last_seq {
            return;
        }
        if !self.session_id.is_empty() && !env.session_id.is_empty() && env.session_id != self.session_id {
            return;
        }
        if self.session_id.is_empty() {
            self.session_id = env.session_id.clone();
        }
        self.last_seq = env.seq;
        self.event_count += 1;

        use crate::models::AtlasSessionEvent as E;
        match &env.event {
            E::MissionStarted {
                session_id,
                prompt,
                provider_name,
                model,
                specialist_hint,
            } => {
                self.session_id = session_id.clone();
                self.prompt = prompt.clone();
                self.provider_name = provider_name.clone();
                self.model = model.clone();
                self.specialist_hint = specialist_hint.clone();
                if matches!(self.state, GuildRunState::Pending) {
                    self.state = GuildRunState::Exploring;
                }
            }
            E::StepRecorded {
                step,
                presentation_meta,
            } => {
                self.steps.push(ProjectedStep {
                    seq: env.seq,
                    step: step.clone(),
                    presentation_meta: presentation_meta.clone(),
                });
                if !self.is_terminal() {
                    self.state = match step.role {
                        crate::models::GuildRole::Explorador => GuildRunState::Exploring,
                        crate::models::GuildRole::Mago => GuildRunState::Reasoning,
                        crate::models::GuildRole::Herrero => GuildRunState::Forging,
                        crate::models::GuildRole::Guardian => GuildRunState::Guarding,
                        _ => self.state,
                    };
                }
            }
            E::SpecialistDelegated {
                from,
                to,
                hop,
                reason,
            } => {
                self.handoffs.push(SpecialistHandoffRecord {
                    seq: env.seq,
                    from: from.clone(),
                    to: to.clone(),
                    hop: *hop,
                    reason: reason.clone(),
                });
            }
            E::TokenDelta { text } => {
                self.streamed_text.push_str(text);
            }
            E::GuardianVeto {
                attempt,
                max_retries,
                reasons,
            } => {
                self.retries = self.retries.max(*attempt);
                self.max_retries = (*max_retries).max(1);
                self.guardian_vetos.push(GuardianVetoRecord {
                    seq: env.seq,
                    attempt: *attempt,
                    max_retries: self.max_retries,
                    reasons: reasons.clone(),
                });
                if !self.is_terminal() {
                    self.state = GuildRunState::Guarding;
                }
            }
            E::ApprovalRequested {
                approval_id,
                kind,
                summary,
                diff_meta,
            } => {
                if !self.cancelled && self.state != GuildRunState::Escalated {
                    self.pending_approval = Some(PendingApproval {
                        approval_id: approval_id.clone(),
                        session_id: self.session_id.clone(),
                        kind: *kind,
                        summary: summary.clone(),
                        diff_meta: diff_meta.clone(),
                        requested_at_utc: env.created_at.clone(),
                    });
                    self.state = GuildRunState::AwaitingApproval;
                }
            }
            E::ApprovalDecided {
                approval_id,
                decision,
                modified_content: _,
                note,
            } => {
                self.approval_history.push(ApprovalHistoryRecord {
                    seq: env.seq,
                    approval_id: approval_id.clone(),
                    decision: format!("{decision:?}").to_lowercase(),
                    note: note.clone(),
                });
                if self
                    .pending_approval
                    .as_ref()
                    .is_some_and(|p| p.approval_id == *approval_id)
                {
                    self.pending_approval = None;
                }
            }
            E::DeliverablesReady {
                filter_diff,
                upgrades,
                memory_note,
            } => {
                if filter_diff.is_some() {
                    self.filter_diff = filter_diff.clone();
                }
                self.upgrades = upgrades.clone();
                self.memory_note = memory_note.clone();
            }
            E::MissionCompleted {
                state,
                answer_summary,
                retries,
                cancelled,
            } => {
                self.retries = self.retries.max(*retries);
                if !answer_summary.is_empty() {
                    self.answer_summary = answer_summary.clone();
                } else if self.answer_summary.is_empty() && !self.streamed_text.is_empty() {
                    self.answer_summary = self.streamed_text.trim().to_string();
                }
                // Monotonic terminal invariants: Cancelled and Escalated cannot be silently overwritten to Approved.
                if *cancelled || *state == GuildRunState::Cancelled {
                    self.cancelled = true;
                    self.pending_approval = None;
                    self.state = GuildRunState::Cancelled;
                } else if !self.is_terminal() || self.state == GuildRunState::AwaitingApproval {
                    if *state == GuildRunState::Approved && self.cancelled {
                        self.state = GuildRunState::Cancelled;
                    } else if *state == GuildRunState::Approved && self.state == GuildRunState::Escalated {
                        self.state = GuildRunState::Escalated;
                    } else {
                        self.state = *state;
                        if matches!(
                            state,
                            GuildRunState::Approved | GuildRunState::Escalated | GuildRunState::Failed
                        ) {
                            self.pending_approval = None;
                        }
                    }
                }
            }
            E::MissionFailed { error } => {
                self.last_error = Some(error.clone());
                self.pending_approval = None;
                if !self.is_terminal() {
                    self.state = GuildRunState::Failed;
                }
            }
        }
    }

    pub fn is_terminal(&self) -> bool {
        matches!(
            self.state,
            GuildRunState::Approved
                | GuildRunState::Escalated
                | GuildRunState::Cancelled
                | GuildRunState::Failed
        )
    }

    pub fn parse_jsonl(raw: &str) -> Result<Vec<SessionEventEnvelope>, AtlasError> {
        let mut events = Vec::new();
        for (idx, line) in raw.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let env: SessionEventEnvelope = serde_json::from_str(trimmed).map_err(|e| {
                AtlasError::validation(format!("Invalid JSONL event on line {}: {e}", idx + 1))
            })?;
            events.push(env);
        }
        Ok(events)
    }
}
