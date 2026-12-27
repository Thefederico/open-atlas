use std::path::PathBuf;
use std::sync::Mutex;
use std::time::Instant;

use crate::db::{locality_str, same_url_origin, AtlasDb};
use crate::guild::{
    build_poe2_filter_text, load_mission_inputs, probe_ai_provider_endpoint, run_guild_mission,
    run_guild_mission_with_inputs, tool_character_gap_analyzer, tool_trade2_link_builder,
};
use crate::ingest::{fetch_live_poe2_economy, probe_live_currency_feed, TokenBucket};
use crate::knowledge::poe2_verified_facts;
use crate::models::{
    AiProviderUpsert, CharacterProfile, FilterDiff, FilterStageState, GuildMissionResult,
    LibraryRuleDto, ProviderApiFormat, ProviderLocality, ProviderProbeRequest, ProviderProbeResult,
    WorkspaceSnapshot,
};
use crate::platform::{apply_staged_filter_atomic, detect_capabilities, stage_filter_proposal};

pub struct AppState {
    pub db: Mutex<AtlasDb>,
    pub workspace_dir: PathBuf,
    pub filter_target: PathBuf,
    pub staging_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub ggg_bucket: Mutex<TokenBucket>,
    pub eco_bucket: Mutex<TokenBucket>,
    pub last_bucket_tick: Mutex<Instant>,
    pub last_mission: Mutex<Option<GuildMissionResult>>,
    pub staged_diff: Mutex<FilterDiff>,
}

fn resolve_filter_target(base_dir: &PathBuf) -> PathBuf {
    if let Some(env_path) = std::env::var_os("OPEN_ATLAS_FILTER_PATH") {
        let p = PathBuf::from(env_path);
        if !p.as_os_str().is_empty() {
            return p;
        }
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

impl AppState {
    pub fn initialize(base_dir: PathBuf) -> Result<Self, String> {
        let db_path = base_dir.join("open_atlas.sqlite");
        let db = AtlasDb::open(&db_path)?;
        let filter_target = resolve_filter_target(&base_dir);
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

        if !filter_target.exists() {
            if let Some(p) = filter_target.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let baseline = "# Open Atlas baseline PoE 2 filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
            let _ = std::fs::write(&filter_target, baseline);
        }

        let restricted: Vec<String> = db
            .get_market_items()
            .into_iter()
            .filter(|m| m.price.state != crate::models::PriceState::Fresh)
            .map(|m| m.name)
            .collect();

        // Restore persisted mission from SQLite if present; otherwise seed initial run once.
        let restored_mission = db.get_last_mission();
        let last_mission = match restored_mission {
            Some(m) => m,
            None => run_guild_mission(
                &db,
                "Cerrar Caos -12% en Waystone T11 con 42 Ex y proteger Goldshaper SIN_DATOS en .filter",
                &db.get_config("llm_mode", "local"),
                &filter_target,
                &staging_dir,
                0,
            ),
        };

        let mut initial_diff = match &last_mission.filter_diff {
            Some(d) => d.clone(),
            None => {
                let proposal = build_poe2_filter_text("T11 Conquerors · Vespera_Lich", &restricted);
                stage_filter_proposal(&filter_target, &staging_dir, &proposal)?
            }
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
            filter_target,
            staging_dir,
            backup_dir,
            ggg_bucket: Mutex::new(initial_bucket),
            eco_bucket: Mutex::new(eco_bucket),
            last_bucket_tick: Mutex::new(Instant::now()),
            last_mission: Mutex::new(Some(last_mission)),
            staged_diff: Mutex::new(initial_diff),
        })
    }

    pub fn snapshot(&self) -> WorkspaceSnapshot {
        let db = self.db.lock().expect("db lock");
        let (active_provider_id, active_model) = db.get_active_model_selection();
        let providers = db.get_ai_provider_views();
        let llm_mode = providers
            .iter()
            .find(|p| p.id == active_provider_id)
            .map(|p| locality_str(p.locality).to_string())
            .unwrap_or_else(|| db.get_config("llm_mode", "local"));
        let last_mission = self.last_mission.lock().expect("mission lock").clone();
        let filter_preview = self.staged_diff.lock().expect("diff lock").clone();

        WorkspaceSnapshot {
            league: "Conquerors of Wraeclast (1.0.1)".to_string(),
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
            platform: detect_capabilities(),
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
        let result = run_guild_mission_with_inputs(
            inputs,
            prompt,
            &llm_mode,
            &self.filter_target,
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
        let current = self.staged_diff.lock().expect("diff lock").clone();
        let applied = apply_staged_filter_atomic(&self.filter_target, &self.backup_dir, &current)?;
        *self.staged_diff.lock().expect("diff lock") = applied.clone();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.filter_diff = Some(applied.clone());
            let db = self.db.lock().expect("db lock");
            let _ = db.update_mission_result(m);
        }
        Ok(applied)
    }

    pub fn rollback_filter(&self) -> Result<FilterDiff, String> {
        let current = self.staged_diff.lock().expect("diff lock").clone();
        let bak_path = current
            .backup_path
            .as_deref()
            .ok_or_else(|| "No hay archivo .bak previo disponible para revertir.".to_string())?;
        let bak_content =
            std::fs::read_to_string(bak_path).map_err(|e| format!("Error leyendo respaldo: {e}"))?;
        let parent = self
            .filter_target
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let tmp = parent.join(".open_atlas_rollback.tmp");
        std::fs::write(&tmp, &bak_content).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.filter_target).map_err(|e| e.to_string())?;
        // Consume the applied .bak -> .bak.restored so consecutive rollbacks walk back in history.
        let consumed = format!("{bak_path}.restored");
        let _ = std::fs::rename(bak_path, &consumed);

        let mut restored = stage_filter_proposal(&self.filter_target, &self.staging_dir, &bak_content)?;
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

    pub fn update_character_profile(&self, budget_exalted: f64, res_chaos: i32) -> Result<CharacterProfile, String> {
        let db = self.db.lock().expect("db lock");
        let profile = db.update_character_profile_patch(budget_exalted, res_chaos)?;
        let market_items = db.get_market_items();
        let restricted_count = market_items
            .iter()
            .filter(|i| i.price.state != crate::models::PriceState::Fresh)
            .count();
        if let Some(m) = self.last_mission.lock().expect("mission lock").as_mut() {
            m.upgrades = tool_trade2_link_builder(&profile, &market_items, &m.prompt);
            let in_budget = m
                .upgrades
                .iter()
                .filter(|u| {
                    u.price_state != crate::models::PriceState::Null
                        && u.est_exalted.is_some_and(|v| v <= profile.budget_exalted)
                })
                .count();
            let gap = tool_character_gap_analyzer(&profile);
            let mago_text = format!(
                "[perfil actualizado] {gap} Presupuesto: {:.0} Exalted.",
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
        Ok(profile)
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
                    "probe vivo GGG OK (catálogo PoE 2 demo offline en precios)".to_string()
                } else {
                    "probe GGG completado".to_string()
                };
                bucket.to_health(Some(measured_ms.max(1)), Some(leagues_note))
            }
            Err(err) => bucket.to_health(Some(measured_ms), Some(err)),
        };
        drop(bucket);

        // Attempt read-only PoE 2 economy feed ingestion (poe.ninja JSON or OPEN_ATLAS_MARKET_FEED_URL).
        let mut live_note: Option<String> = None;
        let disable_live = std::env::var("OPEN_ATLAS_DISABLE_LIVE_MARKET")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        if !disable_live {
            let feed_url = std::env::var("OPEN_ATLAS_MARKET_FEED_URL")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    "https://poe.ninja/poe2/api/economy/exchange/current/overview?league=Conquerors%20of%20Wraeclast&type=Currency".to_string()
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
                            eco_bucket.to_health(Some(eco_ms.max(1)), Some("poe.ninja en vivo aplicado".to_string()))
                        }
                        Ok(false) => eco_bucket.to_health(
                            Some(eco_ms.max(1)),
                            Some("Feed respondió sin tasas positivas válidas".to_string()),
                        ),
                        Err(e) => eco_bucket.to_health(Some(eco_ms.max(1)), Some(e)),
                    }
                }
                Err(err) => {
                    let err_note = err.clone();
                    eco_bucket.to_health(Some(eco_ms.max(1)), Some(err_note))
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
