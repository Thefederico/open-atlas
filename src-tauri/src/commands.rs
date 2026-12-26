use std::path::PathBuf;
use std::sync::Mutex;

use crate::db::AtlasDb;
use crate::guild::{build_poe2_filter_text, run_guild_mission};
use crate::knowledge::poe2_verified_facts;
use crate::models::{FilterDiff, GuildMissionResult, LibraryRuleDto, WorkspaceSnapshot};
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

        // Ensure an initial target .filter exists inside our sandboxed app workspace
        if !filter_target.exists() {
            if let Some(p) = filter_target.parent() {
                let _ = std::fs::create_dir_all(p);
            }
            let baseline = "# Open Atlas baseline PoE 2 filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
            let _ = std::fs::write(&filter_target, baseline);
        }

        let initial_proposal = build_poe2_filter_text("T11 Conquerors · Vespera_Lich");
        let initial_diff = stage_filter_proposal(&filter_target, &staging_dir, &initial_proposal)?;

        Ok(Self {
            db: Mutex::new(db),
            workspace_dir: base_dir,
            filter_target,
            staging_dir,
            backup_dir,
            last_mission: Mutex::new(None),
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
            client_events: db.get_sample_client_events(),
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
        if let Some(diff) = &result.filter_diff {
            *self.staged_diff.lock().expect("diff lock") = diff.clone();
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
            .ok_or_else(|| "No .bak backup recorded yet for rollback".to_string())?;
        let bak_content =
            std::fs::read_to_string(bak_path).map_err(|e| format!("read backup failed: {e}"))?;
        let restored = stage_filter_proposal(&self.filter_target, &self.staging_dir, &bak_content)?;
        let parent = self
            .filter_target
            .parent()
            .unwrap_or_else(|| std::path::Path::new("."));
        let tmp = parent.join(".open_atlas_rollback.tmp");
        std::fs::write(&tmp, &bak_content).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.filter_target).map_err(|e| e.to_string())?;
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
}
