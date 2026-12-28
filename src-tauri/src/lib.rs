pub mod auth {
    pub use atlas_auth::auth::*;
}
pub mod vault {
    pub use atlas_auth::vault::*;
}
pub mod models {
    pub use atlas_core::models::*;
}
pub mod knowledge {
    pub use atlas_core::knowledge::*;
}
pub mod platform {
    pub use atlas_core::platform::*;
}
pub mod ingest {
    pub use atlas_ingest::ingest::*;
}
pub mod pob2 {
    pub use atlas_ingest::pob2::*;
}
pub mod db {
    pub use atlas_storage::db::*;
}
pub mod guild {
    pub use atlas_guild::legacy::*;
    pub use atlas_guild::legacy::mentions_zero_price_pub as mentions_zero_price;
    pub use atlas_guild::guardian::MAX_GUARDIAN_RETRIES;

    /// Legacy test helper wrapping `run_guild_mission_with_inputs` against an `AtlasDb`.
    pub fn run_guild_mission(
        db: &atlas_storage::AtlasDb,
        prompt: &str,
        llm_mode: &str,
        filter_target: &std::path::Path,
        staging_dir: &std::path::Path,
        simulate_flawed_attempts: u8,
    ) -> atlas_core::models::GuildMissionResult {
        let desired_locality = if llm_mode == "cloud" {
            atlas_core::models::ProviderLocality::Cloud
        } else {
            atlas_core::models::ProviderLocality::Local
        };
        let active_selection = db
            .resolve_active_provider()
            .filter(|(p, _)| p.locality == desired_locality || llm_mode.is_empty())
            .or_else(|| {
                db.get_ai_providers()
                    .into_iter()
                    .find(|p| p.enabled && p.locality == desired_locality && !p.models.is_empty())
                    .map(|p| {
                        let m = p.models[0].clone();
                        (p, m)
                    })
            });
        let inputs = atlas_guild::MissionInputs {
            active_selection,
            prior_memory: db.get_recent_scribe_memory(2),
            char_profile: db.get_character(),
            all_items: db.get_market_items(),
            client_events: db.get_client_events(),
        };
        let result = atlas_guild::run_guild_mission_with_inputs(
            inputs,
            prompt,
            llm_mode,
            filter_target,
            staging_dir,
            simulate_flawed_attempts,
        );
        let _ = db.log_mission_and_memory(&result);
        result
    }
}
pub mod commands {
    pub use atlas_service::{
        detect_poe2_install_paths, AtlasService as AppState, AtlasService,
    };
}
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use atlas_core::models::{
    AiProviderUpsert, ApprovalDecision, CharacterProfile, CharacterProfileUpdate,
    ClerkSessionView, CloseGuardStatus, DetectedPaths, FilterDiff, GggOAuthStatusView,
    GuildMissionResult, LibraryRuleDto, ModeBCaptureAck, ProviderProbeRequest,
    ProviderProbeResult, SaveSetupRequest, SessionEventEnvelope, TimeMachinePoint,
    WorkspaceSnapshot,
};
use atlas_core::MissionProjection;
use atlas_service::AtlasService;
use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    Emitter, Manager, State, WindowEvent,
};

#[tauri::command]
fn get_workspace_snapshot(state: State<'_, Arc<AtlasService>>) -> WorkspaceSnapshot {
    state.snapshot()
}

#[tauri::command]
fn detect_poe2_paths_cmd(state: State<'_, Arc<AtlasService>>) -> DetectedPaths {
    state.detect_poe2_paths()
}

#[tauri::command]
fn save_setup_config_cmd(
    state: State<'_, Arc<AtlasService>>,
    req: SaveSetupRequest,
) -> Result<WorkspaceSnapshot, String> {
    state.save_setup_config(req).map_err(|e| e.message)
}

#[tauri::command]
fn update_character_full_cmd(
    state: State<'_, Arc<AtlasService>>,
    input: CharacterProfileUpdate,
) -> Result<WorkspaceSnapshot, String> {
    state.update_character_full(input).map_err(|e| e.message)
}

#[tauri::command]
fn get_time_machine_cmd(state: State<'_, Arc<AtlasService>>, item_id: String) -> Vec<TimeMachinePoint> {
    state.get_time_machine(&item_id)
}

#[tauri::command]
fn select_active_model_cmd(
    state: State<'_, Arc<AtlasService>>,
    provider_id: String,
    model: String,
) -> Result<WorkspaceSnapshot, String> {
    state
        .select_active_model(&provider_id, &model)
        .map_err(|e| e.message)
}

#[tauri::command]
fn upsert_ai_provider_cmd(
    state: State<'_, Arc<AtlasService>>,
    input: AiProviderUpsert,
) -> Result<WorkspaceSnapshot, String> {
    state.upsert_ai_provider(input).map_err(|e| e.message)
}

#[tauri::command]
fn delete_ai_provider_cmd(
    state: State<'_, Arc<AtlasService>>,
    provider_id: String,
) -> Result<WorkspaceSnapshot, String> {
    state.delete_ai_provider(&provider_id).map_err(|e| e.message)
}

#[tauri::command]
async fn probe_ai_provider_cmd(
    state: State<'_, Arc<AtlasService>>,
    req: ProviderProbeRequest,
) -> Result<ProviderProbeResult, String> {
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || st.probe_ai_provider(req))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_guild_mission_cmd(
    state: State<'_, Arc<AtlasService>>,
    prompt: String,
    simulate_flaw_first: Option<bool>,
) -> Result<GuildMissionResult, String> {
    let st = Arc::clone(&state);
    let flaw = simulate_flaw_first.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || st.execute_mission(&prompt, flaw))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.message)
}

#[tauri::command]
async fn start_mission_stream_cmd(
    state: State<'_, Arc<AtlasService>>,
    prompt: String,
    simulate_flaw_first: Option<bool>,
) -> Result<String, String> {
    let st = Arc::clone(&state);
    let flaw = simulate_flaw_first.unwrap_or(false);
    st.start_mission_stream(prompt, flaw)
        .await
        .map_err(|e| e.message)
}

#[tauri::command]
fn cancel_mission_cmd(
    state: State<'_, Arc<AtlasService>>,
    session_id: String,
) -> Result<bool, String> {
    state.cancel_mission(&session_id).map_err(|e| e.message)
}

#[tauri::command]
fn decide_approval_cmd(
    state: State<'_, Arc<AtlasService>>,
    approval_id: String,
    decision: ApprovalDecision,
    modified_content: Option<String>,
) -> Result<WorkspaceSnapshot, String> {
    state
        .decide_approval(&approval_id, decision, modified_content)
        .map_err(|e| e.message)
}

#[derive(serde::Serialize)]
struct SessionEventsReply {
    events: Vec<SessionEventEnvelope>,
    projection: MissionProjection,
}

#[tauri::command]
fn get_session_events_cmd(
    state: State<'_, Arc<AtlasService>>,
    session_id: String,
    after_seq: Option<i64>,
) -> Result<SessionEventsReply, String> {
    let (events, projection) = state
        .get_session_events(&session_id, after_seq.unwrap_or(0))
        .map_err(|e| e.message)?;
    Ok(SessionEventsReply { events, projection })
}

#[tauri::command]
fn get_close_guard_status_cmd(state: State<'_, Arc<AtlasService>>) -> CloseGuardStatus {
    state.close_guard_status()
}

#[tauri::command]
fn confirm_force_close_cmd(app: tauri::AppHandle, state: State<'_, Arc<AtlasService>>) {
    state.confirm_force_close();
    app.exit(0);
}

#[tauri::command]
fn apply_filter_with_bak(state: State<'_, Arc<AtlasService>>) -> Result<FilterDiff, String> {
    state.apply_staged_filter().map_err(|e| e.message)
}

#[tauri::command]
fn rollback_filter_from_bak(state: State<'_, Arc<AtlasService>>) -> Result<FilterDiff, String> {
    state.rollback_filter().map_err(|e| e.message)
}

#[tauri::command]
fn get_library_facts(state: State<'_, Arc<AtlasService>>) -> Vec<LibraryRuleDto> {
    state.library_facts()
}

#[tauri::command]
async fn refresh_market_sources_cmd(
    state: State<'_, Arc<AtlasService>>,
) -> Result<WorkspaceSnapshot, String> {
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || st.refresh_market_sources())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_character_profile_cmd(
    state: State<'_, Arc<AtlasService>>,
    budget_exalted: f64,
    res_chaos: Option<i32>,
) -> Result<CharacterProfile, String> {
    state
        .update_character_profile(budget_exalted, res_chaos)
        .map_err(|e| e.message)
}

#[tauri::command]
fn parse_pob2_character_cmd(
    state: State<'_, Arc<AtlasService>>,
    raw: String,
) -> Result<CharacterProfile, String> {
    state.parse_pob2_preview(&raw).map_err(|e| e.message)
}

#[tauri::command]
fn import_pob2_character_cmd(
    state: State<'_, Arc<AtlasService>>,
    raw: String,
) -> Result<WorkspaceSnapshot, String> {
    state.import_pob2_character(&raw).map_err(|e| e.message)
}

#[tauri::command]
fn import_clipboard_character_cmd(
    state: State<'_, Arc<AtlasService>>,
    raw: String,
) -> Result<WorkspaceSnapshot, String> {
    state.import_clipboard_character(&raw).map_err(|e| e.message)
}

#[tauri::command]
fn sync_client_log_character_cmd(
    state: State<'_, Arc<AtlasService>>,
) -> Result<WorkspaceSnapshot, String> {
    state.sync_client_log_character().map_err(|e| e.message)
}

#[tauri::command]
fn get_auth_status_cmd(
    state: State<'_, Arc<AtlasService>>,
) -> atlas_core::models::AuthOverviewSnapshot {
    state.auth_overview()
}

#[tauri::command]
fn start_clerk_login_cmd(
    state: State<'_, Arc<AtlasService>>,
    use_loopback_fallback: bool,
) -> Result<ClerkSessionView, String> {
    state
        .start_clerk_login(use_loopback_fallback)
        .map_err(|e| e.message)
}

#[tauri::command]
async fn complete_clerk_callback_cmd(
    state: State<'_, Arc<AtlasService>>,
    code: String,
    state_param: String,
) -> Result<WorkspaceSnapshot, String> {
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || st.complete_clerk_callback(&code, &state_param))
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.message)
}

#[tauri::command]
fn logout_clerk_cmd(state: State<'_, Arc<AtlasService>>) -> Result<WorkspaceSnapshot, String> {
    state.logout_clerk().map_err(|e| e.message)
}

#[tauri::command]
fn set_billing_mode_cmd(
    state: State<'_, Arc<AtlasService>>,
    mode: String,
) -> Result<WorkspaceSnapshot, String> {
    state.set_billing_mode(&mode).map_err(|e| e.message)
}

#[tauri::command]
fn set_ggg_oauth_flag_cmd(
    state: State<'_, Arc<AtlasService>>,
    enabled: bool,
) -> Result<WorkspaceSnapshot, String> {
    state.set_ggg_oauth_flag(enabled).map_err(|e| e.message)
}

#[tauri::command]
fn update_ggg_oauth_config_cmd(
    state: State<'_, Arc<AtlasService>>,
    client_id: String,
    contact_email: String,
    scopes: Vec<String>,
) -> Result<WorkspaceSnapshot, String> {
    state
        .update_ggg_oauth_config(&client_id, &contact_email, scopes)
        .map_err(|e| e.message)
}

#[tauri::command]
fn start_ggg_oauth_login_cmd(
    state: State<'_, Arc<AtlasService>>,
) -> Result<GggOAuthStatusView, String> {
    state.start_ggg_oauth_login().map_err(|e| e.message)
}

#[tauri::command]
fn logout_ggg_oauth_cmd(state: State<'_, Arc<AtlasService>>) -> Result<WorkspaceSnapshot, String> {
    state.logout_ggg_oauth().map_err(|e| e.message)
}

#[tauri::command]
fn set_mode_b_strict_hotkey_cmd(
    state: State<'_, Arc<AtlasService>>,
    enabled: bool,
) -> Result<WorkspaceSnapshot, String> {
    state.set_mode_b_strict_hotkey(enabled).map_err(|e| e.message)
}

#[tauri::command]
fn trigger_mode_b_capture_cmd(
    state: State<'_, Arc<AtlasService>>,
    manual_hotkey_triggered: bool,
) -> Result<ModeBCaptureAck, String> {
    state
        .trigger_mode_b_capture(manual_hotkey_triggered)
        .map_err(|e| e.message)
}

#[tauri::command]
fn toggle_window(app: tauri::AppHandle, label: String, visible: bool) -> Result<(), String> {
    let win = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("Window `{label}` not found"))?;
    if visible {
        win.show().map_err(|e| e.to_string())?;
    } else {
        win.hide().map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("OPEN_ATLAS_DATA_DIR") {
        return PathBuf::from(dir);
    }
    #[cfg(target_os = "macos")]
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join("Library")
            .join("Application Support")
            .join("open-atlas");
    }
    #[cfg(target_os = "windows")]
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        return PathBuf::from(local).join("open-atlas");
    }
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("open-atlas");
    }
    if let Some(home) = std::env::var_os("HOME") {
        return PathBuf::from(home)
            .join(".local")
            .join("share")
            .join("open-atlas");
    }
    std::env::temp_dir().join("open-atlas-data")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let service = Arc::new(
        AtlasService::initialize(default_data_dir()).expect("Failed to initialize Open Atlas service"),
    );
    let service_for_events = Arc::clone(&service);

    tauri::Builder::default()
        .manage(service)
        .on_window_event(|window, event| {
            if window.label() == "cowork-studio" {
                if let WindowEvent::CloseRequested { api, .. } = event {
                    let st = window.state::<Arc<AtlasService>>();
                    let guard = st.close_guard_status();
                    if guard.should_warn && !st.is_force_close_confirmed() {
                        api.prevent_close();
                        let _ = window.emit("atlas:close-guard-prompt", &guard);
                    }
                }
            }
        })
        .setup(move |app| {
            // Bridge internal broadcast session events to Tauri WebView (`atlas:session-event`).
            let handle = app.handle().clone();
            let mut rx = service_for_events.subscribe_events();
            tauri::async_runtime::spawn(async move {
                loop {
                    match rx.recv().await {
                        Ok(env) => {
                            let _ = handle.emit("atlas:session-event", &env);
                        }
                        Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                        Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                    }
                }
            });

            let open_studio =
                MenuItem::with_id(app, "open_studio", "Abrir Cowork Studio", true, None::<&str>)?;
            let toggle_card = MenuItem::with_id(
                app,
                "toggle_card",
                "Overlay Modo A (Tarjeta)",
                true,
                None::<&str>,
            )?;
            let toggle_hud =
                MenuItem::with_id(app, "toggle_hud", "Overlay Modo B (HUD)", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Salir de Open Atlas", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&open_studio, &toggle_card, &toggle_hud, &quit])?;

            let mut tray_builder = TrayIconBuilder::new()
                .menu(&menu)
                .tooltip("Open Atlas · El Gremio (PoE 2)");
            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            #[cfg(target_os = "macos")]
            {
                tray_builder = tray_builder.title("OA");
            }
            let _tray = tray_builder
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "open_studio" => {
                        if let Some(w) = app.get_webview_window("cowork-studio") {
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "toggle_card" => {
                        if let Some(w) = app.get_webview_window("overlay-card") {
                            let vis = w.is_visible().unwrap_or(false);
                            if vis {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                            }
                        }
                    }
                    "toggle_hud" => {
                        if let Some(w) = app.get_webview_window("overlay-hud") {
                            let vis = w.is_visible().unwrap_or(false);
                            if vis {
                                let _ = w.hide();
                            } else {
                                let _ = w.show();
                            }
                        }
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_workspace_snapshot,
            detect_poe2_paths_cmd,
            save_setup_config_cmd,
            update_character_full_cmd,
            get_time_machine_cmd,
            select_active_model_cmd,
            upsert_ai_provider_cmd,
            delete_ai_provider_cmd,
            probe_ai_provider_cmd,
            run_guild_mission_cmd,
            start_mission_stream_cmd,
            cancel_mission_cmd,
            decide_approval_cmd,
            get_session_events_cmd,
            get_close_guard_status_cmd,
            confirm_force_close_cmd,
            apply_filter_with_bak,
            rollback_filter_from_bak,
            get_library_facts,
            refresh_market_sources_cmd,
            set_character_profile_cmd,
            parse_pob2_character_cmd,
            import_pob2_character_cmd,
            import_clipboard_character_cmd,
            sync_client_log_character_cmd,
            get_auth_status_cmd,
            start_clerk_login_cmd,
            complete_clerk_callback_cmd,
            logout_clerk_cmd,
            set_billing_mode_cmd,
            set_ggg_oauth_flag_cmd,
            update_ggg_oauth_config_cmd,
            start_ggg_oauth_login_cmd,
            logout_ggg_oauth_cmd,
            set_mode_b_strict_hotkey_cmd,
            trigger_mode_b_capture_cmd,
            toggle_window
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
