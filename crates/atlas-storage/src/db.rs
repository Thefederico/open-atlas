use std::path::Path;

use chrono::Utc;
use rusqlite::{params, Connection};

use atlas_core::assert_no_poesessid;
pub use atlas_core::same_url_origin;
use atlas_ingest::{read_client_log_tail, LiveEconomyRates, TokenBucket};
use atlas_core::knowledge::validate_skill_manifest;
use atlas_core::models::{
    AiProviderRecord, AiProviderUpsert, AiProviderView, ArbitrageRoute, BreakerState,
    AtlasSessionEvent, CharacterImportMeta, CharacterProfile, CharacterProfileUpdate,
    CharacterSourceOrigin, ClientLogEvent, CreditAccountCache, CurrencyRates,
    GuildMissionResult, MarketItem, PriceState, ProviderApiFormat, ProviderLocality,
    SaveSetupRequest, SessionEventEnvelope, SetupConfig, SignalAuditEntry, SignalAuditSummary,
    SkillEntry, SourceHealth, TimeMachinePoint, TriplePrice,
};
use atlas_auth::{
    delete_provider_api_key, load_provider_api_key, store_provider_api_key, SecretVault,
};

pub struct AtlasDb {
    pub conn: Connection,
}

impl AtlasDb {
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("db mkdir error: {e}"))?;
        }
        let conn = Connection::open(path).map_err(|e| format!("sqlite open error: {e}"))?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 1500;
            PRAGMA foreign_keys = ON;
            ",
        )
        .map_err(|e| format!("sqlite pragma error: {e}"))?;

        let db = Self { conn };
        db.init_schema()?;
        db.ensure_system_defaults()?;
        enforce_owner_only_permissions(path);
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("sqlite mem error: {e}"))?;
        conn.execute_batch("PRAGMA busy_timeout = 1500; PRAGMA foreign_keys = ON;")
            .map_err(|e| format!("sqlite pragma error: {e}"))?;
        let db = Self { conn };
        db.init_schema()?;
        db.ensure_system_defaults()?;
        Ok(db)
    }

    fn init_schema(&self) -> Result<(), String> {
        self.conn
            .execute_batch(
                "
                CREATE TABLE IF NOT EXISTS league (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    active INTEGER NOT NULL,
                    started_utc TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS item_catalog (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    category TEXT NOT NULL,
                    ilvl INTEGER NOT NULL,
                    rarity TEXT NOT NULL,
                    trade2_url TEXT NOT NULL,
                    affixes_json TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS currency_rate_snapshot (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    league_id TEXT NOT NULL,
                    divine_in_exalted REAL,
                    chaos_in_exalted REAL,
                    divine_in_chaos REAL,
                    state TEXT NOT NULL,
                    timestamp_utc TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS market_price_snapshot (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    league_id TEXT NOT NULL,
                    item_id TEXT NOT NULL,
                    price_exalted REAL,
                    price_chaos REAL,
                    price_divine REAL,
                    state TEXT NOT NULL,
                    sample_size INTEGER NOT NULL,
                    age_minutes INTEGER,
                    change_24h_pct REAL,
                    source TEXT NOT NULL,
                    timestamp_utc TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS aggregated_candle (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    league_id TEXT NOT NULL,
                    item_id TEXT NOT NULL,
                    granularity TEXT NOT NULL,
                    bucket_ts TEXT NOT NULL,
                    median_exalted REAL,
                    mad_exalted REAL,
                    sample_size INTEGER NOT NULL,
                    state TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS arbitrage_opportunity (
                    id TEXT PRIMARY KEY,
                    league_id TEXT NOT NULL,
                    path TEXT NOT NULL,
                    net_profit_pct REAL,
                    gold_fee INTEGER NOT NULL,
                    slippage_pct REAL NOT NULL,
                    opportunity_score INTEGER,
                    leg_states_json TEXT NOT NULL,
                    excluded_reason TEXT
                );
                CREATE TABLE IF NOT EXISTS signal_audit_log (
                    id TEXT PRIMARY KEY,
                    route TEXT NOT NULL,
                    t0_score INTEGER NOT NULL,
                    outcome_t4h TEXT NOT NULL,
                    realized_pct REAL,
                    state TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS source_health_state (
                    source TEXT PRIMARY KEY,
                    breaker TEXT NOT NULL,
                    effective_cap_80pct INTEGER NOT NULL,
                    reported_limit INTEGER NOT NULL,
                    available_tokens REAL NOT NULL,
                    latency_ms INTEGER,
                    freshness TEXT NOT NULL,
                    last_error TEXT
                );
                CREATE TABLE IF NOT EXISTS user_config (
                    key TEXT PRIMARY KEY,
                    value TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS character_profile (
                    id TEXT PRIMARY KEY,
                    league_id TEXT NOT NULL,
                    source_origin TEXT NOT NULL DEFAULT 'unconfigured',
                    payload_json TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS credit_account_cache (
                    id TEXT PRIMARY KEY,
                    clerk_user_id TEXT,
                    display_name TEXT,
                    provider_label TEXT,
                    access_expires_at_utc TEXT,
                    balance_credits INTEGER,
                    tier TEXT NOT NULL DEFAULT 'local_free',
                    billing_mode TEXT NOT NULL DEFAULT 'local',
                    last_synced_utc TEXT
                );
                CREATE TABLE IF NOT EXISTS skill_registry (
                    id TEXT PRIMARY KEY,
                    name TEXT NOT NULL,
                    version TEXT NOT NULL,
                    model_profile TEXT NOT NULL,
                    max_steps INTEGER NOT NULL,
                    allowed_tools_json TEXT NOT NULL,
                    body TEXT NOT NULL DEFAULT '',
                    sha256 TEXT NOT NULL,
                    verified INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS mission_run (
                    mission_id TEXT PRIMARY KEY,
                    prompt TEXT NOT NULL,
                    llm_mode TEXT NOT NULL,
                    state TEXT NOT NULL,
                    retries INTEGER NOT NULL,
                    answer_summary TEXT NOT NULL,
                    result_json TEXT NOT NULL DEFAULT '',
                    created_utc TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS mission_step_log (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    mission_id TEXT NOT NULL,
                    step_index INTEGER NOT NULL,
                    role TEXT NOT NULL,
                    action TEXT NOT NULL,
                    privilege TEXT NOT NULL,
                    data_status TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    vetoed INTEGER NOT NULL
                );
                CREATE TABLE IF NOT EXISTS mission_artifact (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    mission_id TEXT NOT NULL,
                    kind TEXT NOT NULL,
                    status TEXT NOT NULL,
                    payload_json TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS scribe_memory (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    key TEXT NOT NULL,
                    summary TEXT NOT NULL,
                    updated_utc TEXT NOT NULL
                );
                CREATE TABLE IF NOT EXISTS session_events (
                    session_id TEXT NOT NULL,
                    seq INTEGER NOT NULL,
                    kind TEXT NOT NULL,
                    payload_json TEXT NOT NULL,
                    ignorable INTEGER NOT NULL DEFAULT 0,
                    created_at TEXT NOT NULL,
                    PRIMARY KEY (session_id, seq)
                );
                CREATE INDEX IF NOT EXISTS idx_session_events_session_seq
                    ON session_events(session_id, seq);
                ",
            )
            .map_err(|e| format!("schema init error: {e}"))?;
        // Safe migration for pre-existing SQLite files without `source_origin`.
        let _ = self.conn.execute(
            "ALTER TABLE character_profile ADD COLUMN source_origin TEXT NOT NULL DEFAULT 'unconfigured'",
            [],
        );
        // Ensure zero-config / security defaults exist even on upgraded databases.
        for (k, v) in [
            ("feature_ggg_oauth", "false"),
            ("mode_b_strict_hotkey", "true"),
            ("mode_b_hotkey", "Ctrl+Shift+D"),
            ("clerk_gateway_url", "https://auth.openatlas.app"),
            ("llm_mode", "local"),
            ("setup_completed", "false"),
        ] {
            let _ = self.conn.execute(
                "INSERT OR IGNORE INTO user_config (key, value) VALUES (?1, ?2)",
                params![k, v],
            );
        }
        let _ = self.conn.execute(
            "INSERT OR IGNORE INTO credit_account_cache (id, tier, billing_mode) VALUES ('active', 'local_free', 'local')",
            [],
        );
        Ok(())
    }

    /// Initializes non-dummy system capabilities only (built-in playbooks and unprobed rate-limiter buckets).
    /// Zero fake leagues, market prices, characters, candles, arbitrage routes, or client logs are ever inserted.
    fn ensure_system_defaults(&self) -> Result<(), String> {
        let ggg_bucket = TokenBucket::new("GGG Currency Exchange", 30);
        let ninja_bucket = TokenBucket::new("poe.ninja (PoE 2)", 60);
        let scout_bucket = TokenBucket::new("poe2scout", 40);
        let trade_bucket = TokenBucket::new("GGG trade2 (Manual Only)", 10);

        for h in [
            ggg_bucket.to_health(None, Some("Sin consultar todavía".to_string())),
            ninja_bucket.to_health(None, Some("Sin consultar todavía".to_string())),
            scout_bucket.to_health(None, Some("Sin consultar todavía".to_string())),
            trade_bucket.to_health(None, Some("Solo bajo demanda manual P0/P1".to_string())),
        ] {
            let _ = self.conn.execute(
                "INSERT OR IGNORE INTO source_health_state
                 (source, breaker, effective_cap_80pct, reported_limit, available_tokens, latency_ms, freshness, last_error)
                 VALUES (?1, ?2, ?3, ?4, ?5, NULL, 'NULL', ?6)",
                params![
                    h.source,
                    format!("{:?}", h.breaker).to_uppercase(),
                    h.effective_cap_80pct as i64,
                    h.reported_limit as i64,
                    h.available_tokens,
                    h.last_error
                ],
            );
        }

        // Built-in SkillRegistry playbooks with validated SHA-256 pinning (system code, not dummy user data).
        let skills = vec![
            (
                "filter_editor",
                "Editor Asistido de .filter",
                "1.0.1",
                "fast",
                6_i64,
                vec!["market_price_bundle".to_string(), "filter_stage_and_validate".to_string()],
                "Show high-value PoE 2 currency/Waystones & fail-safe SIN_DATOS items; stage + .bak.",
            ),
            (
                "upgrade_planner",
                "Plan de Upgrades con Presupuesto",
                "1.0.1",
                "reasoning",
                6,
                vec![
                    "character_gap_analyzer".to_string(),
                    "market_price_bundle".to_string(),
                    "trade2_link_builder".to_string(),
                ],
                "Close Chaos/Ele caps within Exalted budget; exclude NULL from sums.",
            ),
            (
                "campaign_audit",
                "Auditoría de Progreso / Campaña",
                "1.0.1",
                "fast",
                5,
                vec!["clientlog_session_summary".to_string(), "character_gap_analyzer".to_string()],
                "Tail Client.txt deaths & zone levels against PoE 2 Act/Atlas thresholds.",
            ),
        ];
        for (id, name, ver, profile_m, max_s, tools, body) in skills {
            let digest = validate_skill_manifest(id, name, &tools, body)?;
            let tools_json = serde_json::to_string(&tools).unwrap_or_else(|_| "[]".into());
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO skill_registry (id, name, version, model_profile, max_steps, allowed_tools_json, body, sha256, verified)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
                    params![id, name, ver, profile_m, max_s, tools_json, body, digest],
                )
                .map_err(|e| e.to_string())?;
        }

        Ok(())
    }

    pub fn upsert_source_health(&self, h: &SourceHealth) -> Result<(), String> {
        let breaker = format!("{:?}", h.breaker).to_uppercase();
        let fresh = format!("{:?}", h.freshness).to_uppercase();
        self.conn
            .execute(
                "INSERT INTO source_health_state
                 (source, breaker, effective_cap_80pct, reported_limit, available_tokens, latency_ms, freshness, last_error)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(source) DO UPDATE SET
                   breaker = excluded.breaker,
                   effective_cap_80pct = excluded.effective_cap_80pct,
                   reported_limit = excluded.reported_limit,
                   available_tokens = excluded.available_tokens,
                   latency_ms = excluded.latency_ms,
                   freshness = excluded.freshness,
                   last_error = excluded.last_error",
                params![
                    h.source,
                    breaker,
                    h.effective_cap_80pct as i64,
                    h.reported_limit as i64,
                    h.available_tokens,
                    h.latency_ms.map(|v| v as i64),
                    fresh,
                    h.last_error
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_config(&self, key: &str, default: &str) -> String {
        self.conn
            .query_row(
                "SELECT value FROM user_config WHERE key = ?1",
                params![key],
                |r| r.get(0),
            )
            .unwrap_or_else(|_| default.to_string())
    }

    pub fn set_config(&self, key: &str, value: &str) -> Result<(), String> {
        assert_no_poesessid(key, "user_config key")?;
        assert_no_poesessid(value, "user_config value")?;
        self.conn
            .execute(
                "INSERT INTO user_config (key, value) VALUES (?1, ?2)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![key, value],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_ai_providers(&self) -> Vec<AiProviderRecord> {
        let raw = self.get_config("ai_providers_json", "");
        if !raw.trim().is_empty() {
            if let Ok(list) = serde_json::from_str::<Vec<AiProviderRecord>>(&raw) {
                return list;
            }
        }
        default_ai_providers()
    }

    pub fn get_ai_provider_views(&self) -> Vec<AiProviderView> {
        self.get_ai_providers()
            .into_iter()
            .map(provider_to_view)
            .collect()
    }

    /// Migrates any legacy plaintext `api_key` stored in SQLite `user_config["ai_providers_json"]`
    /// into `SecretVault` and strips it from SQLite so plaintext BYOK keys never stay at rest in DB.
    pub fn migrate_legacy_provider_keys_to_vault(
        &self,
        vault: &dyn SecretVault,
    ) -> Result<usize, String> {
        let mut providers = self.get_ai_providers();
        let mut migrated = 0usize;
        let mut changed = false;
        for p in &mut providers {
            let trimmed = p.api_key.trim().to_string();
            if !trimmed.is_empty() {
                store_provider_api_key(vault, &p.id, &trimmed)?;
                p.api_key = String::new();
                migrated += 1;
                changed = true;
            }
        }
        if changed {
            self.save_ai_providers(&providers)?;
        }
        Ok(migrated)
    }

    pub fn resolve_provider_api_key(&self, vault: &dyn SecretVault, provider_id: &str) -> Option<String> {
        if let Ok(Some(secret)) = load_provider_api_key(vault, provider_id) {
            if !secret.trim().is_empty() {
                return Some(secret);
            }
        }
        // Fallback only for pre-migration rows in memory; callers should run migration on init.
        self.get_ai_providers()
            .into_iter()
            .find(|p| p.id == provider_id)
            .map(|p| p.api_key)
            .filter(|k| !k.trim().is_empty())
    }

    pub fn get_ai_provider_views_with_vault(&self, vault: &dyn SecretVault) -> Vec<AiProviderView> {
        self.get_ai_providers()
            .into_iter()
            .map(|mut p| {
                if let Ok(Some(secret)) = load_provider_api_key(vault, &p.id) {
                    p.api_key = secret;
                }
                provider_to_view(p)
            })
            .collect()
    }

    pub fn resolve_active_provider_with_vault(
        &self,
        vault: &dyn SecretVault,
    ) -> Option<(AiProviderRecord, String)> {
        let (mut provider, model) = self.resolve_active_provider()?;
        if let Ok(Some(secret)) = load_provider_api_key(vault, &provider.id) {
            provider.api_key = secret;
        }
        Some((provider, model))
    }

    /// Upserts a provider storing its `api_key` exclusively in `SecretVault` (empty string in SQLite).
    pub fn upsert_ai_provider_with_vault(
        &self,
        vault: &dyn SecretVault,
        input: AiProviderUpsert,
    ) -> Result<AiProviderRecord, String> {
        let incoming_key = input
            .api_key
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string);
        let clear_key = input.clear_api_key;
        let existing_prev = input
            .id
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .and_then(|eid| {
                self.get_ai_providers()
                    .into_iter()
                    .find(|p| p.id == eid)
                    .map(|p| {
                        let key = load_provider_api_key(vault, &p.id)
                            .ok()
                            .flatten()
                            .filter(|s| !s.trim().is_empty())
                            .unwrap_or_else(|| p.api_key.clone());
                        (p.base_url, key)
                    })
            });

        // Strip key before persisting metadata in SQLite.
        let mut metadata_input = input;
        if let Some(ref k) = incoming_key {
            assert_no_poesessid(k, "AI provider api_key")?;
        }
        metadata_input.api_key = Some(String::new());
        metadata_input.clear_api_key = true;
        let mut saved = self.upsert_ai_provider(metadata_input)?;

        // Decide vault secret preserving strict same-origin protection.
        let final_key = if clear_key {
            delete_provider_api_key(vault, &saved.id)?;
            String::new()
        } else if let Some(k) = incoming_key {
            store_provider_api_key(vault, &saved.id, &k)?;
            k
        } else if let Some((prev_url, prev_key)) = existing_prev {
            if !prev_key.is_empty() && same_url_origin(&saved.base_url, &prev_url) {
                store_provider_api_key(vault, &saved.id, &prev_key)?;
                prev_key
            } else {
                delete_provider_api_key(vault, &saved.id)?;
                String::new()
            }
        } else {
            delete_provider_api_key(vault, &saved.id)?;
            String::new()
        };

        // Ensure SQLite record always keeps `api_key: ""`.
        let mut providers = self.get_ai_providers();
        if let Some(rec) = providers.iter_mut().find(|p| p.id == saved.id) {
            rec.api_key = String::new();
        }
        self.save_ai_providers(&providers)?;
        saved.api_key = final_key;
        Ok(saved)
    }

    pub fn delete_ai_provider_with_vault(
        &self,
        vault: &dyn SecretVault,
        provider_id: &str,
    ) -> Result<(), String> {
        self.delete_ai_provider(provider_id)?;
        delete_provider_api_key(vault, provider_id)?;
        Ok(())
    }

    /// Appends a domain event to the append-only `session_events` log with monotonic `seq`.
    pub fn append_session_event(
        &self,
        session_id: &str,
        event: &AtlasSessionEvent,
        ignorable: bool,
    ) -> Result<SessionEventEnvelope, String> {
        let next_seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM session_events WHERE session_id = ?1",
                params![session_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("session_events seq query failed: {e}"))?;
        let kind = event.kind_name().to_string();
        let payload_json = serde_json::to_string(event)
            .map_err(|e| format!("session_events serialize failed: {e}"))?;
        assert_no_poesessid(&payload_json, "session_events payload")?;
        let created_at = Utc::now().to_rfc3339();
        self.conn
            .execute(
                "INSERT INTO session_events (session_id, seq, kind, payload_json, ignorable, created_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    next_seq,
                    kind,
                    payload_json,
                    if ignorable { 1_i64 } else { 0_i64 },
                    created_at
                ],
            )
            .map_err(|e| format!("session_events insert failed: {e}"))?;
        Ok(SessionEventEnvelope {
            session_id: session_id.to_string(),
            seq: next_seq,
            kind,
            event: event.clone(),
            ignorable,
            created_at,
        })
    }

    /// Loads ordered session events strictly after `after_seq`.
    pub fn get_session_events(
        &self,
        session_id: &str,
        after_seq: i64,
    ) -> Result<Vec<SessionEventEnvelope>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT session_id, seq, kind, payload_json, ignorable, created_at
                 FROM session_events
                 WHERE session_id = ?1 AND seq > ?2
                 ORDER BY seq ASC",
            )
            .map_err(|e| format!("session_events prepare failed: {e}"))?;
        let rows = stmt
            .query_map(params![session_id, after_seq], |r| {
                let sid: String = r.get(0)?;
                let seq: i64 = r.get(1)?;
                let kind: String = r.get(2)?;
                let payload_json: String = r.get(3)?;
                let ignorable_i: i64 = r.get(4)?;
                let created_at: String = r.get(5)?;
                Ok((sid, seq, kind, payload_json, ignorable_i != 0, created_at))
            })
            .map_err(|e| format!("session_events query failed: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            let (sid, seq, kind, payload_json, ignorable, created_at) =
                row.map_err(|e| format!("session_events row error: {e}"))?;
            let event: AtlasSessionEvent = serde_json::from_str(&payload_json)
                .map_err(|e| format!("session_events decode failed (seq {seq}): {e}"))?;
            out.push(SessionEventEnvelope {
                session_id: sid,
                seq,
                kind,
                event,
                ignorable,
                created_at,
            });
        }
        Ok(out)
    }

    pub fn get_latest_session_id(&self) -> Option<String> {
        self.conn
            .query_row(
                "SELECT session_id FROM session_events ORDER BY rowid DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .ok()
    }

    pub fn save_ai_providers(&self, providers: &[AiProviderRecord]) -> Result<(), String> {
        let json = serde_json::to_string(providers).map_err(|e| e.to_string())?;
        self.set_config("ai_providers_json", &json)
    }

    pub fn get_active_model_selection(&self) -> (String, String) {
        let providers = self.get_ai_providers();
        let saved_pid = self.get_config("active_provider_id", "");
        let saved_model = self.get_config("active_model", "");
        if !saved_pid.is_empty() {
            if let Some(p) = providers.iter().find(|p| p.id == saved_pid && p.enabled) {
                if p.models.iter().any(|m| m == &saved_model) {
                    return (p.id.clone(), saved_model);
                }
                if let Some(first) = p.models.first() {
                    return (p.id.clone(), first.clone());
                }
            }
        }

        let desired_locality = if self.get_config("llm_mode", "local") == "cloud" {
            ProviderLocality::Cloud
        } else {
            ProviderLocality::Local
        };
        if let Some(p) = providers
            .iter()
            .find(|p| p.enabled && p.locality == desired_locality && !p.models.is_empty())
            .or_else(|| providers.iter().find(|p| p.enabled && !p.models.is_empty()))
        {
            return (p.id.clone(), p.models[0].clone());
        }
        (String::new(), String::new())
    }

    pub fn resolve_active_provider(&self) -> Option<(AiProviderRecord, String)> {
        let (pid, model) = self.get_active_model_selection();
        if pid.is_empty() || model.is_empty() {
            return None;
        }
        let provider = self
            .get_ai_providers()
            .into_iter()
            .find(|p| p.id == pid && p.enabled)?;
        Some((provider, model))
    }

    pub fn set_active_model_selection(&self, provider_id: &str, model: &str) -> Result<(), String> {
        let providers = self.get_ai_providers();
        let provider = providers
            .iter()
            .find(|p| p.id == provider_id)
            .ok_or_else(|| format!("Proveedor '{provider_id}' no encontrado."))?;
        if !provider.enabled {
            return Err(format!("El proveedor '{}' está desactivado.", provider.name));
        }
        let clean_model = model.trim();
        if clean_model.is_empty() || !provider.models.iter().any(|m| m == clean_model) {
            return Err(format!(
                "El modelo '{clean_model}' no está configurado en {}.",
                provider.name
            ));
        }
        self.set_config("active_provider_id", &provider.id)?;
        self.set_config("active_model", clean_model)?;
        self.set_config("llm_mode", locality_str(provider.locality))?;
        Ok(())
    }

    pub fn upsert_ai_provider(&self, input: AiProviderUpsert) -> Result<AiProviderRecord, String> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err("El nombre del proveedor es obligatorio.".to_string());
        }
        assert_no_poesessid(&name, "AI provider name")?;
        let base_url = input.base_url.trim().trim_end_matches('/').to_string();
        assert_no_poesessid(&base_url, "AI provider base_url")?;
        if let Some(k) = input.api_key.as_deref() {
            assert_no_poesessid(k, "AI provider api_key")?;
        }
        if !(base_url.starts_with("http://") || base_url.starts_with("https://")) {
            return Err("La URL base debe empezar con http:// o https://.".to_string());
        }
        let mut models = Vec::new();
        for m in input.models {
            let trimmed = m.trim();
            if !trimmed.is_empty() && !models.iter().any(|existing: &String| existing == trimmed) {
                models.push(trimmed.to_string());
            }
        }
        if models.is_empty() {
            return Err("Agrega al menos un modelo (ej. qwen2.5:7b o gpt-4o-mini).".to_string());
        }

        let mut providers = self.get_ai_providers();
        let target_id = input.id.as_deref().map(str::trim).filter(|s| !s.is_empty());

        let saved_record = if let Some(existing_id) = target_id {
            if let Some(idx) = providers.iter().position(|p| p.id == existing_id) {
                let prev_key = providers[idx].api_key.clone();
                let same_origin = same_url_origin(&base_url, &providers[idx].base_url);
                let next_key = if input.clear_api_key {
                    String::new()
                } else if let Some(k) = input.api_key.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                    k.to_string()
                } else if same_origin {
                    prev_key
                } else {
                    String::new()
                };
                providers[idx] = AiProviderRecord {
                    id: existing_id.to_string(),
                    name,
                    locality: input.locality,
                    api_format: input.api_format,
                    base_url,
                    api_key: next_key,
                    models,
                    enabled: input.enabled,
                };
                providers[idx].clone()
            } else {
                let next_key = input
                    .api_key
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or("")
                    .to_string();
                let rec = AiProviderRecord {
                    id: sanitize_provider_id(existing_id, &providers),
                    name,
                    locality: input.locality,
                    api_format: input.api_format,
                    base_url,
                    api_key: next_key,
                    models,
                    enabled: input.enabled,
                };
                providers.push(rec.clone());
                rec
            }
        } else {
            let id = sanitize_provider_id(&name, &providers);
            let next_key = input
                .api_key
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let rec = AiProviderRecord {
                id,
                name,
                locality: input.locality,
                api_format: input.api_format,
                base_url,
                api_key: next_key,
                models,
                enabled: input.enabled,
            };
            providers.push(rec.clone());
            rec
        };

        self.save_ai_providers(&providers)?;
        self.sync_active_selection_after_provider_change(&providers, Some(&saved_record.id))?;
        Ok(saved_record)
    }

    pub fn delete_ai_provider(&self, provider_id: &str) -> Result<(), String> {
        let mut providers = self.get_ai_providers();
        let before = providers.len();
        providers.retain(|p| p.id != provider_id);
        if providers.len() == before {
            return Err(format!("Proveedor '{provider_id}' no encontrado."));
        }
        let json = serde_json::to_string(&providers).map_err(|e| e.to_string())?;
        self.set_config("ai_providers_json", &json)?;
        self.sync_active_selection_after_provider_change(&providers, None)?;
        Ok(())
    }

    fn sync_active_selection_after_provider_change(
        &self,
        providers: &[AiProviderRecord],
        preferred_id: Option<&str>,
    ) -> Result<(), String> {
        let cur_pid = self.get_config("active_provider_id", "");
        let cur_model = self.get_config("active_model", "");
        if let Some(p) = providers.iter().find(|p| p.id == cur_pid && p.enabled && !p.models.is_empty()) {
            let next_model = if p.models.iter().any(|m| m == &cur_model) {
                cur_model
            } else {
                p.models[0].clone()
            };
            self.set_config("active_provider_id", &p.id)?;
            self.set_config("active_model", &next_model)?;
            self.set_config("llm_mode", locality_str(p.locality))?;
            return Ok(());
        }

        if let Some(pref_id) = preferred_id {
            if let Some(p) = providers.iter().find(|p| p.id == pref_id && p.enabled && !p.models.is_empty()) {
                self.set_config("active_provider_id", &p.id)?;
                self.set_config("active_model", &p.models[0])?;
                self.set_config("llm_mode", locality_str(p.locality))?;
                return Ok(());
            }
        }

        if let Some(p) = providers.iter().find(|p| p.enabled && !p.models.is_empty()) {
            self.set_config("active_provider_id", &p.id)?;
            self.set_config("active_model", &p.models[0])?;
            self.set_config("llm_mode", locality_str(p.locality))?;
        } else {
            self.set_config("active_provider_id", "")?;
            self.set_config("active_model", "")?;
        }
        Ok(())
    }

    pub fn get_setup_config(&self, effective_filter_path: &Path) -> SetupConfig {
        let completed = self.get_config("setup_completed", "false") == "true";
        let poe2_install_path = self.get_config("poe2_install_path", "");
        let client_txt_path = self.get_config("client_txt_path", "");
        let saved_filter = self.get_config("filter_path", "");
        let filter_path = if saved_filter.is_empty() {
            effective_filter_path.display().to_string()
        } else {
            saved_filter
        };
        let league = self.get_config("active_league", "");
        let install_path_exists =
            !poe2_install_path.is_empty() && Path::new(&poe2_install_path).is_dir();
        let client_txt_exists =
            !client_txt_path.is_empty() && Path::new(&client_txt_path).is_file();
        let filter_path_exists = !filter_path.is_empty() && Path::new(&filter_path).is_file();
        SetupConfig {
            completed,
            poe2_install_path,
            client_txt_path,
            filter_path,
            league,
            client_txt_exists,
            install_path_exists,
            filter_path_exists,
        }
    }

    pub fn save_setup_config(&self, req: &SaveSetupRequest) -> Result<(), String> {
        let install = req.poe2_install_path.trim();
        let mut client_txt = req.client_txt_path.trim().to_string();
        let filter_path = req.filter_path.trim();
        let league = req.league.trim();

        for (label, val) in [
            ("poe2_install_path", install),
            ("client_txt_path", client_txt.as_str()),
            ("filter_path", filter_path),
            ("active_league", league),
        ] {
            if val.contains('\0') {
                return Err(format!("Ruta o valor inválido en {label}."));
            }
            if val.len() > 1024 {
                return Err(format!("Valor demasiado largo en {label}."));
            }
        }

        // Derive Client.txt from install directory when user left it empty and the file exists.
        if client_txt.is_empty() && !install.is_empty() {
            let candidate = Path::new(install).join("logs").join("Client.txt");
            if candidate.is_file() {
                client_txt = candidate.display().to_string();
            }
        }

        // Reject directory targets and non-.filter files to prevent arbitrary file overwrites.
        if !client_txt.is_empty() && Path::new(&client_txt).is_dir() {
            return Err("La ruta de Client.txt no puede ser una carpeta; selecciona el archivo Client.txt.".to_string());
        }
        if !filter_path.is_empty() {
            let fp = Path::new(filter_path);
            if fp.is_dir() {
                return Err("La ruta del filtro no puede ser una carpeta; debe terminar en .filter.".to_string());
            }
            if !filter_path.to_ascii_lowercase().ends_with(".filter") {
                return Err("La ruta del archivo de filtro debe terminar en .filter.".to_string());
            }
        }

        self.set_config("poe2_install_path", install)?;
        self.set_config("client_txt_path", &client_txt)?;
        self.set_config("filter_path", filter_path)?;
        self.set_config("active_league", league)?;
        self.set_config("setup_completed", "true")?;

        if !league.is_empty() {
            let slug: String = league
                .to_lowercase()
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
                .collect::<String>()
                .trim_matches('_')
                .to_string();
            let league_id = if slug.is_empty() {
                "custom_league".to_string()
            } else {
                slug
            };
            let _ = self.conn.execute("UPDATE league SET active = 0", []);
            self.conn
                .execute(
                    "INSERT INTO league (id, name, active, started_utc)
                     VALUES (?1, ?2, 1, ?3)
                     ON CONFLICT(id) DO UPDATE SET name = excluded.name, active = 1",
                    params![league_id, league, Utc::now().to_rfc3339()],
                )
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn save_setup_config_atomic(
        &self,
        req: &SaveSetupRequest,
    ) -> Result<Option<CharacterProfile>, String> {
        self.conn
            .execute_batch("BEGIN IMMEDIATE")
            .map_err(|e| e.to_string())?;
        let res = (|| {
            self.save_setup_config(req)?;
            if let Some(ref char_update) = req.character {
                let profile = self.save_manual_character_update_with_meta(
                    char_update,
                    req.character_meta.as_ref(),
                )?;
                Ok(Some(profile))
            } else {
                Ok(None)
            }
        })();
        match res {
            Ok(opt_profile) => {
                self.conn
                    .execute_batch("COMMIT")
                    .map_err(|e| e.to_string())?;
                Ok(opt_profile)
            }
            Err(err) => {
                let _ = self.conn.execute_batch("ROLLBACK");
                Err(err)
            }
        }
    }

    pub fn save_manual_character_update(
        &self,
        input: &CharacterProfileUpdate,
    ) -> Result<CharacterProfile, String> {
        self.save_manual_character_update_with_meta(input, None)
    }

    pub fn save_manual_character_update_with_meta(
        &self,
        input: &CharacterProfileUpdate,
        meta: Option<&CharacterImportMeta>,
    ) -> Result<CharacterProfile, String> {
        let name = input.name.trim();
        if name.is_empty() {
            return Err("El nombre del personaje es obligatorio.".to_string());
        }
        if name.chars().count() > 64 {
            return Err("El nombre del personaje no puede superar 64 caracteres.".to_string());
        }
        if !input.budget_exalted.is_finite() || input.budget_exalted < 0.0 {
            return Err("El presupuesto en Exalted debe ser >= 0.".to_string());
        }
        if !input.budget_divine.is_finite() || input.budget_divine < 0.0 {
            return Err("El presupuesto en Divine debe ser >= 0.".to_string());
        }
        if let Some(lvl) = input.level {
            if !(1..=100).contains(&lvl) {
                return Err("El nivel debe estar entre 1 y 100.".to_string());
            }
        }
        for (label, res) in [
            ("Fuego", input.res_fire),
            ("Frío", input.res_cold),
            ("Rayo", input.res_lightning),
            ("Caos", input.res_chaos),
        ] {
            if let Some(v) = res {
                if !(-100..=90).contains(&v) {
                    return Err(format!("Resistencia de {label} debe estar entre -100% y 90%."));
                }
            }
        }

        let current = self.get_character();
        let league_clean = {
            let l = input.league.trim();
            if l.is_empty() {
                self.get_config("active_league", "")
            } else {
                l.to_string()
            }
        };
        let same_char = current.name.trim().eq_ignore_ascii_case(name);
        let next_origin = if let Some(m_origin) = meta.and_then(|m| m.source_origin) {
            m_origin
        } else if current.source_origin != CharacterSourceOrigin::Unconfigured && same_char {
            current.source_origin
        } else {
            CharacterSourceOrigin::Manual
        };
        let next_slots = if let Some(slots) = meta.and_then(|m| m.slots.clone()) {
            slots
        } else if same_char {
            current.slots.clone()
        } else {
            Vec::new()
        };
        let next_gems = if let Some(gems) = meta.and_then(|m| m.gems.clone()) {
            gems
        } else if same_char {
            current.gems.clone()
        } else {
            Vec::new()
        };
        let next_passives = if let Some(p) = meta.and_then(|m| m.passive_nodes_count) {
            Some(p)
        } else if same_char {
            current.passive_nodes_count
        } else {
            None
        };
        let profile = CharacterProfile {
            name: name.to_string(),
            class_name: input.class_name.trim().to_string(),
            ascendancy: input.ascendancy.trim().to_string(),
            level: input.level,
            league: league_clean,
            area_tier: input.area_tier.trim().to_string(),
            life: input.life,
            energy_shield: input.energy_shield,
            spirit_used: input.spirit_used,
            spirit_max: input.spirit_max,
            res_fire: input.res_fire,
            res_cold: input.res_cold,
            res_lightning: input.res_lightning,
            res_chaos: input.res_chaos,
            budget_exalted: input.budget_exalted,
            budget_divine: input.budget_divine,
            slots: next_slots,
            source_origin: next_origin,
            gems: next_gems,
            passive_nodes_count: next_passives,
            updated_at_utc: Some(Utc::now().to_rfc3339()),
        };
        self.save_character_profile(&profile)?;
        Ok(profile)
    }

    pub fn get_rates(&self) -> CurrencyRates {
        let active_league = self.get_config("active_league", "");
        self.conn
            .query_row(
                "SELECT league_id, divine_in_exalted, chaos_in_exalted, divine_in_chaos, state, timestamp_utc
                 FROM currency_rate_snapshot ORDER BY id DESC LIMIT 1",
                [],
                |r| {
                    Ok(CurrencyRates {
                        league: r.get(0)?,
                        divine_in_exalted: r.get(1)?,
                        chaos_in_exalted: r.get(2)?,
                        divine_in_chaos: r.get(3)?,
                        state: parse_price_state(&r.get::<_, String>(4)?),
                        timestamp_utc: r.get(5)?,
                    })
                },
            )
            .unwrap_or(CurrencyRates {
                league: active_league,
                divine_in_exalted: None,
                chaos_in_exalted: None,
                divine_in_chaos: None,
                state: PriceState::Null,
                timestamp_utc: Utc::now().to_rfc3339(),
            })
    }

    pub fn save_character_profile(&self, profile: &CharacterProfile) -> Result<(), String> {
        let json = serde_json::to_string(profile).map_err(|e| e.to_string())?;
        assert_no_poesessid(&json, "character_profile")?;
        let league_id = if profile.league.trim().is_empty() {
            let cfg = self.get_config("active_league", "");
            if cfg.is_empty() {
                "default".to_string()
            } else {
                cfg
            }
        } else {
            profile.league.trim().to_string()
        };
        self.conn
            .execute(
                "INSERT INTO character_profile (id, league_id, source_origin, payload_json)
                 VALUES ('active_char', ?1, ?2, ?3)
                 ON CONFLICT(id) DO UPDATE SET
                    league_id = excluded.league_id,
                    source_origin = excluded.source_origin,
                    payload_json = excluded.payload_json",
                params![league_id, profile.source_origin.as_str(), json],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_character(&self) -> CharacterProfile {
        let row: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT source_origin, payload_json FROM character_profile WHERE id = 'active_char'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .ok();
        if let Some((origin_col, json)) = row {
            if let Ok(mut profile) = serde_json::from_str::<CharacterProfile>(&json) {
                profile.source_origin = CharacterSourceOrigin::from_db_str(
                    if origin_col.trim().is_empty() {
                        profile.source_origin.as_str()
                    } else {
                        &origin_col
                    },
                );
                return profile;
            }
        }
        CharacterProfile {
            name: String::new(),
            class_name: String::new(),
            ascendancy: String::new(),
            level: None,
            league: self.get_config("active_league", ""),
            area_tier: String::new(),
            life: None,
            energy_shield: None,
            spirit_used: None,
            spirit_max: None,
            res_fire: None,
            res_cold: None,
            res_lightning: None,
            res_chaos: None,
            budget_exalted: 0.0,
            budget_divine: 0.0,
            slots: vec![],
            source_origin: CharacterSourceOrigin::Unconfigured,
            gems: vec![],
            passive_nodes_count: None,
            updated_at_utc: None,
        }
    }

    pub fn sync_character_from_client_log(
        &self,
        events: &[ClientLogEvent],
    ) -> Result<CharacterProfile, String> {
        let mut profile = self.get_character();
        let mut changed = false;
        if let Some(last_zone) = events.iter().rev().find(|e| e.kind == "zone_enter") {
            if !last_zone.zone.trim().is_empty() {
                profile.area_tier = last_zone.zone.clone();
                changed = true;
            }
        }
        if let Some(last_lvl) = events.iter().rev().find(|e| e.kind == "level_up") {
            if let Some(pos) = last_lvl.detail.rfind("level ") {
                let digits: String = last_lvl.detail[pos + 6..]
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if let Ok(lvl) = digits.parse::<u16>() {
                    if lvl >= 1 {
                        profile.level = Some(lvl);
                        changed = true;
                    }
                }
            }
        }
        if changed {
            profile.source_origin = CharacterSourceOrigin::ClientLog;
            profile.updated_at_utc = Some(Utc::now().to_rfc3339());
            self.save_character_profile(&profile)?;
        }
        Ok(profile)
    }

    /// Reads non-secret Clerk session metadata + cached credit balance (ZERO tokens in SQLite).
    pub fn get_credit_account_cache(
        &self,
    ) -> (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
        CreditAccountCache,
    ) {
        self.conn
            .query_row(
                "SELECT clerk_user_id, display_name, provider_label, access_expires_at_utc,
                        balance_credits, tier, billing_mode, last_synced_utc
                 FROM credit_account_cache WHERE id = 'active'",
                [],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        CreditAccountCache {
                            balance_credits: r.get(4)?,
                            tier: r.get(5)?,
                            billing_mode: r.get(6)?,
                            last_synced_utc: r.get(7)?,
                        },
                    ))
                },
            )
            .unwrap_or_else(|_| {
                (
                    None,
                    None,
                    None,
                    None,
                    CreditAccountCache {
                        balance_credits: None,
                        tier: "local_free".into(),
                        billing_mode: "local".into(),
                        last_synced_utc: None,
                    },
                )
            })
    }

    pub fn upsert_clerk_session_meta(
        &self,
        clerk_user_id: &str,
        display_name: &str,
        provider_label: &str,
        access_expires_at_utc: &str,
        balance_credits: Option<i64>,
        tier: &str,
    ) -> Result<(), String> {
        assert_no_poesessid(clerk_user_id, "clerk_user_id")?;
        let now = Utc::now().to_rfc3339();
        self.conn
            .execute(
                "INSERT INTO credit_account_cache
                 (id, clerk_user_id, display_name, provider_label, access_expires_at_utc, balance_credits, tier, billing_mode, last_synced_utc)
                 VALUES ('active', ?1, ?2, ?3, ?4, ?5, ?6, COALESCE((SELECT billing_mode FROM credit_account_cache WHERE id = 'active'), 'local'), ?7)
                 ON CONFLICT(id) DO UPDATE SET
                    clerk_user_id = excluded.clerk_user_id,
                    display_name = excluded.display_name,
                    provider_label = excluded.provider_label,
                    access_expires_at_utc = excluded.access_expires_at_utc,
                    balance_credits = excluded.balance_credits,
                    tier = excluded.tier,
                    last_synced_utc = excluded.last_synced_utc",
                params![clerk_user_id, display_name, provider_label, access_expires_at_utc, balance_credits, tier, now],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn clear_clerk_session_meta(&self) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE credit_account_cache
                 SET clerk_user_id = NULL, display_name = NULL, provider_label = NULL,
                     access_expires_at_utc = NULL, balance_credits = NULL, tier = 'local_free',
                     billing_mode = 'local', last_synced_utc = NULL
                 WHERE id = 'active'",
                [],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn set_billing_mode(&self, mode: &str) -> Result<(), String> {
        let clean = match mode.trim().to_ascii_lowercase().as_str() {
            "cloud_credits" | "credits" => "cloud_credits",
            _ => "local",
        };
        self.conn
            .execute(
                "UPDATE credit_account_cache SET billing_mode = ?1 WHERE id = 'active'",
                params![clean],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn save_market_item_for_test(&self, item: &MarketItem) -> Result<(), String> {
        let affixes = serde_json::to_string(&item.affixes).unwrap_or_else(|_| "[]".into());
        self.conn
            .execute(
                "INSERT OR REPLACE INTO item_catalog (id, name, category, ilvl, rarity, trade2_url, affixes_json)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    item.id,
                    item.name,
                    item.category,
                    item.ilvl as i64,
                    item.rarity,
                    item.trade2_query_url,
                    affixes
                ],
            )
            .map_err(|e| e.to_string())?;
        let state_str = match item.price.state {
            PriceState::Fresh => "FRESH",
            PriceState::Stale => "STALE",
            PriceState::LowLiquidity => "LOW_LIQUIDITY",
            PriceState::Null => "NULL",
        };
        let league = self.get_config("active_league", "Standard");
        self.conn
            .execute(
                "INSERT INTO market_price_snapshot
                 (league_id, item_id, price_exalted, price_chaos, price_divine, state, sample_size, age_minutes, change_24h_pct, source, timestamp_utc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    league,
                    item.id,
                    item.price.exalted,
                    item.price.chaos,
                    item.price.divine,
                    state_str,
                    item.price.sample_size as i64,
                    item.price.age_minutes.map(|m| m as i64),
                    item.change_24h_pct,
                    item.price.source,
                    Utc::now().to_rfc3339()
                ],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_market_items(&self) -> Vec<MarketItem> {
        let mut stmt = match self.conn.prepare(
            "SELECT c.id, c.name, c.category, c.ilvl, c.rarity, c.trade2_url, c.affixes_json,
                    s.price_exalted, s.price_chaos, s.price_divine, s.state, s.sample_size,
                    s.age_minutes, s.change_24h_pct, s.source
             FROM item_catalog c
             JOIN market_price_snapshot s ON s.item_id = c.id
             WHERE s.id IN (SELECT MAX(id) FROM market_price_snapshot GROUP BY item_id)
             ORDER BY c.id",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };

        stmt.query_map([], |r| {
            let affixes_str: String = r.get(6)?;
            let affixes: Vec<String> = serde_json::from_str(&affixes_str).unwrap_or_default();
            Ok(MarketItem {
                id: r.get(0)?,
                name: r.get(1)?,
                category: r.get(2)?,
                ilvl: r.get::<_, i64>(3)? as u16,
                rarity: r.get(4)?,
                trade2_query_url: r.get(5)?,
                affixes,
                price: TriplePrice {
                    exalted: r.get(7)?,
                    chaos: r.get(8)?,
                    divine: r.get(9)?,
                    state: parse_price_state(&r.get::<_, String>(10)?),
                    sample_size: r.get::<_, i64>(11)? as u32,
                    age_minutes: r.get::<_, Option<i64>>(12)?.map(|v| v as u32),
                    source: r.get(14)?,
                },
                change_24h_pct: r.get(13)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_time_machine(&self, item_id: &str) -> Vec<TimeMachinePoint> {
        let mut stmt = match self.conn.prepare(
            "SELECT bucket_ts, median_exalted, mad_exalted, sample_size, state
             FROM aggregated_candle WHERE item_id = ?1 ORDER BY id ASC",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map(params![item_id], |r| {
            Ok(TimeMachinePoint {
                timestamp: r.get(0)?,
                median_exalted: r.get(1)?,
                mad_exalted: r.get(2)?,
                sample_size: r.get::<_, i64>(3)? as u32,
                state: parse_price_state(&r.get::<_, String>(4)?),
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_arbitrage_routes(&self) -> Vec<ArbitrageRoute> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, path, net_profit_pct, gold_fee, slippage_pct, opportunity_score, leg_states_json, excluded_reason
             FROM arbitrage_opportunity ORDER BY COALESCE(opportunity_score, -1) DESC",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], |r| {
            let legs_str: String = r.get(6)?;
            let leg_states: Vec<PriceState> = serde_json::from_str(&legs_str).unwrap_or_default();
            let reason: Option<String> = r.get(7)?;
            // Enforce NULL/Stale exclusion invariant even on read
            let has_bad_leg = leg_states.iter().any(|s| *s != PriceState::Fresh);
            let profit: Option<f64> = if has_bad_leg { None } else { r.get(2)? };
            let score: Option<u8> = if has_bad_leg {
                None
            } else {
                r.get::<_, Option<i64>>(5)?.map(|v| v as u8)
            };
            Ok(ArbitrageRoute {
                id: r.get(0)?,
                path: r.get(1)?,
                net_profit_pct: profit,
                gold_fee: r.get::<_, i64>(3)? as u32,
                slippage_pct: r.get(4)?,
                opportunity_score: score,
                leg_states,
                excluded_reason: reason,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_signal_audit(&self) -> SignalAuditSummary {
        let mut logs = Vec::new();
        if let Ok(mut stmt) = self.conn.prepare(
            "SELECT id, route, t0_score, outcome_t4h, realized_pct, state FROM signal_audit_log ORDER BY id DESC",
        ) {
            if let Ok(rows) = stmt.query_map([], |r| {
                Ok(SignalAuditEntry {
                    id: r.get(0)?,
                    route: r.get(1)?,
                    t0_score: r.get::<_, i64>(2)? as u8,
                    outcome_t4h: r.get(3)?,
                    realized_pct: r.get(4)?,
                    state: parse_price_state(&r.get::<_, String>(5)?),
                })
            }) {
                logs = rows.filter_map(Result::ok).collect();
            }
        }
        let total = logs.len() as u32;
        let null_count = logs.iter().filter(|l| l.state == PriceState::Null).count() as f64;
        let wins = logs
            .iter()
            .filter(|l| l.realized_pct.map(|p| p > 0.0).unwrap_or(false))
            .count() as f64;
        let verifiable = logs.iter().filter(|l| l.realized_pct.is_some()).count() as f64;
        let mut realized: Vec<f64> = logs.iter().filter_map(|l| l.realized_pct).collect();
        realized.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let median_return_pct = if realized.is_empty() {
            0.0
        } else {
            let mid = realized.len() / 2;
            if realized.len() % 2 == 0 {
                ((realized[mid - 1] + realized[mid]) / 2.0 * 100.0).round() / 100.0
            } else {
                (realized[mid] * 100.0).round() / 100.0
            }
        };
        SignalAuditSummary {
            total_signals: total,
            win_rate_pct: if verifiable > 0.0 {
                (wins / verifiable * 1000.0).round() / 10.0
            } else {
                0.0
            },
            median_return_pct,
            null_unverifiable_pct: if total > 0 {
                (null_count / total as f64 * 1000.0).round() / 10.0
            } else {
                0.0
            },
            recent_logs: logs,
        }
    }

    pub fn get_source_health(&self) -> Vec<SourceHealth> {
        let mut stmt = match self.conn.prepare(
            "SELECT source, breaker, effective_cap_80pct, reported_limit, available_tokens, latency_ms, freshness, last_error
             FROM source_health_state ORDER BY source",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], |r| {
            let b = match r.get::<_, String>(1)?.as_str() {
                "OPEN" => BreakerState::Open,
                "HALF_OPEN" | "HALFOPEN" => BreakerState::HalfOpen,
                _ => BreakerState::Closed,
            };
            Ok(SourceHealth {
                source: r.get(0)?,
                breaker: b,
                effective_cap_80pct: r.get::<_, i64>(2)? as u32,
                reported_limit: r.get::<_, i64>(3)? as u32,
                available_tokens: r.get(4)?,
                latency_ms: r.get::<_, Option<i64>>(5)?.map(|v| v as u32),
                freshness: parse_price_state(&r.get::<_, String>(6)?),
                last_error: r.get(7)?,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_skills(&self) -> Vec<SkillEntry> {
        let mut stmt = match self.conn.prepare(
            "SELECT id, name, version, model_profile, max_steps, allowed_tools_json, body, sha256 FROM skill_registry ORDER BY id",
        ) {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map([], |r| {
            let id: String = r.get(0)?;
            let name: String = r.get(1)?;
            let tools_str: String = r.get(5)?;
            let body: String = r.get(6)?;
            let stored_sha: String = r.get(7)?;
            let tools: Vec<String> = serde_json::from_str(&tools_str).unwrap_or_default();
            // Re-verify SHA-256 and tool/shell constraints on every load
            let verified = validate_skill_manifest(&id, &name, &tools, &body)
                .map(|computed| computed == stored_sha)
                .unwrap_or(false);
            Ok(SkillEntry {
                id,
                name,
                version: r.get(2)?,
                model_profile: r.get(3)?,
                max_steps: r.get::<_, i64>(4)? as u8,
                allowed_tools: tools,
                sha256: stored_sha,
                verified,
            })
        })
        .map(|rows| rows.filter_map(Result::ok).collect())
        .unwrap_or_default()
    }

    pub fn get_client_events(&self) -> Vec<ClientLogEvent> {
        let mut custom_path = self.get_config("client_txt_path", "");
        if custom_path.is_empty() {
            if let Ok(env_path) = std::env::var("OPEN_ATLAS_CLIENT_TXT") {
                custom_path = env_path;
            }
        }
        if !custom_path.is_empty() {
            return match read_client_log_tail(Path::new(&custom_path), 100) {
                Ok(events) => events,
                Err(err) => vec![ClientLogEvent {
                    timestamp: Utc::now().format("%Y/%m/%d %H:%M:%S").to_string(),
                    kind: "error".to_string(),
                    zone: "Client.txt".to_string(),
                    detail: err,
                }],
            };
        }
        vec![]
    }

    pub fn update_character_profile_patch(&self, budget_exalted: f64, res_chaos: Option<i32>) -> Result<CharacterProfile, String> {
        if !budget_exalted.is_finite() || budget_exalted < 0.0 {
            return Err("Presupuesto debe ser >= 0 y resistencia de Caos entre -100% y 90%.".to_string());
        }
        if let Some(rc) = res_chaos {
            if !(-100..=90).contains(&rc) {
                return Err("Presupuesto debe ser >= 0 y resistencia de Caos entre -100% y 90%.".to_string());
            }
        }
        let mut profile = self.get_character();
        profile.budget_exalted = budget_exalted;
        profile.res_chaos = res_chaos.map(|v| v as i16);
        profile.updated_at_utc = Some(Utc::now().to_rfc3339());
        self.save_character_profile(&profile)?;
        Ok(profile)
    }

    /// Applies verified live PoE 2 currency rates into SQLite WAL without fabricating NULL items
    /// or fake sample counts. Recomputes cross-currency conversions on non-NULL snapshots.
    pub fn apply_live_economy_rates(&self, live: &LiveEconomyRates) -> Result<bool, String> {
        let div = live.divine_in_exalted.filter(|v| v.is_finite() && *v > 0.0);
        let chaos = live.chaos_in_exalted.filter(|v| v.is_finite() && *v > 0.0);
        if div.is_none() && chaos.is_none() {
            return Ok(false);
        }
        let now = Utc::now().to_rfc3339();
        let prev = self.get_rates();
        let next_div = div.or(prev.divine_in_exalted);
        let next_chaos = chaos.or(prev.chaos_in_exalted);
        let next_div_in_chaos = live
            .divine_in_chaos
            .filter(|v| v.is_finite() && *v > 0.0)
            .or_else(|| match (next_div, next_chaos) {
                (Some(d), Some(c)) if d.is_finite() && d > 0.0 && c.is_finite() && c > 0.0 => {
                    Some(((d / c) * 100.0).round() / 100.0)
                }
                _ => None,
            });
        let active_league = {
            let l = self.get_config("active_league", "");
            if l.is_empty() {
                "default".to_string()
            } else {
                l
            }
        };
        let trade_exchange_url = if active_league != "default" && !active_league.trim().is_empty() {
            let encoded: String = url::form_urlencoded::byte_serialize(active_league.trim().as_bytes())
                .collect::<String>()
                .replace('+', "%20");
            format!("https://www.pathofexile.com/trade2/exchange/poe2/{encoded}")
        } else {
            "https://www.pathofexile.com/trade2".to_string()
        };
        self.conn
            .execute(
                "INSERT INTO currency_rate_snapshot (league_id, divine_in_exalted, chaos_in_exalted, divine_in_chaos, state, timestamp_utc)
                 VALUES (?1, ?2, ?3, ?4, 'FRESH', ?5)",
                params![active_league, next_div, next_chaos, next_div_in_chaos, now],
            )
            .map_err(|e| e.to_string())?;

        // Honest sample/liquidity indicator derived from reported exchange volume (never fabricated [val; 6]).
        let (honest_sample_size, honest_state) = match live.volume_primary {
            Some(vol) if vol.is_finite() && vol >= 5.0 => (vol.round().min(9999.0) as i64, "FRESH"),
            Some(vol) if vol.is_finite() && vol >= 1.0 => (vol.round() as i64, "LOW_LIQUIDITY"),
            _ => (1_i64, "LOW_LIQUIDITY"),
        };
        let upsert_market_item = |id: &str,
                                  name: &str,
                                  category: &str,
                                  px_ex: f64,
                                  px_ch: Option<f64>,
                                  px_div: Option<f64>,
                                  state: &str,
                                  sample_size: i64,
                                  chg: Option<f64>|
         -> Result<(), String> {
            self.conn
                .execute(
                    "INSERT INTO item_catalog (id, name, category, ilvl, rarity, trade2_url, affixes_json)
                     VALUES (?1, ?2, ?3, 1, 'Currency', ?4, '[]')
                     ON CONFLICT(id) DO UPDATE SET trade2_url = excluded.trade2_url",
                    params![id, name, category, trade_exchange_url],
                )
                .map_err(|e| e.to_string())?;
            let updated = self
                .conn
                .execute(
                    "UPDATE market_price_snapshot
                     SET price_exalted = ?1, price_chaos = ?2, price_divine = ?3, state = ?4, sample_size = ?5, age_minutes = 1, change_24h_pct = ?6, source = ?7, timestamp_utc = ?8
                     WHERE item_id = ?9",
                    params![px_ex, px_ch, px_div, state, sample_size, chg, live.source_label, now, id],
                )
                .map_err(|e| e.to_string())?;
            if updated == 0 {
                self.conn
                    .execute(
                        "INSERT INTO market_price_snapshot
                         (league_id, item_id, price_exalted, price_chaos, price_divine, state, sample_size, age_minutes, change_24h_pct, source, timestamp_utc)
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, ?8, ?9, ?10)",
                        params![active_league, id, px_ex, px_ch, px_div, state, sample_size, chg, live.source_label, now],
                    )
                    .map_err(|e| e.to_string())?;
            }
            Ok(())
        };

        if let Some(div_ex) = div {
            upsert_market_item(
                "divine_orb",
                "Divine Orb",
                "Currency",
                (div_ex * 100.0).round() / 100.0,
                next_div_in_chaos,
                Some(1.0),
                honest_state,
                honest_sample_size,
                None,
            )?;
        }
        if let Some(ch_ex) = next_chaos {
            let ch_div = next_div_in_chaos
                .filter(|v| v.is_finite() && *v > 0.0)
                .map(|d| ((1.0 / d) * 10000.0).round() / 10000.0);
            upsert_market_item(
                "chaos_orb",
                "Chaos Orb",
                "Currency",
                (ch_ex * 100.0).round() / 100.0,
                Some(1.0),
                ch_div,
                honest_state,
                honest_sample_size,
                None,
            )?;
        }
        for q in &live.currencies {
            let clean_id: String = q
                .id
                .chars()
                .map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_lowercase() } else { '_' })
                .collect();
            if clean_id.is_empty() {
                continue;
            }
            let item_id = format!("poe2_{clean_id}");
            let (q_samples, q_state) = match q.volume_primary {
                Some(vol) if vol.is_finite() && vol >= 5.0 => (vol.round().min(9999.0) as i64, "FRESH"),
                Some(vol) if vol.is_finite() && vol >= 1.0 => (vol.round() as i64, "LOW_LIQUIDITY"),
                _ => (1_i64, "LOW_LIQUIDITY"),
            };
            let px_ex = (q.price_exalted * 100.0).round() / 100.0;
            let px_ch = next_chaos
                .filter(|c| c.is_finite() && *c > 0.0)
                .map(|c| ((q.price_exalted / c) * 100.0).round() / 100.0);
            let px_div = next_div
                .filter(|d| d.is_finite() && *d > 0.0)
                .map(|d| ((q.price_exalted / d) * 10000.0).round() / 10000.0);
            upsert_market_item(
                &item_id,
                &q.name,
                &q.category,
                px_ex,
                px_ch,
                px_div,
                q_state,
                q_samples,
                q.change_24h_pct,
            )?;
        }

        // Recompute cross-currency ratios (chaos/divine) for all existing non-NULL items while keeping NULL rows untouched.
        if let (Some(d_ex), Some(c_ex)) = (next_div, next_chaos) {
            if d_ex.is_finite() && d_ex > 0.0 && c_ex.is_finite() && c_ex > 0.0 {
                self.conn
                    .execute(
                        "UPDATE market_price_snapshot
                         SET price_chaos = ROUND(price_exalted / ?1, 2),
                             price_divine = ROUND(price_exalted / ?2, 4)
                         WHERE item_id NOT IN ('divine_orb', 'chaos_orb')
                           AND state != 'NULL'
                           AND price_exalted IS NOT NULL
                           AND price_exalted > 0",
                        params![c_ex, d_ex],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }

        // Prevent mixing non-live candles with a live divine_in_exalted divisor.
        if let Some(div_ex) = div {
            let was_non_live = self.get_config("market_feed_mode", "empty") != "live";
            let bucket_ts = Utc::now().format("%H:%M").to_string();
            if was_non_live {
                self.conn
                    .execute(
                        "DELETE FROM aggregated_candle WHERE item_id = 'divine_orb'",
                        [],
                    )
                    .map_err(|e| e.to_string())?;
            }
            self.conn
                .execute(
                    "DELETE FROM aggregated_candle WHERE item_id = 'divine_orb' AND bucket_ts = ?1",
                    params![bucket_ts],
                )
                .map_err(|e| e.to_string())?;
            self.conn
                .execute(
                    "INSERT INTO aggregated_candle (league_id, item_id, granularity, bucket_ts, median_exalted, mad_exalted, sample_size, state)
                     VALUES (?1, 'divine_orb', 'live', ?2, ?3, NULL, ?4, ?5)",
                    params![
                        active_league,
                        bucket_ts,
                        (div_ex * 100.0).round() / 100.0,
                        honest_sample_size,
                        honest_state
                    ],
                )
                .map_err(|e| e.to_string())?;
        }

        // Invalidate any stale arbitrage profit when switching to live rates without a live multi-leg orderbook.
        self.conn
            .execute(
                "UPDATE arbitrage_opportunity
                 SET net_profit_pct = NULL,
                     opportunity_score = NULL,
                     excluded_reason = 'Sin orderbook multi-leg en vivo: verificar spreads reales manualmente en Currency Exchange.'
                 WHERE net_profit_pct IS NOT NULL",
                [],
            )
            .map_err(|e| e.to_string())?;

        self.set_config("market_feed_mode", "live")?;
        Ok(true)
    }

    pub fn update_mission_result(&self, mission: &GuildMissionResult) -> Result<(), String> {
        let result_json = serde_json::to_string(mission).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE mission_run SET result_json = ?1, answer_summary = ?2 WHERE mission_id = ?3",
                params![result_json, mission.answer_summary, mission.mission_id],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn get_recent_scribe_memory(&self, limit: usize) -> Vec<String> {
        let mut stmt = match self
            .conn
            .prepare("SELECT summary FROM scribe_memory ORDER BY id DESC LIMIT ?1")
        {
            Ok(s) => s,
            Err(_) => return vec![],
        };
        stmt.query_map(params![limit as i64], |r| r.get(0))
            .map(|rows| rows.filter_map(Result::ok).collect())
            .unwrap_or_default()
    }

    pub fn get_last_mission(&self) -> Option<GuildMissionResult> {
        let json: String = self
            .conn
            .query_row(
                "SELECT result_json FROM mission_run WHERE result_json != '' ORDER BY created_utc DESC LIMIT 1",
                [],
                |r| r.get(0),
            )
            .ok()?;
        serde_json::from_str(&json).ok()
    }

    pub fn log_mission_and_memory(
        &self,
        mission: &GuildMissionResult,
    ) -> Result<(), String> {
        let now = Utc::now().to_rfc3339();
        let state_str = format!("{:?}", mission.state).to_uppercase();
        let result_json = serde_json::to_string(mission).unwrap_or_default();
        self.conn
            .execute(
                "INSERT OR REPLACE INTO mission_run (mission_id, prompt, llm_mode, state, retries, answer_summary, result_json, created_utc)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    mission.mission_id,
                    mission.prompt,
                    mission.llm_mode,
                    state_str,
                    mission.retries as i64,
                    mission.answer_summary,
                    result_json,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;

        for step in &mission.steps {
            let role_str = format!("{:?}", step.role);
            let status_str = format!("{:?}", step.data_status).to_uppercase();
            self.conn
                .execute(
                    "INSERT INTO mission_step_log (mission_id, step_index, role, action, privilege, data_status, summary, vetoed)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![
                        mission.mission_id,
                        step.step_index as i64,
                        role_str,
                        step.action,
                        step.privilege,
                        status_str,
                        step.summary,
                        if step.vetoed { 1 } else { 0 }
                    ],
                )
                .map_err(|e| e.to_string())?;
        }

        if let Some(diff) = &mission.filter_diff {
            let payload = serde_json::to_string(diff).unwrap_or_default();
            let status = format!("{:?}", diff.stage_state);
            self.conn
                .execute(
                    "INSERT INTO mission_artifact (mission_id, kind, status, payload_json) VALUES (?1, 'FilterDiffArtifact', ?2, ?3)",
                    params![mission.mission_id, status, payload],
                )
                .map_err(|e| e.to_string())?;
        }

        self.conn
            .execute(
                "INSERT INTO scribe_memory (key, summary, updated_utc) VALUES (?1, ?2, ?3)",
                params![mission.mission_id, mission.memory_note, now],
            )
            .map_err(|e| e.to_string())?;

        // Strictly bounded rolling compaction: at most 5 recent missions + 1 capped `compact_window` row.
        let non_compact_count: i64 = self
            .conn
            .query_row(
                "SELECT COUNT(*) FROM scribe_memory WHERE key != 'compact_window'",
                [],
                |r| r.get(0),
            )
            .unwrap_or(0);
        if non_compact_count > 5 {
            let excess = non_compact_count - 5;
            let mut old_stmt = self
                .conn
                .prepare("SELECT id, summary FROM scribe_memory WHERE key != 'compact_window' ORDER BY id ASC LIMIT ?1")
                .map_err(|e| e.to_string())?;
            let olds: Vec<(i64, String)> = old_stmt
                .query_map(params![excess], |r| Ok((r.get(0)?, r.get(1)?)))
                .map_err(|e| e.to_string())?
                .filter_map(Result::ok)
                .collect();
            if !olds.is_empty() {
                let existing_compact: String = self
                    .conn
                    .query_row(
                        "SELECT summary FROM scribe_memory WHERE key = 'compact_window' ORDER BY id DESC LIMIT 1",
                        [],
                        |r| r.get(0),
                    )
                    .unwrap_or_default();
                let mut parts: Vec<String> = Vec::new();
                let prev_body = strip_compact_prefix(&existing_compact);
                if !prev_body.is_empty() {
                    parts.push(truncate_chars(prev_body, 140));
                }
                for (_, s) in &olds {
                    let clean = strip_compact_prefix(s);
                    if !clean.is_empty() {
                        parts.push(truncate_chars(clean, 64));
                    }
                }
                let joined = parts.join(" · ");
                let tail = keep_last_chars(&joined, 280);
                let compacted = format!("Resumen compactado: {tail}");
                let max_old_id = olds.iter().map(|(id, _)| *id).max().unwrap_or(0);
                self.conn
                    .execute(
                        "DELETE FROM scribe_memory WHERE key != 'compact_window' AND id <= ?1",
                        params![max_old_id],
                    )
                    .map_err(|e| e.to_string())?;
                self.conn
                    .execute("DELETE FROM scribe_memory WHERE key = 'compact_window'", [])
                    .map_err(|e| e.to_string())?;
                self.conn
                    .execute(
                        "INSERT INTO scribe_memory (key, summary, updated_utc) VALUES ('compact_window', ?1, ?2)",
                        params![compacted, now],
                    )
                    .map_err(|e| e.to_string())?;
                let _ = self.conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE);");
            }
        }

        Ok(())
    }
}

fn strip_compact_prefix(s: &str) -> &str {
    let mut cur = s.trim();
    loop {
        if let Some(rest) = cur.strip_prefix("Resumen compactado:") {
            cur = rest.trim();
        } else if cur.starts_with("Resumen compactado (") {
            if let Some(idx) = cur.find("):") {
                cur = cur[idx + 2..].trim();
            } else {
                break;
            }
        } else {
            break;
        }
    }
    cur
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let single = s.replace(['\r', '\n'], " ");
    let mut iter = single.chars();
    let collected: String = iter.by_ref().take(max_chars).collect();
    if iter.next().is_some() {
        let shortened: String = collected.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{shortened}…")
    } else {
        collected
    }
}

fn keep_last_chars(s: &str, max_chars: usize) -> String {
    let chars: Vec<char> = s.chars().collect();
    if chars.len() <= max_chars {
        s.to_string()
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}



#[cfg(unix)]
fn enforce_owner_only_permissions(path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    for suffix in ["", "-wal", "-shm"] {
        let mut os = path.as_os_str().to_os_string();
        if !suffix.is_empty() {
            os.push(suffix);
        }
        let target = std::path::PathBuf::from(os);
        if target.exists() {
            let _ = std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600));
        }
    }
}

#[cfg(not(unix))]
fn enforce_owner_only_permissions(_path: &Path) {}

pub fn parse_price_state(s: &str) -> PriceState {
    match s.to_uppercase().as_str() {
        "FRESH" => PriceState::Fresh,
        "STALE" => PriceState::Stale,
        "LOW_LIQUIDITY" | "LOWLIQUIDITY" => PriceState::LowLiquidity,
        _ => PriceState::Null,
    }
}

pub fn locality_str(locality: ProviderLocality) -> &'static str {
    match locality {
        ProviderLocality::Local => "local",
        ProviderLocality::Cloud => "cloud",
    }
}

pub fn default_ai_providers() -> Vec<AiProviderRecord> {
    vec![
        AiProviderRecord {
            id: "ollama_local".to_string(),
            name: "Ollama Local".to_string(),
            locality: ProviderLocality::Local,
            api_format: ProviderApiFormat::OpenAi,
            base_url: "http://127.0.0.1:11434/v1".to_string(),
            api_key: String::new(),
            models: vec!["qwen2.5:7b".to_string(), "llama3.1:8b".to_string()],
            enabled: true,
        },
        AiProviderRecord {
            id: "openai_cloud".to_string(),
            name: "OpenAI".to_string(),
            locality: ProviderLocality::Cloud,
            api_format: ProviderApiFormat::OpenAi,
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: String::new(),
            models: vec![
                "gpt-4o-mini".to_string(),
                "gpt-4.1-mini".to_string(),
                "gpt-4o".to_string(),
            ],
            enabled: false,
        },
    ]
}

fn mask_api_key(key: &str) -> (bool, String) {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return (false, String::new());
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() >= 8 {
        let tail: String = chars[chars.len() - 4..].iter().collect();
        (true, format!("••••{tail}"))
    } else {
        (true, "••••".to_string())
    }
}

pub fn provider_to_view(p: AiProviderRecord) -> AiProviderView {
    let (has_api_key, api_key_hint) = mask_api_key(&p.api_key);
    AiProviderView {
        id: p.id,
        name: p.name,
        locality: p.locality,
        api_format: p.api_format,
        base_url: p.base_url,
        has_api_key,
        api_key_hint,
        models: p.models,
        enabled: p.enabled,
    }
}

fn sanitize_provider_id(seed: &str, existing: &[AiProviderRecord]) -> String {
    let mut base: String = seed
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    while base.contains("__") {
        base = base.replace("__", "_");
    }
    let base = base.trim_matches('_').to_string();
    let base = if base.is_empty() {
        "provider".to_string()
    } else {
        base
    };
    if !existing.iter().any(|p| p.id == base) {
        return base;
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base}_{idx}");
        if !existing.iter().any(|p| p.id == candidate) {
            return candidate;
        }
        idx += 1;
    }
}
