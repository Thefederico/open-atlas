use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use open_atlas_lib::commands::AppState;
use open_atlas_lib::default_data_dir;
use open_atlas_lib::models::{
    AiProviderUpsert, CharacterProfileUpdate, ProviderProbeRequest, SaveSetupRequest,
};
use serde::Deserialize;
use tiny_http::{Header, Method, Request, Response, Server};

const MAX_BODY_BYTES: u64 = 64 * 1024;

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

fn content_type(path: &Path) -> &'static str {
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

fn json_response(status: u16, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    Response::from_string(body)
        .with_status_code(status)
        .with_header(Header::from_bytes("Content-Type", "application/json; charset=utf-8").unwrap())
}

fn json_error(status: u16, msg: &str) -> Response<std::io::Cursor<Vec<u8>>> {
    let payload = serde_json::json!({ "error": msg }).to_string();
    json_response(status, payload)
}

fn read_bounded_body(req: &mut tiny_http::Request) -> Result<String, &'static str> {
    let mut buf = String::new();
    let mut reader = req.as_reader().take(MAX_BODY_BYTES + 1);
    reader
        .read_to_string(&mut buf)
        .map_err(|_| "invalid UTF-8 body")?;
    if buf.len() as u64 > MAX_BODY_BYTES {
        return Err("request body exceeds 64 KiB limit");
    }
    Ok(buf)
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

fn validate_mutating_request(req: &Request, port: &str) -> Result<(), (u16, &'static str)> {
    let expected_host_ip = format!("127.0.0.1:{port}");
    let expected_host_lh = format!("localhost:{port}");
    let expected_origin_ip = format!("http://127.0.0.1:{port}");
    let expected_origin_lh = format!("http://localhost:{port}");

    let mut content_type: Option<String> = None;
    for h in req.headers() {
        let name = h.field.as_str().as_str().to_ascii_lowercase();
        let val = h.value.as_str().trim();
        match name.as_str() {
            "content-type" => content_type = Some(val.to_ascii_lowercase()),
            "host" => {
                let low = val.to_ascii_lowercase();
                if low != expected_host_ip && low != expected_host_lh {
                    return Err((403, "Invalid Host header"));
                }
            }
            "origin" => {
                let low = val.to_ascii_lowercase();
                if low != expected_origin_ip && low != expected_origin_lh {
                    return Err((403, "Cross-origin requests are forbidden"));
                }
            }
            "sec-fetch-site" => {
                let low = val.to_ascii_lowercase();
                if low != "same-origin" && low != "none" {
                    return Err((403, "Cross-site requests are forbidden"));
                }
            }
            _ => {}
        }
    }

    match content_type {
        Some(ct) if ct.starts_with("application/json") => Ok(()),
        _ => Err((415, "Content-Type must be application/json")),
    }
}

fn main() {
    let port = std::env::var("PORT").unwrap_or_else(|_| "4173".to_string());
    let addr = format!("127.0.0.1:{port}");
    let ui_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .join("ui");
    let canon_root = std::fs::canonicalize(&ui_root).expect("canonical ui root");

    let data_dir = std::env::var_os("OPEN_ATLAS_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| default_data_dir().join(format!("preview-{port}")));
    let state = Arc::new(AppState::initialize(data_dir).expect("init AppState"));

    let server = Server::http(&addr).expect("bind preview server");
    println!("Open Atlas Rust preview server listening on http://{addr}");

    for req in server.incoming_requests() {
        let state = Arc::clone(&state);
        let canon_root = canon_root.clone();
        let port = port.clone();
        std::thread::spawn(move || handle_request(req, &state, &canon_root, &port));
    }
}

fn handle_request(mut req: Request, state: &AppState, canon_root: &Path, port: &str) {
    if !matches!(req.method(), Method::Get | Method::Head) {
        if let Err((status, msg)) = validate_mutating_request(&req, port) {
            let _ = req.respond(json_error(status, msg));
            return;
        }
    }
    let raw_url = req.url().to_string();
    let (url, query) = match raw_url.split_once('?') {
        Some((u, q)) => (u.to_string(), q.to_string()),
        None => (raw_url, String::new()),
    };
    match (req.method(), url.as_str()) {
            (&Method::Get, "/api/snapshot") => {
                let json = serde_json::to_string(&state.snapshot()).unwrap_or_else(|_| "{}".into());
                let _ = req.respond(json_response(200, json));
            }
            (&Method::Get, "/api/setup/detect") => {
                let detected = state.detect_poe2_paths();
                let _ = req.respond(json_response(200, serde_json::to_string(&detected).unwrap()));
            }
            (&Method::Post, "/api/setup") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                match serde_json::from_str::<SaveSetupRequest>(&buf) {
                    Ok(p) => match state.save_setup_config(p) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    },
                    Err(e) => {
                        let _ = req.respond(json_error(400, &format!("Datos inválidos en el formulario: {e}")));
                    }
                }
            }
            (&Method::Post, "/api/character/full") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                match serde_json::from_str::<CharacterProfileUpdate>(&buf) {
                    Ok(p) => match state.update_character_full(p) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    },
                    Err(e) => {
                        let _ = req.respond(json_error(400, &format!("Datos inválidos del personaje: {e}")));
                    }
                }
            }
            (&Method::Get, "/api/time-machine") => {
                let item_id = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("item="))
                    .unwrap_or("divine_orb");
                let db = state.db.lock().expect("db lock");
                let series = db.get_time_machine(item_id);
                let _ = req.respond(json_response(200, serde_json::to_string(&series).unwrap()));
            }
            (&Method::Post, "/api/ai/select-model") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<SelectModelPayload>(&buf) {
                    match state.select_active_model(&p.provider_id, &p.model) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/ai/providers") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<AiProviderUpsert>(&buf) {
                    match state.upsert_ai_provider(p) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/ai/providers/delete") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<DeleteProviderPayload>(&buf) {
                    match state.delete_ai_provider(&p.provider_id) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/ai/providers/probe") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<ProviderProbeRequest>(&buf) {
                    let res = state.probe_ai_provider(p);
                    let _ = req.respond(json_response(200, serde_json::to_string(&res).unwrap()));
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/mission") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<MissionPayload>(&buf) {
                    match state.execute_mission(&p.prompt, p.simulate_flaw_first) {
                        Ok(res) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&res).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/character") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<CharacterPatchPayload>(&buf) {
                    match state.update_character_profile(p.budget_exalted, p.res_chaos) {
                        Ok(profile) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&profile).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/character/parse-pob2") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<RawTextPayload>(&buf) {
                    match state.parse_pob2_preview(&p.raw) {
                        Ok(profile) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&profile).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "Datos inválidos para decodificar PoB2."));
                }
            }
            (&Method::Post, "/api/character/import-pob2") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<RawTextPayload>(&buf) {
                    match state.import_pob2_character(&p.raw) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/character/import-clipboard") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<RawTextPayload>(&buf) {
                    match state.import_clipboard_character(&p.raw) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/character/sync-client-log") => {
                match state.sync_client_log_character() {
                    Ok(snap) => {
                        let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                    }
                    Err(e) => {
                        let _ = req.respond(json_error(400, &e));
                    }
                }
            }
            (&Method::Get, "/api/auth/status") => {
                let auth = state.auth_overview();
                let _ = req.respond(json_response(200, serde_json::to_string(&auth).unwrap()));
            }
            (&Method::Post, "/api/auth/clerk/start") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                let use_fallback = serde_json::from_str::<ClerkStartPayload>(&buf)
                    .map(|p| p.use_loopback_fallback)
                    .unwrap_or(false);
                match state.start_clerk_login(use_fallback) {
                    Ok(view) => {
                        let _ = req.respond(json_response(200, serde_json::to_string(&view).unwrap()));
                    }
                    Err(e) => {
                        let _ = req.respond(json_error(400, &e));
                    }
                }
            }
            (&Method::Post, "/api/auth/clerk/callback") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<ClerkCallbackPayload>(&buf) {
                    match state.complete_clerk_callback(&p.code, &p.state) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/auth/clerk/logout") => {
                match state.logout_clerk() {
                    Ok(snap) => {
                        let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                    }
                    Err(e) => {
                        let _ = req.respond(json_error(400, &e));
                    }
                }
            }
            (&Method::Post, "/api/auth/billing-mode") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<BillingModePayload>(&buf) {
                    match state.set_billing_mode(&p.mode) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/auth/ggg/flag") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<FlagPayload>(&buf) {
                    match state.set_ggg_oauth_flag(p.enabled) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/auth/ggg/config") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<GggConfigPayload>(&buf) {
                    match state.update_ggg_oauth_config(&p.client_id, &p.contact_email, p.scopes) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/auth/ggg/start") => {
                match state.start_ggg_oauth_login() {
                    Ok(view) => {
                        let _ = req.respond(json_response(200, serde_json::to_string(&view).unwrap()));
                    }
                    Err(e) => {
                        let _ = req.respond(json_error(400, &e));
                    }
                }
            }
            (&Method::Post, "/api/auth/ggg/logout") => {
                match state.logout_ggg_oauth() {
                    Ok(snap) => {
                        let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                    }
                    Err(e) => {
                        let _ = req.respond(json_error(400, &e));
                    }
                }
            }
            (&Method::Post, "/api/overlay/mode-b-strict") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<FlagPayload>(&buf) {
                    match state.set_mode_b_strict_hotkey(p.enabled) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/overlay/mode-b-capture") => {
                let buf = match read_bounded_body(&mut req) {
                    Ok(b) => b,
                    Err(e) => {
                        let _ = req.respond(json_error(400, e));
                        return;
                    }
                };
                if let Ok(p) = serde_json::from_str::<ModeBCapturePayload>(&buf) {
                    match state.trigger_mode_b_capture(p.manual_hotkey_triggered) {
                        Ok(ack) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&ack).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_error(400, &e));
                        }
                    }
                } else {
                    let _ = req.respond(json_error(400, "invalid payload"));
                }
            }
            (&Method::Post, "/api/filter/apply") => match state.apply_staged_filter() {
                Ok(diff) => {
                    let _ = req.respond(json_response(200, serde_json::to_string(&diff).unwrap()));
                }
                Err(e) => {
                    let _ = req.respond(json_error(400, &e));
                }
            },
            (&Method::Post, "/api/filter/rollback") => match state.rollback_filter() {
                Ok(diff) => {
                    let _ = req.respond(json_response(200, serde_json::to_string(&diff).unwrap()));
                }
                Err(e) => {
                    let _ = req.respond(json_error(400, &e));
                }
            },
            (&Method::Get, "/api/library") => {
                let facts = state.library_facts();
                let _ = req.respond(json_response(200, serde_json::to_string(&facts).unwrap()));
            }
            (&Method::Post, "/api/refresh-market") => {
                let snap = state.refresh_market_sources();
                let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
            }
            (&Method::Get, path) => {
                if let Some(asset) = resolve_safe_ui_asset(&canon_root, path) {
                    if let Ok(bytes) = std::fs::read(&asset) {
                        let resp = Response::from_data(bytes)
                            .with_status_code(200)
                            .with_header(Header::from_bytes("Content-Type", content_type(&asset)).unwrap());
                        let _ = req.respond(resp);
                        return;
                    }
                }
                let _ = req.respond(Response::from_string("Not found").with_status_code(404));
            }
            _ => {
                let _ = req.respond(Response::from_string("Method not allowed").with_status_code(405));
            }
        }
}
