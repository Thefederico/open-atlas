use std::path::PathBuf;
use std::sync::Mutex;

use crate::db::AtlasDb;
use crate::guild::{build_poe2_filter_text, run_guild_mission};
use crate::ingest::{probe_live_currency_feed, TokenBucket};
use crate::knowledge::{poe2_verified_facts, validate_skill_manifest};
use crate::models::{FilterDiff, GuildMissionResult, LibraryRuleDto, SkillEntry, WorkspaceSnapshot};
use crate::platform::{apply_staged_filter_atomic, detect_capabilities, stage_filter_proposal};

pub struct AppState {
    pub db: Mutex<AtlasDb>,
    pub workspace_dir: PathBuf,
    pub filter_target: PathBuf,
    pub staging_dir: PathBuf,
    pub backup_dir: PathBuf,
    pub last_mission: Mutex<Option<GuildMissionResult>>,
    pub staged_diff: Mutex<FilterDiff>,
}

impl AppState {
    pub fn initialize(base_dir: PathBuf) -> Result<Self, String> {
        let db_path = base_dir.join("open_atlas.sqlite");
        let db = AtlasDb::open(&db_path)?;
        let filter_target = base_dir.join("filters").join("OpenAtlas.filter");
        let staging_dir = base_dir.join("staging");
        let backup_dir = base_dir.join("backups");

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

        Ok(Self {
            db: Mutex::new(db),
            workspace_dir: base_dir,
            filter_target,
            staging_dir,
            backup_dir,
            last_mission: Mutex::new(Some(last_mission)),
            staged_diff: Mutex::new(initial_diff),
        })
    }

    pub fn snapshot(&self) -> WorkspaceSnapshot {
        let db = self.db.lock().expect("db lock");
        let llm_mode = db.get_config("llm_mode", "local");
        let credits: f64 = db.get_config("credits_usd", "4.82").parse().unwrap_or(4.82);
        let last_mission = self.last_mission.lock().expect("mission lock").clone();
        let filter_preview = self.staged_diff.lock().expect("diff lock").clone();

        WorkspaceSnapshot {
            league: "Conquerors of Wraeclast (1.0.1)".to_string(),
            llm_mode,
            llm_credits_usd: credits,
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

    pub fn set_llm_mode(&self, mode: &str) -> Result<WorkspaceSnapshot, String> {
        let normalized = if mode == "cloud" { "cloud" } else { "local" };
        {
            let db = self.db.lock().expect("db lock");
            db.set_config("llm_mode", normalized)?;
        }
        Ok(self.snapshot())
    }

    pub fn execute_mission(
        &self,
        prompt: &str,
        simulate_flaw_first: bool,
    ) -> Result<GuildMissionResult, String> {
        let prev_bak = self.staged_diff.lock().expect("diff lock").backup_path.clone();
        let result = {
            let db = self.db.lock().expect("db lock");
            let llm_mode = db.get_config("llm_mode", "local");
            run_guild_mission(
                &db,
                prompt,
                &llm_mode,
                &self.filter_target,
                &self.staging_dir,
                if simulate_flaw_first { 1 } else { 0 },
            )
        };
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
        let mut restored = stage_filter_proposal(&self.filter_target, &self.staging_dir, &bak_content)?;
        restored.backup_path = find_latest_backup(&self.backup_dir).map(|p| p.display().to_string());
        *self.staged_diff.lock().expect("diff lock") = restored.clone();
        Ok(restored)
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

    /// Exercises real TokenBucket 80% + CircuitBreaker probe against GGG CDN / poe2scout,
    /// persisting honest health/stale state in SQLite WAL without fabricating prices.
    pub fn refresh_market_sources(&self) -> WorkspaceSnapshot {
        {
            let db = self.db.lock().expect("db lock");
            let mut bucket = TokenBucket::new("GGG Currency Exchange", 30);
            bucket.apply_rate_limit_header("30:60:120");
            match probe_live_currency_feed(
                &mut bucket,
                "https://www.pathofexile.com/api/trade2/data/leagues",
            ) {
                Ok(_) => {
                    let _ = db.upsert_source_health(&bucket.to_health(Some(48), None));
                }
                Err(err) => {
                    let _ = db.upsert_source_health(&bucket.to_health(None, Some(err)));
                }
            }
        }
        self.snapshot()
    }

    pub fn validate_skill(
        &self,
        id: &str,
        name: &str,
        allowed_tools: Vec<String>,
        body: &str,
    ) -> Result<SkillEntry, String> {
        let sha = validate_skill_manifest(id, name, &allowed_tools, body)?;
        Ok(SkillEntry {
            id: id.to_string(),
            name: name.to_string(),
            version: "1.0.1".to_string(),
            model_profile: "fast".to_string(),
            max_steps: 6,
            allowed_tools,
            sha256: sha,
            verified: true,
        })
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
