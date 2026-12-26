#[cfg(test)]
mod tests {
    use std::fs;
    use tempfile::TempDir;

    use crate::commands::AppState;
    use crate::db::AtlasDb;
    use crate::guild::{run_guild_mission, MAX_GUARDIAN_RETRIES};
    use crate::ingest::{
        normalize_triple_price, parse_client_log_lines, trimmed_median, RequestPriority, TokenBucket,
    };
    use crate::models::{BreakerState, FilterStageState, GuildRunState, PriceState};
    use crate::platform::{apply_staged_filter_atomic, stage_filter_proposal, validate_poe2_filter};

    #[test]
    fn null_never_coerces_to_zero_and_trimmed_median_filters_outliers() {
        let empty = normalize_triple_price(&[], Some(112.0), Some(3.2), None, "poe2scout");
        assert_eq!(empty.state, PriceState::Null);
        assert_eq!(empty.sample_size, 0);
        assert!(empty.exalted.is_none());
        assert!(empty.chaos.is_none());
        assert!(empty.divine.is_none());
        // Low liquidity differs from Null even when samples is empty vs 1..4
        assert_ne!(
            normalize_triple_price(&[], Some(112.0), Some(3.2), None, "x").state,
            normalize_triple_price(&[10.0], Some(112.0), Some(3.2), None, "x").state
        );

        // Low liquidity (<5) preserves sample_size and marks LowLiquidity
        let low = normalize_triple_price(&[40.0, 44.0], Some(112.0), Some(3.2), Some(5), "poe2scout");
        assert_eq!(low.state, PriceState::LowLiquidity);
        assert_eq!(low.sample_size, 2);

        // Price-fixing outlier (1.0 and 9999.0) trimmed out on 10 samples
        let samples = [1.0, 100.0, 102.0, 103.0, 104.0, 105.0, 106.0, 107.0, 108.0, 9999.0];
        let med = trimmed_median(&samples, 5).expect("valid trimmed median");
        assert!((med - 104.5).abs() < 0.01);

        // Stale age (>75m)
        let stale = normalize_triple_price(&samples, Some(112.0), Some(3.2), Some(95), "poe.ninja");
        assert_eq!(stale.state, PriceState::Stale);
    }

    #[test]
    fn token_bucket_enforces_80pct_cap_and_circuit_breaker() {
        let mut bucket = TokenBucket::new("GGG", 30);
        bucket.apply_rate_limit_header("30:60:120");
        assert_eq!(bucket.effective_cap, 24);
        assert_eq!(bucket.tokens as u32, 24);

        // Consume down to reserve (25% of 24 = 6)
        for _ in 0..18 {
            bucket.try_acquire(RequestPriority::P2BaseCurrency).unwrap();
        }
        // At reserve, P2 suspends while P0/P1 still allowed
        assert!(bucket.try_acquire(RequestPriority::P2BaseCurrency).is_err());
        assert!(bucket.try_acquire(RequestPriority::P0ManualClipboard).is_ok());

        // HTTP 429 trips breaker OPEN immediately
        bucket.record_failure(429);
        assert_eq!(bucket.breaker, BreakerState::Open);
        assert!(bucket.try_acquire(RequestPriority::P0ManualClipboard).is_err());

        bucket.probe_half_open();
        assert_eq!(bucket.breaker, BreakerState::HalfOpen);
        bucket.record_success();
        assert_eq!(bucket.breaker, BreakerState::Closed);
    }

    #[test]
    fn guardian_vetoes_flaws_and_escalates_at_max_3_retries() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("test.filter");
        let staging = tmp.path().join("staging");
        let db = AtlasDb::open_in_memory().unwrap();

        // 1 planted flaw -> vetoed once, retry succeeds -> Approved, retries == 1
        let ok_res = run_guild_mission(&db, "Fix chaos cap", "local", &target, &staging, 1);
        assert_eq!(ok_res.state, GuildRunState::Approved);
        assert_eq!(ok_res.retries, 1);
        assert!(ok_res.steps.iter().any(|s| s.vetoed));

        // 4 planted flaws -> hits hard cap MAX_GUARDIAN_RETRIES (3) -> Escalated, never loops past 3
        let esc_res = run_guild_mission(&db, "Fix chaos cap", "local", &target, &staging, 4);
        assert_eq!(esc_res.state, GuildRunState::Escalated);
        assert_eq!(esc_res.retries, MAX_GUARDIAN_RETRIES);
        assert!(esc_res.filter_diff.is_none());

        // Direct guardian_audit check: valid syntax + claims_null_as_zero MUST still be vetoed
        let sneaky = crate::guild::ForgeOutput {
            summary: "Clean summary".into(),
            filter_diff: None,
            upgrades: vec![],
            data_status: PriceState::Null,
            claims_null_as_zero: true,
        };
        assert!(crate::guild::guardian_audit(&sneaky, 3, 0).is_err());
    }

    #[test]
    fn filter_staging_validation_and_atomic_bak_apply() {
        let tmp = TempDir::new().unwrap();
        let target = tmp.path().join("MyFilter.filter");
        let staging = tmp.path().join("staging");
        let backup = tmp.path().join("backups");
        let original_bytes = "# Original PoE 2 filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
        fs::write(&target, original_bytes).unwrap();

        // Invalid PoE 1 syntax must fail validation and never mutate target
        let invalid = stage_filter_proposal(&target, &staging, "Hide\n  MapTier < 5\n").unwrap();
        assert_eq!(invalid.stage_state, FilterStageState::StagedInvalid);
        assert!(!invalid.syntax_errors.is_empty());
        assert!(apply_staged_filter_atomic(&target, &backup, &invalid).is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), original_bytes);

        // Invalid stage state even with empty syntax_errors must still be refused
        let mut forged_state = stage_filter_proposal(&target, &staging, "Show\n  Class \"Currency\"\n").unwrap();
        forged_state.stage_state = FilterStageState::StagedInvalid;
        forged_state.syntax_errors.clear();
        assert!(apply_staged_filter_atomic(&target, &backup, &forged_state).is_err());

        // Valid PoE 2 filter writes .bak matching prior content and updates target atomically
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
        let db = AtlasDb::open_in_memory().unwrap();
        // Plant a tainted row with a STALE leg and fake profit/score; read-time invariant must strip it.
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
    fn client_txt_parser_and_app_state_smoke() {
        let events = parse_client_log_lines(
            "2026/12/26 16:40:12 104122 [INFO Client 8812] : You have entered Ziggurat Refuge.\n\
             2026/12/26 16:43:05 104295 [INFO Client 8812] : Vespera_Lich has been slain.",
        );
        assert_eq!(events.len(), 2);
        assert_eq!(events[0].kind, "zone_enter");
        assert_eq!(events[1].kind, "death");

        let tmp = TempDir::new().unwrap();
        let state = AppState::initialize(tmp.path().to_path_buf()).unwrap();
        let snap = state.snapshot();
        assert_eq!(snap.time_machine.len(), 8);
        assert!(snap.market_items.iter().any(|i| i.price.state == PriceState::Null));
        let (errs, _, blocks) = validate_poe2_filter(&snap.filter_preview.staged_content);
        assert!(errs.is_empty());
        assert!(blocks >= 3);

        // Apply then rollback restores exact baseline filter bytes
        let before = fs::read_to_string(&state.filter_target).unwrap();
        state.apply_staged_filter().unwrap();
        assert_ne!(fs::read_to_string(&state.filter_target).unwrap(), before);
        state.rollback_filter().unwrap();
        assert_eq!(fs::read_to_string(&state.filter_target).unwrap(), before);
        assert!(!state.library_facts().is_empty());
    }
}
