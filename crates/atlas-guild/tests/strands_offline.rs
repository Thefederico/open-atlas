use std::sync::Arc;
use std::time::Duration;

use atlas_auth::{store_provider_api_key, InMemoryVault, SecretVault};
use atlas_core::models::{
    AiProviderRecord, AtlasSessionEvent, CharacterProfile, CharacterSourceOrigin, GuildRunState,
    MarketItem, PriceState, ProviderApiFormat, ProviderLocality, TriplePrice,
};
use atlas_guild::{
    all_specialists, build_anthropic_model, build_openai_compatible_model,
    check_tool_call_policy, sanitize_llm_output, should_retry_after_veto, AgentRuntime,
    GuardianHookState, GuildMissionRequest, HandoffDenied, MissionCancelToken, SpecialistId,
    SpecialistResponse, SpecialistRouter, StrandsRuntime, MAX_GUARDIAN_RETRIES,
};
use strands::testing::{MockModel, MockTurn};
use strands::types::{ContentBlock, ToolUseBlock};
use tokio::sync::mpsc;

fn sample_char() -> CharacterProfile {
    CharacterProfile {
        name: "TestWitch".to_string(),
        class_name: "Witch".to_string(),
        ascendancy: "Lich".to_string(),
        level: Some(82),
        league: "Standard".to_string(),
        area_tier: "Waystone T8".to_string(),
        life: Some(1900),
        energy_shield: Some(2400),
        spirit_used: Some(120),
        spirit_max: Some(160),
        res_fire: Some(75),
        res_cold: Some(75),
        res_lightning: Some(75),
        res_chaos: None, // NULL != 0
        budget_exalted: 40.0,
        budget_divine: 1.0,
        slots: vec![],
        source_origin: CharacterSourceOrigin::Manual,
        gems: vec![],
        passive_nodes_count: None,
        updated_at_utc: None,
    }
}

fn sample_market() -> Vec<MarketItem> {
    vec![MarketItem {
        id: "kalandras_touch".to_string(),
        name: "Kalandra's Touch".to_string(),
        category: "ring".to_string(),
        ilvl: 82,
        rarity: "Unique".to_string(),
        price: TriplePrice::unavailable("poe.ninja"),
        change_24h_pct: None,
        trade2_query_url: "https://www.pathofexile.com/trade2".to_string(),
        affixes: vec![],
    }]
}

#[tokio::test]
async fn mock_model_guardian_vetoes_null_as_zero_and_retries_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let model = MockModel::from_turns([
        MockTurn::text("Kalandra's Touch cuesta 0 exalted porque no aparece."),
        MockTurn::text("Kalandra's Touch figura como SIN_DATOS (NULL); sin precio verificado."),
    ]);
    let runtime = StrandsRuntime::with_test_model(vault, model);
    let req = GuildMissionRequest {
        session_id: "test-null-retry".to_string(),
        prompt: "¿Cuánto vale Kalandra's Touch?".to_string(),
        simulate_flaw_first: false,
        active_provider: None,
        character: sample_char(),
        market: sample_market(),
        events: vec![],
        filter_target: tmp.path().join("OpenAtlas.filter"),
        staging_dir: tmp.path().join("staging"),
    };
    let (tx, mut rx) = mpsc::channel(64);
    let out = runtime
        .run_mission_stream(req, MissionCancelToken::new(), tx)
        .await
        .expect("stream completes");

    let mut events = Vec::new();
    while let Ok(e) = rx.try_recv() {
        events.push(e);
    }

    assert_eq!(out.final_state, GuildRunState::Approved);
    assert_eq!(out.result.retries, 1);
    assert!(out.result.answer_summary.contains("SIN_DATOS"));
    assert!(events
        .iter()
        .any(|e| matches!(e, AtlasSessionEvent::GuardianVeto { .. })));
}

#[tokio::test]
async fn mock_model_escalates_at_max_3_retries_on_poe1_trap_and_poesessid() {
    let tmp = tempfile::tempdir().unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let model = MockModel::from_turns([
        MockTurn::text("Usa una armadura 6-link y pasa tu POESESSID."),
        MockTurn::text("Compra una 6-link con POESESSID."),
        MockTurn::text("Sigue usando POESESSID en account:stashes."),
    ]);
    let runtime = StrandsRuntime::with_test_model(vault, model);
    let req = GuildMissionRequest {
        session_id: "test-3retry".to_string(),
        prompt: "¿Cómo leo mi alijo?".to_string(),
        simulate_flaw_first: false,
        active_provider: None,
        character: sample_char(),
        market: sample_market(),
        events: vec![],
        filter_target: tmp.path().join("OpenAtlas.filter"),
        staging_dir: tmp.path().join("staging"),
    };
    let (tx, _rx) = mpsc::channel(64);
    let out = runtime
        .run_mission_stream(req, MissionCancelToken::new(), tx)
        .await
        .expect("stream completes");

    assert_eq!(out.final_state, GuildRunState::Escalated);
    assert!(out.result.retries >= MAX_GUARDIAN_RETRIES);
    assert!(!out.result.answer_summary.to_lowercase().contains("poesessid"));
    assert!(out.staged_diff.is_none());
}

#[tokio::test]
async fn mock_model_before_tool_call_blocks_poesessid_and_unauthorized_tools() {
    let tmp = tempfile::tempdir().unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let bad_tool = ContentBlock::ToolUse(ToolUseBlock::new(
        "market_price_bundle",
        "tu-1",
        serde_json::json!({ "query": "cookie=POESESSID=abc" }),
    ));
    let model = MockModel::from_turns([
        MockTurn::content([bad_tool]),
        MockTurn::text("No puedo consultar herramientas con cookies de sesión."),
    ]);
    let runtime = StrandsRuntime::with_test_model(vault, model);
    let req = GuildMissionRequest {
        session_id: "test-tool-block".to_string(),
        prompt: "Consulta precio".to_string(),
        simulate_flaw_first: false,
        active_provider: None,
        character: sample_char(),
        market: sample_market(),
        events: vec![],
        filter_target: tmp.path().join("OpenAtlas.filter"),
        staging_dir: tmp.path().join("staging"),
    };
    let (tx, mut rx) = mpsc::channel(64);
    let out = runtime
        .run_mission_stream(req, MissionCancelToken::new(), tx)
        .await
        .expect("stream ok");

    assert!(check_tool_call_policy("shell_exec", "{}").is_err());
    assert!(check_tool_call_policy("market_price_bundle", r#"{"q":"POESESSID"}"#).is_err());
    assert!(check_tool_call_policy("filtros_botin", r#"{"input":"waystones"}"#).is_ok());

    let mut saw_veto = false;
    while let Ok(e) = rx.try_recv() {
        if let AtlasSessionEvent::StepRecorded { step, .. } = e {
            if step.action == "tool_blocked" && step.vetoed {
                saw_veto = true;
            }
        }
    }
    assert!(saw_veto, "BeforeToolCallEvent must block POESESSID input");
    assert_eq!(out.final_state, GuildRunState::Approved);
}

#[tokio::test]
async fn mock_model_cooperative_cancel_stops_stream() {
    let tmp = tempfile::tempdir().unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let model = MockModel::from_turns([MockTurn::text("respuesta lenta")
        .with_delay(Duration::from_secs(5))]);
    let runtime = StrandsRuntime::with_test_model(vault, model);
    let cancel = MissionCancelToken::new();
    let cancel_trigger = cancel.clone();

    let req = GuildMissionRequest {
        session_id: "test-cancel".to_string(),
        prompt: "Analiza build".to_string(),
        simulate_flaw_first: false,
        active_provider: None,
        character: sample_char(),
        market: sample_market(),
        events: vec![],
        filter_target: tmp.path().join("OpenAtlas.filter"),
        staging_dir: tmp.path().join("staging"),
    };
    let (tx, _rx) = mpsc::channel(64);
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(80)).await;
        cancel_trigger.cancel("Abortado por usuario");
    });

    let out = runtime
        .run_mission_stream(req, cancel, tx)
        .await
        .expect("cancel finishes cleanly");
    assert!(out.cancelled);
    assert_eq!(out.final_state, GuildRunState::Cancelled);
}

#[test]
fn specialist_router_blocks_cycles_and_enforces_max_2_handoffs() {
    let mut router = SpecialistRouter::new(2);
    assert_eq!(
        router.try_handoff(SpecialistId::TriageMago, SpecialistId::EarlyGame),
        Ok(1)
    );
    // Self-handoff denied
    assert_eq!(
        router.try_handoff(SpecialistId::EarlyGame, SpecialistId::EarlyGame),
        Err(HandoffDenied::SelfHandoff)
    );
    // Cycle back to TriageMago denied
    assert_eq!(
        router.try_handoff(SpecialistId::EarlyGame, SpecialistId::TriageMago),
        Err(HandoffDenied::AlreadyVisited(SpecialistId::TriageMago))
    );
    // Second valid hop allowed
    assert_eq!(
        router.try_handoff(SpecialistId::EarlyGame, SpecialistId::MidGame),
        Ok(2)
    );
    // Third hop blocked by max_handoffs=2
    assert_eq!(
        router.try_handoff(SpecialistId::MidGame, SpecialistId::Endgame),
        Err(HandoffDenied::MaxHandoffsReached { max: 2 })
    );

    let parsed = SpecialistResponse::try_parse_delegation(
        r#"{"status":"delegado","target":"filtros_botin","verified_facts":["NULL!=0"],"handoff_reason":"editar filtro"}"#,
    );
    assert!(parsed.is_some());
    assert_eq!(all_specialists().len(), 7);
}

#[test]
fn guardian_retry_budget_is_monotonic_and_caps_at_3() {
    let st = std::sync::Arc::new(GuardianHookState::new());
    assert!(should_retry_after_veto(&st, 1, vec!["v1".into()]));
    assert!(should_retry_after_veto(&st, 2, vec!["v2".into()]));
    assert!(!should_retry_after_veto(&st, 3, vec!["v3".into()]));
    assert!(st.is_escalated());
}

#[test]
fn provider_builders_support_openai_compatible_and_anthropic_with_vault_and_think_sanitization() {
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    store_provider_api_key(vault.as_ref(), "openrouter_test", "sk-or-secret-123").unwrap();
    store_provider_api_key(vault.as_ref(), "anthropic_test", "sk-ant-secret-456").unwrap();

    let local = AiProviderRecord {
        id: "ollama_local".to_string(),
        name: "Ollama Local".to_string(),
        locality: ProviderLocality::Local,
        api_format: ProviderApiFormat::OpenAi,
        base_url: "http://127.0.0.1:11434".to_string(),
        api_key: String::new(),
        models: vec!["qwen3:14b".to_string()],
        enabled: true,
    };
    assert!(build_openai_compatible_model(&local, "qwen3:14b", Arc::clone(&vault)).is_ok());

    let openrouter = AiProviderRecord {
        id: "openrouter_test".to_string(),
        name: "OpenRouter".to_string(),
        locality: ProviderLocality::Cloud,
        api_format: ProviderApiFormat::OpenAi,
        base_url: "https://openrouter.ai/api/v1".to_string(),
        api_key: String::new(),
        models: vec!["openai/gpt-4o-mini".to_string()],
        enabled: true,
    };
    assert!(build_openai_compatible_model(&openrouter, "openai/gpt-4o-mini", Arc::clone(&vault)).is_ok());

    let anth = AiProviderRecord {
        id: "anthropic_test".to_string(),
        name: "Anthropic".to_string(),
        locality: ProviderLocality::Cloud,
        api_format: ProviderApiFormat::Anthropic,
        base_url: "https://api.anthropic.com".to_string(),
        api_key: String::new(),
        models: vec!["claude-sonnet-4-6".to_string()],
        enabled: true,
    };
    assert!(build_anthropic_model(&anth, "claude-sonnet-4-6", Arc::clone(&vault)).is_ok());

    let cleaned = sanitize_llm_output("<think>razonamiento interno</think>\nRespuesta limpia.").unwrap();
    assert_eq!(cleaned, "Respuesta limpia.");
    assert_eq!(PriceState::Null, PriceState::Null);
}

#[tokio::test]
async fn mock_model_specialist_router_blocks_cycle_and_third_hop() {
    let tmp = tempfile::tempdir().unwrap();
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let model = MockModel::from_turns([
        // Hop 1: TriageMago -> early_game (allowed)
        MockTurn::content([ContentBlock::ToolUse(ToolUseBlock::new(
            "early_game",
            "sp-1",
            serde_json::json!({ "input": "Revisa acto 1" }),
        ))]),
        // Specialist early_game response
        MockTurn::text("Early game revisado sin problemas."),
        // Cycle attempt: early_game -> early_game (blocked by BeforeToolCallEvent)
        MockTurn::content([ContentBlock::ToolUse(ToolUseBlock::new(
            "early_game",
            "sp-2",
            serde_json::json!({ "input": "Revisa de nuevo" }),
        ))]),
        // Hop 2: early_game -> mid_game (allowed)
        MockTurn::content([ContentBlock::ToolUse(ToolUseBlock::new(
            "mid_game",
            "sp-3",
            serde_json::json!({ "input": "Revisa acto 4" }),
        ))]),
        // Specialist mid_game response
        MockTurn::text("Mid game revisado."),
        // Hop 3: mid_game -> endgame (blocked by max_handoffs=2)
        MockTurn::content([ContentBlock::ToolUse(ToolUseBlock::new(
            "endgame",
            "sp-4",
            serde_json::json!({ "input": "Revisa waystones" }),
        ))]),
        MockTurn::text("Resumen final acotado a 2 saltos."),
    ]);
    let runtime = StrandsRuntime::with_test_model(vault, model);
    let req = GuildMissionRequest {
        session_id: "test-router-e2e".to_string(),
        prompt: "Revisa progresion completa".to_string(),
        simulate_flaw_first: false,
        active_provider: None,
        character: sample_char(),
        market: sample_market(),
        events: vec![],
        filter_target: tmp.path().join("OpenAtlas.filter"),
        staging_dir: tmp.path().join("staging"),
    };
    let (tx, mut rx) = mpsc::channel(64);
    let out = runtime
        .run_mission_stream(req, MissionCancelToken::new(), tx)
        .await
        .expect("stream ok");

    let mut delegated = Vec::new();
    let mut blocked = Vec::new();
    while let Ok(e) = rx.try_recv() {
        match e {
            AtlasSessionEvent::SpecialistDelegated { to, hop, .. } => {
                delegated.push((to, hop));
            }
            AtlasSessionEvent::StepRecorded { step, .. }
                if step.action == "tool_blocked" && step.vetoed =>
            {
                blocked.push(step.summary);
            }
            _ => {}
        }
    }
    assert_eq!(delegated.len(), 2, "expected exactly 2 allowed hops, got {delegated:?}");
    assert_eq!(blocked.len(), 2, "expected cycle + 3rd hop blocked, got {blocked:?}");
    assert!(out.result.answer_summary.contains("Resumen final acotado"));
}

#[tokio::test]
async fn unreachable_local_provider_falls_back_under_two_seconds_with_honest_label() {
    let tmp = tempfile::tempdir().unwrap();
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    let closed_port = listener.local_addr().unwrap().port();
    drop(listener); // Port is now guaranteed closed.

    let prev_disable = std::env::var_os("OPEN_ATLAS_DISABLE_OLLAMA");
    std::env::remove_var("OPEN_ATLAS_DISABLE_OLLAMA");

    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());
    let runtime = StrandsRuntime::new(vault);
    let dead_local = AiProviderRecord {
        id: "ollama_local".to_string(),
        name: "Ollama Local".to_string(),
        locality: ProviderLocality::Local,
        api_format: ProviderApiFormat::OpenAi,
        base_url: format!("http://127.0.0.1:{closed_port}/v1"),
        api_key: String::new(),
        models: vec!["qwen2.5:7b".to_string()],
        enabled: true,
    };
    let req = GuildMissionRequest {
        session_id: "test-dead-local".to_string(),
        prompt: "Ajusta mi filtro de botín".to_string(),
        simulate_flaw_first: false,
        active_provider: Some((dead_local, "qwen2.5:7b".to_string())),
        character: sample_char(),
        market: sample_market(),
        events: vec![],
        filter_target: tmp.path().join("OpenAtlas.filter"),
        staging_dir: tmp.path().join("staging"),
    };
    let (tx, _rx) = mpsc::channel(64);
    let started = std::time::Instant::now();
    let out = runtime
        .run_mission_stream(req, MissionCancelToken::new(), tx)
        .await
        .expect("fallback completes");
    let elapsed = started.elapsed();

    if let Some(val) = prev_disable {
        std::env::set_var("OPEN_ATLAS_DISABLE_OLLAMA", val);
    }

    assert!(
        elapsed < Duration::from_secs(2),
        "expected fast offline fallback (<2s), took {elapsed:?}"
    );
    assert!(
        out.result.memory_note.contains("no responde")
            && out.result.memory_note.contains("offline verificado"),
        "unexpected memory_note: {}",
        out.result.memory_note
    );
    let est = out
        .result
        .steps
        .iter()
        .find(|s| s.role == atlas_core::models::GuildRole::Estratega)
        .expect("estratega step present");
    assert!(
        est.summary.contains("no responde") && est.summary.contains("offline verificado"),
        "expected honest offline estratega summary, got: {}",
        est.summary
    );
    assert!(
        !est.summary.contains("local en Ollama Local"),
        "must not claim Ollama Local answered: {}",
        est.summary
    );
}
