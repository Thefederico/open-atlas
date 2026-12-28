use std::sync::Arc;
use std::time::Duration;

use atlas_auth::{InMemoryVault, SecretVault};
use atlas_core::models::{
    ApprovalDecision, CharacterProfile, CharacterSourceOrigin, GuildRunState, MarketItem,
    TriplePrice,
};
use atlas_guild::StrandsRuntime;
use atlas_service::AtlasService;

#[tokio::test]
async fn hitl_filter_approval_gates_disk_write_and_supports_allow_deny_modify() {
    let tmp = tempfile::tempdir().unwrap();
    let filter_path = tmp.path().join("filters").join("OpenAtlas.filter");
    std::fs::create_dir_all(filter_path.parent().unwrap()).unwrap();
    let original_bytes = "# Original filter\nShow\n  Class \"Currency\"\n  SetFontSize 36\n";
    std::fs::write(&filter_path, original_bytes).unwrap();

    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let runtime = Arc::new(StrandsRuntime::new(Arc::clone(&vault)));
    // Force offline deterministic path so test never depends on a live local Ollama daemon.
    std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", "1");
    let data_dir = tmp.path().to_path_buf();
    let service = Arc::new(
        tokio::task::spawn_blocking(move || {
            AtlasService::initialize_with_deps(data_dir, vault, runtime).unwrap()
        })
        .await
        .unwrap(),
    );

    // Seed character so mission stages a valid .filter proposal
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
        if let Some(p) = service.pending_approval.lock().unwrap().clone() {
            approval_id = Some(p.approval_id);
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

    // 2. Deny keeps target bytes untouched (decide_approval uses blocking storage helpers -> spawn_blocking)
    let svc_d = Arc::clone(&service);
    let appr_d = appr_id.clone();
    let after_deny = tokio::task::spawn_blocking(move || {
        svc_d.decide_approval(&appr_d, ApprovalDecision::Deny, None)
    })
    .await
    .unwrap()
    .unwrap();
    assert!(after_deny.pending_approval.is_none());
    assert_eq!(
        std::fs::read_to_string(&filter_path).unwrap(),
        original_bytes
    );

    // 3. Re-stage and test invalid Modify rejection + valid Modify atomic .bak apply
    let _sid2 = service
        .start_mission_stream("Prepara otro filtro PoE 2".to_string(), false)
        .await
        .unwrap();
    let mut approval_id2 = None;
    for _ in 0..50 {
        if let Some(p) = service.pending_approval.lock().unwrap().clone() {
            approval_id2 = Some(p.approval_id);
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let appr_id2 = approval_id2.expect("second approval requested");

    // Invalid PoE 1 MapTier must be rejected without touching disk or clearing pending approval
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
    assert_eq!(
        std::fs::read_to_string(&filter_path).unwrap(),
        original_bytes
    );
    assert!(service.pending_approval.lock().unwrap().is_some());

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

    let svc_ev = Arc::clone(&service);
    let sid_ev = sid.clone();
    let (events, proj) = tokio::task::spawn_blocking(move || svc_ev.get_session_events(&sid_ev, 0))
        .await
        .unwrap()
        .unwrap();
    assert!(!events.is_empty());
    assert_eq!(proj.state, GuildRunState::Approved);
}
