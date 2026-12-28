use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum PriceState {
    Fresh,
    Stale,
    LowLiquidity,
    Null,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TriplePrice {
    pub exalted: Option<f64>,
    pub chaos: Option<f64>,
    pub divine: Option<f64>,
    pub state: PriceState,
    pub sample_size: u32,
    pub age_minutes: Option<u32>,
    pub source: String,
}

impl TriplePrice {
    pub fn unavailable(source: impl Into<String>) -> Self {
        Self {
            exalted: None,
            chaos: None,
            divine: None,
            state: PriceState::Null,
            sample_size: 0,
            age_minutes: None,
            source: source.into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CurrencyRates {
    pub league: String,
    pub divine_in_exalted: Option<f64>,
    pub chaos_in_exalted: Option<f64>,
    pub divine_in_chaos: Option<f64>,
    pub state: PriceState,
    pub timestamp_utc: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MarketItem {
    pub id: String,
    pub name: String,
    pub category: String,
    pub ilvl: u16,
    pub rarity: String,
    pub price: TriplePrice,
    pub change_24h_pct: Option<f64>,
    pub trade2_query_url: String,
    pub affixes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeMachinePoint {
    pub timestamp: String,
    pub median_exalted: Option<f64>,
    pub mad_exalted: Option<f64>,
    pub sample_size: u32,
    pub state: PriceState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArbitrageRoute {
    pub id: String,
    pub path: String,
    pub net_profit_pct: Option<f64>,
    pub gold_fee: u32,
    pub slippage_pct: f64,
    pub opportunity_score: Option<u8>,
    pub leg_states: Vec<PriceState>,
    pub excluded_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalAuditSummary {
    pub total_signals: u32,
    pub win_rate_pct: f64,
    pub median_return_pct: f64,
    pub null_unverifiable_pct: f64,
    pub recent_logs: Vec<SignalAuditEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignalAuditEntry {
    pub id: String,
    pub route: String,
    pub t0_score: u8,
    pub outcome_t4h: String,
    pub realized_pct: Option<f64>,
    pub state: PriceState,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum BreakerState {
    Closed,
    Open,
    HalfOpen,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceHealth {
    pub source: String,
    pub breaker: BreakerState,
    pub effective_cap_80pct: u32,
    pub reported_limit: u32,
    pub available_tokens: f64,
    pub latency_ms: Option<u32>,
    pub freshness: PriceState,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterSlot {
    pub slot: String,
    pub item_name: String,
    pub rarity: String,
    pub ilvl: u16,
    pub stats_summary: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CharacterSourceOrigin {
    Pob2,
    ClientLog,
    Clipboard,
    Oauth,
    Manual,
    Unconfigured,
    Seed,
}

impl CharacterSourceOrigin {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Pob2 => "pob2",
            Self::ClientLog => "client_log",
            Self::Clipboard => "clipboard",
            Self::Oauth => "oauth",
            Self::Manual => "manual",
            Self::Unconfigured => "unconfigured",
            Self::Seed => "seed",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "pob2" => Self::Pob2,
            "client_log" => Self::ClientLog,
            "clipboard" => Self::Clipboard,
            "oauth" => Self::Oauth,
            "manual" => Self::Manual,
            "seed" => Self::Seed,
            _ => Self::Unconfigured,
        }
    }
}

fn default_source_origin() -> CharacterSourceOrigin {
    CharacterSourceOrigin::Unconfigured
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterProfile {
    pub name: String,
    pub class_name: String,
    pub ascendancy: String,
    #[serde(default)]
    pub level: Option<u16>,
    pub league: String,
    pub area_tier: String,
    #[serde(default)]
    pub life: Option<u32>,
    #[serde(default)]
    pub energy_shield: Option<u32>,
    #[serde(default)]
    pub spirit_used: Option<u16>,
    #[serde(default)]
    pub spirit_max: Option<u16>,
    #[serde(default)]
    pub res_fire: Option<i16>,
    #[serde(default)]
    pub res_cold: Option<i16>,
    #[serde(default)]
    pub res_lightning: Option<i16>,
    #[serde(default)]
    pub res_chaos: Option<i16>,
    pub budget_exalted: f64,
    pub budget_divine: f64,
    #[serde(default)]
    pub slots: Vec<CharacterSlot>,
    #[serde(default = "default_source_origin")]
    pub source_origin: CharacterSourceOrigin,
    #[serde(default)]
    pub gems: Vec<String>,
    #[serde(default)]
    pub passive_nodes_count: Option<u16>,
    #[serde(default)]
    pub updated_at_utc: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuildRole {
    Estratega,
    Explorador,
    Mago,
    Herrero,
    Guardian,
    Escriba,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum GuildRunState {
    Pending,
    Exploring,
    Reasoning,
    Forging,
    Guarding,
    AwaitingApproval,
    Approved,
    Escalated,
    Cancelled,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalKind {
    FilterApply,
    SensitiveAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    Allow,
    Deny,
    Modify,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalDiffMeta {
    pub target_path: String,
    pub staged_path: String,
    pub affected_rules: u32,
    pub added_lines: usize,
    pub removed_lines: usize,
    pub null_preserved_lines: usize,
    pub syntax_errors: Vec<String>,
    pub shadowed_warnings: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingApproval {
    pub approval_id: String,
    pub session_id: String,
    pub kind: ApprovalKind,
    pub summary: String,
    pub diff_meta: ApprovalDiffMeta,
    pub requested_at_utc: String,
}

/// Domain-owned event-sourced session event (zero `strands` SDK types leak here).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum AtlasSessionEvent {
    MissionStarted {
        session_id: String,
        prompt: String,
        provider_name: String,
        model: String,
        #[serde(default)]
        specialist_hint: Option<String>,
    },
    StepRecorded {
        step: CouncilStep,
        #[serde(default)]
        presentation_meta: serde_json::Value,
    },
    SpecialistDelegated {
        from: String,
        to: String,
        hop: u8,
        reason: String,
    },
    TokenDelta {
        text: String,
    },
    GuardianVeto {
        attempt: u8,
        max_retries: u8,
        reasons: Vec<String>,
    },
    ApprovalRequested {
        approval_id: String,
        kind: ApprovalKind,
        summary: String,
        diff_meta: ApprovalDiffMeta,
    },
    ApprovalDecided {
        approval_id: String,
        decision: ApprovalDecision,
        #[serde(default)]
        modified_content: Option<String>,
        note: String,
    },
    DeliverablesReady {
        filter_diff: Option<FilterDiff>,
        upgrades: Vec<UpgradeSuggestion>,
        memory_note: String,
    },
    MissionCompleted {
        state: GuildRunState,
        answer_summary: String,
        retries: u8,
        cancelled: bool,
    },
    MissionFailed {
        error: crate::error::AtlasError,
    },
}

impl AtlasSessionEvent {
    pub fn kind_name(&self) -> &'static str {
        match self {
            Self::MissionStarted { .. } => "mission_started",
            Self::StepRecorded { .. } => "step_recorded",
            Self::SpecialistDelegated { .. } => "specialist_delegated",
            Self::TokenDelta { .. } => "token_delta",
            Self::GuardianVeto { .. } => "guardian_veto",
            Self::ApprovalRequested { .. } => "approval_requested",
            Self::ApprovalDecided { .. } => "approval_decided",
            Self::DeliverablesReady { .. } => "deliverables_ready",
            Self::MissionCompleted { .. } => "mission_completed",
            Self::MissionFailed { .. } => "mission_failed",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionEventEnvelope {
    pub session_id: String,
    pub seq: i64,
    pub kind: String,
    pub event: AtlasSessionEvent,
    #[serde(default)]
    pub ignorable: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloseGuardStatus {
    pub should_warn: bool,
    pub active_mission: bool,
    pub pending_approval: bool,
    pub unapplied_filter_diff: bool,
    pub reason: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CouncilStep {
    pub step_index: u32,
    pub role: GuildRole,
    pub action: String,
    pub privilege: String,
    pub data_status: PriceState,
    pub summary: String,
    pub vetoed: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FilterDiff {
    pub target_path: String,
    pub staged_path: String,
    pub backup_path: Option<String>,
    pub stage_state: FilterStageState,
    pub affected_rules: u32,
    pub syntax_errors: Vec<String>,
    pub shadowed_warnings: Vec<String>,
    pub diff_lines: Vec<DiffLine>,
    pub staged_content: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum FilterStageState {
    Unstaged,
    StagedValid,
    StagedInvalid,
    AppliedWithBak,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiffLine {
    pub kind: String, // "add" | "del" | "ctx" | "null"
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpgradeSuggestion {
    pub slot: String,
    pub target_item: String,
    pub reason: String,
    pub est_exalted: Option<f64>,
    pub price_state: PriceState,
    pub trade2_url: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderLocality {
    Local,
    Cloud,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProviderApiFormat {
    OpenAi,
    Anthropic,
}

fn default_api_format() -> ProviderApiFormat {
    ProviderApiFormat::OpenAi
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderRecord {
    pub id: String,
    pub name: String,
    pub locality: ProviderLocality,
    #[serde(default = "default_api_format")]
    pub api_format: ProviderApiFormat,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    pub models: Vec<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderView {
    pub id: String,
    pub name: String,
    pub locality: ProviderLocality,
    pub api_format: ProviderApiFormat,
    pub base_url: String,
    pub has_api_key: bool,
    pub api_key_hint: String,
    pub models: Vec<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AiProviderUpsert {
    pub id: Option<String>,
    pub name: String,
    pub locality: ProviderLocality,
    #[serde(default = "default_api_format")]
    pub api_format: ProviderApiFormat,
    pub base_url: String,
    pub api_key: Option<String>,
    #[serde(default)]
    pub clear_api_key: bool,
    pub models: Vec<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderProbeRequest {
    pub provider_id: Option<String>,
    pub locality: Option<ProviderLocality>,
    pub api_format: Option<ProviderApiFormat>,
    pub base_url: Option<String>,
    pub api_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderProbeResult {
    pub ok: bool,
    pub message: String,
    pub discovered_models: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GuildMissionResult {
    pub mission_id: String,
    pub prompt: String,
    pub llm_mode: String,
    pub llm_endpoint: String,
    #[serde(default)]
    pub llm_provider_name: String,
    #[serde(default)]
    pub llm_model: String,
    pub state: GuildRunState,
    pub retries: u8,
    pub max_retries: u8,
    pub answer_summary: String,
    pub steps: Vec<CouncilStep>,
    pub filter_diff: Option<FilterDiff>,
    pub upgrades: Vec<UpgradeSuggestion>,
    pub memory_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClientLogEvent {
    pub timestamp: String,
    pub kind: String,
    pub zone: String,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PlatformCapabilities {
    pub os: String,
    pub win32_noactivate_supported: bool,
    pub wgc_ocr_supported: bool,
    pub mode_a_rule: String,
    pub ggg_tos_note: String,
    pub mode_b_strict_hotkey: bool,
    pub mode_b_hotkey: String,
    pub mode_b_capture_rule: String,
    pub last_mode_b_capture_utc: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModeBCaptureAck {
    pub allowed: bool,
    pub captured_at_utc: Option<String>,
    pub strict_hotkey: bool,
    pub wgc_ocr_supported: bool,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreditAccountCache {
    pub balance_credits: Option<i64>,
    pub tier: String,
    pub billing_mode: String,
    pub last_synced_utc: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClerkSessionView {
    pub authenticated: bool,
    pub clerk_user_id: Option<String>,
    pub display_name: Option<String>,
    pub provider_label: Option<String>,
    pub access_expires_at_utc: Option<String>,
    pub vault_backend: String,
    pub gateway_base_url: String,
    pub pending_login_url: Option<String>,
    pub redirect_uri: Option<String>,
    pub credit_cache: CreditAccountCache,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GggOAuthConfigView {
    pub client_id: String,
    pub contact_email: String,
    pub scopes: Vec<String>,
    pub user_agent_preview: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GggOAuthStatusView {
    pub feature_enabled: bool,
    pub authenticated: bool,
    pub account_name: Option<String>,
    pub realm: String,
    pub scopes: Vec<String>,
    pub access_expires_at_utc: Option<String>,
    pub refresh_expires_at_utc: Option<String>,
    pub vault_backend: String,
    pub pending_authorize_url: Option<String>,
    pub ephemeral_redirect_uri: Option<String>,
    pub config: GggOAuthConfigView,
    pub ggg_disclaimer: String,
    pub status_note: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthOverviewSnapshot {
    pub poesessid_forbidden: bool,
    pub zero_config_active: bool,
    pub clerk: ClerkSessionView,
    pub ggg_oauth: GggOAuthStatusView,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SkillEntry {
    pub id: String,
    pub name: String,
    pub version: String,
    pub model_profile: String,
    pub max_steps: u8,
    pub allowed_tools: Vec<String>,
    pub sha256: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LibraryRuleDto {
    pub domain: String,
    pub rule: String,
    pub verified: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SetupConfig {
    pub completed: bool,
    pub poe2_install_path: String,
    pub client_txt_path: String,
    pub filter_path: String,
    pub league: String,
    pub client_txt_exists: bool,
    pub install_path_exists: bool,
    pub filter_path_exists: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DetectedPaths {
    pub poe2_install_path: Option<String>,
    pub client_txt_path: Option<String>,
    pub filter_path: Option<String>,
    pub checked_locations: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterProfileUpdate {
    pub name: String,
    pub class_name: String,
    pub ascendancy: String,
    #[serde(default)]
    pub level: Option<u16>,
    pub league: String,
    pub area_tier: String,
    #[serde(default)]
    pub life: Option<u32>,
    #[serde(default)]
    pub energy_shield: Option<u32>,
    #[serde(default)]
    pub spirit_used: Option<u16>,
    #[serde(default)]
    pub spirit_max: Option<u16>,
    #[serde(default)]
    pub res_fire: Option<i16>,
    #[serde(default)]
    pub res_cold: Option<i16>,
    #[serde(default)]
    pub res_lightning: Option<i16>,
    #[serde(default)]
    pub res_chaos: Option<i16>,
    pub budget_exalted: f64,
    pub budget_divine: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CharacterImportMeta {
    #[serde(default)]
    pub source_origin: Option<CharacterSourceOrigin>,
    #[serde(default)]
    pub slots: Option<Vec<CharacterSlot>>,
    #[serde(default)]
    pub gems: Option<Vec<String>>,
    #[serde(default)]
    pub passive_nodes_count: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveSetupRequest {
    pub poe2_install_path: String,
    pub client_txt_path: String,
    pub filter_path: String,
    pub league: String,
    #[serde(default)]
    pub character: Option<CharacterProfileUpdate>,
    #[serde(default)]
    pub character_meta: Option<CharacterImportMeta>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceSnapshot {
    pub league: String,
    pub setup: SetupConfig,
    pub llm_mode: String,
    pub active_provider_id: String,
    pub active_model: String,
    pub providers: Vec<AiProviderView>,
    pub rates: CurrencyRates,
    pub character: CharacterProfile,
    pub market_items: Vec<MarketItem>,
    pub source_health: Vec<SourceHealth>,
    pub time_machine: Vec<TimeMachinePoint>,
    pub arbitrage_routes: Vec<ArbitrageRoute>,
    pub signal_audit: SignalAuditSummary,
    pub client_events: Vec<ClientLogEvent>,
    pub skills: Vec<SkillEntry>,
    pub platform: PlatformCapabilities,
    pub auth: AuthOverviewSnapshot,
    pub last_mission: Option<GuildMissionResult>,
    pub filter_preview: FilterDiff,
    #[serde(default)]
    pub active_session_id: Option<String>,
    #[serde(default)]
    pub pending_approval: Option<PendingApproval>,
}
