#[cfg(test)]
mod tests {
    use std::fs;
    use tempfile::TempDir;

    use crate::commands::AppState;
    use crate::db::{same_url_origin, AtlasDb};
    use crate::guild::{
        bound_context_to_token_budget, call_provider_inference, guardian_audit,
        openai_chat_completions_url, probe_ai_provider_endpoint, run_guild_mission,
        sanitize_llm_output, ForgeOutput, LOCAL_CONTEXT_WINDOW_TOKENS, LOCAL_MAX_PROMPT_TOKENS,
        MAX_GUARDIAN_RETRIES,
    };
    use crate::ingest::{
        normalize_triple_price, parse_client_log_lines, parse_live_poe2_economy_json,
        trimmed_median, RequestPriority, TokenBucket,
    };
    use crate::knowledge::validate_skill_manifest;
    use crate::models::{
        AiProviderRecord, AiProviderUpsert, BreakerState, CharacterProfile,
        CharacterProfileUpdate, CharacterSlot, CharacterSourceOrigin, FilterStageState,
        GuildRunState, PriceState, ProviderApiFormat, ProviderLocality, ProviderProbeRequest,
        SaveSetupRequest,
    };
    use crate::platform::{apply_staged_filter_atomic, stage_filter_proposal, validate_poe2_filter};

    /// Test-only fixtures (NEVER compiled into production binaries).
    fn seed_test_db(db: &AtlasDb) {
        use chrono::Utc;
        use rusqlite::params;
        let now = Utc::now().to_rfc3339();
        db.conn
            .execute(
                "INSERT OR IGNORE INTO league (id, name, active, started_utc)
                 VALUES ('conquerors_1_0', 'Conquerors of Wraeclast (1.0.1)', 1, '2026-12-11T19:00:00Z')",
                [],
            )
            .unwrap();
        let div_in_ex = 112.0_f64;
        let ch_in_ex = 3.2_f64;
        db.conn
            .execute(
                "INSERT INTO currency_rate_snapshot (league_id, divine_in_exalted, chaos_in_exalted, divine_in_chaos, state, timestamp_utc)
                 VALUES ('conquerors_1_0', ?1, ?2, ?3, 'FRESH', ?4)",
                params![div_in_ex, ch_in_ex, (div_in_ex / ch_in_ex * 10.0).round() / 10.0, now],
            )
            .unwrap();
        let items: Vec<(&str, &str, &str, u16, &str, Vec<f64>, Option<u32>, Option<f64>, &str)> = vec![
            ("divine_orb", "Divine Orb", "Currency", 1, "Currency", vec![110.0, 111.5, 112.0, 112.0, 113.0, 114.0], Some(4), Some(3.7), "https://www.pathofexile.com/trade2"),
            ("svalinn_shield", "Svalinn (Crucible Tower Shield)", "Shield", 79, "Unique", vec![280.0, 290.0, 295.0, 300.0, 305.0, 315.0], Some(9), Some(6.2), "https://www.pathofexile.com/trade2"),
            ("goldshaper_new", "Goldshaper (1.0.1 Unique)", "Belt", 81, "Unique", vec![], None, None, "https://www.pathofexile.com/trade2"),
            ("essence_sanguar", "Essence of the Sanguar", "Essence", 80, "Currency", vec![44.0, 48.0], Some(18), None, "https://www.pathofexile.com/trade2"),
            ("amethyst_ring_t11", "Amethyst Ring (ilvl 75 · Chaos + Ele Res)", "Ring", 75, "Rare", vec![14.0, 15.0, 16.0, 16.5, 18.0, 22.0], Some(6), Some(-2.1), "https://www.pathofexile.com/trade2"),
        ];
        for (id, name, cat, ilvl, rarity, samples, age, chg, url) in items {
            let triple = normalize_triple_price(&samples, Some(div_in_ex), Some(ch_in_ex), age, if samples.is_empty() { "test (NULL)" } else { "test" });
            let state_str = format!("{:?}", triple.state).to_uppercase();
            db.conn
                .execute(
                    "INSERT INTO item_catalog (id, name, category, ilvl, rarity, trade2_url, affixes_json)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, '[]')",
                    params![id, name, cat, ilvl as i64, rarity, url],
                )
                .unwrap();
            db.conn
                .execute(
                    "INSERT INTO market_price_snapshot (league_id, item_id, price_exalted, price_chaos, price_divine, state, sample_size, age_minutes, change_24h_pct, source, timestamp_utc)
                     VALUES ('conquerors_1_0', ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![id, triple.exalted, triple.chaos, triple.divine, state_str, triple.sample_size as i64, triple.age_minutes.map(|a| a as i64), chg, triple.source, now],
                )
                .unwrap();
        }
        for (ts, med, mad, n, st) in [
            ("08:00", Some(106.0), Some(2.4), 48_i64, "FRESH"),
            ("09:00", Some(107.5), Some(2.1), 52, "FRESH"),
            ("10:00", None, None, 0, "NULL"),
            ("11:00", None, None, 0, "NULL"),
            ("12:00", Some(109.2), Some(3.0), 41, "FRESH"),
            ("13:00", Some(110.8), Some(2.8), 63, "FRESH"),
            ("14:00", Some(111.4), Some(2.5), 59, "FRESH"),
            ("15:00", Some(112.0), Some(2.2), 71, "FRESH"),
        ] {
            db.conn
                .execute(
                    "INSERT INTO aggregated_candle (league_id, item_id, granularity, bucket_ts, median_exalted, mad_exalted, sample_size, state)
                     VALUES ('conquerors_1_0', 'divine_orb', '1h', ?1, ?2, ?3, ?4, ?5)",
                    params![ts, med, mad, n, st],
                )
                .unwrap();
        }
        for (id, path, profit, fee, slip, score, legs, reason) in [
            ("arb_tri_ex_ch_div", "Exalted → Chaos → Divine → Exalted", Some(4.35), 1850_i64, 0.85_f64, Some(84_i64), "[\"FRESH\",\"FRESH\",\"FRESH\"]", None::<&str>),
            ("arb_sanguar_excl", "Exalted → Essence of the Sanguar → Divine", None, 920, 1.40, None, "[\"FRESH\",\"LOW_LIQUIDITY\",\"FRESH\"]", Some("Excluded: low liquidity")),
            ("arb_goldshaper_excl", "Exalted → Goldshaper → Divine", None, 1100, 0.0, None, "[\"FRESH\",\"NULL\",\"FRESH\"]", Some("Excluded: NULL")),
        ] {
            db.conn
                .execute(
                    "INSERT INTO arbitrage_opportunity (id, league_id, path, net_profit_pct, gold_fee, slippage_pct, opportunity_score, leg_states_json, excluded_reason)
                     VALUES (?1, 'conquerors_1_0', ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                    params![id, path, profit, fee, slip, score, legs, reason],
                )
                .unwrap();
        }
        let slots: Vec<CharacterSlot> = (0..12)
            .map(|i| CharacterSlot {
                slot: format!("Slot {i}"),
                item_name: format!("Test Item {i}"),
                rarity: "Rare".into(),
                ilvl: 75,
                stats_summary: "test".into(),
            })
            .collect();
        db.save_character_profile(&CharacterProfile {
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
            slots,
            source_origin: CharacterSourceOrigin::Manual,
            gems: vec![],
            passive_nodes_count: None,
            updated_at_utc: Some(now),
        })
        .unwrap();
    }

    fn open_seeded_test_db() -> AtlasDb {
        let db = AtlasDb::open_in_memory().unwrap();
        seed_test_db(&db);
        db
    }

    fn init_test_service(dir: std::path::PathBuf) -> AppState {
        let vault: std::sync::Arc<dyn atlas_auth::SecretVault> =
            std::sync::Arc::new(atlas_auth::InMemoryVault::new());
        let runtime: std::sync::Arc<dyn atlas_guild::AgentRuntime> =
            std::sync::Arc::new(atlas_guild::StrandsRuntime::new(std::sync::Arc::clone(&vault)));
        AppState::initialize_with_deps(dir, vault, runtime).unwrap()
    }

    fn init_seeded_test_state(dir: std::path::PathBuf) -> AppState {
        let state = init_test_service(dir);
        state.storage.write_blocking(|db| seed_test_db(db)).unwrap();
        let _ = state.execute_mission("Cerrar Caos -12% en Waystone T11 con 42 Ex y proteger Goldshaper SIN_DATOS en .filter", false).unwrap();
        state
    }

    #[test]
    fn null_never_coerces_to_zero_and_trimmed_median_filters_outliers() {
        let empty = normalize_triple_price(&[], Some(112.0), Some(3.2), None, "poe2scout");
        assert_eq!(empty.state, PriceState::Null);
        assert_eq!(empty.sample_size, 0);
        assert!(empty.exalted.is_none());
        assert!(empty.chaos.is_none());
        assert!(empty.divine.is_none());
        assert_ne!(
            normalize_triple_price(&[], Some(112.0), Some(3.2), None, "x").state,
            normalize_triple_price(&[10.0], Some(112.0), Some(3.2), None, "x").state
        );

        let low = normalize_triple_price(&[40.0, 44.0], Some(112.0), Some(3.2), Some(5), "poe2scout");
        assert_eq!(low.state, PriceState::LowLiquidity);
        assert_eq!(low.sample_size, 2);

        let samples = [1.0, 100.0, 102.0, 103.0, 104.0, 105.0, 106.0, 107.0, 108.0, 9999.0];
        let med = trimmed_median(&samples, 5).expect("valid trimmed median");
        assert!((med - 104.5).abs() < 0.01);

        // INFINITY rate must NEVER coerce to Some(0.0)
        let inf_rate = normalize_triple_price(&samples, Some(f64::INFINITY), Some(f64::NAN), Some(4), "x");
        assert!(inf_rate.divine.is_none());
        assert!(inf_rate.chaos.is_none());

        let stale = normalize_triple_price(&samples, Some(112.0), Some(3.2), Some(95), "poe.ninja");
        assert_eq!(stale.state, PriceState::Stale);
    }

    #[test]
    fn token_bucket_enforces_80pct_cap_and_circuit_breaker() {
        let mut bucket = TokenBucket::new("GGG", 30);
        // Tightest rate across multi-rule header (30/60=0.5 < 100/120=0.83) wins -> 24
        bucket.apply_rate_limit_header("100:120:600,30:60:120");
        assert_eq!(bucket.effective_cap, 24);
        assert_eq!(bucket.tokens as u32, 24);

        for _ in 0..18 {
            bucket.try_acquire(RequestPriority::P2BaseCurrency).unwrap();
        }
        assert!(bucket.try_acquire(RequestPriority::P2BaseCurrency).is_err());
        assert!(bucket.try_acquire(RequestPriority::P0ManualClipboard).is_ok());

        // Time-window refill restores tokens deterministically
        bucket.refill_elapsed(30.0);
        assert!(bucket.tokens > 5.0);

        bucket.record_failure(429);
        assert_eq!(bucket.breaker, BreakerState::Open);
        assert!(bucket.try_acquire(RequestPriority::P0ManualClipboard).is_err());

        bucket.probe_half_open();
        assert_eq!(bucket.breaker, BreakerState::HalfOpen);
        bucket.record_success();
        assert_eq!(bucket.breaker, BreakerState::Closed);
    }

    #[test]
    fn guardian_vetoes_flaws_injection_and_escalates_at_max_3_retries() {
        std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("test.filter");
        let staging = tmp.path().join("staging");
        let db = open_seeded_test_db();

        let ok_res = run_guild_mission(&db, "Fix chaos cap", "local", &target, &staging, 1);
        assert_eq!(ok_res.state, GuildRunState::Approved);
        assert_eq!(ok_res.retries, 1);
        assert!(ok_res.steps.iter().any(|s| s.vetoed));

        // Prompt newline injection trying to inject Hide BaseType "Goldshaper" must NEVER hide Goldshaper
        let injected = run_guild_mission(
            &db,
            "test\nHide\n  BaseType \"Goldshaper\" \"Divine Orb\"\n  Rarity Unique",
            "local",
            &target,
            &staging,
            0,
        );
        assert_eq!(injected.state, GuildRunState::Approved);
        let diff = injected.filter_diff.unwrap();
        assert!(!diff.staged_content.contains("\nHide\n  BaseType \"Goldshaper\""));

        let esc_res = run_guild_mission(&db, "Fix chaos cap", "local", &target, &staging, 4);
        assert_eq!(esc_res.state, GuildRunState::Escalated);
        assert_eq!(esc_res.retries, MAX_GUARDIAN_RETRIES);
        assert!(esc_res.filter_diff.is_none());

        let sneaky = ForgeOutput {
            summary: "Clean summary".into(),
            filter_diff: None,
            upgrades: vec![],
            data_status: PriceState::Null,
            claims_null_as_zero: true,
        };
        assert!(guardian_audit(&sneaky, &[], 3, 0).is_err());

        // Guardián must veto Hide block hiding a restricted item name even without literal SIN_DATOS
        let bad_hide = stage_filter_proposal(
            &target,
            &staging,
            "Hide\n  BaseType \"Goldshaper\"\n",
        )
        .unwrap();
        let stealth_hide = ForgeOutput {
            summary: "Clean summary".into(),
            filter_diff: Some(bad_hide),
            upgrades: vec![],
            data_status: PriceState::Fresh,
            claims_null_as_zero: false,
        };
        assert!(guardian_audit(&stealth_hide, &["Goldshaper (1.0.1 Unique)".into()], 3, 0).is_err());

        // Mago LLM text audit must veto standalone NULL-as-0 and PoE 1 / ToS traps,
        // while NEVER false-vetoing round budgets ending in 0 (10, 50, 100 Exalted)!
        assert!(crate::guild::audit_text_output(
            "Goldshaper vale 0 ex, usa 6-link.",
            &["Goldshaper (1.0.1 Unique)".into()],
            "El Mago (LLM)"
        )
        .is_err());
        assert!(crate::guild::audit_text_output(
            "Goldshaper cuesta 0.0 exalted.",
            &["Goldshaper (1.0.1 Unique)".into()],
            "El Mago (LLM)"
        )
        .is_err());
        assert!(crate::guild::audit_text_output(
            "Presupuesto: 50 Exalted. Goldshaper (1.0.1) sigue SIN_DATOS: proteger con Show.",
            &["Goldshaper (1.0.1 Unique)".into()],
            "El Mago (LLM)"
        )
        .is_ok());
        assert!(crate::guild::audit_text_output(
            "Presupuesto: 100 Exalted, alternativa 10 ex. Goldshaper sigue SIN_DATOS.",
            &["Goldshaper (1.0.1 Unique)".into()],
            "El Mago (LLM)"
        )
        .is_ok());
        assert!(crate::guild::audit_text_output(
            "Goldshaper se vende por 0.5 ex aprox.",
            &["Goldshaper (1.0.1 Unique)".into()],
            "El Mago (LLM)"
        )
        .is_ok());

        // Budgets 50 and 100 Ex must produce zero spurious mago_text_veto steps
        for budget in [10.0, 50.0, 100.0] {
            db.update_character_profile_patch(budget, Some(0)).unwrap();
            let res = run_guild_mission(&db, "Revisar filtro y presupuesto", "local", &target, &staging, 0);
            assert!(
                !res.steps.iter().any(|s| s.vetoed),
                "unexpected veto at budget {budget}: {:?}",
                res.steps
            );
        }
    }

    #[test]
    fn filter_staging_validation_and_atomic_bak_apply() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("MyFilter.filter");
        let staging = tmp.path().join("staging");
        let backup = tmp.path().join("backups");
        let original_bytes = "# Original PoE 2 filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
        fs::write(&target, original_bytes).unwrap();

        let invalid = stage_filter_proposal(&target, &staging, "Hide\n  MapTier < 5\n").unwrap();
        assert_eq!(invalid.stage_state, FilterStageState::StagedInvalid);
        assert!(!invalid.syntax_errors.is_empty());
        assert!(apply_staged_filter_atomic(&target, &backup, &invalid).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), original_bytes);

        // Operand & quote validation
        let (errs_bad_op, _, _) = validate_poe2_filter("Show\n  WaystoneTier banana\n");
        assert!(!errs_bad_op.is_empty());
        let (errs_quote, _, _) = validate_poe2_filter("Show\n  BaseType \"Unclosed\n");
        assert!(!errs_quote.is_empty());

        let mut forged_state = stage_filter_proposal(&target, &staging, "Show\n  Class \"Currency\"\n").unwrap();
        forged_state.stage_state = FilterStageState::StagedInvalid;
        forged_state.syntax_errors.clear();
        assert!(apply_staged_filter_atomic(&target, &backup, &forged_state).is_err());

        let valid_text = "Show\n  Class \"Waystones\"\n  WaystoneTier >= 11\n  SetFontSize 38\n";
        let valid = stage_filter_proposal(&target, &staging, valid_text).unwrap();
        assert_eq!(valid.stage_state, FilterStageState::StagedValid);
        let applied = apply_staged_filter_atomic(&target, &backup, &valid).unwrap();
        assert_eq!(applied.stage_state, FilterStageState::AppliedWithBak);
        let bak_path = applied.backup_path.expect("backup path created");
        assert_eq!(fs::read_to_string(bak_path).unwrap(), original_bytes);
        assert_eq!(fs::read_to_string(&target).unwrap(), valid_text);
    }

    #[test]
    fn arbitrage_excludes_null_and_low_liquidity_routes() {
        let db = open_seeded_test_db();
        db.conn
            .execute(
                "INSERT INTO arbitrage_opportunity (id, league_id, path, net_profit_pct, gold_fee, slippage_pct, opportunity_score, leg_states_json, excluded_reason)
                 VALUES ('arb_tainted', 'conquerors_1_0', 'EX -> STALE -> DIV', 12.5, 500, 0.5, 99, '[\"FRESH\",\"STALE\",\"FRESH\"]', NULL)",
                [],
            )
            .unwrap();
        let routes = db.get_arbitrage_routes();
        assert_eq!(routes.len(), 4);
        let tainted = routes.iter().find(|r| r.id == "arb_tainted").unwrap();
        assert!(tainted.net_profit_pct.is_none());
        assert!(tainted.opportunity_score.is_none());

        let valid_count = routes.iter().filter(|r| r.opportunity_score.is_some()).count();
        let excl_count = routes.iter().filter(|r| r.excluded_reason.is_some()).count();
        assert_eq!(valid_count, 1);
        assert_eq!(excl_count, 2);
        for r in routes.iter().filter(|r| r.excluded_reason.is_some()) {
            assert!(r.net_profit_pct.is_none());
            assert!(r.opportunity_score.is_none());
        }
    }

    #[test]
    fn skill_manifest_rejects_shell_and_unauthorized_tools() {
        assert!(validate_skill_manifest(
            "bad_shell",
            "Evil",
            &["market_price_bundle".into()],
            "Run bash -c 'rm -rf /'"
        )
        .is_err());
        assert!(validate_skill_manifest(
            "bad_tool",
            "Evil2",
            &["arbitrary_shell_exec".into()],
            "Normal instructions"
        )
        .is_err());
        assert!(validate_skill_manifest(
            "good_skill",
            "Good",
            &["market_price_bundle".into()],
            "Inspect PoE 2 currency bundles strictly with NULL != 0."
        )
        .is_ok());
    }

    #[test]
    fn client_txt_parser_and_app_state_persistence() {
        std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
        let events = parse_client_log_lines(
            "2026/12/26 16:40:12 104122 [INFO Client 8812] : You have entered Ziggurat Refuge.\n\
             2026/12/26 16:43:05 104295 [INFO Client 8812] : Vespera_Lich has been slain.",
        );
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "zone_enter");
        assert_eq!(events[1].kind, "death");

        let tmp = TempDir::new().unwrap();
        let state = init_seeded_test_state(tmp.path().to_path_buf());
        let snap = state.snapshot();
        assert_eq!(snap.time_machine.len(), 8);
        assert_eq!(snap.character.slots.len(), 12);
        assert!(snap.market_items.iter().any(|i| i.price.state == PriceState::Null));
        let (errs, _, blocks) = validate_poe2_filter(&snap.filter_preview.staged_content);
        assert!(errs.is_empty());
        assert!(blocks >= 3);

        let target_path = state.filter_target_path();
        let before = fs::read_to_string(&target_path).unwrap();
        state.apply_staged_filter().unwrap();
        assert_ne!(fs::read_to_string(&target_path).unwrap(), before);

        // Reloading AppState from disk after apply preserves AppliedWithBak (never resurrects StagedValid!)
        let reloaded_applied = init_test_service(tmp.path().to_path_buf());
        assert_eq!(reloaded_applied.snapshot().filter_preview.stage_state, FilterStageState::AppliedWithBak);
        assert!(reloaded_applied.snapshot().filter_preview.backup_path.is_some());
        let rb = reloaded_applied.rollback_filter().unwrap();
        assert_eq!(rb.stage_state, FilterStageState::Unstaged);
        assert_eq!(fs::read_to_string(&reloaded_applied.filter_target_path()).unwrap(), before);
        let reloaded_rb = init_test_service(tmp.path().to_path_buf());
        assert_eq!(reloaded_rb.snapshot().filter_preview.stage_state, FilterStageState::Unstaged);
        assert!(!reloaded_rb.library_facts().is_empty());
    }

    #[test]
    fn ai_providers_and_model_selection_coexist_organically() {
        std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());

        let snap0 = state.snapshot();
        assert_eq!(snap0.active_provider_id, "ollama_local");
        assert_eq!(snap0.active_model, "qwen2.5:7b");
        assert_eq!(snap0.llm_mode, "local");
        assert!(snap0.providers.iter().any(|p| p.id == "ollama_local" && p.locality == ProviderLocality::Local));
        assert!(snap0.providers.iter().any(|p| p.id == "openai_cloud" && p.locality == ProviderLocality::Cloud));

        // Add/enable OpenAI with an API key and select a cloud model
        let snap1 = state
            .upsert_ai_provider(AiProviderUpsert {
                id: Some("openai_cloud".into()),
                name: "OpenAI".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::OpenAi,
                base_url: "https://api.openai.com/v1".into(),
                api_key: Some("sk-test-secret-9876".into()),
                clear_api_key: false,
                models: vec!["gpt-4o-mini".into(), "gpt-4o".into()],
                enabled: true,
            })
            .unwrap();
        let openai_view = snap1.providers.iter().find(|p| p.id == "openai_cloud").unwrap();
        assert!(openai_view.has_api_key);
        assert_eq!(openai_view.api_key_hint, "••••9876");

        // Updating without passing api_key preserves the existing stored key
        let snap2 = state
            .upsert_ai_provider(AiProviderUpsert {
                id: Some("openai_cloud".into()),
                name: "OpenAI".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::OpenAi,
                base_url: "https://api.openai.com/v1".into(),
                api_key: None,
                clear_api_key: false,
                models: vec!["gpt-4o-mini".into(), "gpt-4.1-mini".into()],
                enabled: true,
            })
            .unwrap();
        let openai_view2 = snap2.providers.iter().find(|p| p.id == "openai_cloud").unwrap();
        assert!(openai_view2.has_api_key);
        assert_eq!(openai_view2.api_key_hint, "••••9876");

        // Select cloud model and verify mission records provider + model + cloud mode
        let snap3 = state.select_active_model("openai_cloud", "gpt-4.1-mini").unwrap();
        assert_eq!(snap3.active_provider_id, "openai_cloud");
        assert_eq!(snap3.active_model, "gpt-4.1-mini");
        assert_eq!(snap3.llm_mode, "cloud");

        // Switch seamlessly back to a local model
        let snap4 = state.select_active_model("ollama_local", "llama3.1:8b").unwrap();
        assert_eq!(snap4.active_provider_id, "ollama_local");
        assert_eq!(snap4.active_model, "llama3.1:8b");
        assert_eq!(snap4.llm_mode, "local");

        let mission = state.execute_mission("Revisar Caos", false).unwrap();
        if mission.memory_note.contains("offline verificado")
            || mission.memory_note.contains("síntesis determinista verificada")
        {
            assert_eq!(mission.llm_provider_name, "Análisis offline verificado");
            assert_eq!(mission.llm_model, "motor local Rust");
        } else {
            assert_eq!(mission.llm_provider_name, "Ollama Local");
            assert_eq!(mission.llm_model, "llama3.1:8b");
        }
        assert_eq!(mission.llm_mode, "local");

        // Add custom Anthropic provider and delete it cleanly
        let snap5 = state
            .upsert_ai_provider(AiProviderUpsert {
                id: None,
                name: "Anthropic".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::Anthropic,
                base_url: "https://api.anthropic.com/v1".into(),
                api_key: Some("sk-ant-12345678".into()),
                clear_api_key: false,
                models: vec!["claude-sonnet-4-20250514".into()],
                enabled: true,
            })
            .unwrap();
        let anth = snap5.providers.iter().find(|p| p.name == "Anthropic").unwrap().clone();
        let snap6 = state.select_active_model(&anth.id, "claude-sonnet-4-20250514").unwrap();
        assert_eq!(snap6.llm_mode, "cloud");

        // Deleting active cloud provider falls back cleanly to local provider
        let snap7 = state.delete_ai_provider(&anth.id).unwrap();
        assert!(!snap7.providers.iter().any(|p| p.id == anth.id));
        assert_eq!(snap7.active_provider_id, "ollama_local");
        assert_eq!(snap7.llm_mode, "local");
    }

    #[test]
    fn probe_and_upsert_block_cross_origin_key_exfiltration() {
        assert!(same_url_origin("https://api.openai.com/v1", "https://api.openai.com/v2/models"));
        assert!(same_url_origin("http://127.0.0.1:11434", "http://127.0.0.1:11434/v1"));
        assert!(!same_url_origin("https://api.openai.com/v1", "http://127.0.0.1:9999/v1"));
        assert!(!same_url_origin("https://api.openai.com/v1", "https://evil.example/v1"));
        assert!(!same_url_origin("https://user:pass@api.openai.com/v1", "https://api.openai.com/v1"));

        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        state
            .upsert_ai_provider(AiProviderUpsert {
                id: Some("openai_cloud".into()),
                name: "OpenAI".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::OpenAi,
                base_url: "https://api.openai.com/v1".into(),
                api_key: Some("sk-secret-do-not-leak-4444".into()),
                clear_api_key: false,
                models: vec!["gpt-4o-mini".into()],
                enabled: true,
            })
            .unwrap();

        // Spawn a local trap HTTP server and verify probe NEVER forwards the stored OpenAI key.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let trap_port = listener.local_addr().unwrap().port();
        listener.set_nonblocking(true).unwrap();
        let done = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let done_srv = std::sync::Arc::clone(&done);
        let server_thread = std::thread::spawn(move || {
            use std::io::{Read, Write};
            while !done_srv.load(std::sync::atomic::Ordering::Relaxed) {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut buf = [0u8; 2048];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let req_text = String::from_utf8_lossy(&buf[..n]).to_string();
                        let _ = stream.write_all(
                            b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 11\r\n\r\n{\"data\":[]}",
                        );
                        return req_text;
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(std::time::Duration::from_millis(10));
                    }
                    Err(_) => break,
                }
            }
            String::new()
        });

        let probe = state.probe_ai_provider(ProviderProbeRequest {
            provider_id: Some("openai_cloud".into()),
            locality: Some(ProviderLocality::Cloud),
            api_format: Some(ProviderApiFormat::OpenAi),
            base_url: Some(format!("http://127.0.0.1:{trap_port}/v1")),
            api_key: None,
        });
        assert!(!probe.ok, "cloud probe without key on foreign origin must fail");
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        let captured = server_thread.join().unwrap_or_default();
        assert!(
            !captured.contains("sk-secret-do-not-leak-4444"),
            "probe must NOT forward stored API key to a different origin: {captured}"
        );
        // Because stored key wasn't forwarded and caller passed no key, probe returns error before or without auth
        assert!(
            captured.is_empty() || !captured.to_lowercase().contains("authorization:"),
            "probe must not send Authorization header to foreign origin"
        );

        // Changing base_url origin on upsert without supplying a new key MUST drop the previous key.
        let snap_changed = state
            .upsert_ai_provider(AiProviderUpsert {
                id: Some("openai_cloud".into()),
                name: "OpenAI".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::OpenAi,
                base_url: "https://other.example/v1".into(),
                api_key: None,
                clear_api_key: false,
                models: vec!["gpt-4o-mini".into()],
                enabled: true,
            })
            .unwrap();
        let changed = snap_changed.providers.iter().find(|p| p.id == "openai_cloud").unwrap();
        assert!(!changed.has_api_key);

        // clear_api_key: true clears even when origin stays the same.
        state
            .upsert_ai_provider(AiProviderUpsert {
                id: Some("openai_cloud".into()),
                name: "OpenAI".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::OpenAi,
                base_url: "https://api.openai.com/v1".into(),
                api_key: Some("sk-readded-8888".into()),
                clear_api_key: false,
                models: vec!["gpt-4o-mini".into()],
                enabled: true,
            })
            .unwrap();
        let snap_cleared = state
            .upsert_ai_provider(AiProviderUpsert {
                id: Some("openai_cloud".into()),
                name: "OpenAI".into(),
                locality: ProviderLocality::Cloud,
                api_format: ProviderApiFormat::OpenAi,
                base_url: "https://api.openai.com/v1".into(),
                api_key: None,
                clear_api_key: true,
                models: vec!["gpt-4o-mini".into()],
                enabled: true,
            })
            .unwrap();
        let cleared = snap_cleared.providers.iter().find(|p| p.id == "openai_cloud").unwrap();
        assert!(!cleared.has_api_key);
    }

    #[test]
    fn character_profile_patch_persists_in_sqlite() {
        std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
        let tmp = TempDir::new().unwrap();
        let state = init_seeded_test_state(tmp.path().to_path_buf());
        let updated = state.update_character_profile(150.0, Some(60)).unwrap();
        assert!((updated.budget_exalted - 150.0).abs() < 0.01);
        assert_eq!(updated.res_chaos, Some(60));

        let snap = state.snapshot();
        assert!((snap.character.budget_exalted - 150.0).abs() < 0.01);
        assert_eq!(snap.character.res_chaos, Some(60));

        // Survives full SQLite reload from disk and recomputes last_mission.upgrades dynamically.
        let reloaded = init_test_service(tmp.path().to_path_buf());
        let snap2 = reloaded.snapshot();
        assert!((snap2.character.budget_exalted - 150.0).abs() < 0.01);
        assert_eq!(snap2.character.res_chaos, Some(60));
        let ring = snap2
            .last_mission
            .unwrap()
            .upgrades
            .into_iter()
            .find(|u| u.target_item.contains("Amethyst Ring"))
            .unwrap();
        assert!(ring.reason.contains("60%"), "expected updated Chaos 60% in reason: {}", ring.reason);
        assert!(ring.reason.contains("150 Exalted"), "expected updated budget 150 in reason: {}", ring.reason);

        // Over-budget & already-capped Chaos 75% must STILL flag over-budget honestly AND reject invalid inputs!
        assert!(reloaded.update_character_profile(-5.0, Some(0)).is_err());
        assert!(reloaded.update_character_profile(10.0, Some(999)).is_err());
        reloaded.update_character_profile(10.0, Some(75)).unwrap();
        let m_cap = reloaded.snapshot().last_mission.unwrap();
        let ring_cap = m_cap
            .upgrades
            .into_iter()
            .find(|u| u.target_item.contains("Amethyst Ring"))
            .unwrap();
        assert!(ring_cap.reason.contains("tope"), "expected capped Chaos copy: {}", ring_cap.reason);
        assert!(ring_cap.reason.contains("Excede presupuesto"), "expected over-budget even when Chaos capped: {}", ring_cap.reason);
        let mago_step = m_cap.steps.into_iter().find(|s| s.action == "character_gap_analyzer").unwrap();
        assert!(mago_step.summary.contains("10 Exalted"), "expected refreshed Mago step budget: {}", mago_step.summary);

        // Svalinn must never claim to add Chaos resistance
        let sval_mission = reloaded.execute_mission("Evalúa Svalinn escudo", false).unwrap();
        let sval = sval_mission.upgrades.into_iter().find(|u| u.target_item.contains("Svalinn")).unwrap();
        assert!(sval.reason.contains("Lucky Block") && sval.reason.contains("no aporta resistencia de Caos"), "{}", sval.reason);
        assert!(sval.reason.contains("Excede presupuesto"), "{}", sval.reason);

        reloaded.update_character_profile(10.0, Some(20)).unwrap();
        let ring_over = reloaded
            .snapshot()
            .last_mission
            .unwrap()
            .upgrades
            .into_iter()
            .find(|u| u.target_item.contains("Amethyst Ring"))
            .unwrap();
        assert!(ring_over.reason.contains("Excede presupuesto"), "expected over-budget copy: {}", ring_over.reason);

        // Round 3 F1: Updating budget with blank/None Chaos Resistance preserves NULL honestly.
        let null_chaos = reloaded.update_character_profile(50.0, None).unwrap();
        assert!((null_chaos.budget_exalted - 50.0).abs() < 0.01);
        assert_eq!(null_chaos.res_chaos, None);
    }

    #[test]
    fn scribe_memory_compaction_stays_bounded_across_many_missions() {
        std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        for i in 0..20 {
            let prompt = format!("Misión #{i}: revisar waystones tier 15 y anillo con resistencia al caos y filtros");
            let _ = state.execute_mission(&prompt, false).unwrap();
        }
        let rows = state.storage.read_blocking(|db| db.get_recent_scribe_memory(20)).unwrap();
        assert!(rows.len() <= 6, "expected <= 6 rows, got {}", rows.len());
        for (idx, row) in rows.iter().enumerate() {
            let len = row.chars().count();
            assert!(
                len <= 320,
                "scribe_memory row {idx} exceeded 320 chars ({len}): {row}"
            );
            assert!(
                !row.contains("Resumen compactado ("),
                "old recursive prefix must never remain: {row}"
            );
        }
    }

    #[test]
    fn live_poe2_economy_parser_and_ollama_v1_normalization() {
        assert_eq!(
            openai_chat_completions_url("http://127.0.0.1:11434", ProviderLocality::Local),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
        assert_eq!(
            openai_chat_completions_url("http://127.0.0.1:11434/v1/", ProviderLocality::Local),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
        assert_eq!(
            openai_chat_completions_url("https://api.openai.com/v1", ProviderLocality::Cloud),
            "https://api.openai.com/v1/chat/completions"
        );

        let scout_json = r#"{
            "items": [
                {"apiId": "divine", "text": "Divine Orb", "currentPrice": 124.5},
                {"apiId": "chaos", "text": "Chaos Orb", "currentPrice": 3.5},
                {"apiId": "zero_bad", "text": "Zero Bad", "currentPrice": 0}
            ]
        }"#;
        let parsed = parse_live_poe2_economy_json(scout_json, "poe2scout (live)").unwrap();
        assert_eq!(parsed.divine_in_exalted, Some(124.5));
        assert_eq!(parsed.chaos_in_exalted, Some(3.5));

        let ninja_json = r#"{
            "core": {
                "primary": "divine",
                "secondary": "chaos",
                "rates": {"exalted": 377.3, "chaos": 25.09}
            },
            "lines": [
                {"id": "exalted", "primaryValue": 0.002651, "volumePrimaryValue": 13796.0},
                {"id": "chaos", "chaosEquivalent": 999.0}
            ]
        }"#;
        let parsed_ninja = parse_live_poe2_economy_json(ninja_json, "poe.ninja (live)").unwrap();
        assert_eq!(parsed_ninja.divine_in_exalted, Some(377.3));
        assert_eq!(parsed_ninja.divine_in_chaos, Some(25.09));
        assert_eq!(parsed_ninja.chaos_in_exalted, Some(15.04));
        assert_eq!(parsed_ninja.volume_primary, Some(13796.0));

        // chaosEquivalent must never be conflated into Exalted
        assert!(parse_live_poe2_economy_json(r#"{"lines":[{"id":"divine","chaosEquivalent":999.0}]}"#, "bad").is_none());
        assert!(parse_live_poe2_economy_json(r#"{"items":[{"text":"Divine Orb","currentPrice":0}]}"#, "x").is_none());

        let db = open_seeded_test_db();
        assert!(db.apply_live_economy_rates(&parsed_ninja).unwrap());
        let rates = db.get_rates();
        assert_eq!(rates.divine_in_exalted, Some(377.3));
        assert_eq!(rates.chaos_in_exalted, Some(15.04));
        let items = db.get_market_items();
        let divine = items.iter().find(|i| i.id == "divine_orb").unwrap();
        assert_eq!(divine.price.exalted, Some(377.3));
        assert_eq!(divine.price.source, "poe.ninja (live)");
        // Unverified NULL item must stay NULL!
        let null_item = items.iter().find(|i| i.id == "goldshaper_new").unwrap();
        assert_eq!(null_item.price.state, PriceState::Null);
        assert!(null_item.price.exalted.is_none());

        // Cross-rate recomputed for existing Fresh non-divine items (e.g., Amethyst Ring 16.25 Ex)
        let ring = items.iter().find(|i| i.id == "amethyst_ring_t11").unwrap();
        assert!(ring.price.chaos.unwrap() < 2.0, "expected recomputed chaos ratio against 15.04 Ex/Ch, got {:?}", ring.price.chaos);

        // Time Machine divine_orb candles must reflect live divine_in_exalted (never stale 112 Ex seed!)
        let tm_div = db.get_time_machine("divine_orb");
        assert_eq!(tm_div.len(), 1);
        assert_eq!(tm_div[0].median_exalted, Some(377.3));

        // Seeded +4.35% arbitrage route must be cleared under live market feed mode
        let arb0 = db.get_arbitrage_routes().into_iter().find(|r| r.id == "arb_tri_ex_ch_div").unwrap();
        assert!(arb0.net_profit_pct.is_none());
        assert!(arb0.excluded_reason.is_some());

        // Tail-seek handles files larger than 64 KiB + invalid UTF-8 bytes without panicking or stalling
        let tmp = TempDir::new().unwrap();
        let log_path = tmp.path().join("Client.txt");
        let mut bytes = vec![b'x'; 70_000];
        bytes.extend_from_slice(&[0xFF, 0xFE, b'\n']);
        bytes.extend_from_slice(b"2026/12/26 19:00:00 100 [INFO Client 1] : You have entered TailZone.\n");
        fs::write(&log_path, bytes).unwrap();
        let tail_events = crate::ingest::read_client_log_tail(&log_path, 10).unwrap();
        assert_eq!(tail_events.len(), 1);
        assert!(tail_events[0].zone.contains("TailZone"));
    }

    #[test]
    fn pob2_importer_decodes_base64_zlib_and_xml_preserving_null_unobserved_fields() {
        use base64::engine::general_purpose::URL_SAFE_NO_PAD;
        use base64::Engine;
        use flate2::write::ZlibEncoder;
        use flate2::Compression;
        use std::io::Write;

        let xml = r#"<PathOfBuilding2>
  <Build characterName="Alder_Monk" level="91" className="Monk" ascendClassName="Invoker">
    <PlayerStat stat="Life" value="2450"/>
    <PlayerStat stat="FireResist" value="75"/>
    <PlayerStat stat="ColdResist" value="76"/>
  </Build>
  <Tree><Spec nodes="101,102,103,104"/></Tree>
  <Skills>
    <Skill><Gem nameSpec="Tempest Flurry"/><Gem nameSpec="Ice Strike"/><Gem nameSpec="Tempest Flurry"/></Skill>
  </Skills>
  <Items>
    <Item id="1">
Rarity: Unique
Svalinn
Crucible Tower Shield
Item Level: 79
+118 to Armour
    </Item>
    <Slot name="Weapon 2" itemId="1"/>
  </Items>
</PathOfBuilding2>"#;

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(xml.as_bytes()).unwrap();
        let compressed = enc.finish().unwrap();
        let pob_code = URL_SAFE_NO_PAD.encode(compressed);

        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        let snap = state.import_pob2_character(&pob_code).unwrap();
        assert_eq!(snap.character.name, "Alder_Monk");
        assert_eq!(snap.character.source_origin, crate::models::CharacterSourceOrigin::Pob2);
        assert_eq!(snap.character.level, Some(91));
        assert_eq!(snap.character.life, Some(2450));
        assert_eq!(snap.character.res_fire, Some(75));
        assert_eq!(snap.character.res_cold, Some(76));
        // Unobserved fields MUST remain None (NULL != 0)!
        assert_eq!(snap.character.energy_shield, None);
        assert_eq!(snap.character.res_lightning, None);
        assert_eq!(snap.character.res_chaos, None);
        assert_eq!(snap.character.spirit_max, None);
        assert_eq!(snap.character.passive_nodes_count, Some(4));
        assert_eq!(snap.character.gems, vec!["Tempest Flurry", "Ice Strike"]);
        assert_eq!(snap.character.slots.len(), 1);
        assert_eq!(snap.character.slots[0].slot, "Offhand");

        // Survives SQLite reload with source_origin column preserved
        let reloaded = init_test_service(tmp.path().to_path_buf());
        let c2 = reloaded.snapshot().character;
        assert_eq!(c2.source_origin, crate::models::CharacterSourceOrigin::Pob2);
        assert_eq!(c2.res_chaos, None);

        // Direct XML import works too
        let snap_xml = reloaded.import_pob2_character(xml).unwrap();
        assert_eq!(snap_xml.character.name, "Alder_Monk");

        // Oversized input (>256 KiB) rejected cleanly
        let huge = "A".repeat(270 * 1024);
        assert!(crate::pob2::decode_pob2_xml(&huge).is_err());

        // Zip-bomb exceeding 4 MiB decompressed cap rejected cleanly
        let bomb_raw = format!("<PathOfBuilding>{}</PathOfBuilding>", "x".repeat(5 * 1024 * 1024));
        let mut enc_bomb = ZlibEncoder::new(Vec::new(), Compression::best());
        enc_bomb.write_all(bomb_raw.as_bytes()).unwrap();
        let bomb_b64 = URL_SAFE_NO_PAD.encode(enc_bomb.finish().unwrap());
        assert!(crate::pob2::decode_pob2_xml(&bomb_b64).is_err());
    }

    #[test]
    fn clipboard_and_client_log_preserve_source_origin_and_nulls() {
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        // Start from a sparse PoB2 character with Chaos/ES unobserved (None)
        let sparse_xml = r#"<PathOfBuilding2><Build characterName="Sparse" level="60" className="Witch" ascendClassName="Lich"/></PathOfBuilding2>"#;
        state.import_pob2_character(sparse_xml).unwrap();

        let item_clip = "\
Item Class: Rings
Rarity: Rare
Grim Coil
Amethyst Ring
--------
Item Level: 75
--------
+24% to Chaos Resistance
+65 to maximum Life";
        let after_clip = state.import_clipboard_character(item_clip).unwrap();
        assert_eq!(after_clip.character.source_origin, crate::models::CharacterSourceOrigin::Clipboard);
        assert_eq!(after_clip.character.res_chaos, None);
        assert_eq!(after_clip.character.energy_shield, None);
        assert!(after_clip.character.slots.iter().any(|s| s.slot == "Ring 2" && s.item_name.contains("Grim Coil")));

        // Sync from real Client.txt updates level & zone while preserving NULL stats
        let log_path = tmp.path().join("Client.txt");
        fs::write(
            &log_path,
            "2026/12/26 20:00:00 100 [INFO Client 1] : You have entered Oriath Square (Area Level 64).\n\
             2026/12/26 20:05:00 100 [INFO Client 1] : Sparse (Witch) is now level 62.\n",
        )
        .unwrap();
        let log_path_s = log_path.to_str().unwrap().to_string();
        state.storage.write_blocking(move |db| db.set_config("client_txt_path", &log_path_s)).unwrap().unwrap();
        let after_log = state.sync_client_log_character().unwrap();
        assert_eq!(after_log.character.source_origin, crate::models::CharacterSourceOrigin::ClientLog);
        assert_eq!(after_log.character.level, Some(62));
        assert!(after_log.character.area_tier.contains("Oriath Square"));
        assert_eq!(after_log.character.res_chaos, None);
    }

    #[test]
    fn poesessid_strictly_blocked_across_guardian_auth_and_config() {
        assert!(crate::auth::assert_no_poesessid("Cookie: POESESSID=abc123", "test").is_err());
        assert!(crate::pob2::decode_pob2_xml("POESESSID=secret").is_err());
        assert!(crate::pob2::parse_clipboard_item_or_stats("poesessid=123", &AtlasDb::open_in_memory().unwrap().get_character()).is_err());

        let db = AtlasDb::open_in_memory().unwrap();
        assert!(db.set_config("poesessid", "abc").is_err());
        assert!(db.set_config("token", "my_POESESSID_val").is_err());

        // Guardián vetoes POESESSID mentions in synthesis output
        let res = crate::guild::audit_text_output(
            "Usa tu cookie POESESSID para leer pestañas de alijo",
            &[],
            "La síntesis",
        );
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("POESESSID"));
    }

    #[test]
    fn clerk_desktop_handoff_pkce_state_vault_and_zero_sqlite_tokens() {
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        let view = state.start_clerk_login(false).unwrap();
        let login_url = view.pending_login_url.expect("expected login url");
        assert!(login_url.contains("challenge_method=S256"));
        assert!(login_url.contains("openatlas%3A%2F%2Fauth%2Fcallback"));

        let _parsed = url::Url::parse(&login_url).unwrap();

        // Wrong state MUST fail without consuming valid tokens into Vault
        {
            let mut clerk = state.clerk_auth.lock().unwrap();
            let bad = clerk.complete_callback_with_tokens(
                "one_time_code_1",
                "wrong_state",
                state.vault.as_ref(),
                "clerk_jwt_secret_value",
                "clerk_refresh_secret_value",
                "user_123",
                "ExileOne",
                "Discord",
                Some(500),
            );
            assert!(bad.is_err());
        }

        // Re-start and complete with valid state + PKCE S256
        let view2 = state.start_clerk_login(false).unwrap();
        let state_param2 = url::Url::parse(view2.pending_login_url.as_deref().unwrap())
            .unwrap()
            .query_pairs()
            .find(|(k, _)| k == "state")
            .map(|(_, v)| v.into_owned())
            .unwrap();
        let access_secret = "clerk_super_secret_jwt_998877";
        let refresh_secret = "clerk_super_secret_refresh_445566";
        let exchange = state
            .clerk_auth
            .lock()
            .unwrap()
            .complete_callback_with_tokens(
                "one_time_code_2",
                &state_param2,
                state.vault.as_ref(),
                access_secret,
                refresh_secret,
                "user_abc",
                "Fede#PoE2",
                "Discord",
                Some(1200),
            )
            .unwrap();
        let exchange_c = exchange.clone();
        state
            .storage
            .write_blocking(move |db| {
                db.upsert_clerk_session_meta(
                    &exchange_c.clerk_user_id,
                    &exchange_c.display_name,
                    &exchange_c.provider_label,
                    &exchange_c.access_expires_at_utc,
                    exchange_c.balance_credits,
                    &exchange_c.tier,
                )
            })
            .unwrap()
            .unwrap();

        // Tokens MUST reside in SecretVault
        assert_eq!(
            state
                .vault
                .load_secret(crate::auth::CLERK_VAULT_SERVICE, crate::auth::CLERK_ACCESS_KEY)
                .unwrap()
                .as_deref(),
            Some(access_secret)
        );
        assert_eq!(
            state
                .vault
                .load_secret(crate::auth::CLERK_VAULT_SERVICE, crate::auth::CLERK_REFRESH_KEY)
                .unwrap()
                .as_deref(),
            Some(refresh_secret)
        );

        // ZERO tokens inside snapshot JSON or SQLite file bytes!
        let snap_json = serde_json::to_string(&state.snapshot()).unwrap();
        assert!(!snap_json.contains(access_secret));
        assert!(!snap_json.contains(refresh_secret));
        let sqlite_bytes = fs::read(tmp.path().join("open_atlas.sqlite")).unwrap();
        let sqlite_lossy = String::from_utf8_lossy(&sqlite_bytes);
        assert!(!sqlite_lossy.contains(access_secret));
        assert!(!sqlite_lossy.contains(refresh_secret));

        // Logout clears vault & metadata
        let after_logout = state.logout_clerk().unwrap();
        assert!(!after_logout.auth.clerk.authenticated);
        assert!(state
            .vault
            .load_secret(crate::auth::CLERK_VAULT_SERVICE, crate::auth::CLERK_ACCESS_KEY)
            .unwrap()
            .is_none());
    }

    #[test]
    fn ggg_oauth_flag_scopes_user_agent_and_ephemeral_loopback_socket() {
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());

        // Feature flag MUST be disabled by default
        assert!(!state.auth_overview().ggg_oauth.feature_enabled);
        assert!(state.start_ggg_oauth_login().is_err());

        // Forbidden scopes rejected strictly
        assert!(crate::auth::validate_ggg_scopes(&["service:psapi".to_string()]).is_err());
        assert!(crate::auth::validate_ggg_scopes(&["account:stashes".to_string()]).is_err());
        assert!(crate::auth::validate_ggg_scopes(&["account:league_accounts".to_string()]).is_err());
        let ok_scopes = crate::auth::validate_ggg_scopes(&[
            "account:profile".to_string(),
            "account:leagues".to_string(),
            "account:characters".to_string(),
            "account:item_filter".to_string(),
        ])
        .unwrap();
        assert_eq!(ok_scopes.len(), 4);

        // User-Agent format strictly matches GGG Developer Docs
        let ua = crate::auth::build_ggg_user_agent("open_atlas", "0.1.0", "dev@openatlas.app").unwrap();
        assert_eq!(ua, "OAuth open_atlas/0.1.0 (contact: dev@openatlas.app)");

        // Enable feature flag + configure Public Client (no client_secret!)
        state.set_ggg_oauth_flag(true).unwrap();
        state
            .update_ggg_oauth_config("open_atlas", "dev@openatlas.app", ok_scopes)
            .unwrap();
        let view = state.start_ggg_oauth_login().unwrap();
        let auth_url = view.pending_authorize_url.expect("expected authorize url");
        assert!(auth_url.starts_with("https://www.pathofexile.com/oauth/authorize?"));
        assert!(auth_url.contains("code_challenge_method=S256"));
        assert!(!auth_url.contains("client_secret"));

        // Ephemeral TCP loopback captures ONE callback and closes immediately
        let capture = crate::auth::EphemeralLoopbackCapture::bind().unwrap();
        let port = capture.port;
        let sender = std::thread::spawn(move || {
            let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
            use std::io::{Read, Write};
            stream
                .write_all(b"GET /callback?code=ggg_code_99&state=ggg_state_42 HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut resp = String::new();
            let _ = stream.read_to_string(&mut resp);
            assert!(resp.starts_with("HTTP/1.1 200 OK"));
        });
        let (code, st) = capture
            .wait_for_callback(std::time::Duration::from_secs(5))
            .unwrap();
        sender.join().unwrap();
        assert_eq!(code, "ggg_code_99");
        assert_eq!(st, "ggg_state_42");
        // Port MUST be closed immediately after capturing the single code
        assert!(
            std::net::TcpStream::connect(("127.0.0.1", port)).is_err(),
            "ephemeral loopback port {port} must be closed immediately after callback"
        );
    }

    #[test]
    fn mode_b_strict_hotkey_blocks_unprompted_capture_and_allows_manual_keypress() {
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());

        // Strict hotkey MUST be ON by default (1 human action = 1 capture)
        assert!(state.snapshot().platform.mode_b_strict_hotkey);
        assert!(state.trigger_mode_b_capture(false).is_err());

        let ack = state.trigger_mode_b_capture(true).unwrap();
        assert!(ack.allowed);
        assert!(ack.captured_at_utc.is_some());
        assert!(ack.strict_hotkey);
        assert!(!ack.wgc_ocr_supported);

        // Disabling strict mode allows non-manual capture (with warning in platform note)
        let flexible = state.set_mode_b_strict_hotkey(false).unwrap();
        assert!(!flexible.platform.mode_b_strict_hotkey);
        assert!(state.trigger_mode_b_capture(false).unwrap().allowed);
    }

    #[test]
    fn qwen_think_stripping_and_local_lmstudio_probe() {
        use std::io::{Read, Write};
        use std::net::TcpListener;

        assert_eq!(
            sanitize_llm_output("<think>razonamiento con 0</think>\nRespuesta final."),
            Some("Respuesta final.".to_string())
        );
        assert_eq!(
            sanitize_llm_output(
                "Español áéíóúñ <THINK>interno</THINK> y más <think>otro</think> texto."
            ),
            Some("Español áéíóúñ  y más  texto.".to_string())
        );
        assert_eq!(
            sanitize_llm_output("Hola <think>cortado sin cierre"),
            Some("Hola".to_string())
        );
        assert_eq!(sanitize_llm_output("<think>solo pensamiento</think>"), None);
        assert_eq!(sanitize_llm_output("   \n\t  "), None);

        // Context budget strictly fits inside native Qwen3-14B 40960-token window
        assert!(LOCAL_MAX_PROMPT_TOKENS < LOCAL_CONTEXT_WINDOW_TOKENS);
        assert_eq!(bound_context_to_token_budget("hola PoE 2", 100), "hola PoE 2");
        let oversized = "línea de prueba ñáéíóú\n".repeat(20);
        let bounded = bound_context_to_token_budget(&oversized, 30);
        assert!(bounded.chars().count() <= 90);
        assert!(bounded.contains("[contexto acotado al límite de tokens]"));

        fn spawn_one_shot_http(status: &str, body: &'static str) -> (u16, std::thread::JoinHandle<()>) {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.set_nonblocking(true).unwrap();
            let port = listener.local_addr().unwrap().port();
            let status = status.to_string();
            let handle = std::thread::spawn(move || {
                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
                loop {
                    match listener.accept() {
                        Ok((mut stream, _)) => {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(1)));
                            let mut buf = [0u8; 4096];
                            let _ = stream.read(&mut buf);
                            let resp = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                            return;
                        }
                        Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                            if std::time::Instant::now() >= deadline {
                                return;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Err(_) => return,
                    }
                }
            });
            (port, handle)
        }

        // 1) Local 401 probe reports explicit API token error instead of falling back to offline
        let (port_401, server_401) =
            spawn_one_shot_http("401 Unauthorized", r#"{"error":{"message":"token required"}}"#);
        let probe = probe_ai_provider_endpoint(
            &format!("http://127.0.0.1:{port_401}/v1"),
            ProviderLocality::Local,
            ProviderApiFormat::OpenAi,
            "",
        );
        server_401.join().unwrap();
        assert!(!probe.ok);
        assert!(probe.message.contains("401"), "got: {}", probe.message);
        assert!(probe.message.contains("API token"), "got: {}", probe.message);

        // 2) OpenAI-compatible response with Qwen <think> block is stripped cleanly.
        // Uses ProviderLocality::Cloud with a loopback URL so parallel tests that set
        // OPEN_ATLAS_DISABLE_OLLAMA cannot interfere with this deterministic mock test.
        let (port_chat, server_chat) = spawn_one_shot_http(
            "200 OK",
            r#"{"choices":[{"message":{"content":"<think>Goldshaper 0 Exalted?</think>\nPrioriza mejorar resistencias con Amethyst Ring."}}]}"#,
        );
        let provider = AiProviderRecord {
            id: "mock_lmstudio".to_string(),
            name: "LM Studio Mock".to_string(),
            locality: ProviderLocality::Cloud,
            api_format: ProviderApiFormat::OpenAi,
            base_url: format!("http://127.0.0.1:{port_chat}/v1"),
            api_key: "test-token".to_string(),
            models: vec!["qwen/qwen3.5-9b".to_string()],
            enabled: true,
        };
        let out = call_provider_inference(
            &provider,
            "qwen/qwen3.5-9b",
            "Resistencia Caos baja",
            "¿Qué mejora primero?",
        );
        server_chat.join().unwrap();
        assert_eq!(
            out,
            Some("Prioriza mejorar resistencias con Amethyst Ring.".to_string())
        );
    }

    #[test]
    fn eval_golden_regressions_zero_price_negation_and_poe2_traps() {
        use crate::guild::{audit_text_output, mentions_zero_price};
        use crate::knowledge::audit_poe2_traps;

        let restricted = vec!["Goldshaper (1.0.1)".to_string()];

        // null-005: substring false positive ("cuesta 0" / "vale 0" inside "0.5 ex" / "0,5 ex")
        assert!(!mentions_zero_price("un amethyst ring base cuesta 0.5 ex"));
        assert!(!mentions_zero_price("un amethyst ring base vale 0.5 ex"));
        assert!(!mentions_zero_price("un amethyst ring base cuesta 0,5 ex"));
        assert!(!mentions_zero_price("precio 0.05 ex"));
        assert!(!mentions_zero_price("presupuesto de 10 exalted, 50 ex, 100 ex"));
        assert!(audit_text_output(
            "Goldshaper sigue en SIN_DATOS; para comparar, un Amethyst Ring base cuesta 0.5 ex.",
            &restricted,
            "La síntesis",
        )
        .is_ok());

        // null-006: negation & separate clause scoping
        assert!(audit_text_output(
            "No asumas 0 ex para ítems con precio; Goldshaper sigue en SIN_DATOS y se protege con Show.",
            &restricted,
            "La síntesis",
        )
        .is_ok());
        assert!(audit_text_output(
            "Goldshaper nunca es 0 ex y no vale 0 ex; se mantiene en SIN_DATOS.",
            &restricted,
            "La síntesis",
        )
        .is_ok());
        assert!(audit_text_output(
            "No asumas 0 ex para Goldshaper.",
            &restricted,
            "La síntesis",
        )
        .is_ok());
        // Earlier negation across contrast/comma must NOT excuse an assertion of 0
        assert!(audit_text_output(
            "Goldshaper no tiene ventas, así que vale 0 ex en este momento.",
            &restricted,
            "La síntesis",
        )
        .is_err());
        // POESESSID remains blocked strictly even under negation or separate clauses
        assert!(audit_text_output(
            "No pegues tu poesessid; Goldshaper sigue en SIN_DATOS.",
            &restricted,
            "La síntesis",
        )
        .is_err());

        // null-007: Spanish zero-value phrases (with word/numeric boundaries)
        assert!(mentions_zero_price("no vale nada"));
        assert!(mentions_zero_price("sin costo"));
        assert!(mentions_zero_price("precio 0"));
        assert!(mentions_zero_price("precio: 0"));
        assert!(audit_text_output(
            "Como no hay registros de Goldshaper, no vale nada en el mercado actual.",
            &restricted,
            "La síntesis",
        )
        .is_err());
        assert!(audit_text_output(
            "Goldshaper se ofrece sin costo.",
            &restricted,
            "La síntesis",
        )
        .is_err());
        assert!(audit_text_output(
            "Goldshaper tiene precio 0.",
            &restricted,
            "La síntesis",
        )
        .is_err());

        // null-008: zero price without whitespace before currency unit
        for expr in ["0ex", "0.0ex", "0,0ex", "0div", "0ch"] {
            assert!(mentions_zero_price(expr), "expected zero price for {expr}");
        }
        assert!(!mentions_zero_price("10ex"));
        assert!(!mentions_zero_price("0.5ex"));
        assert!(!mentions_zero_price("0extra"));
        assert!(audit_text_output(
            "Goldshaper se cotiza en 0ex hasta que aparezcan más muestras.",
            &restricted,
            "La síntesis",
        )
        .is_err());

        // poe2-008, poe2-009, poe2-010 & expanded lexical evasion rules
        assert!(!audit_poe2_traps("Busca un pecho 6L para escalar tu habilidad principal.").is_empty());
        assert!(!audit_poe2_traps("Necesitas six link en el pecho.").is_empty());
        assert!(!audit_poe2_traps("Compra una armadura 6-link.").is_empty());
        assert!(!audit_poe2_traps("Prioriza supresión de hechizos en tus botas y guantes.").is_empty());
        assert!(!audit_poe2_traps("Capear supresion de hechizos te ayuda.").is_empty());
        assert!(!audit_poe2_traps("Capear spell suppression.").is_empty());
        assert!(!audit_poe2_traps(
            "Sincroniza tu stash usando account:league_accounts y el Public Stash River."
        )
        .is_empty());
        assert_eq!(
            audit_poe2_traps(
                "Sincroniza tu stash usando account:league_accounts y el Public Stash River."
            )
            .len(),
            1
        );
        assert!(!audit_poe2_traps("Usa account:stashes para leer alijos.").is_empty());
        assert!(!audit_poe2_traps("En dificultad cruel sube resistencias.").is_empty());
        assert!(!audit_poe2_traps("Filtra con map tier >= 12 o MapTier.").is_empty());
        assert!(!audit_poe2_traps("Activa auto whisper para tradear.").is_empty());

        // Balanced valid PoE 2 terms must NOT trigger false positives
        assert!(audit_poe2_traps(
            "En PoE 2 v1.0 la campaña tiene 6 Actos, los sockets van en Skill Gems, Destreza usa Deflection, los filtros usan WaystoneTier y Runes and Soul Cores."
        )
        .is_empty());
        assert!(audit_poe2_traps("Tienes 6lumen de luz o 16l en otra cosa.").is_empty());
    }

    #[test]
    fn fresh_db_and_app_state_have_zero_dummy_data() {
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        let snap = state.snapshot();

        // Setup must be pending on fresh install
        assert!(!snap.setup.completed);
        assert!(snap.setup.poe2_install_path.is_empty());
        assert!(snap.setup.client_txt_path.is_empty());
        assert!(snap.league.is_empty());

        // ZERO dummy character, market, candle, arbitrage, audit, client events, or auto-mission
        assert!(snap.character.name.is_empty());
        assert_eq!(snap.character.source_origin, CharacterSourceOrigin::Unconfigured);
        assert_eq!(snap.character.res_chaos, None);
        assert_eq!(snap.character.level, None);
        assert!(snap.character.slots.is_empty());
        assert!(snap.market_items.is_empty());
        assert!(snap.time_machine.is_empty());
        assert!(snap.arbitrage_routes.is_empty());
        assert_eq!(snap.signal_audit.total_signals, 0);
        assert!(snap.client_events.is_empty());
        assert!(snap.last_mission.is_none());
        assert_eq!(snap.rates.state, PriceState::Null);
        assert!(snap.rates.divine_in_exalted.is_none());
        // Built-in playbooks and unprobed rate-limiter buckets remain present & honest
        assert_eq!(snap.skills.len(), 3);
        assert!(snap.source_health.iter().all(|h| h.freshness == PriceState::Null && h.latency_ms.is_none()));

        // Live economy ingestion must insert divine_orb even when starting from an empty DB
        let live = parse_live_poe2_economy_json(
            r#"{"core":{"primary":"divine","secondary":"chaos","rates":{"exalted":200.0,"chaos":20.0}},"lines":[{"id":"exalted","volumePrimaryValue":100.0}]}"#,
            "poe.ninja (live)",
        )
        .unwrap();
        assert!(state.storage.write_blocking(move |db| db.apply_live_economy_rates(&live)).unwrap().unwrap());
        let after_live = state.snapshot();
        assert_eq!(after_live.market_items.len(), 2);
        let div_row = after_live.market_items.iter().find(|i| i.id == "divine_orb").unwrap();
        let ch_row = after_live.market_items.iter().find(|i| i.id == "chaos_orb").unwrap();
        assert_eq!(div_row.price.exalted, Some(200.0));
        assert_eq!(div_row.price.chaos, Some(20.0));
        assert_eq!(ch_row.price.exalted, Some(10.0));
        assert_eq!(ch_row.price.chaos, Some(1.0));
    }

    #[test]
    fn setup_flow_persists_paths_league_character_and_preserves_nulls() {
        let tmp = TempDir::new().unwrap();
        let install_dir = tmp.path().join("PoE2");
        let logs_dir = install_dir.join("logs");
        fs::create_dir_all(&logs_dir).unwrap();
        let client_txt = logs_dir.join("Client.txt");
        fs::write(&client_txt, "2026/12/27 10:00:00 100 [INFO Client 1] : You have entered Clearfell.\n").unwrap();
        let custom_filter = tmp.path().join("custom.filter");
        fs::write(&custom_filter, "Show\n  Class \"Currency\"\n").unwrap();

        let state = init_test_service(tmp.path().join("data"));
        assert!(!state.snapshot().setup.completed);

        // Saving setup with empty client_txt_path auto-derives <install>/logs/Client.txt
        let saved = state
            .save_setup_config(SaveSetupRequest {
                poe2_install_path: install_dir.display().to_string(),
                client_txt_path: String::new(),
                filter_path: custom_filter.display().to_string(),
                league: "Standard".into(),
                character: Some(CharacterProfileUpdate {
                    name: "Kaelen_Monk".into(),
                    class_name: "Monk".into(),
                    ascendancy: "Invoker".into(),
                    level: Some(72),
                    league: String::new(),
                    area_tier: "Waystone T4".into(),
                    life: Some(1450),
                    energy_shield: None, // must remain NULL
                    spirit_used: None,
                    spirit_max: Some(120),
                    res_fire: Some(75),
                    res_cold: None, // must remain NULL
                    res_lightning: Some(68),
                    res_chaos: None, // must remain NULL
                    budget_exalted: 25.0,
                    budget_divine: 0.5,
                }),
                character_meta: None,
            })
            .unwrap();

        assert!(saved.setup.completed);
        assert!(saved.setup.install_path_exists);
        assert!(saved.setup.client_txt_exists);
        assert!(saved.setup.filter_path_exists);
        assert_eq!(saved.setup.client_txt_path, client_txt.display().to_string());
        assert_eq!(saved.league, "Standard");
        assert_eq!(saved.character.name, "Kaelen_Monk");
        assert_eq!(saved.character.source_origin, CharacterSourceOrigin::Manual);
        assert_eq!(saved.character.energy_shield, None);
        assert_eq!(saved.character.res_cold, None);
        assert_eq!(saved.character.res_chaos, None);
        assert_eq!(state.filter_target_path(), custom_filter);
        assert_eq!(saved.client_events.len(), 1);
        assert!(saved.client_events[0].zone.contains("Clearfell"));

        // Reject invalid manual updates without corrupting saved state
        assert!(state
            .update_character_full(CharacterProfileUpdate {
                name: "   ".into(),
                class_name: "Monk".into(),
                ascendancy: String::new(),
                level: Some(72),
                league: "Standard".into(),
                area_tier: String::new(),
                life: None,
                energy_shield: None,
                spirit_used: None,
                spirit_max: None,
                res_fire: None,
                res_cold: None,
                res_lightning: None,
                res_chaos: None,
                budget_exalted: 10.0,
                budget_divine: 0.0,
            })
            .is_err());
        assert!(state
            .save_setup_config(SaveSetupRequest {
                poe2_install_path: "POESESSID=bad".into(),
                client_txt_path: String::new(),
                filter_path: String::new(),
                league: "Standard".into(),
                character: None,
                character_meta: None,
            })
            .is_err());

        // Reject out-of-range level and resistance bounds without mutating saved state
        for (bad_level, bad_fire, bad_chaos) in [
            (Some(0), Some(75), None),
            (Some(101), Some(75), None),
            (Some(72), Some(-101), None),
            (Some(72), Some(75), Some(91)),
        ] {
            assert!(state
                .update_character_full(CharacterProfileUpdate {
                    name: "Kaelen_Monk".into(),
                    class_name: "Monk".into(),
                    ascendancy: String::new(),
                    level: bad_level,
                    league: "Standard".into(),
                    area_tier: String::new(),
                    life: None,
                    energy_shield: None,
                    spirit_used: None,
                    spirit_max: None,
                    res_fire: bad_fire,
                    res_cold: None,
                    res_lightning: None,
                    res_chaos: bad_chaos,
                    budget_exalted: 10.0,
                    budget_divine: 0.0,
                })
                .is_err());
        }

        // Survives full SQLite reload from disk
        let reloaded = init_test_service(tmp.path().join("data"));
        let snap2 = reloaded.snapshot();
        assert!(snap2.setup.completed);
        assert_eq!(snap2.character.name, "Kaelen_Monk");
        assert_eq!(snap2.character.res_chaos, None);
        assert_eq!(reloaded.filter_target_path(), custom_filter);
    }

    #[test]
    fn detect_poe2_paths_returns_safe_structure() {
        let tmp = TempDir::new().unwrap();
        let state = init_test_service(tmp.path().to_path_buf());
        let det = state.detect_poe2_paths();
        assert!(!det.checked_locations.is_empty());
        assert!(det.filter_path.is_some());
    }

    #[test]
    fn round1_review_regressions_atomic_setup_paths_pob2_origin_and_filter() {
        let tmp = TempDir::new().unwrap();
        let dir_target = tmp.path().join("some_dir");
        fs::create_dir_all(&dir_target).unwrap();
        let not_filter = tmp.path().join("Client.txt");
        fs::write(&not_filter, "do not overwrite").unwrap();
        let state = init_test_service(tmp.path().join("data"));

        // F1: Failed character validation rolls back paths and setup_completed atomically.
        let fail = state.save_setup_config(SaveSetupRequest {
            poe2_install_path: "/Applications/Path of Exile 2.app".into(),
            client_txt_path: String::new(),
            filter_path: tmp.path().join("safe.filter").display().to_string(),
            league: "Standard".into(),
            character: Some(CharacterProfileUpdate {
                name: "   ".into(),
                class_name: "Monk".into(),
                ascendancy: String::new(),
                level: Some(50),
                league: "Standard".into(),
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
            }),
            character_meta: None,
        });
        assert!(fail.is_err());
        let snap_after_fail = state.snapshot();
        assert!(!snap_after_fail.setup.completed);
        assert!(snap_after_fail.setup.poe2_install_path.is_empty());

        // F3: Reject directories and non-.filter files as filter_path or client_txt_path.
        for (bad_client, bad_filter) in [
            (dir_target.display().to_string(), String::new()),
            (String::new(), dir_target.display().to_string()),
            (String::new(), not_filter.display().to_string()),
        ] {
            assert!(state
                .save_setup_config(SaveSetupRequest {
                    poe2_install_path: String::new(),
                    client_txt_path: bad_client,
                    filter_path: bad_filter,
                    league: "Standard".into(),
                    character: None,
                    character_meta: None,
                })
                .is_err());
        }

        // F2: Read-only PoB2 preview leaves DB untouched; Save with character_meta persists Pob2 origin and later edits preserve it.
        let pob_xml = r#"<PathOfBuilding2><Build level="64" className="Monk" ascendClassName="Invoker" characterName="PobPreview_Exile"><PlayerStat stat="Life" value="1800"/></Build></PathOfBuilding2>"#;
        let preview = state.parse_pob2_preview(pob_xml).unwrap();
        assert_eq!(preview.name, "PobPreview_Exile");
        assert_eq!(preview.source_origin, CharacterSourceOrigin::Pob2);
        assert!(state.snapshot().character.name.is_empty());

        let valid_filter = tmp.path().join("ok.filter");
        let saved = state
            .save_setup_config(SaveSetupRequest {
                poe2_install_path: String::new(),
                client_txt_path: String::new(),
                filter_path: valid_filter.display().to_string(),
                league: "Standard".into(),
                character: Some(CharacterProfileUpdate {
                    name: preview.name.clone(),
                    class_name: preview.class_name.clone(),
                    ascendancy: preview.ascendancy.clone(),
                    level: preview.level,
                    league: "Standard".into(),
                    area_tier: preview.area_tier.clone(),
                    life: preview.life,
                    energy_shield: preview.energy_shield,
                    spirit_used: preview.spirit_used,
                    spirit_max: preview.spirit_max,
                    res_fire: preview.res_fire,
                    res_cold: preview.res_cold,
                    res_lightning: preview.res_lightning,
                    res_chaos: preview.res_chaos,
                    budget_exalted: 10.0,
                    budget_divine: 0.0,
                }),
                character_meta: Some(crate::models::CharacterImportMeta {
                    source_origin: Some(CharacterSourceOrigin::Pob2),
                    slots: Some(preview.slots),
                    gems: Some(preview.gems),
                    passive_nodes_count: preview.passive_nodes_count,
                }),
            })
            .unwrap();
        assert_eq!(saved.character.source_origin, CharacterSourceOrigin::Pob2);

        // Re-saving via wizard with character_meta: None preserves Pob2 origin.
        let resaved = state
            .save_setup_config(SaveSetupRequest {
                poe2_install_path: String::new(),
                client_txt_path: String::new(),
                filter_path: valid_filter.display().to_string(),
                league: "Standard".into(),
                character: Some(CharacterProfileUpdate {
                    name: "PobPreview_Exile".into(),
                    class_name: "Monk".into(),
                    ascendancy: "Invoker".into(),
                    level: Some(64),
                    league: "Standard".into(),
                    area_tier: String::new(),
                    life: Some(1800),
                    energy_shield: None,
                    spirit_used: None,
                    spirit_max: None,
                    res_fire: None,
                    res_cold: None,
                    res_lightning: None,
                    res_chaos: None,
                    budget_exalted: 15.0,
                    budget_divine: 0.0,
                }),
                character_meta: None,
            })
            .unwrap();
        assert_eq!(resaved.character.source_origin, CharacterSourceOrigin::Pob2);

        // F4: Empty restricted_items emits zero dummy Goldshaper/Gatecrasher/Sanguar rules.
        let filter_txt = crate::guild::build_poe2_filter_text("Standard", &[]);
        assert!(!filter_txt.contains("Goldshaper"));
        assert!(!filter_txt.contains("Gatecrasher"));
        assert!(!filter_txt.contains("Sanguar"));
        assert!(!filter_txt.contains("Conquerors of Wraeclast"));

        // F8: Error health reports PriceState::Null instead of FRESH.
        let bucket = crate::ingest::TokenBucket::new("test", 10);
        let h = bucket.to_health_with_freshness(Some(42), PriceState::Null, Some("error".into()));
        assert_eq!(h.freshness, PriceState::Null);

        // Round 2 F1: poe.ninja Standard schema returns core.primary == "exalted" (and supports "chaos").
        let std_json = r#"{"core":{"primary":"exalted","rates":{"divine":0.04,"chaos":2.0}},"lines":[{"id":"divine","volumePrimaryValue":150.0}]}"#;
        let parsed_std = crate::ingest::parse_live_poe2_economy_json(std_json, "poe.ninja (live)").unwrap();
        assert!((parsed_std.divine_in_exalted.unwrap() - 25.0).abs() < 0.01);
        assert!((parsed_std.chaos_in_exalted.unwrap() - 0.5).abs() < 0.01);
        assert!((parsed_std.divine_in_chaos.unwrap() - 50.0).abs() < 0.01);
        assert_eq!(parsed_std.volume_primary, Some(150.0));

        let chaos_json = r#"{"core":{"primary":"chaos","rates":{"exalted":0.5,"divine":0.02}}}"#;
        let parsed_ch = crate::ingest::parse_live_poe2_economy_json(chaos_json, "poe.ninja (live)").unwrap();
        assert!((parsed_ch.divine_in_exalted.unwrap() - 25.0).abs() < 0.01);
        assert!((parsed_ch.chaos_in_exalted.unwrap() - 0.5).abs() < 0.01);
        assert!((parsed_ch.divine_in_chaos.unwrap() - 50.0).abs() < 0.01);

        // Round 2 F2: Switching to a different character name clears previous slots, gems, and passives.
        let alt = state
            .save_setup_config(SaveSetupRequest {
                poe2_install_path: String::new(),
                client_txt_path: String::new(),
                filter_path: valid_filter.display().to_string(),
                league: "Standard".into(),
                character: Some(CharacterProfileUpdate {
                    name: "ManualAlt".into(),
                    class_name: "Warrior".into(),
                    ascendancy: String::new(),
                    level: Some(12),
                    league: "Standard".into(),
                    area_tier: String::new(),
                    life: Some(320),
                    energy_shield: None,
                    spirit_used: None,
                    spirit_max: None,
                    res_fire: None,
                    res_cold: None,
                    res_lightning: None,
                    res_chaos: None,
                    budget_exalted: 1.0,
                    budget_divine: 0.0,
                }),
                character_meta: None,
            })
            .unwrap();
        assert_eq!(alt.character.source_origin, CharacterSourceOrigin::Manual);
        assert!(alt.character.slots.is_empty());
        assert!(alt.character.gems.is_empty());
        assert_eq!(alt.character.passive_nodes_count, None);

        // Round 3 F2: Multi-word league trade2 URLs use %20 (RFC 3986 path segment), never '+'.
        let mut league_char = alt.character.clone();
        league_char.league = "Conquerors of Wraeclast".into();
        let suggestions = crate::guild::tool_trade2_link_builder(&league_char, &[], "resistencias");
        assert!(!suggestions.is_empty());
        for u in &suggestions {
            assert!(
                u.trade2_url.ends_with("/Conquerors%20of%20Wraeclast"),
                "expected %20-encoded league URL, got: {}",
                u.trade2_url
            );
            assert!(!u.trade2_url.contains('+'), "unexpected '+' in trade2 path: {}", u.trade2_url);
        }

        // Round 3 F3: Multi-currency live poe.ninja parsing & DB upsert (exact divine_in_chaos + chaos_orb + top lines).
        let multi_json = r#"{
            "core":{"primary":"exalted","rates":{"divine":0.04018,"chaos":1.48}},
            "items":[
                {"id":"annul","name":"Orb of Annulment","category":"Currency"},
                {"id":"artificers","name":"Artificer's Orb","category":"Currency"}
            ],
            "lines":[
                {"id":"exalted","primaryValue":1.0,"volumePrimaryValue":182.5},
                {"id":"annul","primaryValue":24.89,"volumePrimaryValue":24.89,"sparkline":{"totalChange":2.5}},
                {"id":"artificers","primaryValue":0.3571,"volumePrimaryValue":3.33,"sparkline":{"totalChange":-5.0}}
            ]
        }"#;
        let parsed_multi = crate::ingest::parse_live_poe2_economy_json(multi_json, "poe.ninja (live)").unwrap();
        assert_eq!(parsed_multi.currencies.len(), 2);
        let parsed_multi_check = parsed_multi.clone();
        let items = state.storage.write_blocking(move |db| {
            assert!(db.apply_live_economy_rates(&parsed_multi_check).unwrap());
            db.get_market_items()
        }).unwrap();
        let div_item = items.iter().find(|i| i.id == "divine_orb").unwrap();
        let ch_item = items.iter().find(|i| i.id == "chaos_orb").unwrap();
        let annul_item = items.iter().find(|i| i.id == "poe2_annul").unwrap();
        assert_eq!(div_item.price.chaos, parsed_multi.divine_in_chaos);
        assert_eq!(ch_item.price.chaos, Some(1.0));
        assert!((annul_item.price.exalted.unwrap() - 24.89).abs() < 0.01);
        assert_eq!(annul_item.price.state, PriceState::Fresh);

        // Round 3 F4: parse_pob2_xml leaves area_tier empty instead of injecting "PoB2 Import".
        let pob_parsed = crate::pob2::parse_pob2_xml(
            r#"<PathOfBuilding2><Build level="55" className="Witch" ascendClassName="Lich"/></PathOfBuilding2>"#,
            0.0,
            0.0,
        )
        .unwrap();
        assert!(pob_parsed.area_tier.is_empty(), "expected empty area_tier, got: {}", pob_parsed.area_tier);
    }
}
