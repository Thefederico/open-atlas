use std::path::PathBuf;

use open_atlas_lib::commands::AppState;
use serde::Deserialize;
use tiny_http::{Header, Method, Response, Server};

#[derive(Deserialize)]
struct MissionPayload {
    prompt: String,
    #[serde(default)]
    simulate_flaw_first: bool,
}

#[derive(Deserialize)]
struct ModePayload {
    mode: String,
}

fn content_type(path: &std::path::Path) -> &'static str {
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

fn main() {
    let port = std::env::var("PORT").unwrap_or_else(|_| "4173".to_string());
    let addr = format!("127.0.0.1:{port}");
    let ui_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repo root")
        .join("ui");
    let data_dir = std::env::temp_dir().join(format!("open-atlas-preview-{port}"));
    let state = AppState::initialize(data_dir).expect("init AppState");

    let server = Server::http(&addr).expect("bind preview server");
    println!("Open Atlas Rust preview server listening on http://{addr}");

    for mut req in server.incoming_requests() {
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
            (&Method::Get, "/api/time-machine") => {
                let item_id = query
                    .split('&')
                    .find_map(|p| p.strip_prefix("item="))
                    .unwrap_or("divine_orb");
                let db = state.db.lock().expect("db lock");
                let series = db.get_time_machine(item_id);
                let _ = req.respond(json_response(200, serde_json::to_string(&series).unwrap()));
            }
            (&Method::Post, "/api/llm-mode") => {
                let mut buf = String::new();
                let _ = req.as_reader().read_to_string(&mut buf);
                if let Ok(p) = serde_json::from_str::<ModePayload>(&buf) {
                    match state.set_llm_mode(&p.mode) {
                        Ok(snap) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&snap).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_response(400, format!("{{\"error\":\"{e}\"}}")));
                        }
                    }
                } else {
                    let _ = req.respond(json_response(400, "{\"error\":\"invalid payload\"}".into()));
                }
            }
            (&Method::Post, "/api/mission") => {
                let mut buf = String::new();
                let _ = req.as_reader().read_to_string(&mut buf);
                if let Ok(p) = serde_json::from_str::<MissionPayload>(&buf) {
                    match state.execute_mission(&p.prompt, p.simulate_flaw_first) {
                        Ok(res) => {
                            let _ = req.respond(json_response(200, serde_json::to_string(&res).unwrap()));
                        }
                        Err(e) => {
                            let _ = req.respond(json_response(400, format!("{{\"error\":\"{e}\"}}")));
                        }
                    }
                } else {
                    let _ = req.respond(json_response(400, "{\"error\":\"invalid payload\"}".into()));
                }
            }
            (&Method::Post, "/api/filter/apply") => match state.apply_staged_filter() {
                Ok(diff) => {
                    let _ = req.respond(json_response(200, serde_json::to_string(&diff).unwrap()));
                }
                Err(e) => {
                    let _ = req.respond(json_response(400, format!("{{\"error\":\"{e}\"}}")));
                }
            },
            (&Method::Post, "/api/filter/rollback") => match state.rollback_filter() {
                Ok(diff) => {
                    let _ = req.respond(json_response(200, serde_json::to_string(&diff).unwrap()));
                }
                Err(e) => {
                    let _ = req.respond(json_response(400, format!("{{\"error\":\"{e}\"}}")));
                }
            },
            (&Method::Get, "/api/library") => {
                let facts = state.library_facts();
                let _ = req.respond(json_response(200, serde_json::to_string(&facts).unwrap()));
            }
            (&Method::Get, path) => {
                let rel = path.trim_start_matches('/');
                let rel = if rel.is_empty() { "index.html" } else { rel };
                let candidate = ui_root.join(rel);
                if candidate.starts_with(&ui_root) && candidate.is_file() {
                    if let Ok(bytes) = std::fs::read(&candidate) {
                        let resp = Response::from_data(bytes)
                            .with_status_code(200)
                            .with_header(Header::from_bytes("Content-Type", content_type(&candidate)).unwrap());
                        let _ = req.respond(resp);
                        continue;
                    }
                }
                let _ = req.respond(Response::from_string("Not found").with_status_code(404));
            }
            _ => {
                let _ = req.respond(Response::from_string("Method not allowed").with_status_code(405));
            }
        }
    }
}
