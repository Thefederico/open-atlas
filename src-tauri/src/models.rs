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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CharacterProfile {
    pub name: String,
    pub class_name: String,
    pub ascendancy: String,
    pub level: u16,
    pub league: String,
    pub area_tier: String,
    pub life: u32,
    pub energy_shield: u32,
    pub spirit_used: u16,
    pub spirit_max: u16,
    pub res_fire: i16,
    pub res_cold: i16,
    pub res_lightning: i16,
    pub res_chaos: i16,
    pub budget_exalted: f64,
    pub budget_divine: f64,
    pub slots: Vec<CharacterSlot>,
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
    Approved,
    Escalated,
    Failed,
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
pub struct WorkspaceSnapshot {
    pub league: String,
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
    pub last_mission: Option<GuildMissionResult>,
    pub filter_preview: FilterDiff,
}
