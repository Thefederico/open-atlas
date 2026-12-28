use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use crate::db::{locality_str, same_url_origin, AtlasDb};
use crate::auth::{
    build_ggg_user_agent, validate_ggg_scopes, ClerkAuthState, GggOAuthState, GGG_ALLOWED_SCOPES,
    GGG_APP_VERSION, GGG_DISCLAIMER, GGG_REALM,
};
use crate::guild::{
    load_mission_inputs, probe_ai_provider_endpoint, run_guild_mission_with_inputs,
    tool_character_gap_analyzer, tool_trade2_link_builder,
};
use crate::ingest::{fetch_live_poe2_economy, probe_live_currency_feed, TokenBucket};
use crate::knowledge::poe2_verified_facts;
use crate::models::{
    AiProviderUpsert, AuthOverviewSnapshot, CharacterProfile, CharacterProfileUpdate,
    ClerkSessionView, DetectedPaths, FilterDiff, FilterStageState, GggOAuthConfigView,
    GggOAuthStatusView, GuildMissionResult, LibraryRuleDto, ModeBCaptureAck, PriceState,
    ProviderApiFormat, ProviderLocality, ProviderProbeRequest, ProviderProbeResult,
    SaveSetupRequest, WorkspaceSnapshot,
};
use crate::platform::{
    apply_staged_filter_atomic, detect_capabilities_with_mode_b, enforce_mode_b_capture_policy,
    stage_filter_proposal,
};
use crate::pob2::{decode_pob2_xml, parse_clipboard_item_or_stats, parse_pob2_xml};
use crate::vault::{default_secret_vault, SecretVault};
use chrono::Utc;
use std::sync::Arc;

pub struct AppState {
    pub db: Mutex<AtlasDb>,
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
    pub clerk_auth: Mutex<ClerkAuthState>,
    pub ggg_oauth: Mutex<GggOAuthState>,
    pub last_mode_b_capture_utc: Mutex<Option<String>>,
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

fn empty_filter_diff(target_path: &PathBuf, staging_dir: &PathBuf, backup_dir: &PathBuf) -> FilterDiff {
    let existing = if target_path.is_file() {
        std::fs::read_to_string(target_path).unwrap_or_default()
    } else {
        String::new()
    };
    let diff_lines = existing
        .lines()
        .take(200)
        .map(|line| crate::models::DiffLine {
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
        found_filter = Some(base_dir.join("filters").join("OpenAtlas.filter").display().to_string());
    }

    DetectedPaths {
        poe2_install_path: found_install,
        client_txt_path: found_client_txt,
        filter_path: found_filter,
        checked_locations: checked,
    }
}

impl AppState {
    pub fn initialize(base_dir: PathBuf) -> Result<Self, String> {
        let db_path = base_dir.join("open_atlas.sqlite");
        let db = AtlasDb::open(&db_path)?;
        let saved_filter_path = db.get_config("filter_path", "");
        let filter_target = resolve_filter_target(&base_dir, &saved_filter_path);
        let staging_dir = base_dir.join("staging");
        let backup_dir = base_dir.join("backups");

        let mut initial_bucket = TokenBucket::new("GGG Currency Exchange", 30);
        if let Some(saved) = db
            .get_source_health()
            .into_iter()
            .find(|s| s.source == "GGG Currency Exchange")
        {
            initial_bucket.reported_limit = saved.reported_limit.max(1);
            initial_bucket.effective_cap = saved.effective_cap_80pct.max(1);
            initial_bucket.tokens = saved.available_tokens.min(initial_bucket.effective_cap as f64);
            initial_bucket.breaker = saved.breaker;
        }

        let mut eco_bucket = TokenBucket::new("poe.ninja (PoE 2)", 60);
        if let Some(saved) = db
            .get_source_health()
            .into_iter()
            .find(|s| s.source == "poe.ninja (PoE 2)")
        {
            eco_bucket.reported_limit = saved.reported_limit.max(1);
            eco_bucket.effective_cap = saved.effective_cap_80pct.max(1);
            eco_bucket.tokens = saved.available_tokens.min(eco_bucket.effective_cap as f64);
            eco_bucket.breaker = saved.breaker;
        }

        // Never fabricate a baseline filter inside an external user directory before setup.
        if !filter_target.exists() && filter_target.starts_with(&base_dir) {
            if let Some(p) = filter_target.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let baseline = "# Open Atlas baseline PoE 2 filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
            let _ = std::fs::write(&filter_target, baseline);
        }

        // Restore persisted mission from SQLite if present; otherwise start honestly empty (no dummy mission).
        let last_mission = db.get_last_mission();

        let mut initial_diff = match last_mission.as_ref().and_then(|m| m.filter_diff.clone()) {
            Some(d) => d,
            None => empty_filter_diff(&filter_target, &staging_dir, &backup_dir),
        };

        // Reattach latest persisted .bak on disk so page reloads preserve rollback capability.
        if initial_diff.backup_path.is_none() {
            if let Some(latest_bak) = find_latest_backup(&backup_dir) {
                initial_diff.backup_path = Some(latest_bak.display().to_string());
            }
        }

        // Compare staged_content against target on disk so restarts never resurrect applied/rolled-back diffs as StagedValid.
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

        Ok(Self {
            db: Mutex::new(db),
            workspace_dir: base_dir,
            filter_target: Mutex::new(filter_target),
            staging_dir,
            backup_dir,
            ggg_bucket: Mutex::new(initial_bucket),
            eco_bucket: Mutex::new(eco_bucket),
            last_bucket_tick: Mutex::new(Instant::now()),
            last_mission: Mutex::new(last_mission),
            staged_diff: Mutex::new(initial_diff),
            vault: default_secret_vault(),
            clerk_auth: Mutex::new(ClerkAuthState::new()),
            ggg_oauth: Mutex::new(GggOAuthState::new()),
            last_mode_b_capture_utc: Mutex::new(None),
        })
    }

    pub fn filter_target_path(&self) -> PathBuf {
        self.filter_target.lock().expect("filter_target lock").clone()
    }

    pub fn detect_poe2_paths(&self) -> DetectedPaths {
        detect_poe2_install_paths(&self.workspace_dir)
    }

    pub fn save_setup_config(&self, req: SaveSetupRequest) -> Result<WorkspaceSnapshot, String> {
        let new_filter_path = {
            let db = self.db.lock().expect("db lock");
            if let Some(updated) = db.save_setup_config_atomic(&req)? {
                self.recompute_mission_for_character_locked(&db, &updated);
            }
            let saved_filter = db.get_config("filter_path", "");
            resolve_filter_target(&self.workspace_dir, &saved_filter)
        };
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
    ) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            let updated = db.save_manual_character_update(&input)?;
            self.recompute_mission_for_character_locked(&db, &updated);
        }
        Ok(self.snapshot())
    }

    pub fn snapshot(&self) -> WorkspaceSnapshot {
        let filter_target = self.filter_target_path();
        let db = self.db.lock().expect("db lock");
        let setup = db.get_setup_config(&filter_target);
        let (active_provider_id, active_model) = db.get_active_model_selection();
        let providers = db.get_ai_provider_views();
        let llm_mode = providers
            .iter()
            .find(|p| p.id == active_provider_id)
            .map(|p| locality_str(p.locality).to_string())
            .unwrap_or_else(|| db.get_config("llm_mode", "local"));
        let mode_b_strict = db.get_config("mode_b_strict_hotkey", "true") != "false";
        let mode_b_hotkey = db.get_config("mode_b_hotkey", "Ctrl+Shift+D");
        let last_capture = self.last_mode_b_capture_utc.lock().expect("capture lock").clone();
        let platform = detect_capabilities_with_mode_b(mode_b_strict, &mode_b_hotkey, last_capture);
        let auth = self.build_auth_overview_locked(&db);
        let last_mission = self.last_mission.lock().expect("mission lock").clone();
        let filter_preview = self.staged_diff.lock().expect("diff lock").clone();

        WorkspaceSnapshot {
            league: setup.league.clone(),
            setup,
            llm_mode,
            active_provider_id,
            active_model,
            providers,
            rates: db.get_rates(),
            character: db.get_character(),
            market_items: db.get_market_items(),
            source_health: db.get_source_health(),
            time_machine: db.get_time_machine("divine_orb"),
            arbitrage_routes: db.get_arbitrage_routes(),
            signal_audit: db.get_signal_audit(),
            client_events: db.get_client_events(),
            skills: db.get_skills(),
            platform,
            auth,
            last_mission,
            filter_preview,
        }
    }

    pub fn select_active_model(
        &self,
        provider_id: &str,
        model: &str,
    ) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            db.set_active_model_selection(provider_id, model)?;
        }
        Ok(self.snapshot())
    }

    pub fn upsert_ai_provider(&self, input: AiProviderUpsert) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            db.upsert_ai_provider(input)?;
        }
        Ok(self.snapshot())
    }

    pub fn delete_ai_provider(&self, provider_id: &str) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            db.delete_ai_provider(provider_id)?;
        }
        Ok(self.snapshot())
    }

    pub fn probe_ai_provider(&self, req: ProviderProbeRequest) -> ProviderProbeResult {
        let stored = {
            let db = self.db.lock().expect("db lock");
            req.provider_id
                .as_deref()
                .and_then(|pid| db.get_ai_providers().into_iter().find(|p| p.id == pid))
        };
        let base_url = req
            .base_url
            .filter(|s| !s.trim().is_empty())
            .or_else(|| stored.as_ref().map(|p| p.base_url.clone()))
            .unwrap_or_default();
        let locality = req
            .locality
            .or_else(|| stored.as_ref().map(|p| p.locality))
            .unwrap_or(ProviderLocality::Local);
        let api_format = req
            .api_format
            .or_else(|| stored.as_ref().map(|p| p.api_format))
            .unwrap_or(ProviderApiFormat::OpenAi);
        // Never attach stored api_key when caller overrides base_url to a different origin.
        let stored_key_allowed = stored
            .as_ref()
            .map(|p| same_url_origin(&base_url, &p.base_url))
            .unwrap_or(false);
        let api_key = req
            .api_key
            .filter(|s| !s.trim().is_empty())
            .or_else(|| {
                if stored_key_allowed {
                    stored.as_ref().map(|p| p.api_key.clone())
                } else {
                    None
                }
            })
            .unwrap_or_default();

        probe_ai_provider_endpoint(&base_url, locality, api_format, &api_key)
    }

    pub fn execute_mission(
        &self,
        prompt: &str,
        simulate_flaw_first: bool,
    ) -> Result<GuildMissionResult, String> {
        let prev_bak = self.staged_diff.lock().expect("diff lock").backup_path.clone();
        // Acquire SQLite lock briefly to read inputs, then release before any HTTP LLM inference.
        let (llm_mode, inputs) = {
            let db = self.db.lock().expect("db lock");
            let llm_mode = db.get_config("llm_mode", "local");
            let inputs = load_mission_inputs(&db, &llm_mode);
            (llm_mode, inputs)
        };
        let filter_target = self.filter_target_path();
        let result = run_guild_mission_with_inputs(
            inputs,
            prompt,
            &llm_mode,
            &filter_target,
            &self.staging_dir,
            if simulate_flaw_first { 1 } else { 0 },
        );
        {
            let db = self.db.lock().expect("db lock");
            let _ = db.log_mission_and_memory(&result);
        }
        if let Some(mut diff) = result.filter_diff.clone() {
            if diff.backup_path.is_none() {
                diff.backup_path = prev_bak;
            }
            *self.staged_diff.lock().expect("diff lock") = diff;
        }
        *self.last_mission.lock().expect("mission lock") = Some(result.clone());
        Ok(result)
    }

    pub fn apply_staged_filter(&self) -> Result<FilterDiff, String> {
        let filter_target = self.filter_target_path();
        let current = self.staged_diff.lock().expect("diff lock").clone();
        let applied = apply_staged_filter_atomic(&filter_target, &self.backup_dir, &current)?;
        *self.staged_diff.lock().expect("diff lock") = applied.clone();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.filter_diff = Some(applied.clone());
            let db = self.db.lock().expect("db lock");
            let _ = db.update_mission_result(m);
        }
        Ok(applied)
    }

    pub fn rollback_filter(&self) -> Result<FilterDiff, String> {
        let filter_target = self.filter_target_path();
        let current = self.staged_diff.lock().expect("diff lock").clone();
        let bak_path = current
            .backup_path
            .as_deref()
            .ok_or_else(|| "No hay archivo .bak previo disponible para revertir.".to_string())?;
        let bak_content =
            std::fs::read_to_string(bak_path).map_err(|e| format!("Error leyendo respaldo: {e}"))?;
        let parent = filter_target
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let tmp = parent.join(".open_atlas_rollback.tmp");
        std::fs::write(&tmp, &bak_content).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &filter_target).map_err(|e| e.to_string())?;
        // Consume the applied .bak -> .bak.restored so consecutive rollbacks walk back in history.
        let consumed = format!("{bak_path}.restored");
        let _ = std::fs::rename(bak_path, &consumed);

        let mut restored = stage_filter_proposal(&filter_target, &self.staging_dir, &bak_content)?;
        restored.stage_state = FilterStageState::Unstaged;
        restored.backup_path = find_latest_backup(&self.backup_dir).map(|p| p.display().to_string());
        *self.staged_diff.lock().expect("diff lock") = restored.clone();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.filter_diff = Some(restored.clone());
            let db = self.db.lock().expect("db lock");
            let _ = db.update_mission_result(m);
        }
        Ok(restored)
    }

    pub fn update_character_profile(&self, budget_exalted: f64, res_chaos: Option<i32>) -> Result<CharacterProfile, String> {
        let db = self.db.lock().expect("db lock");
        let profile = db.update_character_profile_patch(budget_exalted, res_chaos)?;
        self.recompute_mission_for_character_locked(&db, &profile);
        Ok(profile)
    }

    fn recompute_mission_for_character_locked(&self, db: &AtlasDb, profile: &CharacterProfile) {
        let market_items = db.get_market_items();
        let restricted_count = market_items
            .iter()
            .filter(|i| i.price.state != crate::models::PriceState::Fresh)
            .count();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.upgrades = tool_trade2_link_builder(profile, &market_items, &m.prompt);
            let in_budget = m
                .upgrades
                .iter()
                .filter(|u| {
                    u.price_state != crate::models::PriceState::Null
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
                } else if st.action.contains("trade2_link_builder") && !st.summary.starts_with("Intento ") {
                    st.summary = herrero_text.clone();
                }
            }
            m.answer_summary = format!("{mago_text} {herrero_text}");
            let _ = db.update_mission_result(m);
        }
    }

    pub fn parse_pob2_preview(&self, raw: &str) -> Result<CharacterProfile, String> {
        let xml = decode_pob2_xml(raw)?;
        let (budget_ex, budget_div, active_league) = {
            let db = self.db.lock().expect("db lock");
            let current = db.get_character();
            (
                current.budget_exalted,
                current.budget_divine,
                db.get_config("active_league", ""),
            )
        };
        let mut parsed = parse_pob2_xml(&xml, budget_ex, budget_div)?;
        if parsed.league.trim().is_empty() && !active_league.trim().is_empty() {
            parsed.league = active_league;
        }
        Ok(parsed)
    }

    pub fn import_pob2_character(&self, raw: &str) -> Result<WorkspaceSnapshot, String> {
        let xml = decode_pob2_xml(raw)?;
        {
            let db = self.db.lock().expect("db lock");
            let current = db.get_character();
            let mut imported = parse_pob2_xml(&xml, current.budget_exalted, current.budget_divine)?;
            if imported.league.trim().is_empty() {
                imported.league = db.get_config("active_league", "");
            }
            db.save_character_profile(&imported)?;
            self.recompute_mission_for_character_locked(&db, &imported);
        }
        Ok(self.snapshot())
    }

    pub fn import_clipboard_character(&self, raw: &str) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            let current = db.get_character();
            let updated = parse_clipboard_item_or_stats(raw, &current)?;
            db.save_character_profile(&updated)?;
            self.recompute_mission_for_character_locked(&db, &updated);
        }
        Ok(self.snapshot())
    }

    pub fn sync_client_log_character(&self) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            let events = db.get_client_events();
            let updated = db.sync_character_from_client_log(&events)?;
            self.recompute_mission_for_character_locked(&db, &updated);
        }
        Ok(self.snapshot())
    }

    fn build_auth_overview_locked(&self, db: &AtlasDb) -> AuthOverviewSnapshot {
        let (clerk_user_id, display_name, provider_label, access_expires_at_utc, credit_cache) =
            db.get_credit_account_cache();
        let (clerk_login_url, clerk_redirect_uri) =
            self.clerk_auth.lock().expect("clerk lock").pending_urls();
        let clerk_authenticated = clerk_user_id.is_some();
        let gateway_base_url = db.get_config("clerk_gateway_url", "https://auth.openatlas.app");

        let feature_enabled = db.get_config("feature_ggg_oauth", "false") == "true";
        let ggg_client_id = db.get_config("ggg_oauth_client_id", "");
        let ggg_contact_email = db.get_config("ggg_oauth_contact_email", "");
        let raw_scopes = db.get_config(
            "ggg_oauth_scopes_json",
            r#"["account:profile","account:leagues","account:characters","account:item_filter"]"#,
        );
        let parsed_scopes: Vec<String> = serde_json::from_str(&raw_scopes)
            .unwrap_or_else(|_| GGG_ALLOWED_SCOPES.iter().map(|s| (*s).to_string()).collect());
        let user_agent_preview =
            build_ggg_user_agent(&ggg_client_id, GGG_APP_VERSION, &ggg_contact_email).ok();
        let ggg_account = {
            let v = db.get_config("ggg_oauth_account_name", "");
            if v.is_empty() { None } else { Some(v) }
        };
        let ggg_access_exp = {
            let v = db.get_config("ggg_oauth_access_exp", "");
            if v.is_empty() { None } else { Some(v) }
        };
        let ggg_refresh_exp = {
            let v = db.get_config("ggg_oauth_refresh_exp", "");
            if v.is_empty() { None } else { Some(v) }
        };
        let (pending_authorize_url, ephemeral_redirect_uri) =
            self.ggg_oauth.lock().expect("ggg lock").pending_info();
        let ggg_authenticated = ggg_account.is_some();
        let status_note = if !feature_enabled {
            "Desactivado por defecto (feature_ggg_oauth=false). GGG mantiene pausado el registro de nuevas apps OAuth; Open Atlas opera al 100% en Zero-Config.".to_string()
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

    pub fn auth_overview(&self) -> AuthOverviewSnapshot {
        let db = self.db.lock().expect("db lock");
        self.build_auth_overview_locked(&db)
    }

    pub fn start_clerk_login(&self, use_loopback_fallback: bool) -> Result<ClerkSessionView, String> {
        let gateway_url = {
            let db = self.db.lock().expect("db lock");
            db.get_config("clerk_gateway_url", "https://auth.openatlas.app")
        };
        let fallback_redirect = if use_loopback_fallback {
            Some("http://127.0.0.1:0/callback")
        } else {
            None
        };
        {
            let mut clerk = self.clerk_auth.lock().expect("clerk lock");
            clerk.start_handoff(&gateway_url, fallback_redirect)?;
        }
        Ok(self.auth_overview().clerk)
    }

    pub fn complete_clerk_callback(&self, code: &str, state: &str) -> Result<WorkspaceSnapshot, String> {
        let res = {
            let mut clerk = self.clerk_auth.lock().expect("clerk lock");
            clerk.complete_callback(code, state, self.vault.as_ref())?
        };
        {
            let db = self.db.lock().expect("db lock");
            db.upsert_clerk_session_meta(
                &res.clerk_user_id,
                &res.display_name,
                &res.provider_label,
                &res.access_expires_at_utc,
                res.balance_credits,
                &res.tier,
            )?;
        }
        Ok(self.snapshot())
    }

    pub fn logout_clerk(&self) -> Result<WorkspaceSnapshot, String> {
        {
            let mut clerk = self.clerk_auth.lock().expect("clerk lock");
            clerk.logout(self.vault.as_ref())?;
        }
        {
            let db = self.db.lock().expect("db lock");
            db.clear_clerk_session_meta()?;
        }
        Ok(self.snapshot())
    }

    pub fn set_billing_mode(&self, mode: &str) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            db.set_billing_mode(mode)?;
        }
        Ok(self.snapshot())
    }

    pub fn set_ggg_oauth_flag(&self, enabled: bool) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            db.set_config("feature_ggg_oauth", if enabled { "true" } else { "false" })?;
        }
        Ok(self.snapshot())
    }

    pub fn update_ggg_oauth_config(
        &self,
        client_id: &str,
        contact_email: &str,
        scopes: Vec<String>,
    ) -> Result<WorkspaceSnapshot, String> {
        let validated_scopes = validate_ggg_scopes(&scopes)?;
        if !client_id.trim().is_empty() || !contact_email.trim().is_empty() {
            let _ = build_ggg_user_agent(client_id, GGG_APP_VERSION, contact_email)?;
        }
        let scopes_json = serde_json::to_string(&validated_scopes).map_err(|e| e.to_string())?;
        {
            let db = self.db.lock().expect("db lock");
            db.set_config("ggg_oauth_client_id", client_id.trim())?;
            db.set_config("ggg_oauth_contact_email", contact_email.trim())?;
            db.set_config("ggg_oauth_scopes_json", &scopes_json)?;
        }
        Ok(self.snapshot())
    }

    pub fn start_ggg_oauth_login(&self) -> Result<GggOAuthStatusView, String> {
        let (enabled, client_id, contact_email, scopes) = {
            let db = self.db.lock().expect("db lock");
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
        };
        let ephemeral = crate::auth::EphemeralLoopbackCapture::bind()?;
        let redirect_uri = ephemeral.redirect_uri.clone();
        drop(ephemeral); // Ephemeral listener is opened only during the active browser wait window.
        {
            let mut ggg = self.ggg_oauth.lock().expect("ggg lock");
            ggg.start_authorization(enabled, &client_id, &contact_email, &scopes, &redirect_uri)?;
        }
        Ok(self.auth_overview().ggg_oauth)
    }

    pub fn logout_ggg_oauth(&self) -> Result<WorkspaceSnapshot, String> {
        {
            let mut ggg = self.ggg_oauth.lock().expect("ggg lock");
            ggg.logout(self.vault.as_ref())?;
        }
        {
            let db = self.db.lock().expect("db lock");
            db.set_config("ggg_oauth_account_name", "")?;
            db.set_config("ggg_oauth_access_exp", "")?;
            db.set_config("ggg_oauth_refresh_exp", "")?;
        }
        Ok(self.snapshot())
    }

    pub fn set_mode_b_strict_hotkey(&self, enabled: bool) -> Result<WorkspaceSnapshot, String> {
        {
            let db = self.db.lock().expect("db lock");
            db.set_config("mode_b_strict_hotkey", if enabled { "true" } else { "false" })?;
        }
        Ok(self.snapshot())
    }

    pub fn trigger_mode_b_capture(
        &self,
        manual_hotkey_triggered: bool,
    ) -> Result<ModeBCaptureAck, String> {
        let strict = {
            let db = self.db.lock().expect("db lock");
            db.get_config("mode_b_strict_hotkey", "true") != "false"
        };
        enforce_mode_b_capture_policy(strict, manual_hotkey_triggered)?;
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

    /// Exercises persistent TokenBucket 80% + CircuitBreaker probe against GGG public trade2 leagues CDN,
    /// recording measured elapsed latency and quota consumption in SQLite WAL without fabricating prices.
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
        let health = match probe_res {
            Ok(body) => {
                let leagues_note = if body.contains("result") {
                    "probe vivo GGG OK".to_string()
                } else {
                    "probe GGG completado".to_string()
                };
                bucket.to_health(Some(measured_ms.max(1)), Some(leagues_note))
            }
            Err(err) => bucket.to_health_with_freshness(
                Some(measured_ms),
                PriceState::Null,
                Some(err),
            ),
        };
        drop(bucket);

        // Attempt read-only PoE 2 economy feed ingestion (poe.ninja JSON or OPEN_ATLAS_MARKET_FEED_URL).
        let mut live_note: Option<String> = None;
        let disable_live = std::env::var("OPEN_ATLAS_DISABLE_LIVE_MARKET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if !disable_live {
            let active_league = {
                let db = self.db.lock().expect("db lock");
                let l = db.get_config("active_league", "");
                if l.trim().is_empty() {
                    "Standard".to_string()
                } else {
                    l
                }
            };
            let encoded_league: String = url::form_urlencoded::byte_serialize(active_league.as_bytes()).collect();
            let feed_url = std::env::var("OPEN_ATLAS_MARKET_FEED_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    format!("https://poe.ninja/poe2/api/economy/exchange/current/overview?league={encoded_league}&type=Currency")
                });
            let mut eco_bucket = self.eco_bucket.lock().expect("eco bucket lock");
            eco_bucket.refill_elapsed(elapsed_secs);
            let eco_start = Instant::now();
            let eco_res = fetch_live_poe2_economy(&mut eco_bucket, &feed_url, "poe.ninja (live)");
            let eco_ms = eco_start.elapsed().as_millis().min(u32::MAX as u128) as u32;
            let eco_health = match eco_res {
                Ok(live) => {
                    let db = self.db.lock().expect("db lock");
                    match db.apply_live_economy_rates(&live) {
                        Ok(true) => {
                            live_note = Some("poe.ninja en vivo aplicado".to_string());
                            eco_bucket.to_health_with_freshness(
                                Some(eco_ms.max(1)),
                                PriceState::Fresh,
                                Some("poe.ninja en vivo aplicado".to_string()),
                            )
                        }
                        Ok(false) => eco_bucket.to_health_with_freshness(
                            Some(eco_ms.max(1)),
                            PriceState::Null,
                            Some("Feed respondió sin tasas positivas válidas".to_string()),
                        ),
                        Err(e) => eco_bucket.to_health_with_freshness(
                            Some(eco_ms.max(1)),
                            PriceState::Null,
                            Some(e),
                        ),
                    }
                }
                Err(err) => {
                    let err_note = err.clone();
                    eco_bucket.to_health_with_freshness(
                        Some(eco_ms.max(1)),
                        PriceState::Null,
                        Some(err_note),
                    )
                }
            };
            drop(eco_bucket);
            let db = self.db.lock().expect("db lock");
            let _ = db.upsert_source_health(&eco_health);
        }

        let mut health = health;
        if let Some(note) = live_note {
            health.last_error = Some(format!("GGG OK · {note}"));
        }
        {
            let db = self.db.lock().expect("db lock");
            let _ = db.upsert_source_health(&health);
        }
        self.snapshot()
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
