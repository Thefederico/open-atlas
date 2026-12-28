use std::sync::Arc;
use std::time::Duration;

use atlas_auth::{InMemoryVault, SecretVault};
use atlas_core::models::{
    ApprovalDecision, CharacterProfile, CharacterSourceOrigin, FilterStageState, GuildRunState,
    MarketItem, TriplePrice,
};
use atlas_guild::StrandsRuntime;
use atlas_service::AtlasService;

fn latest_pending_id(service: &AtlasService) -> Option<String> {
    service
        .pending_approvals
        .lock()
        .unwrap()
        .values()
        .max_by(|a, b| a.0.requested_at_utc.cmp(&b.0.requested_at_utc))
        .map(|(p, _)| p.approval_id.clone())
}

#[tokio::test]
async fn hitl_filter_approval_gates_disk_write_and_supports_allow_deny_modify() {
    let tmp = tempfile::tempdir().unwrap();
    let filter_path = tmp.path().join("filters").join("OpenAtlas.filter");
    std::fs::create_dir_all(filter_path.parent().unwrap()).unwrap();
    let original_bytes = "# Original filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
    std::fs::write(&filter_path, original_bytes).unwrap();

    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let runtime = Arc::new(StrandsRuntime::new(Arc::clone(&vault)));
    std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
    let data_dir = tmp.path().to_path_buf();
    let service = Arc::new(
        tokio::task::spawn_blocking(move || {
            AtlasService::initialize_with_deps(data_dir, vault, runtime).unwrap()
        })
        .await
        .unwrap(),
    );

    service
        .storage
        .write(|db| {
            let _ = db.save_character_profile(&CharacterProfile {
                name: "HitlTest".to_string(),
                class_name: "Witch".to_string(),
                ascendancy: "Lich".to_string(),
                level: Some(80),
                league: "Standard".to_string(),
                area_tier: "Waystone T10".to_string(),
                life: Some(1800),
                energy_shield: Some(2000),
                spirit_used: Some(100),
                spirit_max: Some(140),
                res_fire: Some(75),
                res_cold: Some(75),
                res_lightning: Some(75),
                res_chaos: None,
                budget_exalted: 40.0,
                budget_divine: 1.0,
                slots: vec![],
                source_origin: CharacterSourceOrigin::Manual,
                gems: vec![],
                passive_nodes_count: None,
                updated_at_utc: None,
            });
            let _ = db.save_market_item_for_test(&MarketItem {
                id: "kalandra".to_string(),
                name: "Kalandra's Touch".to_string(),
                category: "ring".to_string(),
                ilvl: 82,
                rarity: "Unique".to_string(),
                price: TriplePrice::unavailable("poe.ninja"),
                change_24h_pct: None,
                trade2_query_url: "https://www.pathofexile.com/trade2".to_string(),
                affixes: vec![],
            });
        })
        .await
        .unwrap();

    // 1. Start streaming mission -> enters AwaitingApproval WITHOUT mutating target .filter
    let sid = service
        .start_mission_stream(
            "Prepara filtro PoE 2 seguro para waystones sin ocultar SIN_DATOS".to_string(),
            false,
        )
        .await
        .unwrap();

    let mut approval_id = None;
    for _ in 0..80 {
        if let Some(id) = latest_pending_id(&service) {
            approval_id = Some(id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let appr_id = match approval_id {
        Some(id) => id,
        None => {
            let sid_c = sid.clone();
            let evs = service.storage.read(move |db| db.get_session_events(&sid_c, 0)).await.unwrap().unwrap();
            panic!("streaming mission did not raise AwaitingApproval; events={evs:#?}");
        }
    };
    assert_eq!(
        std::fs::read_to_string(&filter_path).unwrap(),
        original_bytes,
        "Target .filter must remain untouched before HITL approval"
    );
    assert!(service.close_guard_status().should_warn);

    // 2. Deny clears pending approval, resets staged_diff to Unstaged, clears close guard, marks Cancelled (F5)
    let svc_d = Arc::clone(&service);
    let appr_d = appr_id.clone();
    let after_deny = tokio::task::spawn_blocking(move || {
        svc_d.decide_approval(&appr_d, ApprovalDecision::Deny, None)
    })
    .await
    .unwrap()
    .unwrap();
    assert!(after_deny.pending_approval.is_none());
    assert_eq!(after_deny.filter_preview.stage_state, FilterStageState::Unstaged);
    assert!(!service.close_guard_status().should_warn, "Close guard must clear after Deny");
    assert_eq!(std::fs::read_to_string(&filter_path).unwrap(), original_bytes);
    let svc_ev = Arc::clone(&service);
    let sid_ev = sid.clone();
    let (events, proj) = tokio::task::spawn_blocking(move || svc_ev.get_session_events(&sid_ev, 0))
        .await
        .unwrap()
        .unwrap();
    assert!(!events.is_empty());
    assert_eq!(proj.state, GuildRunState::Cancelled);

    // 3. Re-stage and test F1 (El Guardián blocks Hide on NULL item & NULL-as-0 claim in Modify)
    let _sid2 = service
        .start_mission_stream("Prepara otro filtro PoE 2".to_string(), false)
        .await
        .unwrap();
    let mut approval_id2 = None;
    for _ in 0..50 {
        if let Some(id) = latest_pending_id(&service) {
            approval_id2 = Some(id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let appr_id2 = approval_id2.expect("second approval requested");

    let svc_null = Arc::clone(&service);
    let appr_null = appr_id2.clone();
    let bad_null_mod = tokio::task::spawn_blocking(move || {
        svc_null.decide_approval(
            &appr_null,
            ApprovalDecision::Modify,
            Some("# Kalandra's Touch cuesta 0 exalted\nHide\n  BaseType \"Kalandra's Touch\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n".to_string()),
        )
    })
    .await
    .unwrap();
    assert!(bad_null_mod.is_err(), "F1: Modify must reject Hide on NULL item / NULL-as-0");
    assert_eq!(std::fs::read_to_string(&filter_path).unwrap(), original_bytes);
    assert!(latest_pending_id(&service).is_some());

    // Round 2 F2 + Round 4 F1: operator-form Rarity == Unique, Class == "Currency",
    // catch-all Hide, styled catch-all Hide, and Rarity ranges matching Unique MUST be rejected.
    for (label, bad_filter) in [
        ("Rarity == Unique", "Hide\n  Rarity == Unique\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Class == Currency", "Hide\n  Class == \"Currency\"\nShow\n  WaystoneTier >= 10\n  SetFontSize 36\n"),
        ("catch-all Hide", "Hide\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("styled catch-all Hide", "Hide\n  SetFontSize 20\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Rarity >= Rare", "Hide\n  Rarity >= Rare\n  SetFontSize 20\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Rarity > Magic", "Hide\n  Rarity > Magic\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Rarity != Normal", "Hide\n  Rarity != Normal\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Class != Waystones", "Hide\n  Class != \"Waystones\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("BaseType != Scroll", "Hide\n  BaseType != \"Scroll of Wisdom\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Class =! Waystones", "Hide\n  Class =! \"Waystones\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Class ! Waystones", "Hide\n  Class ! \"Waystones\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Class ~ Waystones", "Hide\n  Class ~ \"Waystones\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("Class == missing operand", "Hide\n  Class ==\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
        ("BaseType =! Scroll", "Hide\n  BaseType =! \"Scroll of Wisdom\"\nShow\n  Class \"Currency\"\n  SetFontSize 36\n"),
    ] {
        let svc_f2 = Arc::clone(&service);
        let appr_f2 = appr_id2.clone();
        let bad_s = bad_filter.to_string();
        let res_f2 = tokio::task::spawn_blocking(move || {
            svc_f2.decide_approval(&appr_f2, ApprovalDecision::Modify, Some(bad_s))
        })
        .await
        .unwrap();
        assert!(res_f2.is_err(), "F1/F2: Modify must reject {label}");
        assert_eq!(std::fs::read_to_string(&filter_path).unwrap(), original_bytes);
    }

    // Safe `Hide Rarity <= Magic` must NOT be falsely vetoed by guardian_audit
    let safe_hide = atlas_core::platform::stage_filter_proposal(
        &filter_path,
        &tmp.path().join("safe_stage"),
        "Hide\n  Rarity <= Magic\n  SetFontSize 20\nShow\n  Class \"Currency\"\n  SetFontSize 36\n",
    )
    .unwrap();
    let safe_forge = atlas_guild::legacy::ForgeOutput {
        summary: "ok".to_string(),
        filter_diff: Some(safe_hide),
        upgrades: vec![],
        data_status: atlas_core::models::PriceState::Fresh,
        claims_null_as_zero: false,
    };
    assert!(
        atlas_guild::legacy::guardian_audit(&safe_forge, &[], atlas_guild::MAX_GUARDIAN_RETRIES, 0)
            .is_ok(),
        "Safe Hide Rarity <= Magic must pass guardian_audit"
    );

    let (errs_eq, _, _) = atlas_core::platform::validate_poe2_filter(
        "Show\n  Class == \"Waystones\"\n  BaseType = \"Currency\"\n  SetFontSize 36\n",
    );
    assert!(
        errs_eq.is_empty(),
        "Valid Class == and BaseType = must pass validate_poe2_filter: {errs_eq:?}"
    );

    // Invalid PoE 1 MapTier must also be rejected
    let svc_bad = Arc::clone(&service);
    let appr_bad = appr_id2.clone();
    let bad_mod = tokio::task::spawn_blocking(move || {
        svc_bad.decide_approval(
            &appr_bad,
            ApprovalDecision::Modify,
            Some("Show\n  MapTier >= 10\n".to_string()),
        )
    })
    .await
    .unwrap();
    assert!(bad_mod.is_err());
    assert_eq!(std::fs::read_to_string(&filter_path).unwrap(), original_bytes);
    assert!(latest_pending_id(&service).is_some());

    // Valid PoE 2 edit applies atomically and creates a matching .bak
    let valid_mod = "# Modified by HITL\nShow\n  WaystoneTier >= 10\n  SetFontSize 40\n";
    let svc_ok = Arc::clone(&service);
    let appr_ok = appr_id2.clone();
    let valid_mod_s = valid_mod.to_string();
    let after_mod = tokio::task::spawn_blocking(move || {
        svc_ok.decide_approval(&appr_ok, ApprovalDecision::Modify, Some(valid_mod_s))
    })
    .await
    .unwrap()
    .unwrap();
    assert!(after_mod.pending_approval.is_none());
    assert_eq!(std::fs::read_to_string(&filter_path).unwrap(), valid_mod);
    let bak = after_mod.filter_preview.backup_path.expect("backup .bak created");
    assert_eq!(std::fs::read_to_string(&bak).unwrap(), original_bytes);

    // 4. F2: apply_staged_filter() resolves pending_approval atomically and clears close guard
    let _sid3 = service
        .start_mission_stream("Prepara tercer filtro PoE 2".to_string(), false)
        .await
        .unwrap();
    let mut approval_id3 = None;
    for _ in 0..50 {
        if let Some(id) = latest_pending_id(&service) {
            approval_id3 = Some(id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    assert!(approval_id3.is_some());
    assert!(service.close_guard_status().should_warn);
    let svc_apply = Arc::clone(&service);
    let applied = tokio::task::spawn_blocking(move || svc_apply.apply_staged_filter())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(applied.stage_state, FilterStageState::AppliedWithBak);
    assert!(latest_pending_id(&service).is_none(), "F2: apply_staged_filter must clear pending approval");
    assert!(!service.close_guard_status().should_warn, "F2: close guard must clear after direct apply");
}

#[test]
fn execute_mission_drains_over_128_events_without_deadlock() {
    use async_trait::async_trait;
    use atlas_core::error::AtlasError;
    use atlas_core::models::{AtlasSessionEvent, GuildMissionResult};
    use atlas_guild::{AgentRuntime, GuildMissionRequest, GuildRuntimeOutcome, MissionCancelToken, MAX_GUARDIAN_RETRIES};
    use tokio::sync::mpsc;

    struct FloodRuntime;

    #[async_trait]
    impl AgentRuntime for FloodRuntime {
        async fn run_mission_stream(
            &self,
            request: GuildMissionRequest,
            _cancel: MissionCancelToken,
            event_tx: mpsc::Sender<AtlasSessionEvent>,
        ) -> Result<GuildRuntimeOutcome, AtlasError> {
            for i in 0..200 {
                event_tx
                    .send(AtlasSessionEvent::TokenDelta {
                        text: format!("tok-{i} "),
                    })
                    .await
                    .map_err(|e| AtlasError::guild("TX", e.to_string(), false))?;
            }
            Ok(GuildRuntimeOutcome {
                result: GuildMissionResult {
                    mission_id: request.session_id,
                    prompt: request.prompt,
                    llm_mode: "local".to_string(),
                    llm_endpoint: String::new(),
                    llm_provider_name: "Flood".to_string(),
                    llm_model: "mock".to_string(),
                    state: GuildRunState::Approved,
                    retries: 0,
                    max_retries: MAX_GUARDIAN_RETRIES,
                    answer_summary: "ok".to_string(),
                    steps: vec![],
                    filter_diff: None,
                    upgrades: vec![],
                    memory_note: "flood test".to_string(),
                },
                staged_diff: None,
                upgrades: vec![],
                final_state: GuildRunState::Approved,
                cancelled: false,
            })
        }
    }

    let tmp = tempfile::tempdir().unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let runtime: Arc<dyn AgentRuntime> = Arc::new(FloodRuntime);
    let svc = AtlasService::initialize_with_deps(tmp.path().to_path_buf(), vault, runtime).unwrap();
    let res = svc.execute_mission("flood 200 tokens", false).unwrap();
    assert_eq!(res.state, GuildRunState::Approved);
    let (evs, _proj) = svc.get_session_events(&res.mission_id, 0).unwrap();
    assert!(evs.len() >= 200, "expected >=200 persisted events, got {}", evs.len());
}
