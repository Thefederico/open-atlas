use std::path::Path;

use chrono::Utc;
use rusqlite::{params, Connection};

use crate::auth::assert_no_poesessid;
use crate::ingest::{
    normalize_triple_price, parse_client_log_lines, read_client_log_tail, LiveEconomyRates,
    TokenBucket,
};
use crate::knowledge::validate_skill_manifest;
use crate::models::{
    AiProviderRecord, AiProviderUpsert, AiProviderView, ArbitrageRoute, BreakerState,
    CharacterProfile, CharacterSlot, CharacterSourceOrigin, ClientLogEvent, CreditAccountCache,
    CurrencyRates, GuildMissionResult, MarketItem, PriceState, ProviderApiFormat, ProviderLocality,
    SignalAuditEntry, SignalAuditSummary, SkillEntry, SourceHealth, TimeMachinePoint, TriplePrice,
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
        db.seed_if_empty()?;
        enforce_owner_only_permissions(path);
        Ok(db)
    }

    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory().map_err(|e| format!("sqlite mem error: {e}"))?;
        conn.execute_batch("PRAGMA busy_timeout = 1500; PRAGMA foreign_keys = ON;")
            .map_err(|e| format!("sqlite pragma error: {e}"))?;
        let db = Self { conn };
        db.init_schema()?;
        db.seed_if_empty()?;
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
                    source_origin TEXT NOT NULL DEFAULT 'seed',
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
                ",
            )
            .map_err(|e| format!("schema init error: {e}"))?;
        // Safe migration for pre-existing SQLite files without `source_origin`.
        let _ = self.conn.execute(
            "ALTER TABLE character_profile ADD COLUMN source_origin TEXT NOT NULL DEFAULT 'seed'",
            [],
        );
        // Ensure zero-config / security defaults exist even on upgraded databases.
        for (k, v) in [
            ("feature_ggg_oauth", "false"),
            ("mode_b_strict_hotkey", "true"),
            ("mode_b_hotkey", "Ctrl+Shift+D"),
            ("clerk_gateway_url", "https://auth.openatlas.app"),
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

    fn seed_if_empty(&self) -> Result<(), String> {
        let count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM league", [], |r| r.get(0))
            .map_err(|e| format!("count league error: {e}"))?;
        if count > 0 {
            return Ok(());
        }

        let now = Utc::now().to_rfc3339();
        self.conn
            .execute(
                "INSERT INTO league (id, name, active, started_utc) VALUES (?1, ?2, 1, ?3)",
                params![
                    "conquerors_1_0",
                    "Conquerors of Wraeclast (1.0.1)",
                    "2026-12-11T19:00:00Z"
                ],
            )
            .map_err(|e| e.to_string())?;

        self.conn
            .execute(
                "INSERT INTO user_config (key, value) VALUES ('llm_mode', 'local')",
                [],
            )
            .map_err(|e| e.to_string())?;

        let div_in_ex = 112.0_f64;
        let ch_in_ex = 3.2_f64;
        self.conn
            .execute(
                "INSERT INTO currency_rate_snapshot (league_id, divine_in_exalted, chaos_in_exalted, divine_in_chaos, state, timestamp_utc)
                 VALUES (?1, ?2, ?3, ?4, 'FRESH', ?5)",
                params![
                    "conquerors_1_0",
                    div_in_ex,
                    ch_in_ex,
                    (div_in_ex / ch_in_ex * 10.0).round() / 10.0,
                    now
                ],
            )
            .map_err(|e| e.to_string())?;

        // Seed items including fresh, low-liquidity, stale, and NULL (SIN_DATOS) items.
        let items: Vec<(&str, &str, &str, u16, &str, Vec<f64>, Option<u32>, Option<f64>, &str, Vec<&str>)> = vec![
            (
                "divine_orb",
                "Divine Orb",
                "Currency",
                1,
                "Currency",
                vec![110.0, 111.5, 112.0, 112.0, 113.0, 114.0, 111.8, 112.4],
                Some(4),
                Some(3.7),
                "https://www.pathofexile.com/trade2/search/poe2/Conquerors",
                vec!["Reforge numeric values of explicit modifiers", "Endgame reserve currency"],
            ),
            (
                "svalinn_shield",
                "Svalinn (Crucible Tower Shield)",
                "Shield",
                79,
                "Unique",
                vec![280.0, 290.0, 295.0, 300.0, 305.0, 315.0],
                Some(9),
                Some(6.2),
                "https://www.pathofexile.com/trade2/search/poe2/Conquerors?q=Svalinn",
                vec!["Lucky Block Chance (effective ~75%)", "+120 Armour", "-10% Max Block penalty mitigated"],
            ),
            (
                "goldshaper_new",
                "Goldshaper (1.0.1 Unique)",
                "Belt",
                81,
                "Unique",
                vec![], // SIN_DATOS / NULL — must NEVER coerce to 0 or be hidden in filter!
                None,
                None,
                "https://www.pathofexile.com/trade2/search/poe2/Conquerors?q=Goldshaper",
                vec!["1.0.1 release item — insufficient trade volume", "Fail-safe Show rule in .filter"],
            ),
            (
                "essence_sanguar",
                "Essence of the Sanguar",
                "Essence",
                80,
                "Currency",
                vec![44.0, 48.0], // n=2 LowLiquidity — excluded from Arbitrage
                Some(18),
                None,
                "https://www.pathofexile.com/trade2/search/poe2/Conquerors?q=Sanguar",
                vec!["n=2 samples: Low liquidity warning", "Excluded from Arbitrage routes"],
            ),
            (
                "amethyst_ring_t11",
                "Amethyst Ring (ilvl 75 · Chaos + Ele Res)",
                "Ring",
                75,
                "Rare",
                vec![14.0, 15.0, 16.0, 16.5, 18.0, 22.0],
                Some(6),
                Some(-2.1),
                "https://www.pathofexile.com/trade2/search/poe2/Conquerors?q=AmethystRingChaos",
                vec!["Implicit +11% Chaos Resistance", "+38% Chaos Res", "+36% Fire Res", "+68 Max Life"],
            ),
            (
                "gatecrasher_stale",
                "Gatecrasher (Stale Cache)",
                "Boots",
                82,
                "Unique",
                vec![62.0, 64.0, 65.0, 68.0, 70.0],
                Some(110), // >75m => STALE
                Some(0.0),
                "https://www.pathofexile.com/trade2/search/poe2/Conquerors?q=Gatecrasher",
                vec!["Cache age 110m (STALE > 75m)", "Excluded from Arbitrage until refreshed"],
            ),
        ];

        for (id, name, cat, ilvl, rarity, samples, age, chg, url, affixes) in items {
            let triple = normalize_triple_price(
                &samples,
                Some(div_in_ex),
                Some(ch_in_ex),
                age,
                if samples.is_empty() { "poe2scout (NULL)" } else { "GGG Exchange + poe.ninja" },
            );
            let state_str = format!("{:?}", triple.state).to_uppercase();
            let affixes_json = serde_json::to_string(&affixes).unwrap_or_else(|_| "[]".into());
            self.conn
                .execute(
                    "INSERT INTO item_catalog (id, name, category, ilvl, rarity, trade2_url, affixes_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                    params![id, name, cat, ilvl as i64, rarity, url, affixes_json],
                )
                .map_err(|e| e.to_string())?;
            self.conn
                .execute(
                    "INSERT INTO market_price_snapshot
                     (league_id, item_id, price_exalted, price_chaos, price_divine, state, sample_size, age_minutes, change_24h_pct, source, timestamp_utc)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                    params![
                        "conquerors_1_0",
                        id,
                        triple.exalted,
                        triple.chaos,
                        triple.divine,
                        state_str,
                        triple.sample_size as i64,
                        triple.age_minutes.map(|a| a as i64),
                        chg,
                        triple.source,
                        now
                    ],
                )
                .map_err(|e| e.to_string())?;
        }

        // Seed Time Machine series with explicit NULL outage gaps (never 0!)
        let tm_points: Vec<(&str, &str, Option<f64>, Option<f64>, u32, &str)> = vec![
            ("divine_orb", "08:00", Some(106.0), Some(2.4), 48, "FRESH"),
            ("divine_orb", "09:00", Some(107.5), Some(2.1), 52, "FRESH"),
            ("divine_orb", "10:00", None, None, 0, "NULL"), // real gap
            ("divine_orb", "11:00", None, None, 0, "NULL"), // real gap
            ("divine_orb", "12:00", Some(109.2), Some(3.0), 41, "FRESH"),
            ("divine_orb", "13:00", Some(110.8), Some(2.8), 63, "FRESH"),
            ("divine_orb", "14:00", Some(111.4), Some(2.5), 59, "FRESH"),
            ("divine_orb", "15:00", Some(112.0), Some(2.2), 71, "FRESH"),
            ("goldshaper_new", "08:00", None, None, 0, "NULL"),
            ("goldshaper_new", "10:00", None, None, 0, "NULL"),
            ("goldshaper_new", "12:00", None, None, 0, "NULL"),
            ("goldshaper_new", "14:00", None, None, 0, "NULL"),
            ("essence_sanguar", "08:00", Some(42.0), Some(4.5), 2, "LOW_LIQUIDITY"),
            ("essence_sanguar", "10:00", None, None, 0, "NULL"),
            ("essence_sanguar", "12:00", Some(46.0), Some(3.8), 2, "LOW_LIQUIDITY"),
            ("essence_sanguar", "14:00", Some(45.5), Some(3.2), 3, "LOW_LIQUIDITY"),
        ];
        for (item_id, ts, med, mad, n, st) in tm_points {
            self.conn
                .execute(
                    "INSERT INTO aggregated_candle (league_id, item_id, granularity, bucket_ts, median_exalted, mad_exalted, sample_size, state)
                     VALUES ('conquerors_1_0', ?1, '1h', ?2, ?3, ?4, ?5, ?6)",
                    params![item_id, ts, med, mad, n as i64, st],
                )
                .map_err(|e| e.to_string())?;
        }

        // Seed Arbitrage routes (with Gold fee deduction & strict NULL/Stale exclusion)
        let routes = vec![
            (
                "arb_tri_ex_ch_div",
                "Exalted → Chaos → Divine → Exalted",
                Some(4.35),
                1850_i64,
                0.85_f64,
                Some(84_i64),
                vec![PriceState::Fresh, PriceState::Fresh, PriceState::Fresh],
                None::<&str>,
            ),
            (
                "arb_sanguar_excl",
                "Exalted → Essence of the Sanguar → Divine",
                None,
                920,
                1.40,
                None,
                vec![PriceState::Fresh, PriceState::LowLiquidity, PriceState::Fresh],
                Some("Excluded: Essence of the Sanguar has Low Liquidity (n=2 < 5)"),
            ),
            (
                "arb_goldshaper_excl",
                "Exalted → Goldshaper → Divine",
                None,
                1100,
                0.0,
                None,
                vec![PriceState::Fresh, PriceState::Null, PriceState::Fresh],
                Some("Excluded: Goldshaper leg is NULL (SIN_DATOS) — never coerced to 0"),
            ),
        ];
        for (id, path, profit, fee, slip, score, legs, reason) in routes {
            let legs_json = serde_json::to_string(&legs).unwrap_or_else(|_| "[]".into());
            self.conn
                .execute(
                    "INSERT INTO arbitrage_opportunity (id, league_id, path, net_profit_pct, gold_fee, slippage_pct, opportunity_score, leg_states_json, excluded_reason)
                     VALUES (?1, 'conquerors_1_0', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![id, path, profit, fee, slip, score, legs_json, reason],
                )
                .map_err(|e| e.to_string())?;
        }

        // Seed Signal Audit logs (T0 -> T+4h with explicit NULL % disclosure)
        let audits = vec![
            ("sig_104", "EX → CH → DIV → EX", 84_i64, "Confirmed +3.9%", Some(3.9), "FRESH"),
            ("sig_103", "DIV → Regal → EX", 76, "Invalidated -1.2%", Some(-1.2), "FRESH"),
            ("sig_102", "EX → Omen Echo → DIV", 71, "Indeterminate (Illiquid)", None, "NULL"),
        ];
        for (id, route, score, outcome, pct, st) in audits {
            self.conn
                .execute(
                    "INSERT INTO signal_audit_log (id, route, t0_score, outcome_t4h, realized_pct, state)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![id, route, score, outcome, pct, st],
                )
                .map_err(|e| e.to_string())?;
        }

        // Seed SourceHealthState using real TokenBucket 80% math
        let mut ggg_bucket = TokenBucket::new("GGG Currency Exchange", 30);
        ggg_bucket.apply_rate_limit_header("30:60:120");
        let mut ninja_bucket = TokenBucket::new("poe.ninja (PoE 2)", 60);
        ninja_bucket.apply_rate_limit_header("60:300:600");
        let mut scout_bucket = TokenBucket::new("poe2scout", 40);
        scout_bucket.apply_rate_limit_header("40:60:120");
        let mut trade_bucket = TokenBucket::new("GGG trade2 (Manual Only)", 10);
        trade_bucket.apply_rate_limit_header("10:10:60");

        for h in [
            ggg_bucket.to_health(Some(42), None),
            ninja_bucket.to_health(Some(68), None),
            scout_bucket.to_health(Some(115), None),
            trade_bucket.to_health(None, Some("Demand-only P0/P1".to_string())),
        ] {
            self.upsert_source_health(&h)?;
        }

        // Seed CharacterProfile (Witch / Lich in T11 maps, Chaos -12% deficit matching index.html!)
        let profile = CharacterProfile {
            name: "Vespera_Lich".to_string(),
            class_name: "Witch".to_string(),
            ascendancy: "Lich".to_string(),
            level: Some(84),
            league: "Conquerors of Wraeclast".to_string(),
            area_tier: "Waystone T11 (Area Level 75)".to_string(),
            life: Some(1640),
            energy_shield: Some(3820),
            spirit_used: Some(150),
            spirit_max: Some(165),
            res_fire: Some(76),
            res_cold: Some(75),
            res_lightning: Some(78),
            res_chaos: Some(-12),
            budget_exalted: 42.0,
            budget_divine: 1.0,
            source_origin: CharacterSourceOrigin::Seed,
            gems: vec![],
            passive_nodes_count: None,
            updated_at_utc: Some(now.clone()),
            slots: vec![
                CharacterSlot {
                    slot: "Weapon".into(),
                    item_name: "Siphoning Wand (+4 Chaos)".into(),
                    rarity: "Rare".into(),
                    ilvl: 81,
                    stats_summary: "+4 Chaos Spells · 88% Spell Dmg · Cast Speed".into(),
                },
                CharacterSlot {
                    slot: "Helm".into(),
                    item_name: "Corona Astral".into(),
                    rarity: "Rare".into(),
                    ilvl: 76,
                    stats_summary: "+180 ES · +32% Fire Res · +62 Life".into(),
                },
                CharacterSlot {
                    slot: "Offhand".into(),
                    item_name: "Svalinn".into(),
                    rarity: "Unique".into(),
                    ilvl: 79,
                    stats_summary: "Lucky Block (~75% eff.) · +118 Armour".into(),
                },
                CharacterSlot {
                    slot: "Amulet".into(),
                    item_name: "Jade Amulet (+2 Chaos)".into(),
                    rarity: "Rare".into(),
                    ilvl: 78,
                    stats_summary: "+2 Chaos Skills · +28 Spirit · +22% Chaos Res".into(),
                },
                CharacterSlot {
                    slot: "Body Armour".into(),
                    item_name: "Vile Regalia".into(),
                    rarity: "Rare".into(),
                    ilvl: 78,
                    stats_summary: "610 ES · +52 Spirit · +32% Fire Res".into(),
                },
                CharacterSlot {
                    slot: "Ring 1".into(),
                    item_name: "Sapphire Ring".into(),
                    rarity: "Rare".into(),
                    ilvl: 71,
                    stats_summary: "+38% Cold Res · +34% Lightning Res".into(),
                },
                CharacterSlot {
                    slot: "Gloves".into(),
                    item_name: "Guantes de Seda".into(),
                    rarity: "Rare".into(),
                    ilvl: 74,
                    stats_summary: "+14% Cast Speed · +140 ES · +28% Cold Res".into(),
                },
                CharacterSlot {
                    slot: "Belt".into(),
                    item_name: "Faja Vieja (sin Caos)".into(),
                    rarity: "Rare".into(),
                    ilvl: 67,
                    stats_summary: "+68 Max Life · +18% Lightning Res · 0% Chaos Res".into(),
                },
                CharacterSlot {
                    slot: "Boots".into(),
                    item_name: "Silk Slippers".into(),
                    rarity: "Rare".into(),
                    ilvl: 71,
                    stats_summary: "25% MS · +36% Cold Res · +140 ES".into(),
                },
                CharacterSlot {
                    slot: "Flask 1".into(),
                    item_name: "Life Flask III".into(),
                    rarity: "Magic".into(),
                    ilvl: 70,
                    stats_summary: "Recuperación instantánea de vida".into(),
                },
                CharacterSlot {
                    slot: "Ring 2".into(),
                    item_name: "Gold Ring (sin Caos)".into(),
                    rarity: "Rare".into(),
                    ilvl: 68,
                    stats_summary: "14% IIR · +18% Fire Res · 0% Chaos Res (prioridad de mejora)".into(),
                },
                CharacterSlot {
                    slot: "Flask 2".into(),
                    item_name: "Mana Flask II".into(),
                    rarity: "Magic".into(),
                    ilvl: 70,
                    stats_summary: "Cargas al golpear".into(),
                },
            ],
        };
        self.save_character_profile(&profile)?;

        // Seed SkillRegistry playbooks with validated SHA-256 pinning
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
                "Close Chaos/Ele caps in T11 maps within Exalted budget; exclude NULL from sums.",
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
                    "INSERT INTO skill_registry (id, name, version, model_profile, max_steps, allowed_tools_json, body, sha256, verified)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
                    params![id, name, ver, profile_m, max_s, tools_json, body, digest],
                )
                .map_err(|e| e.to_string())?;
        }

        // Seed initial Scribe memory
        self.conn
            .execute(
                "INSERT INTO scribe_memory (key, summary, updated_utc)
                 VALUES ('poe2_t11_chaos', 'Vespera_Lich (lvl 84) en Waystone T11 tiene Caos -12% (meta T11: 75%). Prioridad: Amethyst Ring y fail-safe .filter para drops 1.0.1 SIN_DATOS.', ?1)",
                params![now],
            )
            .map_err(|e| e.to_string())?;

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

    pub fn get_rates(&self) -> CurrencyRates {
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
                league: "conquerors_1_0".into(),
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
        self.conn
            .execute(
                "INSERT INTO character_profile (id, league_id, source_origin, payload_json)
                 VALUES ('active_char', 'conquerors_1_0', ?1, ?2)
                 ON CONFLICT(id) DO UPDATE SET
                    league_id = excluded.league_id,
                    source_origin = excluded.source_origin,
                    payload_json = excluded.payload_json",
                params![profile.source_origin.as_str(), json],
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
            name: "Vespera_Lich".into(),
            class_name: "Witch".into(),
            ascendancy: "Lich".into(),
            level: Some(84),
            league: "Conquerors of Wraeclast".into(),
            area_tier: "Waystone T11".into(),
            life: Some(1640),
            energy_shield: Some(3820),
            spirit_used: Some(150),
            spirit_max: Some(165),
            res_fire: Some(76),
            res_cold: Some(75),
            res_lightning: Some(78),
            res_chaos: Some(-12),
            budget_exalted: 42.0,
            budget_divine: 1.0,
            slots: vec![],
            source_origin: CharacterSourceOrigin::Seed,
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
        let sample = "\
2026/12/26 16:40:12 104122 [INFO Client 8812] : You have entered Crypt of the Forgotten (Area Level 75).
2026/12/26 16:43:05 104295 [INFO Client 8812] : Vespera_Lich has been slain.
2026/12/26 16:44:10 104360 [INFO Client 8812] : You have entered Ziggurat Refuge.
2026/12/26 16:48:22 104612 [INFO Client 8812] : Vespera_Lich (Witch) is now level 84.";
        parse_client_log_lines(sample)
    }

    pub fn update_character_profile_patch(&self, budget_exalted: f64, res_chaos: i32) -> Result<CharacterProfile, String> {
        if !budget_exalted.is_finite() || budget_exalted < 0.0 {
            return Err("Presupuesto debe ser >= 0 y resistencia de Caos entre -100% y 90%.".to_string());
        }
        if !(-100..=90).contains(&res_chaos) {
            return Err("Presupuesto debe ser >= 0 y resistencia de Caos entre -100% y 90%.".to_string());
        }
        let mut profile = self.get_character();
        profile.budget_exalted = budget_exalted;
        profile.res_chaos = Some(res_chaos as i16);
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
        self.conn
            .execute(
                "INSERT INTO currency_rate_snapshot (league_id, divine_in_exalted, chaos_in_exalted, divine_in_chaos, state, timestamp_utc)
                 VALUES ('conquerors_1_0', ?1, ?2, ?3, 'FRESH', ?4)",
                params![next_div, next_chaos, next_div_in_chaos, now],
            )
            .map_err(|e| e.to_string())?;

        // Honest sample/liquidity indicator derived from reported exchange volume (never fabricated [val; 6]).
        let (honest_sample_size, honest_state) = match live.volume_primary {
            Some(vol) if vol.is_finite() && vol >= 5.0 => (vol.round().min(9999.0) as i64, "FRESH"),
            Some(vol) if vol.is_finite() && vol >= 1.0 => (vol.round() as i64, "LOW_LIQUIDITY"),
            _ => (1_i64, "LOW_LIQUIDITY"),
        };

        if let Some(div_ex) = div {
            let div_ch = next_chaos.map(|c| ((div_ex / c) * 100.0).round() / 100.0);
            self.conn
                .execute(
                    "UPDATE market_price_snapshot
                     SET price_exalted = ?1, price_chaos = ?2, price_divine = 1.0, state = ?3, sample_size = ?4, age_minutes = 1, source = ?5, timestamp_utc = ?6
                     WHERE item_id = 'divine_orb'",
                    params![
                        (div_ex * 100.0).round() / 100.0,
                        div_ch,
                        honest_state,
                        honest_sample_size,
                        live.source_label,
                        now
                    ],
                )
                .map_err(|e| e.to_string())?;
        }

        // Recompute cross-currency ratios (chaos/divine) for all existing non-NULL items while keeping NULL rows untouched.
        if let (Some(d_ex), Some(c_ex)) = (next_div, next_chaos) {
            if d_ex.is_finite() && d_ex > 0.0 && c_ex.is_finite() && c_ex > 0.0 {
                self.conn
                    .execute(
                        "UPDATE market_price_snapshot
                         SET price_chaos = ROUND(price_exalted / ?1, 2),
                             price_divine = ROUND(price_exalted / ?2, 4)
                         WHERE item_id != 'divine_orb'
                           AND state != 'NULL'
                           AND price_exalted IS NOT NULL
                           AND price_exalted > 0",
                        params![c_ex, d_ex],
                    )
                    .map_err(|e| e.to_string())?;
            }
        }

        // Prevent mixing stale 112 Ex seed candles with a live divine_in_exalted divisor (which plotted ~0.30 DIV for 1 Divine Orb).
        if let Some(div_ex) = div {
            let was_seed = self.get_config("market_feed_mode", "seed") != "live";
            let bucket_ts = Utc::now().format("%H:%M").to_string();
            if was_seed {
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
                     VALUES ('conquerors_1_0', 'divine_orb', 'live', ?1, ?2, NULL, ?3, ?4)",
                    params![
                        bucket_ts,
                        (div_ex * 100.0).round() / 100.0,
                        honest_sample_size,
                        honest_state
                    ],
                )
                .map_err(|e| e.to_string())?;
        }

        // Never show stale demo +4.35% arbitrage profit under a live market banner.
        self.conn
            .execute(
                "UPDATE arbitrage_opportunity
                 SET net_profit_pct = NULL,
                     opportunity_score = NULL,
                     excluded_reason = 'Sin orderbook multi-leg en vivo: verificar spreads reales manualmente en Currency Exchange.'
                 WHERE id = 'arb_tri_ex_ch_div'",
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

/// Returns true only when both URLs use `http`/`https` and share the exact same scheme + host[:port].
pub fn same_url_origin(a: &str, b: &str) -> bool {
    match (extract_origin(a), extract_origin(b)) {
        (Some(oa), Some(ob)) => oa == ob,
        _ => false,
    }
}

fn extract_origin(url: &str) -> Option<(String, String)> {
    let trimmed = url.trim();
    let (scheme, rest) = if let Some(r) = trimmed.strip_prefix("https://") {
        ("https", r)
    } else if let Some(r) = trimmed.strip_prefix("http://") {
        ("http", r)
    } else {
        return None;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("").trim();
    if authority.is_empty() || authority.contains('@') {
        return None;
    }
    Some((scheme.to_string(), authority.to_lowercase()))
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
