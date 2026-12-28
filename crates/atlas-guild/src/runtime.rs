use std::sync::Arc;

use atlas_core::error::AtlasError;
use atlas_core::models::{
    AiProviderRecord, AtlasSessionEvent, CharacterProfile, ClientLogEvent, FilterDiff,
    GuildMissionResult, GuildRunState, MarketItem, UpgradeSuggestion,
};
use async_trait::async_trait;
use tokio::sync::mpsc;

/// Cooperative cancellation handle exposed by `AgentRuntime` without leaking `strands::CancelHandle`.
#[derive(Clone)]
pub struct MissionCancelToken {
    flag: Arc<std::sync::atomic::AtomicBool>,
    cancel_fn: Arc<std::sync::Mutex<Option<Box<dyn Fn(String) + Send + Sync>>>>,
}

impl Default for MissionCancelToken {
    fn default() -> Self {
        Self::new()
    }
}

impl MissionCancelToken {
    pub fn new() -> Self {
        Self {
            flag: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            cancel_fn: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    pub fn attach_callback(&self, cb: impl Fn(String) + Send + Sync + 'static) {
        let already_cancelled = self.is_cancelled();
        if let Ok(mut guard) = self.cancel_fn.lock() {
            if already_cancelled {
                cb("Misión cancelada por el usuario.".to_string());
            } else {
                *guard = Some(Box::new(cb));
            }
        }
    }

    pub fn cancel(&self, reason: impl Into<String>) {
        let msg = reason.into();
        self.flag.store(true, std::sync::atomic::Ordering::SeqCst);
        if let Ok(guard) = self.cancel_fn.lock() {
            if let Some(ref cb) = *guard {
                cb(msg);
            }
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.flag.load(std::sync::atomic::Ordering::SeqCst)
    }
}

/// Snapshot of read-only inputs passed to an `AgentRuntime` mission execution.
#[derive(Debug, Clone)]
pub struct GuildMissionRequest {
    pub session_id: String,
    pub prompt: String,
    pub simulate_flaw_first: bool,
    pub active_provider: Option<(AiProviderRecord, String)>,
    pub character: CharacterProfile,
    pub market: Vec<MarketItem>,
    pub events: Vec<ClientLogEvent>,
    pub filter_target: std::path::PathBuf,
    pub staging_dir: std::path::PathBuf,
}

#[derive(Debug, Clone)]
pub struct GuildRuntimeOutcome {
    pub result: GuildMissionResult,
    pub staged_diff: Option<FilterDiff>,
    pub upgrades: Vec<UpgradeSuggestion>,
    pub final_state: GuildRunState,
    pub cancelled: bool,
}

/// Anti-Corruption Layer for El Gremio agent execution.
/// Neither `atlas-core`, `atlas-service`, `atlas-preview`, `src-tauri`, nor the UI depend on `strands`.
#[async_trait]
pub trait AgentRuntime: Send + Sync {
    async fn run_mission_stream(
        &self,
        request: GuildMissionRequest,
        cancel: MissionCancelToken,
        event_tx: mpsc::Sender<AtlasSessionEvent>,
    ) -> Result<GuildRuntimeOutcome, AtlasError>;
}
