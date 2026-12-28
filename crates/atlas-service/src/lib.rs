use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use atlas_auth::{
    build_ggg_user_agent, default_secret_vault, validate_ggg_scopes, ClerkAuthState, GggOAuthState,
    SecretVault, GGG_ALLOWED_SCOPES, GGG_APP_VERSION, GGG_DISCLAIMER, GGG_REALM,
};
use atlas_core::error::AtlasError;
use atlas_core::knowledge::poe2_verified_facts;
use atlas_core::models::{
    AiProviderUpsert, ApprovalDecision, ApprovalDiffMeta, ApprovalKind, AtlasSessionEvent,
    AuthOverviewSnapshot, CharacterProfile, CharacterProfileUpdate, ClerkSessionView,
    CloseGuardStatus, DetectedPaths, DiffLine, FilterDiff, FilterStageState, GggOAuthConfigView,
    GggOAuthStatusView, GuildMissionResult, GuildRunState, LibraryRuleDto, ModeBCaptureAck,
    PendingApproval, PriceState, ProviderApiFormat, ProviderLocality, ProviderProbeRequest,
    ProviderProbeResult, SaveSetupRequest, SessionEventEnvelope, TimeMachinePoint,
    WorkspaceSnapshot,
};
use atlas_core::platform::{
    apply_staged_filter_atomic, detect_capabilities_with_mode_b, enforce_mode_b_capture_policy,
    stage_filter_proposal, validate_poe2_filter,
};
use atlas_core::security::{assert_no_poesessid, same_url_origin};
use atlas_core::MissionProjection;
use atlas_guild::{
    audit_text_output, guardian_audit, probe_ai_provider_endpoint, tool_character_gap_analyzer,
    tool_trade2_link_builder, AgentRuntime, GuildMissionRequest, MissionCancelToken,
    StrandsRuntime,
};
use atlas_ingest::{
    decode_pob2_xml, fetch_live_poe2_economy, parse_clipboard_item_or_stats, parse_pob2_xml,
    probe_live_currency_feed, TokenBucket,
};
use atlas_storage::{locality_str, AtlasDb, StorageHandle};
use chrono::Utc;
use tokio::sync::{broadcast, mpsc};

/// Single unified facade consumed by BOTH `src-tauri` IPC commands and `crates/atlas-preview` Axum routes.
pub struct AtlasService {
    pub storage: StorageHandle,
    pub workspace_dir: PathBuf,
    pub filter_target: Mutex<PathBuf>,
    pub staging_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub ggg_bucket: Mutex<TokenBucket>,
    pub eco_bucket: Mutex<TokenBucket>,
    pub last_bucket_tick: Mutex<Instant>,
    pub last_mission: Mutex<Option<GuildMissionResult>>,
    pub staged_diff: Mutex<FilterDiff>,
    pub vault: Arc<dyn SecretVault>,
    pub runtime: Arc<dyn AgentRuntime>,
    pub clerk_auth: Mutex<ClerkAuthState>,
    pub ggg_oauth: Mutex<GggOAuthState>,
    pub last_mode_b_capture_utc: Mutex<Option<String>>,
    pub event_tx: broadcast::Sender<SessionEventEnvelope>,
    pub active_cancels: Arc<Mutex<HashMap<String, MissionCancelToken>>>,
    pub pending_approvals: Mutex<HashMap<String, (PendingApproval, FilterDiff)>>,
    pub active_session_id: Mutex<Option<String>>,
    pub force_close_confirmed: Mutex<bool>,
}

fn resolve_filter_target(base_dir: &PathBuf, saved_filter_path: &str) -> PathBuf {
    if let Some(env_path) = std::env::var_os("OPEN_ATLAS_FILTER_PATH") {
        let p = PathBuf::from(env_path);
        if !p.as_os_str().is_empty() {
            return p;
        }
    }
    let saved = saved_filter_path.trim();
    if !saved.is_empty() {
        return PathBuf::from(saved);
    }
    if cfg!(not(test)) && !base_dir.starts_with(std::env::temp_dir()) {
        if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
            let poe2_docs = PathBuf::from(home)
                .join("Documents")
                .join("My Games")
                .join("Path of Exile 2");
            if poe2_docs.is_dir() {
                return poe2_docs.join("OpenAtlas.filter");
            }
        }
    }
    base_dir.join("filters").join("OpenAtlas.filter")
}

fn empty_filter_diff(
    target_path: &PathBuf,
    staging_dir: &PathBuf,
    backup_dir: &PathBuf,
) -> FilterDiff {
    let existing = if target_path.is_file() {
        std::fs::read_to_string(target_path).unwrap_or_default()
    } else {
        String::new()
    };
    let diff_lines = existing
        .lines()
        .take(200)
        .map(|line| DiffLine {
            kind: "ctx".to_string(),
            text: format!("  {line}"),
        })
        .collect();
    FilterDiff {
        target_path: target_path.display().to_string(),
        staged_path: staging_dir.join("candidate.filter").display().to_string(),
        backup_path: find_latest_backup(backup_dir).map(|p| p.display().to_string()),
        stage_state: FilterStageState::Unstaged,
        affected_rules: 0,
        syntax_errors: vec![],
        shadowed_warnings: vec![],
        diff_lines,
        staged_content: existing,
    }
}

pub fn compute_approval_diff_meta(diff: &FilterDiff) -> ApprovalDiffMeta {
    let added_lines = diff.diff_lines.iter().filter(|l| l.kind == "add").count();
    let removed_lines = diff.diff_lines.iter().filter(|l| l.kind == "del").count();
    let null_preserved_lines = diff.diff_lines.iter().filter(|l| l.kind == "null").count();
    ApprovalDiffMeta {
        target_path: diff.target_path.clone(),
        staged_path: diff.staged_path.clone(),
        affected_rules: diff.affected_rules,
        added_lines,
        removed_lines,
        null_preserved_lines,
        syntax_errors: diff.syntax_errors.clone(),
        shadowed_warnings: diff.shadowed_warnings.clone(),
    }
}

pub fn detect_poe2_install_paths(base_dir: &PathBuf) -> DetectedPaths {
    let mut install_candidates: Vec<PathBuf> = Vec::new();
    let mut checked: Vec<String> = Vec::new();

    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let h = PathBuf::from(home);
        #[cfg(target_os = "macos")]
        {
            install_candidates.push(
                h.join("Library")
                    .join("Application Support")
                    .join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("Path of Exile 2"),
            );
            install_candidates.push(PathBuf::from("/Applications/Path of Exile 2.app"));
        }
        #[cfg(target_os = "linux")]
        {
            install_candidates.push(
                h.join(".steam")
                    .join("steam")
                    .join("steamapps")
                    .join("common")
                    .join("Path of Exile 2"),
            );
            install_candidates.push(
                h.join(".local")
                    .join("share")
                    .join("Steam")
                    .join("steamapps")
                    .join("common")
                    .join("Path of Exile 2"),
            );
        }
        let docs_poe2 = h.join("Documents").join("My Games").join("Path of Exile 2");
        checked.push(docs_poe2.display().to_string());
    }

    #[cfg(target_os = "windows")]
    {
        for p in [
            r"C:\Program Files (x86)\Steam\steamapps\common\Path of Exile 2",
            r"C:\Program Files\Grinding Gear Games\Path of Exile 2",
            r"D:\SteamLibrary\steamapps\common\Path of Exile 2",
        ] {
            install_candidates.push(PathBuf::from(p));
        }
    }

    let mut found_install: Option<String> = None;
    let mut found_client_txt: Option<String> = None;
    for cand in install_candidates {
        checked.push(cand.display().to_string());
        if cand.exists() {
            if found_install.is_none() {
                found_install = Some(cand.display().to_string());
            }
            for log_rel in ["logs/Client.txt", "Contents/Resources/logs/Client.txt"] {
                let log_path = cand.join(log_rel);
                if log_path.is_file() && found_client_txt.is_none() {
                    found_client_txt = Some(log_path.display().to_string());
                }
            }
        }
    }

    let mut found_filter: Option<String> = None;
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")) {
        let docs_poe2 = PathBuf::from(home)
            .join("Documents")
            .join("My Games")
            .join("Path of Exile 2");
        if docs_poe2.is_dir() {
            found_filter = Some(docs_poe2.join("OpenAtlas.filter").display().to_string());
        }
    }
    if found_filter.is_none() {
        found_filter = Some(
            base_dir
                .join("filters")
                .join("OpenAtlas.filter")
                .display()
                .to_string(),
        );
    }

    DetectedPaths {
        poe2_install_path: found_install,
        client_txt_path: found_client_txt,
        filter_path: found_filter,
        checked_locations: checked,
    }
}

fn find_latest_backup(backup_dir: &PathBuf) -> Option<PathBuf> {
    let entries = std::fs::read_dir(backup_dir).ok()?;
    let mut baks: Vec<PathBuf> = entries
        .filter_map(|e| e.ok().map(|x| x.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("bak"))
        .collect();
    baks.sort();
    baks.pop()
}

fn new_id(prefix: &str) -> String {
    let ms = Utc::now().timestamp_nanos_opt().unwrap_or_else(|| Utc::now().timestamp_millis());
    format!("{prefix}-{ms:x}")
}

impl AtlasService {
    pub fn initialize(base_dir: PathBuf) -> Result<Self, AtlasError> {
        let vault: Arc<dyn SecretVault> = if cfg!(test)
            || std::env::var("OPEN_ATLAS_VAULT_MODE")
                .map(|v| v.eq_ignore_ascii_case("memory"))
                .unwrap_or(false)
        {
            Arc::new(atlas_auth::InMemoryVault::new())
        } else {
            default_secret_vault()
        };
        let runtime: Arc<dyn AgentRuntime> = Arc::new(StrandsRuntime::new(Arc::clone(&vault)));
        Self::initialize_with_deps(base_dir, vault, runtime)
    }

    pub fn initialize_with_deps(
        base_dir: PathBuf,
        vault: Arc<dyn SecretVault>,
        runtime: Arc<dyn AgentRuntime>,
    ) -> Result<Self, AtlasError> {
        let db_path = base_dir.join("open_atlas.sqlite");
        let storage = StorageHandle::open(&db_path)?;

        // Automatically migrate legacy plaintext BYOK `api_key` values from SQLite into SecretVault.
        let vault_for_mig = Arc::clone(&vault);
        storage.write_blocking(move |db| {
            let _ = db.migrate_legacy_provider_keys_to_vault(vault_for_mig.as_ref());
        })?;

        let (saved_filter_path, source_health, last_mission, latest_session_id) =
            storage.read_blocking(|db| {
                (
                    db.get_config("filter_path", ""),
                    db.get_source_health(),
                    db.get_last_mission(),
                    db.get_latest_session_id(),
                )
            })?;

        let filter_target = resolve_filter_target(&base_dir, &saved_filter_path);
        let staging_dir = base_dir.join("staging");
        let backup_dir = base_dir.join("backups");

        let mut initial_bucket = TokenBucket::new("GGG Currency Exchange", 30);
        if let Some(saved) = source_health
            .iter()
            .find(|s| s.source == "GGG Currency Exchange")
        {
            initial_bucket.reported_limit = saved.reported_limit.max(1);
            initial_bucket.effective_cap = saved.effective_cap_80pct.max(1);
            initial_bucket.tokens = saved.available_tokens.min(initial_bucket.effective_cap as f64);
            initial_bucket.breaker = saved.breaker;
        }

        let mut eco_bucket = TokenBucket::new("poe.ninja (PoE 2)", 60);
        if let Some(saved) = source_health
            .iter()
            .find(|s| s.source == "poe.ninja (PoE 2)")
        {
            eco_bucket.reported_limit = saved.reported_limit.max(1);
            eco_bucket.effective_cap = saved.effective_cap_80pct.max(1);
            eco_bucket.tokens = saved.available_tokens.min(eco_bucket.effective_cap as f64);
            eco_bucket.breaker = saved.breaker;
        }

        if !filter_target.exists() && filter_target.starts_with(&base_dir) {
            if let Some(p) = filter_target.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let baseline =
                "# Open Atlas baseline PoE 2 filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
            let _ = std::fs::write(&filter_target, baseline);
        }

        let mut initial_diff = match last_mission.as_ref().and_then(|m| m.filter_diff.clone()) {
            Some(d) => d,
            None => empty_filter_diff(&filter_target, &staging_dir, &backup_dir),
        };
        if initial_diff.backup_path.is_none() {
            if let Some(latest_bak) = find_latest_backup(&backup_dir) {
                initial_diff.backup_path = Some(latest_bak.display().to_string());
            }
        }
        if initial_diff.stage_state == FilterStageState::StagedValid {
            if let Ok(disk_content) = std::fs::read_to_string(&filter_target) {
                if disk_content.trim() == initial_diff.staged_content.trim() {
                    initial_diff.stage_state = if initial_diff.backup_path.is_some() {
                        FilterStageState::AppliedWithBak
                    } else {
                        FilterStageState::Unstaged
                    };
                }
            }
        }

        // Restore any unresolved HITL approval from the latest event-sourced session.
        let restored_approval = if let Some(ref sid) = latest_session_id {
            let sid_c = sid.clone();
            storage
                .read_blocking(move |db| db.get_session_events(&sid_c, 0).ok())
                .ok()
                .flatten()
                .and_then(|evs| MissionProjection::from_events(&evs).pending_approval)
        } else {
            None
        };

        let mut restored_approvals = HashMap::new();
        if let Some(approval) = restored_approval {
            restored_approvals.insert(approval.approval_id.clone(), (approval, initial_diff.clone()));
        }

        let (event_tx, _) = broadcast::channel(512);

        Ok(Self {
            storage,
            workspace_dir: base_dir,
            filter_target: Mutex::new(filter_target),
            staging_dir,
            backup_dir,
            ggg_bucket: Mutex::new(initial_bucket),
            eco_bucket: Mutex::new(eco_bucket),
            last_bucket_tick: Mutex::new(Instant::now()),
            last_mission: Mutex::new(last_mission),
            staged_diff: Mutex::new(initial_diff),
            vault,
            runtime,
            clerk_auth: Mutex::new(ClerkAuthState::new()),
            ggg_oauth: Mutex::new(GggOAuthState::new()),
            last_mode_b_capture_utc: Mutex::new(None),
            event_tx,
            active_cancels: Arc::new(Mutex::new(HashMap::new())),
            pending_approvals: Mutex::new(restored_approvals),
            active_session_id: Mutex::new(latest_session_id),
            force_close_confirmed: Mutex::new(false),
        })
    }

    pub fn subscribe_events(&self) -> broadcast::Receiver<SessionEventEnvelope> {
        self.event_tx.subscribe()
    }

    pub fn filter_target_path(&self) -> PathBuf {
        self.filter_target.lock().expect("filter_target lock").clone()
    }

    pub fn detect_poe2_paths(&self) -> DetectedPaths {
        detect_poe2_install_paths(&self.workspace_dir)
    }

    pub fn get_time_machine(&self, item_id: &str) -> Vec<TimeMachinePoint> {
        let id = item_id.to_string();
        self.storage
            .read_blocking(move |db| db.get_time_machine(&id))
            .unwrap_or_default()
    }

    pub fn save_setup_config(&self, req: SaveSetupRequest) -> Result<WorkspaceSnapshot, AtlasError> {
        let base_dir = self.workspace_dir.clone();
        let (new_filter_path, updated_char, market_items) = self.storage.write_blocking(move |db| {
            let updated = db.save_setup_config_atomic(&req)?;
            let saved_filter = db.get_config("filter_path", "");
            let market = db.get_market_items();
            Ok::<_, String>((resolve_filter_target(&base_dir, &saved_filter), updated, market))
        })??;

        if let Some(ref updated) = updated_char {
            self.recompute_mission_for_character(updated, &market_items);
        }
        let old_target = self.filter_target_path();
        if new_filter_path != old_target {
            *self.filter_target.lock().expect("filter_target lock") = new_filter_path.clone();
            let refreshed = empty_filter_diff(&new_filter_path, &self.staging_dir, &self.backup_dir);
            *self.staged_diff.lock().expect("diff lock") = refreshed;
        }
        Ok(self.snapshot())
    }

    pub fn update_character_full(
        &self,
        input: CharacterProfileUpdate,
    ) -> Result<WorkspaceSnapshot, AtlasError> {
        let (updated, market_items) = self.storage.write_blocking(move |db| {
            let updated = db.save_manual_character_update(&input)?;
            let market = db.get_market_items();
            Ok::<_, String>((updated, market))
        })??;
        self.recompute_mission_for_character(&updated, &market_items);
        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> WorkspaceSnapshot {
        let filter_target = self.filter_target_path();
        let vault = Arc::clone(&self.vault);
        let data = self
            .storage
            .read_blocking(move |db| {
                let setup = db.get_setup_config(&filter_target);
                let (active_provider_id, active_model) = db.get_active_model_selection();
                let providers = db.get_ai_provider_views_with_vault(vault.as_ref());
                let llm_mode = providers
                    .iter()
                    .find(|p| p.id == active_provider_id)
                    .map(|p| locality_str(p.locality).to_string())
                    .unwrap_or_else(|| db.get_config("llm_mode", "local"));
                let mode_b_strict = db.get_config("mode_b_strict_hotkey", "true") != "false";
                let mode_b_hotkey = db.get_config("mode_b_hotkey", "Ctrl+Shift+D");
                (
                    setup,
                    active_provider_id,
                    active_model,
                    providers,
                    llm_mode,
                    mode_b_strict,
                    mode_b_hotkey,
                    db.get_rates(),
                    db.get_character(),
                    db.get_market_items(),
                    db.get_source_health(),
                    db.get_time_machine("divine_orb"),
                    db.get_arbitrage_routes(),
                    db.get_signal_audit(),
                    db.get_client_events(),
                    db.get_skills(),
                )
            })
            .expect("snapshot read");

        let (
            setup,
            active_provider_id,
            active_model,
            providers,
            llm_mode,
            mode_b_strict,
            mode_b_hotkey,
            rates,
            character,
            market_items,
            source_health,
            time_machine,
            arbitrage_routes,
            signal_audit,
            client_events,
            skills,
        ) = data;

        let last_capture = self.last_mode_b_capture_utc.lock().expect("capture lock").clone();
        let platform = detect_capabilities_with_mode_b(mode_b_strict, &mode_b_hotkey, last_capture);
        let auth = self.auth_overview();
        let last_mission = self.last_mission.lock().expect("mission lock").clone();
        let filter_preview = self.staged_diff.lock().expect("diff lock").clone();
        let active_session_id = self.active_session_id.lock().expect("sid lock").clone();
        let pending_approval = self
            .pending_approvals
            .lock()
            .expect("approval lock")
            .values()
            .max_by(|a, b| a.0.requested_at_utc.cmp(&b.0.requested_at_utc))
            .map(|(p, _)| p.clone());

        WorkspaceSnapshot {
            league: setup.league.clone(),
            setup,
            llm_mode,
            active_provider_id,
            active_model,
            providers,
            rates,
            character,
            market_items,
            source_health,
            time_machine,
            arbitrage_routes,
            signal_audit,
            client_events,
            skills,
            platform,
            auth,
            last_mission,
            filter_preview,
            active_session_id,
            pending_approval,
        }
    }

    pub fn select_active_model(
        &self,
        provider_id: &str,
        model: &str,
    ) -> Result<WorkspaceSnapshot, AtlasError> {
        let pid = provider_id.to_string();
        let mdl = model.to_string();
        self.storage
            .write_blocking(move |db| db.set_active_model_selection(&pid, &mdl))??;
        Ok(self.snapshot())
    }

    pub fn upsert_ai_provider(&self, input: AiProviderUpsert) -> Result<WorkspaceSnapshot, AtlasError> {
        let vault = Arc::clone(&self.vault);
        self.storage
            .write_blocking(move |db| db.upsert_ai_provider_with_vault(vault.as_ref(), input))??;
        Ok(self.snapshot())
    }

    pub fn delete_ai_provider(&self, provider_id: &str) -> Result<WorkspaceSnapshot, AtlasError> {
        let vault = Arc::clone(&self.vault);
        let pid = provider_id.to_string();
        self.storage
            .write_blocking(move |db| db.delete_ai_provider_with_vault(vault.as_ref(), &pid))??;
        Ok(self.snapshot())
    }

    pub fn probe_ai_provider(&self, req: ProviderProbeRequest) -> ProviderProbeResult {
        let vault = Arc::clone(&self.vault);
        let stored = req.provider_id.clone().and_then(|pid| {
            self.storage
                .read_blocking(move |db| {
                    let meta = db.get_ai_providers().into_iter().find(|p| p.id == pid)?;
                    let secret = db.resolve_provider_api_key(vault.as_ref(), &pid).unwrap_or_default();
                    Some((meta, secret))
                })
                .ok()
                .flatten()
        });

        let base_url = req
            .base_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| stored.as_ref().map(|(p, _)| p.base_url.clone()))
            .unwrap_or_default();
        let locality = req
            .locality
            .or_else(|| stored.as_ref().map(|(p, _)| p.locality))
            .unwrap_or(ProviderLocality::Local);
        let api_format = req
            .api_format
            .or_else(|| stored.as_ref().map(|(p, _)| p.api_format))
            .unwrap_or(ProviderApiFormat::OpenAi);

        // Never attach stored api_key when caller overrides base_url to a different origin.
        let stored_key_allowed = stored
            .as_ref()
            .map(|(p, _)| same_url_origin(&base_url, &p.base_url))
            .unwrap_or(false);
        let api_key = req
            .api_key
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if stored_key_allowed {
                    stored.as_ref().map(|(_, k)| k.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();

        probe_ai_provider_endpoint(&base_url, locality, api_format, &api_key)
    }

    fn persist_and_broadcast(
        storage: &StorageHandle,
        event_tx: &broadcast::Sender<SessionEventEnvelope>,
        session_id: &str,
        event: AtlasSessionEvent,
    ) -> Option<SessionEventEnvelope> {
        let sid = session_id.to_string();
        let env = storage
            .write_blocking(move |db| db.append_session_event(&sid, &event, false))
            .ok()?
            .ok()?;
        let _ = event_tx.send(env.clone());
        Some(env)
    }

    async fn persist_and_broadcast_async(
        storage: &StorageHandle,
        event_tx: &broadcast::Sender<SessionEventEnvelope>,
        session_id: &str,
        event: AtlasSessionEvent,
    ) -> Option<SessionEventEnvelope> {
        let sid = session_id.to_string();
        let env = storage
            .write(move |db| db.append_session_event(&sid, &event, false))
            .await
            .ok()?
            .ok()?;
        let _ = event_tx.send(env.clone());
        Some(env)
    }

    /// Starts an async streaming mission, persisting monotonic `session_events`,
    /// broadcasting live SSE/Tauri events, and gating `.filter` writes behind `AwaitingApproval`.
    pub async fn start_mission_stream(
        self: &Arc<Self>,
        prompt: String,
        simulate_flaw_first: bool,
    ) -> Result<String, AtlasError> {
        if prompt.trim().is_empty() {
            return Err(AtlasError::validation("Escribe una consulta antes de enviarla al Gremio."));
        }
        assert_no_poesessid(&prompt, "mission prompt").map_err(AtlasError::from)?;

        let session_id = new_id("sess");
        let cancel_token = MissionCancelToken::new();
        {
            let mut active = self.active_cancels.lock().expect("cancels lock");
            active.insert(session_id.clone(), cancel_token.clone());
        }
        *self.active_session_id.lock().expect("sid lock") = Some(session_id.clone());

        let vault = Arc::clone(&self.vault);
        let (character, market, events, active_provider) = self
            .storage
            .read(move |db| {
                (
                    db.get_character(),
                    db.get_market_items(),
                    db.get_client_events(),
                    db.resolve_active_provider_with_vault(vault.as_ref()),
                )
            })
            .await?;

        let req = GuildMissionRequest {
            session_id: session_id.clone(),
            prompt: prompt.clone(),
            simulate_flaw_first,
            active_provider,
            character,
            market,
            events,
            filter_target: self.filter_target_path(),
            staging_dir: self.staging_dir.clone(),
        };

        let svc = Arc::clone(self);
        let sid_task = session_id.clone();
        tokio::spawn(async move {
            let (tx, mut rx) = mpsc::channel::<AtlasSessionEvent>(128);
            let svc_fwd = Arc::clone(&svc);
            let sid_fwd = sid_task.clone();
            let forwarder = tokio::spawn(async move {
                while let Some(ev) = rx.recv().await {
                    Self::persist_and_broadcast_async(
                        &svc_fwd.storage,
                        &svc_fwd.event_tx,
                        &sid_fwd,
                        ev,
                    )
                    .await;
                }
            });

            let outcome = svc
                .runtime
                .run_mission_stream(req, cancel_token, tx)
                .await;
            let _ = forwarder.await;

            match outcome {
                Ok(out) => {
                    let prev_bak = svc.staged_diff.lock().expect("diff lock").backup_path.clone();
                    let mut staged_opt = out.staged_diff.clone();
                    if let Some(ref mut diff) = staged_opt {
                        if diff.backup_path.is_none() {
                            diff.backup_path = prev_bak;
                        }
                        *svc.staged_diff.lock().expect("diff lock") = diff.clone();
                    }

                    // Persist mission record in SQLite
                    let res_clone = out.result.clone();
                    let _ = svc
                        .storage
                        .write(move |db| {
                            let _ = db.log_mission_and_memory(&res_clone);
                        })
                        .await;
                    *svc.last_mission.lock().expect("mission lock") = Some(out.result.clone());

                    Self::persist_and_broadcast_async(
                        &svc.storage,
                        &svc.event_tx,
                        &sid_task,
                        AtlasSessionEvent::DeliverablesReady {
                            filter_diff: staged_opt.clone(),
                            upgrades: out.upgrades.clone(),
                            memory_note: out.result.memory_note.clone(),
                        },
                    )
                    .await;

                    if out.final_state == GuildRunState::AwaitingApproval && !out.cancelled {
                        if let Some(diff) = staged_opt {
                            let approval_id = new_id("appr");
                            let diff_meta = compute_approval_diff_meta(&diff);
                            let summary = format!(
                                "Propuesta de filtro PoE 2 lista en staging (+{} / -{} / ={} NULL). Aprueba para respaldar .bak y aplicar atómicamente.",
                                diff_meta.added_lines,
                                diff_meta.removed_lines,
                                diff_meta.null_preserved_lines
                            );
                            let pending = PendingApproval {
                                approval_id: approval_id.clone(),
                                session_id: sid_task.clone(),
                                kind: ApprovalKind::FilterApply,
                                summary: summary.clone(),
                                diff_meta: diff_meta.clone(),
                                requested_at_utc: Utc::now().to_rfc3339(),
                            };
                            let superseded: Vec<(String, String)> = {
                                let mut map = svc.pending_approvals.lock().expect("approval lock");
                                let old: Vec<(String, String)> = map
                                    .drain()
                                    .map(|(old_id, (p, _))| (old_id, p.session_id))
                                    .collect();
                                map.insert(approval_id.clone(), (pending, diff));
                                old
                            };
                            for (old_id, old_sid) in superseded {
                                let note = "Supersedido por una propuesta de filtro más reciente.".to_string();
                                Self::persist_and_broadcast_async(
                                    &svc.storage,
                                    &svc.event_tx,
                                    &old_sid,
                                    AtlasSessionEvent::ApprovalDecided {
                                        approval_id: old_id,
                                        decision: ApprovalDecision::Deny,
                                        modified_content: None,
                                        note: note.clone(),
                                    },
                                )
                                .await;
                                Self::persist_and_broadcast_async(
                                    &svc.storage,
                                    &svc.event_tx,
                                    &old_sid,
                                    AtlasSessionEvent::MissionCompleted {
                                        state: GuildRunState::Cancelled,
                                        answer_summary: note,
                                        retries: 0,
                                        cancelled: true,
                                    },
                                )
                                .await;
                            }
                            Self::persist_and_broadcast_async(
                                &svc.storage,
                                &svc.event_tx,
                                &sid_task,
                                AtlasSessionEvent::ApprovalRequested {
                                    approval_id,
                                    kind: ApprovalKind::FilterApply,
                                    summary,
                                    diff_meta,
                                },
                            )
                            .await;
                        }
                    } else {
                        Self::persist_and_broadcast_async(
                            &svc.storage,
                            &svc.event_tx,
                            &sid_task,
                            AtlasSessionEvent::MissionCompleted {
                                state: out.final_state,
                                answer_summary: out.result.answer_summary.clone(),
                                retries: out.result.retries,
                                cancelled: out.cancelled,
                            },
                        )
                        .await;
                    }
                }
                Err(err) => {
                    Self::persist_and_broadcast_async(
                        &svc.storage,
                        &svc.event_tx,
                        &sid_task,
                        AtlasSessionEvent::MissionFailed { error: err },
                    )
                    .await;
                }
            }

            svc.active_cancels.lock().expect("cancels lock").remove(&sid_task);
        });

        Ok(session_id)
    }

    /// Blocking compatibility wrapper for legacy synchronous `/api/mission` & Tauri commands.
    pub fn execute_mission(
        &self,
        prompt: &str,
        simulate_flaw_first: bool,
    ) -> Result<GuildMissionResult, AtlasError> {
        if prompt.trim().is_empty() {
            return Err(AtlasError::validation("Escribe una consulta antes de enviarla al Gremio."));
        }
        assert_no_poesessid(prompt, "mission prompt").map_err(AtlasError::from)?;

        let prev_bak = self.staged_diff.lock().expect("diff lock").backup_path.clone();
        let vault = Arc::clone(&self.vault);
        let (character, market, events, active_provider) = self.storage.read_blocking(move |db| {
            (
                db.get_character(),
                db.get_market_items(),
                db.get_client_events(),
                db.resolve_active_provider_with_vault(vault.as_ref()),
            )
        })?;

        let session_id = new_id("sess");
        *self.active_session_id.lock().expect("sid lock") = Some(session_id.clone());

        let req = GuildMissionRequest {
            session_id: session_id.clone(),
            prompt: prompt.to_string(),
            simulate_flaw_first,
            active_provider,
            character,
            market,
            events,
            filter_target: self.filter_target_path(),
            staging_dir: self.staging_dir.clone(),
        };
        let cancel = MissionCancelToken::new();
        let (tx, mut rx) = mpsc::channel::<AtlasSessionEvent>(128);

        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| AtlasError::guild("RUNTIME_ERR", e.to_string(), true))?;
        let (out_res, buffered_events) = rt.block_on(async {
            let drain = async {
                let mut evs = Vec::new();
                while let Some(ev) = rx.recv().await {
                    evs.push(ev);
                }
                evs
            };
            let run = self.runtime.run_mission_stream(req, cancel, tx);
            tokio::join!(run, drain)
        });
        let out = out_res?;

        for ev in buffered_events {
            Self::persist_and_broadcast(&self.storage, &self.event_tx, &session_id, ev);
        }

        let mut result = out.result;
        let mut staged_opt = out.staged_diff;
        if let Some(ref mut diff) = staged_opt {
            if diff.backup_path.is_none() {
                diff.backup_path = prev_bak;
            }
            *self.staged_diff.lock().expect("diff lock") = diff.clone();
            result.filter_diff = Some(diff.clone());
        }

        let res_for_db = result.clone();
        self.storage.write_blocking(move |db| {
            let _ = db.log_mission_and_memory(&res_for_db);
        })?;
        *self.last_mission.lock().expect("mission lock") = Some(result.clone());

        Self::persist_and_broadcast(
            &self.storage,
            &self.event_tx,
            &session_id,
            AtlasSessionEvent::DeliverablesReady {
                filter_diff: staged_opt.clone(),
                upgrades: out.upgrades.clone(),
                memory_note: result.memory_note.clone(),
            },
        );

        if out.final_state == GuildRunState::AwaitingApproval && !out.cancelled {
            if let Some(diff) = staged_opt {
                let approval_id = new_id("appr");
                let diff_meta = compute_approval_diff_meta(&diff);
                let summary = format!(
                    "Propuesta de filtro PoE 2 lista en staging (+{} / -{} / ={} NULL).",
                    diff_meta.added_lines, diff_meta.removed_lines, diff_meta.null_preserved_lines
                );
                let pending = PendingApproval {
                    approval_id: approval_id.clone(),
                    session_id: session_id.clone(),
                    kind: ApprovalKind::FilterApply,
                    summary: summary.clone(),
                    diff_meta: diff_meta.clone(),
                    requested_at_utc: Utc::now().to_rfc3339(),
                };
                let superseded: Vec<(String, String)> = {
                    let mut map = self.pending_approvals.lock().expect("approval lock");
                    let old: Vec<(String, String)> = map
                        .drain()
                        .map(|(old_id, (p, _))| (old_id, p.session_id))
                        .collect();
                    map.insert(approval_id.clone(), (pending, diff));
                    old
                };
                for (old_id, old_sid) in superseded {
                    let note = "Supersedido por una propuesta de filtro más reciente.".to_string();
                    Self::persist_and_broadcast(
                        &self.storage,
                        &self.event_tx,
                        &old_sid,
                        AtlasSessionEvent::ApprovalDecided {
                            approval_id: old_id,
                            decision: ApprovalDecision::Deny,
                            modified_content: None,
                            note: note.clone(),
                        },
                    );
                    Self::persist_and_broadcast(
                        &self.storage,
                        &self.event_tx,
                        &old_sid,
                        AtlasSessionEvent::MissionCompleted {
                            state: GuildRunState::Cancelled,
                            answer_summary: note,
                            retries: 0,
                            cancelled: true,
                        },
                    );
                }
                Self::persist_and_broadcast(
                    &self.storage,
                    &self.event_tx,
                    &session_id,
                    AtlasSessionEvent::ApprovalRequested {
                        approval_id,
                        kind: ApprovalKind::FilterApply,
                        summary,
                        diff_meta,
                    },
                );
            }
        } else {
            Self::persist_and_broadcast(
                &self.storage,
                &self.event_tx,
                &session_id,
                AtlasSessionEvent::MissionCompleted {
                    state: out.final_state,
                    answer_summary: result.answer_summary.clone(),
                    retries: result.retries,
                    cancelled: out.cancelled,
                },
            );
        }

        Ok(result)
    }

    pub fn cancel_mission(&self, session_id: &str) -> Result<bool, AtlasError> {
        let maybe_token = self
            .active_cancels
            .lock()
            .expect("cancels lock")
            .get(session_id)
            .cloned();
        if let Some(token) = maybe_token {
            token.cancel("Cancelado por el usuario desde Open Atlas.");
            Ok(true)
        } else {
            Ok(false)
        }
    }

    pub fn get_session_events(
        &self,
        session_id: &str,
        after_seq: i64,
    ) -> Result<(Vec<SessionEventEnvelope>, MissionProjection), AtlasError> {
        let sid = session_id.to_string();
        let all_for_proj = sid.clone();
        let (events, all_events) = self.storage.read_blocking(move |db| {
            let sliced = db.get_session_events(&sid, after_seq)?;
            let full = if after_seq > 0 {
                db.get_session_events(&all_for_proj, 0)?
            } else {
                sliced.clone()
            };
            Ok::<_, String>((sliced, full))
        })??;
        let projection = MissionProjection::from_events(&all_events);
        Ok((events, projection))
    }

    fn apply_staged_filter_inner(&self, current: &FilterDiff) -> Result<FilterDiff, AtlasError> {
        let filter_target = self.filter_target_path();
        let applied = apply_staged_filter_atomic(&filter_target, &self.backup_dir, current)
            .map_err(AtlasError::filter)?;
        *self.staged_diff.lock().expect("diff lock") = applied.clone();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.filter_diff = Some(applied.clone());
            m.state = GuildRunState::Approved;
            let mc = m.clone();
            let _ = self.storage.write_blocking(move |db| {
                let _ = db.update_mission_result(&mc);
            });
        }
        Ok(applied)
    }

    /// Resolves a pending HITL approval (`allow`, `deny`, or `modify`).
    /// Target `.filter` disk writes NEVER occur unless `allow` or Guardián-validated `modify` succeeds.
    pub fn decide_approval(
        &self,
        approval_id: &str,
        decision: ApprovalDecision,
        modified_content: Option<String>,
    ) -> Result<WorkspaceSnapshot, AtlasError> {
        let (pending, approval_diff) = self
            .pending_approvals
            .lock()
            .expect("approval lock")
            .get(approval_id)
            .cloned()
            .ok_or_else(|| {
                AtlasError::not_found(format!(
                    "No hay ninguna aprobación HITL pendiente con id `{approval_id}`."
                ))
            })?;

        let sid = pending.session_id.clone();
        let prev_retries = self
            .last_mission
            .lock()
            .expect("mission lock")
            .as_ref()
            .map(|m| m.retries)
            .unwrap_or(0);

        let (final_state, cancelled, note) = match decision {
            ApprovalDecision::Allow => {
                let applied = self.apply_staged_filter_inner(&approval_diff)?;
                self.pending_approvals
                    .lock()
                    .expect("approval lock")
                    .remove(approval_id);
                (
                    GuildRunState::Approved,
                    false,
                    format!(
                        "Aprobado y aplicado con respaldo .bak ({}).",
                        applied
                            .backup_path
                            .unwrap_or_else(|| "primera escritura".to_string())
                    ),
                )
            }
            ApprovalDecision::Deny => {
                let target = self.filter_target_path();
                let unstaged = empty_filter_diff(&target, &self.staging_dir, &self.backup_dir);
                *self.staged_diff.lock().expect("diff lock") = unstaged.clone();
                if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
                    m.filter_diff = Some(unstaged);
                    m.state = GuildRunState::Cancelled;
                    let mc = m.clone();
                    let _ = self.storage.write_blocking(move |db| {
                        let _ = db.update_mission_result(&mc);
                    });
                }
                self.pending_approvals
                    .lock()
                    .expect("approval lock")
                    .remove(approval_id);
                (
                    GuildRunState::Cancelled,
                    true,
                    "Denegado por el usuario: archivo .filter en disco intacto.".to_string(),
                )
            }
            ApprovalDecision::Modify => {
                let raw = modified_content.clone().ok_or_else(|| {
                    AtlasError::validation(
                        "Debes proporcionar `modified_content` para modificar el filtro.",
                    )
                })?;
                assert_no_poesessid(&raw, "modified .filter").map_err(AtlasError::from)?;
                let restricted_names: Vec<String> = self
                    .storage
                    .read_blocking(|db| {
                        db.get_market_items()
                            .into_iter()
                            .filter(|i| {
                                matches!(
                                    i.price.state,
                                    PriceState::Null
                                        | PriceState::Stale
                                        | PriceState::LowLiquidity
                                )
                            })
                            .map(|i| i.name)
                            .collect::<Vec<_>>()
                    })?;
                audit_text_output(&raw, &restricted_names, "Filtro modificado")
                    .map_err(AtlasError::from)?;
                let (errs, _warns, _cnt) = validate_poe2_filter(&raw);
                if !errs.is_empty() {
                    return Err(AtlasError::filter(format!(
                        "El filtro modificado tiene errores de sintaxis: {}",
                        errs.join("; ")
                    )));
                }
                let target = self.filter_target_path();
                let staged = stage_filter_proposal(&target, &self.staging_dir, &raw)
                    .map_err(AtlasError::filter)?;
                let forge = atlas_guild::legacy::ForgeOutput {
                    summary: raw.clone(),
                    filter_diff: Some(staged.clone()),
                    upgrades: vec![],
                    data_status: PriceState::Fresh,
                    claims_null_as_zero: false,
                };
                guardian_audit(
                    &forge,
                    &restricted_names,
                    atlas_guild::MAX_GUARDIAN_RETRIES,
                    0,
                )
                .map_err(AtlasError::filter)?;
                let applied = apply_staged_filter_atomic(&target, &self.backup_dir, &staged)
                    .map_err(AtlasError::filter)?;
                *self.staged_diff.lock().expect("diff lock") = applied.clone();
                if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
                    m.filter_diff = Some(applied.clone());
                    m.state = GuildRunState::Approved;
                    let mc = m.clone();
                    let _ = self.storage.write_blocking(move |db| {
                        let _ = db.update_mission_result(&mc);
                    });
                }
                self.pending_approvals
                    .lock()
                    .expect("approval lock")
                    .remove(approval_id);
                (
                    GuildRunState::Approved,
                    false,
                    "Modificado, validado por El Guardián y aplicado atómicamente con respaldo .bak."
                        .to_string(),
                )
            }
        };

        Self::persist_and_broadcast(
            &self.storage,
            &self.event_tx,
            &sid,
            AtlasSessionEvent::ApprovalDecided {
                approval_id: approval_id.to_string(),
                decision,
                modified_content,
                note: note.clone(),
            },
        );
        Self::persist_and_broadcast(
            &self.storage,
            &self.event_tx,
            &sid,
            AtlasSessionEvent::MissionCompleted {
                state: final_state,
                answer_summary: note,
                retries: prev_retries,
                cancelled,
            },
        );

        Ok(self.snapshot())
    }

    pub fn close_guard_status(&self) -> CloseGuardStatus {
        let active_mission = !self.active_cancels.lock().expect("cancels lock").is_empty();
        let pending_approval = !self
            .pending_approvals
            .lock()
            .expect("approval lock")
            .is_empty();
        let unapplied_filter_diff = self
            .staged_diff
            .lock()
            .expect("diff lock")
            .stage_state
            == FilterStageState::StagedValid;
        let should_warn = active_mission || pending_approval || unapplied_filter_diff;
        let reason = if active_mission {
            "Hay una misión de El Gremio ejecutándose en streaming.".to_string()
        } else if pending_approval {
            "Hay una aprobación HITL pendiente para aplicar un .filter.".to_string()
        } else if unapplied_filter_diff {
            "Hay cambios de .filter validados en staging sin aplicar.".to_string()
        } else {
            "Todo guardado; seguro cerrar.".to_string()
        };
        CloseGuardStatus {
            should_warn,
            active_mission,
            pending_approval,
            unapplied_filter_diff,
            reason,
        }
    }

    pub fn confirm_force_close(&self) {
        *self.force_close_confirmed.lock().expect("close lock") = true;
    }

    pub fn is_force_close_confirmed(&self) -> bool {
        *self.force_close_confirmed.lock().expect("close lock")
    }

    pub fn apply_staged_filter(&self) -> Result<FilterDiff, AtlasError> {
        let maybe_pending_id = self
            .pending_approvals
            .lock()
            .expect("approval lock")
            .values()
            .max_by(|a, b| a.0.requested_at_utc.cmp(&b.0.requested_at_utc))
            .map(|(p, _)| p.approval_id.clone());
        if let Some(aid) = maybe_pending_id {
            let snap = self.decide_approval(&aid, ApprovalDecision::Allow, None)?;
            return Ok(snap.filter_preview);
        }
        let current = self.staged_diff.lock().expect("diff lock").clone();
        self.apply_staged_filter_inner(&current)
    }

    pub fn rollback_filter(&self) -> Result<FilterDiff, AtlasError> {
        let filter_target = self.filter_target_path();
        let current = self.staged_diff.lock().expect("diff lock").clone();
        let bak_path = current
            .backup_path
            .as_deref()
            .ok_or_else(|| AtlasError::filter("No hay archivo .bak previo disponible para revertir."))?;
        let bak_content = std::fs::read_to_string(bak_path)
            .map_err(|e| AtlasError::filter(format!("Error leyendo respaldo: {e}")))?;
        let parent = filter_target
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let tmp = parent.join(".open_atlas_rollback.tmp");
        std::fs::write(&tmp, &bak_content).map_err(|e| AtlasError::filter(e.to_string()))?;
        std::fs::rename(&tmp, &filter_target).map_err(|e| AtlasError::filter(e.to_string()))?;
        let consumed = format!("{bak_path}.restored");
        let _ = std::fs::rename(bak_path, &consumed);

        let mut restored = stage_filter_proposal(&filter_target, &self.staging_dir, &bak_content)
            .map_err(AtlasError::filter)?;
        restored.stage_state = FilterStageState::Unstaged;
        restored.backup_path = find_latest_backup(&self.backup_dir).map(|p| p.display().to_string());
        *self.staged_diff.lock().expect("diff lock") = restored.clone();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.filter_diff = Some(restored.clone());
            let mc = m.clone();
            let _ = self.storage.write_blocking(move |db| {
                let _ = db.update_mission_result(&mc);
            });
        }
        Ok(restored)
    }

    pub fn update_character_profile(
        &self,
        budget_exalted: f64,
        res_chaos: Option<i32>,
    ) -> Result<CharacterProfile, AtlasError> {
        let (profile, market_items) = self.storage.write_blocking(move |db| {
            let p = db.update_character_profile_patch(budget_exalted, res_chaos)?;
            let market = db.get_market_items();
            Ok::<_, String>((p, market))
        })??;
        self.recompute_mission_for_character(&profile, &market_items);
        Ok(profile)
    }

    fn recompute_mission_for_character(
        &self,
        profile: &CharacterProfile,
        market_items: &[atlas_core::models::MarketItem],
    ) {
        let restricted_count = market_items
            .iter()
            .filter(|i| i.price.state != PriceState::Fresh)
            .count();
        let updated_mission = {
            let mut guard = self.last_mission.lock().expect("mission lock");
            if let Some(m) = guard.as_mut() {
                m.upgrades = tool_trade2_link_builder(profile, market_items, &m.prompt);
                let in_budget = m
                    .upgrades
                    .iter()
                    .filter(|u| {
                        u.price_state != PriceState::Null
                            && u.est_exalted.is_some_and(|v| v <= profile.budget_exalted)
                    })
                    .count();
                let gap = tool_character_gap_analyzer(profile);
                let mago_text = format!(
                    "[perfil actualizado · {}] {gap} Presupuesto: {:.0} Exalted.",
                    profile.source_origin.as_str(),
                    profile.budget_exalted
                );
                let herrero_text = format!(
                    "Filtro PoE 2 v1.0.1 preparado en staging (Show fail-safe para {restricted_count} ítems sin datos) y {in_budget} de {} enlaces trade2 dentro de presupuesto.",
                    m.upgrades.len()
                );
                for st in m.steps.iter_mut() {
                    if st.action == "character_gap_analyzer" {
                        st.summary = mago_text.clone();
                    } else if st.action.contains("trade2_link_builder")
                        && !st.summary.starts_with("Intento ")
                    {
                        st.summary = herrero_text.clone();
                    }
                }
                m.answer_summary = format!("{mago_text} {herrero_text}");
                Some(m.clone())
            } else {
                None
            }
        };
        if let Some(m) = updated_mission {
            let _ = self.storage.write_blocking(move |db| {
                let _ = db.update_mission_result(&m);
            });
        }
    }

    pub fn parse_pob2_preview(&self, raw: &str) -> Result<CharacterProfile, AtlasError> {
        let xml = decode_pob2_xml(raw).map_err(AtlasError::from)?;
        let (budget_ex, budget_div, active_league) = self.storage.read_blocking(|db| {
            let current = db.get_character();
            (
                current.budget_exalted,
                current.budget_divine,
                db.get_config("active_league", ""),
            )
        })?;
        let mut parsed = parse_pob2_xml(&xml, budget_ex, budget_div).map_err(AtlasError::from)?;
        if parsed.league.trim().is_empty() && !active_league.trim().is_empty() {
            parsed.league = active_league;
        }
        Ok(parsed)
    }

    pub fn import_pob2_character(&self, raw: &str) -> Result<WorkspaceSnapshot, AtlasError> {
        let xml = decode_pob2_xml(raw).map_err(AtlasError::from)?;
        let (imported, market) = self.storage.write_blocking(move |db| {
            let current = db.get_character();
            let mut imported = parse_pob2_xml(&xml, current.budget_exalted, current.budget_divine)?;
            if imported.league.trim().is_empty() {
                imported.league = db.get_config("active_league", "");
            }
            db.save_character_profile(&imported)?;
            let market = db.get_market_items();
            Ok::<_, String>((imported, market))
        })??;
        self.recompute_mission_for_character(&imported, &market);
        Ok(self.snapshot())
    }

    pub fn import_clipboard_character(&self, raw: &str) -> Result<WorkspaceSnapshot, AtlasError> {
        let raw_owned = raw.to_string();
        let (updated, market) = self.storage.write_blocking(move |db| {
            let current = db.get_character();
            let updated = parse_clipboard_item_or_stats(&raw_owned, &current)?;
            db.save_character_profile(&updated)?;
            let market = db.get_market_items();
            Ok::<_, String>((updated, market))
        })??;
        self.recompute_mission_for_character(&updated, &market);
        Ok(self.snapshot())
    }

    pub fn sync_client_log_character(&self) -> Result<WorkspaceSnapshot, AtlasError> {
        let (updated, market) = self.storage.write_blocking(|db| {
            let events = db.get_client_events();
            let updated = db.sync_character_from_client_log(&events)?;
            let market = db.get_market_items();
            Ok::<_, String>((updated, market))
        })??;
        self.recompute_mission_for_character(&updated, &market);
        Ok(self.snapshot())
    }

    pub fn auth_overview(&self) -> AuthOverviewSnapshot {
        let (
            clerk_user_id,
            display_name,
            provider_label,
            access_expires_at_utc,
            credit_cache,
            gateway_base_url,
            feature_enabled,
            ggg_client_id,
            ggg_contact_email,
            raw_scopes,
            ggg_account_raw,
            ggg_access_exp_raw,
            ggg_refresh_exp_raw,
        ) = self
            .storage
            .read_blocking(|db| {
                let (uid, dname, plab, exp, cache) = db.get_credit_account_cache();
                (
                    uid,
                    dname,
                    plab,
                    exp,
                    cache,
                    db.get_config("clerk_gateway_url", "https://auth.openatlas.app"),
                    db.get_config("feature_ggg_oauth", "false") == "true",
                    db.get_config("ggg_oauth_client_id", ""),
                    db.get_config("ggg_oauth_contact_email", ""),
                    db.get_config(
                        "ggg_oauth_scopes_json",
                        r#"["account:profile","account:leagues","account:characters","account:item_filter"]"#,
                    ),
                    db.get_config("ggg_oauth_account_name", ""),
                    db.get_config("ggg_oauth_access_exp", ""),
                    db.get_config("ggg_oauth_refresh_exp", ""),
                )
            })
            .expect("auth read");

        let (clerk_login_url, clerk_redirect_uri) =
            self.clerk_auth.lock().expect("clerk lock").pending_urls();
        let clerk_authenticated = clerk_user_id.is_some();

        let parsed_scopes: Vec<String> = serde_json::from_str(&raw_scopes)
            .unwrap_or_else(|_| GGG_ALLOWED_SCOPES.iter().map(|s| (*s).to_string()).collect());
        let user_agent_preview =
            build_ggg_user_agent(&ggg_client_id, GGG_APP_VERSION, &ggg_contact_email).ok();
        let ggg_account = (!ggg_account_raw.is_empty()).then_some(ggg_account_raw);
        let ggg_access_exp = (!ggg_access_exp_raw.is_empty()).then_some(ggg_access_exp_raw);
        let ggg_refresh_exp = (!ggg_refresh_exp_raw.is_empty()).then_some(ggg_refresh_exp_raw);
        let (pending_authorize_url, ephemeral_redirect_uri) =
            self.ggg_oauth.lock().expect("ggg lock").pending_info();
        let ggg_authenticated = ggg_account.is_some();
        let status_note = if !feature_enabled {
            "Desactivado por defecto (feature_ggg_oauth=false). Open Atlas opera al 100% en Zero-Config.".to_string()
        } else if ggg_authenticated {
            "Conectado vía GGG OAuth 2.1 Public Client + PKCE (tokens en bóveda del SO, realm=poe2).".to_string()
        } else {
            "Feature flag activo. Requiere client_id público registrado en pathofexile.com/developer/docs (sin client_secret).".to_string()
        };

        let vault_name = self.vault.backend_name().to_string();

        AuthOverviewSnapshot {
            poesessid_forbidden: true,
            zero_config_active: true,
            clerk: ClerkSessionView {
                authenticated: clerk_authenticated,
                clerk_user_id,
                display_name,
                provider_label,
                access_expires_at_utc,
                vault_backend: vault_name.clone(),
                gateway_base_url,
                pending_login_url: clerk_login_url,
                redirect_uri: clerk_redirect_uri,
                credit_cache,
            },
            ggg_oauth: GggOAuthStatusView {
                feature_enabled,
                authenticated: ggg_authenticated,
                account_name: ggg_account,
                realm: GGG_REALM.to_string(),
                scopes: parsed_scopes.clone(),
                access_expires_at_utc: ggg_access_exp,
                refresh_expires_at_utc: ggg_refresh_exp,
                vault_backend: vault_name,
                pending_authorize_url,
                ephemeral_redirect_uri,
                config: GggOAuthConfigView {
                    client_id: ggg_client_id,
                    contact_email: ggg_contact_email,
                    scopes: parsed_scopes,
                    user_agent_preview,
                },
                ggg_disclaimer: GGG_DISCLAIMER.to_string(),
                status_note,
            },
        }
    }

    pub fn start_clerk_login(
        &self,
        use_loopback_fallback: bool,
    ) -> Result<ClerkSessionView, AtlasError> {
        let gateway_url = self
            .storage
            .read_blocking(|db| db.get_config("clerk_gateway_url", "https://auth.openatlas.app"))?;
        let fallback_redirect = if use_loopback_fallback {
            Some("http://127.0.0.1:0/callback")
        } else {
            None
        };
        {
            let mut clerk = self.clerk_auth.lock().expect("clerk lock");
            clerk
                .start_handoff(&gateway_url, fallback_redirect)
                .map_err(AtlasError::from)?;
        }
        Ok(self.auth_overview().clerk)
    }

    pub fn complete_clerk_callback(
        &self,
        code: &str,
        state: &str,
    ) -> Result<WorkspaceSnapshot, AtlasError> {
        let res = {
            let mut clerk = self.clerk_auth.lock().expect("clerk lock");
            clerk
                .complete_callback(code, state, self.vault.as_ref())
                .map_err(AtlasError::from)?
        };
        self.storage.write_blocking(move |db| {
            db.upsert_clerk_session_meta(
                &res.clerk_user_id,
                &res.display_name,
                &res.provider_label,
                &res.access_expires_at_utc,
                res.balance_credits,
                &res.tier,
            )
        })??;
        Ok(self.snapshot())
    }

    pub fn logout_clerk(&self) -> Result<WorkspaceSnapshot, AtlasError> {
        {
            let mut clerk = self.clerk_auth.lock().expect("clerk lock");
            clerk.logout(self.vault.as_ref()).map_err(AtlasError::from)?;
        }
        self.storage
            .write_blocking(|db| db.clear_clerk_session_meta())??;
        Ok(self.snapshot())
    }

    pub fn set_billing_mode(&self, mode: &str) -> Result<WorkspaceSnapshot, AtlasError> {
        let m = mode.to_string();
        self.storage
            .write_blocking(move |db| db.set_billing_mode(&m))??;
        Ok(self.snapshot())
    }

    pub fn set_ggg_oauth_flag(&self, enabled: bool) -> Result<WorkspaceSnapshot, AtlasError> {
        self.storage.write_blocking(move |db| {
            db.set_config("feature_ggg_oauth", if enabled { "true" } else { "false" })
        })??;
        Ok(self.snapshot())
    }

    pub fn update_ggg_oauth_config(
        &self,
        client_id: &str,
        contact_email: &str,
        scopes: Vec<String>,
    ) -> Result<WorkspaceSnapshot, AtlasError> {
        let validated_scopes = validate_ggg_scopes(&scopes).map_err(AtlasError::from)?;
        if !client_id.trim().is_empty() || !contact_email.trim().is_empty() {
            let _ = build_ggg_user_agent(client_id, GGG_APP_VERSION, contact_email)
                .map_err(AtlasError::from)?;
        }
        let scopes_json =
            serde_json::to_string(&validated_scopes).map_err(|e| AtlasError::validation(e.to_string()))?;
        let cid = client_id.trim().to_string();
        let email = contact_email.trim().to_string();
        self.storage.write_blocking(move |db| {
            db.set_config("ggg_oauth_client_id", &cid)?;
            db.set_config("ggg_oauth_contact_email", &email)?;
            db.set_config("ggg_oauth_scopes_json", &scopes_json)
        })??;
        Ok(self.snapshot())
    }

    pub fn start_ggg_oauth_login(&self) -> Result<GggOAuthStatusView, AtlasError> {
        let (enabled, client_id, contact_email, scopes) = self.storage.read_blocking(|db| {
            let enabled = db.get_config("feature_ggg_oauth", "false") == "true";
            let client_id = db.get_config("ggg_oauth_client_id", "");
            let contact_email = db.get_config("ggg_oauth_contact_email", "");
            let raw_scopes = db.get_config(
                "ggg_oauth_scopes_json",
                r#"["account:profile","account:leagues","account:characters","account:item_filter"]"#,
            );
            let scopes: Vec<String> = serde_json::from_str(&raw_scopes)
                .unwrap_or_else(|_| GGG_ALLOWED_SCOPES.iter().map(|s| (*s).to_string()).collect());
            (enabled, client_id, contact_email, scopes)
        })?;
        let ephemeral =
            atlas_auth::auth::EphemeralLoopbackCapture::bind().map_err(AtlasError::from)?;
        let redirect_uri = ephemeral.redirect_uri.clone();
        drop(ephemeral);
        {
            let mut ggg = self.ggg_oauth.lock().expect("ggg lock");
            ggg.start_authorization(enabled, &client_id, &contact_email, &scopes, &redirect_uri)
                .map_err(AtlasError::from)?;
        }
        Ok(self.auth_overview().ggg_oauth)
    }

    pub fn logout_ggg_oauth(&self) -> Result<WorkspaceSnapshot, AtlasError> {
        {
            let mut ggg = self.ggg_oauth.lock().expect("ggg lock");
            ggg.logout(self.vault.as_ref()).map_err(AtlasError::from)?;
        }
        self.storage.write_blocking(|db| {
            db.set_config("ggg_oauth_account_name", "")?;
            db.set_config("ggg_oauth_access_exp", "")?;
            db.set_config("ggg_oauth_refresh_exp", "")
        })??;
        Ok(self.snapshot())
    }

    pub fn set_mode_b_strict_hotkey(&self, enabled: bool) -> Result<WorkspaceSnapshot, AtlasError> {
        self.storage.write_blocking(move |db| {
            db.set_config("mode_b_strict_hotkey", if enabled { "true" } else { "false" })
        })??;
        Ok(self.snapshot())
    }

    pub fn trigger_mode_b_capture(
        &self,
        manual_hotkey_triggered: bool,
    ) -> Result<ModeBCaptureAck, AtlasError> {
        let strict = self
            .storage
            .read_blocking(|db| db.get_config("mode_b_strict_hotkey", "true") != "false")?;
        enforce_mode_b_capture_policy(strict, manual_hotkey_triggered).map_err(AtlasError::from)?;
        let now = Utc::now().to_rfc3339();
        *self.last_mode_b_capture_utc.lock().expect("capture lock") = Some(now.clone());
        Ok(ModeBCaptureAck {
            allowed: true,
            captured_at_utc: Some(now),
            strict_hotkey: strict,
            wgc_ocr_supported: false,
            message: "1 captura manual autorizada (política GGG 1 acción humana = 1 captura; WGC/OCR real pendiente en Windows).".to_string(),
        })
    }

    pub fn library_facts(&self) -> Vec<LibraryRuleDto> {
        poe2_verified_facts()
            .into_iter()
            .map(|f| LibraryRuleDto {
                domain: f.domain.to_string(),
                rule: f.rule.to_string(),
                verified: f.verified,
            })
            .collect()
    }

    pub fn refresh_market_sources(&self) -> WorkspaceSnapshot {
        let elapsed_secs = {
            let mut last = self.last_bucket_tick.lock().expect("tick lock");
            let dt = last.elapsed().as_secs_f64();
            *last = Instant::now();
            dt
        };
        let mut bucket = self.ggg_bucket.lock().expect("bucket lock");
        bucket.refill_elapsed(elapsed_secs);
        let probe_start = Instant::now();
        let probe_res = probe_live_currency_feed(
            &mut bucket,
            "https://www.pathofexile.com/api/trade2/data/leagues",
        );
        let measured_ms = probe_start.elapsed().as_millis().min(u32::MAX as u128) as u32;
        let mut health = match probe_res {
            Ok(body) => {
                let leagues_note = if body.contains("result") {
                    "probe vivo GGG OK".to_string()
                } else {
                    "probe GGG completado".to_string()
                };
                bucket.to_health(Some(measured_ms.max(1)), Some(leagues_note))
            }
            Err(err) => {
                bucket.to_health_with_freshness(Some(measured_ms), PriceState::Null, Some(err))
            }
        };
        drop(bucket);

        let mut live_note: Option<String> = None;
        let disable_live = std::env::var("OPEN_ATLAS_DISABLE_LIVE_MARKET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if !disable_live {
            let active_league = self
                .storage
                .read_blocking(|db| {
                    let l = db.get_config("active_league", "");
                    if l.trim().is_empty() {
                        "Standard".to_string()
                    } else {
                        l
                    }
                })
                .unwrap_or_else(|_| "Standard".to_string());
            let encoded_league: String =
                form_urlencoded_simple(&active_league);
            let feed_url = std::env::var("OPEN_ATLAS_MARKET_FEED_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    format!(
                        "https://poe.ninja/poe2/api/economy/exchange/current/overview?league={encoded_league}&type=Currency"
                    )
                });
            let mut eco_bucket = self.eco_bucket.lock().expect("eco bucket lock");
            eco_bucket.refill_elapsed(elapsed_secs);
            let eco_start = Instant::now();
            let eco_res = fetch_live_poe2_economy(&mut eco_bucket, &feed_url, "poe.ninja (live)");
            let eco_ms = eco_start.elapsed().as_millis().min(u32::MAX as u128) as u32;
            let eco_health = match eco_res {
                Ok(live) => {
                    let apply_res = self
                        .storage
                        .write_blocking(move |db| db.apply_live_economy_rates(&live));
                    match apply_res {
                        Ok(Ok(true)) => {
                            live_note = Some("poe.ninja en vivo aplicado".to_string());
                            eco_bucket.to_health_with_freshness(
                                Some(eco_ms.max(1)),
                                PriceState::Fresh,
                                Some("poe.ninja en vivo aplicado".to_string()),
                            )
                        }
                        Ok(Ok(false)) => eco_bucket.to_health_with_freshness(
                            Some(eco_ms.max(1)),
                            PriceState::Null,
                            Some("Feed respondió sin tasas positivas válidas".to_string()),
                        ),
                        Ok(Err(e)) => eco_bucket.to_health_with_freshness(
                            Some(eco_ms.max(1)),
                            PriceState::Null,
                            Some(e),
                        ),
                        Err(e) => eco_bucket.to_health_with_freshness(
                            Some(eco_ms.max(1)),
                            PriceState::Null,
                            Some(e.message),
                        ),
                    }
                }
                Err(err) => {
                    eco_bucket.to_health_with_freshness(Some(eco_ms), PriceState::Null, Some(err))
                }
            };
            drop(eco_bucket);
            let _ = self
                .storage
                .write_blocking(move |db| db.upsert_source_health(&eco_health));
        }

        if let Some(note) = live_note {
            health.last_error = Some(format!("GGG OK · {note}"));
        }
        let _ = self
            .storage
            .write_blocking(move |db| db.upsert_source_health(&health));
        self.snapshot()
    }
}

fn form_urlencoded_simple(input: &str) -> String {
    let mut out = String::new();
    for b in input.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// Expose `AtlasDb` convenience alias for tests verifying SQLite schema directly.
pub fn open_raw_db_for_inspection(path: &std::path::Path) -> Result<AtlasDb, AtlasError> {
    AtlasDb::open(path).map_err(AtlasError::storage)
}
