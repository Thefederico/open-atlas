pub mod auth;
pub mod commands;
pub mod db;
pub mod guild;
pub mod ingest;
pub mod knowledge;
pub mod models;
pub mod platform;
pub mod pob2;
pub mod vault;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;

use tauri::{
    menu::{Menu, MenuItem},
    tray::TrayIconBuilder,
    Manager, State,
};

use crate::commands::AppState;
use crate::models::{
    AiProviderUpsert, CharacterProfile, CharacterProfileUpdate, ClerkSessionView, DetectedPaths,
    FilterDiff, GggOAuthStatusView, GuildMissionResult, LibraryRuleDto, ModeBCaptureAck,
    ProviderProbeRequest, ProviderProbeResult, SaveSetupRequest, TimeMachinePoint,
    WorkspaceSnapshot,
};

#[tauri::command]
fn get_workspace_snapshot(state: State<'_, Arc<AppState>>) -> WorkspaceSnapshot {
    state.snapshot()
}

#[tauri::command]
fn detect_poe2_paths_cmd(state: State<'_, Arc<AppState>>) -> DetectedPaths {
    state.detect_poe2_paths()
}

#[tauri::command]
fn save_setup_config_cmd(
    state: State<'_, Arc<AppState>>,
    req: SaveSetupRequest,
) -> Result<WorkspaceSnapshot, String> {
    state.save_setup_config(req)
}

#[tauri::command]
fn update_character_full_cmd(
    state: State<'_, Arc<AppState>>,
    input: CharacterProfileUpdate,
) -> Result<WorkspaceSnapshot, String> {
    state.update_character_full(input)
}

#[tauri::command]
fn get_time_machine_cmd(state: State<'_, Arc<AppState>>, item_id: String) -> Vec<TimeMachinePoint> {
    let db = state.db.lock().expect("db lock");
    db.get_time_machine(&item_id)
}

#[tauri::command]
fn select_active_model_cmd(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
    model: String,
) -> Result<WorkspaceSnapshot, String> {
    state.select_active_model(&provider_id, &model)
}

#[tauri::command]
fn upsert_ai_provider_cmd(
    state: State<'_, Arc<AppState>>,
    input: AiProviderUpsert,
) -> Result<WorkspaceSnapshot, String> {
    state.upsert_ai_provider(input)
}

#[tauri::command]
fn delete_ai_provider_cmd(
    state: State<'_, Arc<AppState>>,
    provider_id: String,
) -> Result<WorkspaceSnapshot, String> {
    state.delete_ai_provider(&provider_id)
}

#[tauri::command]
async fn probe_ai_provider_cmd(
    state: State<'_, Arc<AppState>>,
    req: ProviderProbeRequest,
) -> Result<ProviderProbeResult, String> {
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || st.probe_ai_provider(req))
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
async fn run_guild_mission_cmd(
    state: State<'_, Arc<AppState>>,
    prompt: String,
    simulate_flaw_first: Option<bool>,
) -> Result<GuildMissionResult, String> {
    let st = Arc::clone(&state);
    let flaw = simulate_flaw_first.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || st.execute_mission(&prompt, flaw))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn apply_filter_with_bak(state: State<'_, Arc<AppState>>) -> Result<FilterDiff, String> {
    state.apply_staged_filter()
}

#[tauri::command]
fn rollback_filter_from_bak(state: State<'_, Arc<AppState>>) -> Result<FilterDiff, String> {
    state.rollback_filter()
}

#[tauri::command]
fn get_library_facts(state: State<'_, Arc<AppState>>) -> Vec<LibraryRuleDto> {
    state.library_facts()
}

#[tauri::command]
async fn refresh_market_sources_cmd(state: State<'_, Arc<AppState>>) -> Result<WorkspaceSnapshot, String> {
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || st.refresh_market_sources())
        .await
        .map_err(|e| e.to_string())
}

#[tauri::command]
fn set_character_profile_cmd(
    state: State<'_, Arc<AppState>>,
    budget_exalted: f64,
    res_chaos: Option<i32>,
) -> Result<CharacterProfile, String> {
    state.update_character_profile(budget_exalted, res_chaos)
}

#[tauri::command]
fn parse_pob2_character_cmd(
    state: State<'_, Arc<AppState>>,
    raw: String,
) -> Result<CharacterProfile, String> {
    state.parse_pob2_preview(&raw)
}

#[tauri::command]
fn import_pob2_character_cmd(
    state: State<'_, Arc<AppState>>,
    raw: String,
) -> Result<WorkspaceSnapshot, String> {
    state.import_pob2_character(&raw)
}

#[tauri::command]
fn import_clipboard_character_cmd(
    state: State<'_, Arc<AppState>>,
    raw: String,
) -> Result<WorkspaceSnapshot, String> {
    state.import_clipboard_character(&raw)
}

#[tauri::command]
fn sync_client_log_character_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<WorkspaceSnapshot, String> {
    state.sync_client_log_character()
}

#[tauri::command]
fn get_auth_status_cmd(
    state: State<'_, Arc<AppState>>,
) -> crate::models::AuthOverviewSnapshot {
    state.auth_overview()
}

#[tauri::command]
fn start_clerk_login_cmd(
    state: State<'_, Arc<AppState>>,
    use_loopback_fallback: bool,
) -> Result<ClerkSessionView, String> {
    state.start_clerk_login(use_loopback_fallback)
}

#[tauri::command]
async fn complete_clerk_callback_cmd(
    state: State<'_, Arc<AppState>>,
    code: String,
    state_param: String,
) -> Result<WorkspaceSnapshot, String> {
    let st = Arc::clone(&state);
    tauri::async_runtime::spawn_blocking(move || st.complete_clerk_callback(&code, &state_param))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn logout_clerk_cmd(state: State<'_, Arc<AppState>>) -> Result<WorkspaceSnapshot, String> {
    state.logout_clerk()
}

#[tauri::command]
fn set_billing_mode_cmd(
    state: State<'_, Arc<AppState>>,
    mode: String,
) -> Result<WorkspaceSnapshot, String> {
    state.set_billing_mode(&mode)
}

#[tauri::command]
fn set_ggg_oauth_flag_cmd(
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<WorkspaceSnapshot, String> {
    state.set_ggg_oauth_flag(enabled)
}

#[tauri::command]
fn update_ggg_oauth_config_cmd(
    state: State<'_, Arc<AppState>>,
    client_id: String,
    contact_email: String,
    scopes: Vec<String>,
) -> Result<WorkspaceSnapshot, String> {
    state.update_ggg_oauth_config(&client_id, &contact_email, scopes)
}

#[tauri::command]
fn start_ggg_oauth_login_cmd(
    state: State<'_, Arc<AppState>>,
) -> Result<GggOAuthStatusView, String> {
    state.start_ggg_oauth_login()
}

#[tauri::command]
fn logout_ggg_oauth_cmd(state: State<'_, Arc<AppState>>) -> Result<WorkspaceSnapshot, String> {
    state.logout_ggg_oauth()
}

#[tauri::command]
fn set_mode_b_strict_hotkey_cmd(
    state: State<'_, Arc<AppState>>,
    enabled: bool,
) -> Result<WorkspaceSnapshot, String> {
    state.set_mode_b_strict_hotkey(enabled)
}

#[tauri::command]
fn trigger_mode_b_capture_cmd(
    state: State<'_, Arc<AppState>>,
    manual_hotkey_triggered: bool,
) -> Result<ModeBCaptureAck, String> {
    state.trigger_mode_b_capture(manual_hotkey_triggered)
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
        return PathBuf::from(home).join(".local").join("share").join("open-atlas");
    }
    std::env::temp_dir().join("open-atlas-data")
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let state = Arc::new(
        AppState::initialize(default_data_dir()).expect("Failed to initialize Open Atlas state"),
    );

    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            let open_studio = MenuItem::with_id(app, "open_studio", "Abrir Cowork Studio", true, None::<&str>)?;
            let toggle_card = MenuItem::with_id(app, "toggle_card", "Overlay Modo A (Tarjeta)", true, None::<&str>)?;
            let toggle_hud = MenuItem::with_id(app, "toggle_hud", "Overlay Modo B (HUD)", true, None::<&str>)?;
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
                            if vis { let _ = w.hide(); } else { let _ = w.show(); }
                        }
                    }
                    "toggle_hud" => {
                        if let Some(w) = app.get_webview_window("overlay-hud") {
                            let vis = w.is_visible().unwrap_or(false);
                            if vis { let _ = w.hide(); } else { let _ = w.show(); }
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
