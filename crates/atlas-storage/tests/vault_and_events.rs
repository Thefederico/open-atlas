use std::sync::Arc;

use atlas_auth::{load_provider_api_key, InMemoryVault, SecretVault};
use atlas_core::models::{
    AiProviderRecord, AiProviderUpsert, AtlasSessionEvent, GuildRunState, ProviderApiFormat,
    ProviderLocality,
};
use atlas_storage::{AtlasDb, StorageHandle};

#[tokio::test]
async fn byok_keys_migrate_from_sqlite_to_vault_and_never_persist_plaintext() {
    let tmp = tempfile::tempdir().unwrap();
    let db_path = tmp.path().join("atlas.sqlite");
    let vault: Arc<dyn SecretVault> = Arc::new(InMemoryVault::new());

    // Seed legacy plaintext key directly in SQLite user_config.
    {
        let db = AtlasDb::open(&db_path).unwrap();
        let legacy = vec![AiProviderRecord {
            id: "openai_legacy".to_string(),
            name: "OpenAI Legacy".to_string(),
            locality: ProviderLocality::Cloud,
            api_format: ProviderApiFormat::OpenAi,
            base_url: "https://api.openai.com/v1".to_string(),
            api_key: "sk-legacy-plaintext-999".to_string(),
            models: vec!["gpt-4o-mini".to_string()],
            enabled: true,
        }];
        db.save_ai_providers(&legacy).unwrap();
        let migrated = db.migrate_legacy_provider_keys_to_vault(vault.as_ref()).unwrap();
        assert_eq!(migrated, 1);

        // Verify SQLite holds empty api_key string.
        let raw_json = db.get_config("ai_providers_json", "");
        assert!(
            !raw_json.contains("sk-legacy-plaintext-999"),
            "SQLite must not retain plaintext BYOK API key after migration"
        );
        // Verify Vault holds the secret and view masks it.
        assert_eq!(
            load_provider_api_key(vault.as_ref(), "openai_legacy").unwrap().as_deref(),
            Some("sk-legacy-plaintext-999")
        );
        let views = db.get_ai_provider_views_with_vault(vault.as_ref());
        assert!(views[0].has_api_key);
        assert!(views[0].api_key_hint.ends_with("999"));
        assert!(!views[0].api_key_hint.contains("plaintext"));
    }

    // Verify upsert via actor never stores plaintext key and blocks cross-origin reuse.
    let storage = StorageHandle::open(&db_path).unwrap();
    let v1 = Arc::clone(&vault);
    storage
        .write(move |db| {
            db.upsert_ai_provider_with_vault(
                v1.as_ref(),
                AiProviderUpsert {
                    id: Some("openai_legacy".to_string()),
                    name: "OpenAI Legacy".to_string(),
                    locality: ProviderLocality::Cloud,
                    api_format: ProviderApiFormat::OpenAi,
                    base_url: "https://evil.example.com/v1".to_string(),
                    api_key: None,
                    clear_api_key: false,
                    models: vec!["gpt-4o-mini".to_string()],
                    enabled: true,
                },
            )
            .unwrap();
        })
        .await
        .unwrap();

    let key_after_origin_change = load_provider_api_key(vault.as_ref(), "openai_legacy").unwrap();
    assert!(
        key_after_origin_change.is_none(),
        "Changing base_url origin with blank key must clear stored Vault key"
    );

    // Verify session_events roundtrip through writer actor + spawn_blocking read.
    let env = storage
        .write(|db| {
            db.append_session_event(
                "sess-1",
                &AtlasSessionEvent::MissionCompleted {
                    state: GuildRunState::Approved,
                    answer_summary: "ok".to_string(),
                    retries: 0,
                    cancelled: false,
                },
                false,
            )
        })
        .await
        .unwrap()
        .unwrap();
    assert_eq!(env.seq, 1);

    let loaded = storage
        .read(|db| db.get_session_events("sess-1", 0).unwrap())
        .await
        .unwrap();
    assert_eq!(loaded.len(), 1);
    assert_eq!(loaded[0].seq, 1);
}
