use std::convert::Infallible;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use atlas_core::error::AtlasError;
use atlas_core::models::{
    AiProviderUpsert, ApprovalDecision, CharacterProfileUpdate, ProviderProbeRequest,
    SaveSetupRequest,
};
use atlas_service::AtlasService;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures::stream::{self, Stream};
use serde::Deserialize;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;

const MAX_BODY_BYTES: usize = 64 * 1024;

#[derive(Clone)]
pub struct PreviewAppState {
    pub service: Arc<AtlasService>,
    pub canon_root: PathBuf,
    pub port: String,
}

#[derive(Deserialize)]
struct MissionPayload {
    prompt: String,
    #[serde(default)]
    simulate_flaw_first: bool,
}

#[derive(Deserialize)]
struct SelectModelPayload {
    provider_id: String,
    model: String,
}

#[derive(Deserialize)]
struct DeleteProviderPayload {
    provider_id: String,
}

#[derive(Deserialize)]
struct CharacterPatchPayload {
    budget_exalted: f64,
    #[serde(default)]
    res_chaos: Option<i32>,
}

#[derive(Deserialize)]
struct RawTextPayload {
    raw: String,
}

#[derive(Deserialize)]
struct ClerkStartPayload {
    #[serde(default)]
    use_loopback_fallback: bool,
}

#[derive(Deserialize)]
struct ClerkCallbackPayload {
    code: String,
    state: String,
}

#[derive(Deserialize)]
struct BillingModePayload {
    mode: String,
}

#[derive(Deserialize)]
struct FlagPayload {
    enabled: bool,
}

#[derive(Deserialize)]
struct GggConfigPayload {
    client_id: String,
    contact_email: String,
    scopes: Vec<String>,
}

#[derive(Deserialize)]
struct ModeBCapturePayload {
    manual_hotkey_triggered: bool,
}

#[derive(Deserialize)]
struct TimeMachineQuery {
    #[serde(default)]
    item: Option<String>,
}

#[derive(Deserialize)]
struct StreamQuery {
    #[serde(default)]
    after_seq: Option<i64>,
}

#[derive(Deserialize)]
struct ApprovalDecidePayload {
    decision: ApprovalDecision,
    #[serde(default)]
    modified_content: Option<String>,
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

fn atlas_err_response(status: StatusCode, err: AtlasError) -> Response {
    let body = serde_json::json!({
        "error": err.message,
        "code": err.code,
        "domain": err.domain,
        "recoverable": err.recoverable,
    });
    (status, Json(body)).into_response()
}

fn plain_err(status: StatusCode, msg: impl Into<String>) -> Response {
    atlas_err_response(status, AtlasError::validation(msg))
}

fn content_type_for_path(path: &Path) -> &'static str {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "html" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "application/javascript; charset=utf-8",
        "json" => "application/json; charset=utf-8",
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    }
}

pub fn resolve_safe_ui_asset(canon_root: &Path, request_path: &str) -> Option<PathBuf> {
    let lower = request_path.to_lowercase();
    if lower.contains("..") || lower.contains('\\') || lower.contains("%2e") || lower.contains('\0') {
        return None;
    }
    let rel = request_path.trim_start_matches('/');
    let rel = if rel.is_empty() { "index.html" } else { rel };
    let candidate = canon_root.join(rel);
    let canon_candidate = std::fs::canonicalize(&candidate).ok()?;
    if canon_candidate.starts_with(canon_root) && canon_candidate.is_file() {
        Some(canon_candidate)
    } else {
        None
    }
}

async fn security_guard(
    State(state): State<PreviewAppState>,
    req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    if !matches!(method, Method::GET | Method::HEAD) {
        let port = &state.port;
        let expected_host_ip = format!("127.0.0.1:{port}");
        let expected_host_lh = format!("localhost:{port}");
        let expected_origin_ip = format!("http://127.0.0.1:{port}");
        let expected_origin_lh = format!("http://localhost:{port}");

        let headers = req.headers();
        if let Some(host) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
            let low = host.trim().to_ascii_lowercase();
            // Allow test harness requests with no port or matching port only
            if low != expected_host_ip && low != expected_host_lh {
                return plain_err(StatusCode::FORBIDDEN, "Invalid Host header");
            }
        }
        if let Some(origin) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) {
            let low = origin.trim().to_ascii_lowercase();
            if low != expected_origin_ip && low != expected_origin_lh {
                return plain_err(StatusCode::FORBIDDEN, "Cross-origin requests are forbidden");
            }
        }
        if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
            let low = sfs.trim().to_ascii_lowercase();
            if low != "same-origin" && low != "none" {
                return plain_err(StatusCode::FORBIDDEN, "Cross-site requests are forbidden");
            }
        }
        let ct = headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_ascii_lowercase();
        if !ct.starts_with("application/json") {
            return plain_err(
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                "Content-Type must be application/json",
            );
        }
    }
    next.run(req).await
}

pub fn build_router(service: Arc<AtlasService>, canon_root: PathBuf, port: String) -> Router {
    let app_state = PreviewAppState {
        service,
        canon_root,
        port,
    };

    Router::new()
        .route("/api/snapshot", get(get_snapshot))
        .route("/api/setup/detect", get(get_setup_detect))
        .route("/api/setup", post(post_setup))
        .route("/api/character/full", post(post_character_full))
        .route("/api/character", post(post_character_patch))
        .route("/api/character/parse-pob2", post(post_parse_pob2))
        .route("/api/character/import-pob2", post(post_import_pob2))
        .route("/api/character/import-clipboard", post(post_import_clipboard))
        .route("/api/character/sync-client-log", post(post_sync_client_log))
        .route("/api/time-machine", get(get_time_machine))
        .route("/api/ai/select-model", post(post_select_model))
        .route("/api/ai/providers", post(post_upsert_provider))
        .route("/api/ai/providers/delete", post(post_delete_provider))
        .route("/api/ai/providers/probe", post(post_probe_provider))
        .route("/api/mission", post(post_mission_sync))
        .route("/api/sessions", post(post_start_session))
        .route("/api/sessions/{id}/stream", get(get_session_stream))
        .route("/api/sessions/{id}/events", get(get_session_events))
        .route("/api/sessions/{id}/cancel", post(post_cancel_session))
        .route("/api/approvals/{id}/decide", post(post_decide_approval))
        .route("/api/guard/close-status", get(get_close_guard_status))
        .route("/api/filter/apply", post(post_filter_apply))
        .route("/api/filter/rollback", post(post_filter_rollback))
        .route("/api/library", get(get_library))
        .route("/api/refresh-market", post(post_refresh_market))
        .route("/api/auth/status", get(get_auth_status))
        .route("/api/auth/clerk/start", post(post_clerk_start))
        .route("/api/auth/clerk/callback", post(post_clerk_callback))
        .route("/api/auth/clerk/logout", post(post_clerk_logout))
        .route("/api/auth/billing-mode", post(post_billing_mode))
        .route("/api/auth/ggg/flag", post(post_ggg_flag))
        .route("/api/auth/ggg/config", post(post_ggg_config))
        .route("/api/auth/ggg/start", post(post_ggg_start))
        .route("/api/auth/ggg/logout", post(post_ggg_logout))
        .route("/api/overlay/mode-b-strict", post(post_mode_b_strict))
        .route("/api/overlay/mode-b-capture", post(post_mode_b_capture))
        .fallback(get(serve_static))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .layer(middleware::from_fn_with_state(app_state.clone(), security_guard))
        .with_state(app_state)
}

async fn get_snapshot(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.snapshot()).await {
        Ok(snap) => Json(snap).into_response(),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_setup_detect(State(st): State<PreviewAppState>) -> Response {
    Json(st.service.detect_poe2_paths()).into_response()
}

async fn post_setup(
    State(st): State<PreviewAppState>,
    Json(req): Json<SaveSetupRequest>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.save_setup_config(req)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_character_full(
    State(st): State<PreviewAppState>,
    Json(req): Json<CharacterProfileUpdate>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.update_character_full(req)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_character_patch(
    State(st): State<PreviewAppState>,
    Json(req): Json<CharacterPatchPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || {
        svc.update_character_profile(req.budget_exalted, req.res_chaos)
    })
    .await
    {
        Ok(Ok(profile)) => Json(profile).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_parse_pob2(
    State(st): State<PreviewAppState>,
    Json(req): Json<RawTextPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.parse_pob2_preview(&req.raw)).await {
        Ok(Ok(profile)) => Json(profile).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_import_pob2(
    State(st): State<PreviewAppState>,
    Json(req): Json<RawTextPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.import_pob2_character(&req.raw)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_import_clipboard(
    State(st): State<PreviewAppState>,
    Json(req): Json<RawTextPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.import_clipboard_character(&req.raw)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_sync_client_log(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.sync_client_log_character()).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_time_machine(
    State(st): State<PreviewAppState>,
    Query(q): Query<TimeMachineQuery>,
) -> Response {
    let item = q.item.unwrap_or_else(|| "divine_orb".to_string());
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.get_time_machine(&item)).await {
        Ok(series) => Json(series).into_response(),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_select_model(
    State(st): State<PreviewAppState>,
    Json(req): Json<SelectModelPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.select_active_model(&req.provider_id, &req.model))
        .await
    {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_upsert_provider(
    State(st): State<PreviewAppState>,
    Json(req): Json<AiProviderUpsert>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.upsert_ai_provider(req)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_delete_provider(
    State(st): State<PreviewAppState>,
    Json(req): Json<DeleteProviderPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.delete_ai_provider(&req.provider_id)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_probe_provider(
    State(st): State<PreviewAppState>,
    Json(req): Json<ProviderProbeRequest>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.probe_ai_provider(req)).await {
        Ok(res) => Json(res).into_response(),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_mission_sync(
    State(st): State<PreviewAppState>,
    Json(req): Json<MissionPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || {
        svc.execute_mission(&req.prompt, req.simulate_flaw_first)
    })
    .await
    {
        Ok(Ok(res)) => Json(res).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_start_session(
    State(st): State<PreviewAppState>,
    Json(req): Json<MissionPayload>,
) -> Response {
    match st
        .service
        .start_mission_stream(req.prompt, req.simulate_flaw_first)
        .await
    {
        Ok(session_id) => Json(serde_json::json!({
            "session_id": session_id,
            "stream_url": format!("/api/sessions/{session_id}/stream"),
            "status": "started",
        }))
        .into_response(),
        Err(e) => atlas_err_response(StatusCode::BAD_REQUEST, e),
    }
}

async fn get_session_events(
    State(st): State<PreviewAppState>,
    AxumPath(session_id): AxumPath<String>,
    Query(q): Query<StreamQuery>,
) -> Response {
    let after_seq = q.after_seq.unwrap_or(0);
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.get_session_events(&session_id, after_seq)).await {
        Ok(Ok((events, projection))) => Json(serde_json::json!({
            "events": events,
            "projection": projection,
        }))
        .into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_session_stream(
    State(st): State<PreviewAppState>,
    AxumPath(session_id): AxumPath<String>,
    Query(q): Query<StreamQuery>,
    headers: HeaderMap,
) -> Sse<impl Stream<Item = Result<Event, Infallible>>> {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<i64>().ok());
    let after_seq = last_event_id.or(q.after_seq).unwrap_or(0);

    // Subscribe BEFORE loading backlog to prevent missing events during replay.
    let rx = st.service.subscribe_events();
    let svc_replay = Arc::clone(&st.service);
    let sid_replay = session_id.clone();
    let backlog = tokio::task::spawn_blocking(move || {
        svc_replay
            .get_session_events(&sid_replay, after_seq)
            .map(|(evs, _)| evs)
            .unwrap_or_default()
    })
    .await
    .unwrap_or_default();

    let mut max_seen = after_seq;
    let replay_events: Vec<Result<Event, Infallible>> = backlog
        .into_iter()
        .map(|env| {
            if env.seq > max_seen {
                max_seen = env.seq;
            }
            let payload = serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string());
            Ok(Event::default()
                .id(env.seq.to_string())
                .event(env.kind)
                .data(payload))
        })
        .collect();

    let sid_live = session_id;
    let live_stream = BroadcastStream::new(rx).filter_map(move |res| match res {
        Ok(env) if env.session_id == sid_live && env.seq > max_seen => {
            max_seen = env.seq;
            let payload = serde_json::to_string(&env).unwrap_or_else(|_| "{}".to_string());
            Some(Ok(Event::default()
                .id(env.seq.to_string())
                .event(env.kind)
                .data(payload)))
        }
        _ => None,
    });

    let combined = stream::iter(replay_events).chain(live_stream);
    Sse::new(combined).keep_alive(KeepAlive::new().interval(Duration::from_secs(15)).text("ping"))
}

async fn post_cancel_session(
    State(st): State<PreviewAppState>,
    AxumPath(session_id): AxumPath<String>,
) -> Response {
    match st.service.cancel_mission(&session_id) {
        Ok(cancelled) => Json(serde_json::json!({
            "session_id": session_id,
            "cancelled": cancelled,
        }))
        .into_response(),
        Err(e) => atlas_err_response(StatusCode::BAD_REQUEST, e),
    }
}

async fn post_decide_approval(
    State(st): State<PreviewAppState>,
    AxumPath(approval_id): AxumPath<String>,
    Json(req): Json<ApprovalDecidePayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || {
        svc.decide_approval(&approval_id, req.decision, req.modified_content)
    })
    .await
    {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_close_guard_status(State(st): State<PreviewAppState>) -> Response {
    Json(st.service.close_guard_status()).into_response()
}

async fn post_filter_apply(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.apply_staged_filter()).await {
        Ok(Ok(diff)) => Json(diff).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_filter_rollback(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.rollback_filter()).await {
        Ok(Ok(diff)) => Json(diff).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_library(State(st): State<PreviewAppState>) -> Response {
    Json(st.service.library_facts()).into_response()
}

async fn post_refresh_market(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.refresh_market_sources()).await {
        Ok(snap) => Json(snap).into_response(),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn get_auth_status(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.auth_overview()).await {
        Ok(ov) => Json(ov).into_response(),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_clerk_start(
    State(st): State<PreviewAppState>,
    Json(req): Json<ClerkStartPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.start_clerk_login(req.use_loopback_fallback)).await
    {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_clerk_callback(
    State(st): State<PreviewAppState>,
    Json(req): Json<ClerkCallbackPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.complete_clerk_callback(&req.code, &req.state)).await
    {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_clerk_logout(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.logout_clerk()).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_billing_mode(
    State(st): State<PreviewAppState>,
    Json(req): Json<BillingModePayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.set_billing_mode(&req.mode)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_ggg_flag(
    State(st): State<PreviewAppState>,
    Json(req): Json<FlagPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.set_ggg_oauth_flag(req.enabled)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_ggg_config(
    State(st): State<PreviewAppState>,
    Json(req): Json<GggConfigPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || {
        svc.update_ggg_oauth_config(&req.client_id, &req.contact_email, req.scopes)
    })
    .await
    {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_ggg_start(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.start_ggg_oauth_login()).await {
        Ok(Ok(v)) => Json(v).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_ggg_logout(State(st): State<PreviewAppState>) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.logout_ggg_oauth()).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_mode_b_strict(
    State(st): State<PreviewAppState>,
    Json(req): Json<FlagPayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.set_mode_b_strict_hotkey(req.enabled)).await {
        Ok(Ok(snap)) => Json(snap).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn post_mode_b_capture(
    State(st): State<PreviewAppState>,
    Json(req): Json<ModeBCapturePayload>,
) -> Response {
    let svc = Arc::clone(&st.service);
    match tokio::task::spawn_blocking(move || svc.trigger_mode_b_capture(req.manual_hotkey_triggered))
        .await
    {
        Ok(Ok(ack)) => Json(ack).into_response(),
        Ok(Err(e)) => atlas_err_response(StatusCode::BAD_REQUEST, e),
        Err(e) => plain_err(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()),
    }
}

async fn serve_static(State(st): State<PreviewAppState>, req: Request) -> Response {
    let path = req.uri().path();
    if path.starts_with("/api/") {
        return plain_err(StatusCode::NOT_FOUND, "API route not found");
    }
    match resolve_safe_ui_asset(&st.canon_root, path) {
        Some(file_path) => match tokio::fs::read(&file_path).await {
            Ok(bytes) => {
                let ct = content_type_for_path(&file_path);
                let mut res = Response::new(axum::body::Body::from(bytes));
                res.headers_mut()
                    .insert(header::CONTENT_TYPE, HeaderValue::from_static(ct));
                res.headers_mut().insert(
                    header::CACHE_CONTROL,
                    HeaderValue::from_static("no-cache"),
                );
                res
            }
            Err(_) => (StatusCode::INTERNAL_SERVER_ERROR, "Failed to read asset").into_response(),
        },
        None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}

fn resolve_ui_root() -> Result<PathBuf, String> {
    if let Some(env_ui) = std::env::var_os("OPEN_ATLAS_UI_DIR") {
        let p = PathBuf::from(env_ui);
        if p.join("index.html").is_file() {
            return std::fs::canonicalize(&p)
                .map_err(|e| format!("Failed to canonicalize OPEN_ATLAS_UI_DIR: {e}"));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let sibling = dir.join("ui");
            if sibling.join("index.html").is_file() {
                return std::fs::canonicalize(&sibling)
                    .map_err(|e| format!("Failed to canonicalize sibling ui dir: {e}"));
            }
        }
    }
    if let Ok(cwd) = std::env::current_dir() {
        let local = cwd.join("ui");
        if local.join("index.html").is_file() {
            return std::fs::canonicalize(&local)
                .map_err(|e| format!("Failed to canonicalize cwd ui dir: {e}"));
        }
    }
    let manifest_ui = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("ui"));
    if let Some(p) = manifest_ui {
        if p.join("index.html").is_file() {
            return std::fs::canonicalize(&p)
                .map_err(|e| format!("Failed to canonicalize repo ui dir: {e}"));
        }
    }
    Err("Could not locate Open Atlas ui/ directory. Set OPEN_ATLAS_UI_DIR or place ui/ next to preview_server.".to_string())
}

#[tokio::main]
async fn main() {
    let port = std::env::var("PORT").unwrap_or_else(|_| "4173".to_string());
    let addr = format!("127.0.0.1:{port}");
    let canon_root = resolve_ui_root().expect("locate ui root");

    let data_dir = std::env::var_os("OPEN_ATLAS_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_data_dir().join(format!("preview-{port}")));
    let service = tokio::task::spawn_blocking(move || {
        AtlasService::initialize(data_dir).expect("init AtlasService")
    })
    .await
    .expect("join init");
    let service = Arc::new(service);

    let app = build_router(service, canon_root, port.clone());
    let listener = tokio::net::TcpListener::bind(&addr)
        .await
        .expect("bind preview server");
    println!("Open Atlas Rust (Axum + SSE) preview server listening on http://{addr}");
    axum::serve(listener, app)
        .await
        .expect("axum preview server error");
}

#[cfg(test)]
mod tests {
    use super::*;
    use atlas_core::models::{CharacterProfile, CharacterSourceOrigin};
    use std::io::{Read, Write};
    use std::net::TcpStream;

    #[tokio::test]
    async fn axum_sse_stream_and_security_guards_work_end_to_end() {
        let tmp = tempfile::tempdir().unwrap();
        let ui_dir = tmp.path().join("ui");
        std::fs::create_dir_all(&ui_dir).unwrap();
        std::fs::write(ui_dir.join("index.html"), "<!doctype html><title>ok</title>").unwrap();
        let canon_ui = std::fs::canonicalize(&ui_dir).unwrap();

        let data_dir = tmp.path().join("data");
        let service = Arc::new(
            tokio::task::spawn_blocking(move || {
                let vault: Arc<dyn atlas_auth::SecretVault> =
                    Arc::new(atlas_auth::InMemoryVault::new());
                let runtime: Arc<dyn atlas_guild::AgentRuntime> =
                    Arc::new(atlas_guild::StrandsRuntime::new(Arc::clone(&vault)));
                AtlasService::initialize_with_deps(data_dir, vault, runtime).unwrap()
            })
            .await
            .unwrap(),
        );
        service
            .storage
            .write(|db| {
                let _ = db.save_character_profile(&CharacterProfile {
                    name: "SseTester".to_string(),
                    class_name: "Witch".to_string(),
                    ascendancy: "Lich".to_string(),
                    level: Some(72),
                    league: "Standard".to_string(),
                    area_tier: "Waystone T5".to_string(),
                    life: Some(1500),
                    energy_shield: Some(1800),
                    spirit_used: Some(80),
                    spirit_max: Some(120),
                    res_fire: Some(75),
                    res_cold: Some(75),
                    res_lightning: Some(75),
                    res_chaos: None,
                    budget_exalted: 25.0,
                    budget_divine: 0.0,
                    slots: vec![],
                    source_origin: CharacterSourceOrigin::Manual,
                    gems: vec![],
                    passive_nodes_count: None,
                    updated_at_utc: None,
                });
            })
            .await
            .unwrap();

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let app = build_router(Arc::clone(&service), canon_ui, port.clone());
        let server_task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });

        let port_num: u16 = port.parse().unwrap();

        // 1. Cross-origin POST must be rejected with 403
        let bad_resp = tokio::task::spawn_blocking(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port_num)).unwrap();
            let req = format!(
                "POST /api/sessions HTTP/1.1\r\nHost: 127.0.0.1:{port_num}\r\nOrigin: https://evil.example\r\nContent-Type: application/json\r\nContent-Length: 20\r\nConnection: close\r\n\r\n{{\"prompt\":\"hola!!\"}}"
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut buf = String::new();
            s.read_to_string(&mut buf).unwrap();
            buf
        })
        .await
        .unwrap();
        assert!(bad_resp.starts_with("HTTP/1.1 403"), "expected 403, got: {bad_resp}");

        // 2. Same-origin POST /api/sessions starts async streaming mission
        let body = r#"{"prompt":"Prepara un filtro PoE 2 seguro","simulate_flaw_first":false}"#;
        let start_resp = tokio::task::spawn_blocking(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port_num)).unwrap();
            let req = format!(
                "POST /api/sessions HTTP/1.1\r\nHost: 127.0.0.1:{port_num}\r\nOrigin: http://127.0.0.1:{port_num}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut buf = String::new();
            s.read_to_string(&mut buf).unwrap();
            buf
        })
        .await
        .unwrap();
        assert!(start_resp.starts_with("HTTP/1.1 200"), "expected 200, got: {start_resp}");
        let json_part = start_resp.split("\r\n\r\n").nth(1).unwrap_or("{}");
        let parsed: serde_json::Value = serde_json::from_str(json_part).unwrap();
        let sid = parsed["session_id"].as_str().unwrap().to_string();

        // Allow background mission to emit events
        tokio::time::sleep(Duration::from_millis(120)).await;

        // 3. GET /api/sessions/{id}/stream returns text/event-stream with recorded events
        let sid_c = sid.clone();
        let sse_chunk = tokio::task::spawn_blocking(move || {
            let mut s = TcpStream::connect(("127.0.0.1", port_num)).unwrap();
            s.set_read_timeout(Some(Duration::from_millis(400))).unwrap();
            let req = format!(
                "GET /api/sessions/{sid_c}/stream HTTP/1.1\r\nHost: 127.0.0.1:{port_num}\r\nAccept: text/event-stream\r\nConnection: close\r\n\r\n"
            );
            s.write_all(req.as_bytes()).unwrap();
            let mut buf = vec![0u8; 4096];
            let mut out = String::new();
            for _ in 0..4 {
                match s.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        out.push_str(&String::from_utf8_lossy(&buf[..n]));
                        if out.contains("mission_started") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            out
        })
        .await
        .unwrap();
        assert!(
            sse_chunk.to_ascii_lowercase().contains("text/event-stream"),
            "missing SSE content-type: {sse_chunk}"
        );
        assert!(
            sse_chunk.contains("mission_started"),
            "SSE stream missing mission_started replay: {sse_chunk}"
        );

        server_task.abort();
    }
}
