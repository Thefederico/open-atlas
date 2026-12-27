use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use chrono::{Duration as ChronoDuration, Utc};
use sha2::{Digest, Sha256};
use url::Url;

use crate::vault::SecretVault;

pub const CLERK_VAULT_SERVICE: &str = "open-atlas-clerk";
pub const CLERK_ACCESS_KEY: &str = "desktop_access_token";
pub const CLERK_REFRESH_KEY: &str = "desktop_refresh_token";
pub const CLERK_DEEP_LINK_REDIRECT: &str = "openatlas://auth/callback";
pub const CLERK_AUTH_CODE_TTL_SECS: i64 = 60;
pub const CLERK_ACCESS_TTL_SECS: i64 = 1800; // 30 minutes

pub const GGG_VAULT_SERVICE: &str = "open-atlas-ggg-oauth";
pub const GGG_ACCESS_KEY: &str = "oauth_access_token";
pub const GGG_REFRESH_KEY: &str = "oauth_refresh_token";
pub const GGG_AUTHORIZE_URL: &str = "https://www.pathofexile.com/oauth/authorize";
pub const GGG_TOKEN_URL: &str = "https://www.pathofexile.com/oauth/token";
pub const GGG_API_BASE: &str = "https://api.pathofexile.com";
pub const GGG_REALM: &str = "poe2";
pub const GGG_ACCESS_TTL_SECS: i64 = 36_000; // 10 hours
pub const GGG_REFRESH_TTL_SECS: i64 = 604_800; // 7 days
pub const GGG_LOOPBACK_TIMEOUT_SECS: u64 = 60;
pub const GGG_APP_VERSION: &str = "0.1.0";
pub const GGG_ALLOWED_SCOPES: &[&str] = &[
    "account:profile",
    "account:leagues",
    "account:characters",
    "account:item_filter",
];
pub const GGG_DISCLAIMER: &str =
    "This product isn't affiliated with or endorsed by Grinding Gear Games in any way.";

/// Non-negotiable security guard: strictly forbids requesting, reading, or storing POESESSID.
pub fn assert_no_poesessid(text: &str, context: &str) -> Result<(), String> {
    if text.to_ascii_lowercase().contains("poesessid") {
        return Err(format!(
            "Regla de seguridad: prohibido solicitar, leer o almacenar POESESSID ({context})."
        ));
    }
    Ok(())
}

/// Generates a PKCE (RFC 7636) `S256` `(code_verifier, code_challenge)` pair in Rust memory.
pub fn generate_pkce_pair() -> Result<(String, String), String> {
    let mut entropy = [0u8; 32];
    getrandom::getrandom(&mut entropy).map_err(|e| format!("PKCE RNG error: {e}"))?;
    let verifier = URL_SAFE_NO_PAD.encode(entropy);
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    Ok((verifier, challenge))
}

/// Verifies a PKCE `S256` verifier against an expected `code_challenge`.
pub fn verify_pkce_s256(verifier: &str, expected_challenge: &str) -> bool {
    let computed = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    constant_time_eq(computed.as_bytes(), expected_challenge.as_bytes())
}

/// Generates a 128-bit anti-CSRF OAuth `state` parameter.
pub fn generate_csrf_state() -> Result<String, String> {
    let mut entropy = [0u8; 16];
    getrandom::getrandom(&mut entropy).map_err(|e| format!("OAuth state RNG error: {e}"))?;
    Ok(URL_SAFE_NO_PAD.encode(entropy))
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn validate_gateway_url(raw: &str) -> Result<String, String> {
    assert_no_poesessid(raw, "gateway URL")?;
    let trimmed = raw.trim().trim_end_matches('/');
    let parsed = Url::parse(trimmed).map_err(|_| "URL de gateway inválida.".to_string())?;
    let scheme = parsed.scheme();
    let host = parsed.host_str().unwrap_or("");
    let is_localhost = matches!(host, "localhost" | "127.0.0.1" | "::1");
    if scheme != "https" && !(scheme == "http" && is_localhost) {
        return Err("El gateway de autenticación requiere HTTPS (o HTTP solo en localhost).".to_string());
    }
    Ok(trimmed.to_string())
}

/// Ephemeral TCP loopback listener on `127.0.0.1` opened ONLY during the login window
/// and dropped immediately after capturing a single `code` + `state` callback.
pub struct EphemeralLoopbackCapture {
    pub port: u16,
    pub redirect_uri: String,
    listener: TcpListener,
}

impl EphemeralLoopbackCapture {
    pub fn bind() -> Result<Self, String> {
        let listener = TcpListener::bind("127.0.0.1:0")
            .map_err(|e| format!("No se pudo abrir socket efímero en 127.0.0.1: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("No se pudo leer puerto efímero: {e}"))?
            .port();
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("No se pudo configurar socket no bloqueante: {e}"))?;
        Ok(Self {
            port,
            redirect_uri: format!("http://127.0.0.1:{port}/callback"),
            listener,
        })
    }

    /// Waits for ONE HTTP callback request up to `timeout`, replies with a minimal HTML notice,
    /// and immediately drops the listener so no persistent HTTP server remains open.
    pub fn wait_for_callback(self, timeout: Duration) -> Result<(String, String), String> {
        let deadline = Instant::now() + timeout;
        loop {
            match self.listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                    let mut buf = [0u8; 4096];
                    let n = stream
                        .read(&mut buf)
                        .map_err(|e| format!("Error leyendo callback loopback: {e}"))?;
                    let req = String::from_utf8_lossy(&buf[..n]);
                    let parsed = extract_callback_params(&req);

                    let (status, body) = match &parsed {
                        Ok(_) => (
                            "200 OK",
                            "<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><title>Open Atlas</title><body><p>Autenticación capturada. Puedes cerrar esta pestaña y volver a Open Atlas.</p></body></html>",
                        ),
                        Err(msg) => (
                            "400 Bad Request",
                            if msg.contains("POESESSID") {
                                "<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><title>Open Atlas</title><body><p>Solicitud rechazada por política de seguridad.</p></body></html>"
                            } else {
                                "<!doctype html><html lang=\"es\"><meta charset=\"utf-8\"><title>Open Atlas</title><body><p>Callback OAuth inválido: faltan code o state.</p></body></html>"
                            },
                        ),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    // `self` (and its `TcpListener`) is dropped immediately on return.
                    return parsed;
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    if Instant::now() >= deadline {
                        return Err(format!(
                            "Tiempo de espera agotado ({}s) esperando callback OAuth en {}.",
                            timeout.as_secs(),
                            self.redirect_uri
                        ));
                    }
                    thread::sleep(Duration::from_millis(25));
                }
                Err(e) => {
                    return Err(format!("Error aceptando callback loopback: {e}"));
                }
            }
        }
    }
}

pub fn extract_callback_params(http_request: &str) -> Result<(String, String), String> {
    assert_no_poesessid(http_request, "OAuth callback")?;
    let first_line = http_request.lines().next().unwrap_or("");
    let target = first_line
        .split_whitespace()
        .nth(1)
        .ok_or_else(|| "Línea HTTP de callback inválida.".to_string())?;
    let url = Url::parse(&format!("http://127.0.0.1{target}"))
        .map_err(|_| "URI de callback inválida.".to_string())?;
    if url.path() != "/callback" {
        return Err(format!("Ruta de callback inesperada: {}", url.path()));
    }
    let mut code = None;
    let mut state = None;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "code" if !v.is_empty() => code = Some(v.into_owned()),
            "state" if !v.is_empty() => state = Some(v.into_owned()),
            _ => {}
        }
    }
    match (code, state) {
        (Some(c), Some(s)) => Ok((c, s)),
        _ => Err("El callback OAuth no incluyó parámetros `code` y `state`.".to_string()),
    }
}

// =========================================================================
// Plane 1: Internal Product Identity (Clerk Desktop Auth Handoff)
// =========================================================================

#[derive(Debug, Clone)]
pub struct ClerkPendingLogin {
    pub code_verifier: String,
    pub code_challenge: String,
    pub state: String,
    pub redirect_uri: String,
    pub login_url: String,
    pub gateway_base_url: String,
    pub expires_at_epoch: i64,
}

#[derive(Debug, Clone)]
pub struct ClerkTokenExchangeResult {
    pub access_token: String,
    pub refresh_token: String,
    pub clerk_user_id: String,
    pub display_name: String,
    pub provider_label: String,
    pub balance_credits: Option<i64>,
    pub tier: String,
    pub access_expires_at_utc: String,
}

#[derive(Debug, Default)]
pub struct ClerkAuthState {
    pending: Option<ClerkPendingLogin>,
}

impl ClerkAuthState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_urls(&self) -> (Option<String>, Option<String>) {
        match &self.pending {
            Some(p) if Utc::now().timestamp() <= p.expires_at_epoch => {
                (Some(p.login_url.clone()), Some(p.redirect_uri.clone()))
            }
            _ => (None, None),
        }
    }

    pub fn start_handoff(
        &mut self,
        gateway_base_url: &str,
        redirect_uri_override: Option<&str>,
    ) -> Result<ClerkPendingLogin, String> {
        let base = validate_gateway_url(gateway_base_url)?;
        let redirect_uri = redirect_uri_override
            .unwrap_or(CLERK_DEEP_LINK_REDIRECT)
            .to_string();
        let (code_verifier, code_challenge) = generate_pkce_pair()?;
        let state = generate_csrf_state()?;

        let mut url = Url::parse(&format!("{base}/desktop-login"))
            .map_err(|_| "URL de login Clerk inválida.".to_string())?;
        url.query_pairs_mut()
            .append_pair("challenge", &code_challenge)
            .append_pair("challenge_method", "S256")
            .append_pair("state", &state)
            .append_pair("redirect_uri", &redirect_uri);

        let pending = ClerkPendingLogin {
            code_verifier,
            code_challenge,
            state,
            redirect_uri,
            login_url: url.to_string(),
            gateway_base_url: base,
            expires_at_epoch: Utc::now().timestamp() + CLERK_AUTH_CODE_TTL_SECS,
        };
        self.pending = Some(pending.clone());
        Ok(pending)
    }

    /// Validates `state` and 60s expiry, consumes the pending PKCE session, and exchanges via HTTP.
    pub fn complete_callback(
        &mut self,
        code: &str,
        state: &str,
        vault: &dyn SecretVault,
    ) -> Result<ClerkTokenExchangeResult, String> {
        assert_no_poesessid(code, "Clerk auth code")?;
        let pending = self.consume_and_validate(code, state)?;
        let exchange_url = format!("{}/api/desktop/exchange", pending.gateway_base_url);
        let payload = serde_json::json!({
            "code": code,
            "code_verifier": pending.code_verifier,
            "redirect_uri": pending.redirect_uri,
        });
        let resp = ureq::post(&exchange_url)
            .set("Content-Type", "application/json")
            .timeout(Duration::from_secs(10))
            .send_json(payload)
            .map_err(|e| format!("Error intercambiando código Clerk en gateway: {e}"))?;
        let body: serde_json::Value = resp
            .into_json()
            .map_err(|e| format!("Respuesta inválida del gateway Clerk: {e}"))?;

        let access_token = body
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Gateway Clerk no devolvió access_token.".to_string())?;
        let refresh_token = body
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Gateway Clerk no devolvió refresh_token.".to_string())?;
        let clerk_user_id = body
            .get("clerk_user_id")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "Gateway Clerk no devolvió clerk_user_id.".to_string())?;
        let display_name = body
            .get("display_name")
            .and_then(|v| v.as_str())
            .unwrap_or(clerk_user_id);
        let provider_label = body
            .get("provider_label")
            .and_then(|v| v.as_str())
            .unwrap_or("Clerk");
        let balance_credits = body.get("balance_credits").and_then(|v| v.as_i64());
        let tier = body
            .get("tier")
            .and_then(|v| v.as_str())
            .unwrap_or("standard");
        let expires_in = body
            .get("expires_in")
            .and_then(|v| v.as_i64())
            .unwrap_or(CLERK_ACCESS_TTL_SECS)
            .clamp(60, CLERK_ACCESS_TTL_SECS);
        let access_expires_at_utc = (Utc::now() + ChronoDuration::seconds(expires_in)).to_rfc3339();

        self.store_tokens(vault, access_token, refresh_token)?;

        Ok(ClerkTokenExchangeResult {
            access_token: access_token.to_string(),
            refresh_token: refresh_token.to_string(),
            clerk_user_id: clerk_user_id.to_string(),
            display_name: display_name.to_string(),
            provider_label: provider_label.to_string(),
            balance_credits,
            tier: tier.to_string(),
            access_expires_at_utc,
        })
    }

    /// Deterministic offline/test completion path that enforces the exact same PKCE/state/TTL
    /// checks and writes tokens strictly to `SecretVault` (never SQLite).
    pub fn complete_callback_with_tokens(
        &mut self,
        code: &str,
        state: &str,
        vault: &dyn SecretVault,
        access_token: &str,
        refresh_token: &str,
        clerk_user_id: &str,
        display_name: &str,
        provider_label: &str,
        balance_credits: Option<i64>,
    ) -> Result<ClerkTokenExchangeResult, String> {
        assert_no_poesessid(code, "Clerk auth code")?;
        assert_no_poesessid(access_token, "Clerk access token")?;
        assert_no_poesessid(refresh_token, "Clerk refresh token")?;
        let pending = self.consume_and_validate(code, state)?;
        if !verify_pkce_s256(&pending.code_verifier, &pending.code_challenge) {
            return Err("Validación PKCE S256 falló.".to_string());
        }
        self.store_tokens(vault, access_token, refresh_token)?;
        Ok(ClerkTokenExchangeResult {
            access_token: access_token.to_string(),
            refresh_token: refresh_token.to_string(),
            clerk_user_id: clerk_user_id.to_string(),
            display_name: display_name.to_string(),
            provider_label: provider_label.to_string(),
            balance_credits,
            tier: "credits".to_string(),
            access_expires_at_utc: (Utc::now() + ChronoDuration::seconds(CLERK_ACCESS_TTL_SECS))
                .to_rfc3339(),
        })
    }

    fn consume_and_validate(&mut self, code: &str, state: &str) -> Result<ClerkPendingLogin, String> {
        let pending = self
            .pending
            .take()
            .ok_or_else(|| "No hay flujo Clerk Desktop Auth activo.".to_string())?;
        if code.trim().is_empty() {
            return Err("Código de autorización Clerk vacío.".to_string());
        }
        if Utc::now().timestamp() > pending.expires_at_epoch {
            return Err("El flujo Clerk expiró (límite 60 s).".to_string());
        }
        if !constant_time_eq(pending.state.as_bytes(), state.as_bytes()) {
            return Err("Validación anti-CSRF `state` de Clerk falló.".to_string());
        }
        Ok(pending)
    }

    fn store_tokens(
        &self,
        vault: &dyn SecretVault,
        access_token: &str,
        refresh_token: &str,
    ) -> Result<(), String> {
        vault.store_secret(CLERK_VAULT_SERVICE, CLERK_ACCESS_KEY, access_token)?;
        vault.store_secret(CLERK_VAULT_SERVICE, CLERK_REFRESH_KEY, refresh_token)?;
        Ok(())
    }

    pub fn logout(&mut self, vault: &dyn SecretVault) -> Result<(), String> {
        self.pending = None;
        vault.delete_secret(CLERK_VAULT_SERVICE, CLERK_ACCESS_KEY)?;
        vault.delete_secret(CLERK_VAULT_SERVICE, CLERK_REFRESH_KEY)?;
        Ok(())
    }
}

// =========================================================================
// Plane 2: Optional Future GGG OAuth 2.1 (Public Client + PKCE, PoE 2)
// =========================================================================

pub fn validate_ggg_scopes(scopes: &[String]) -> Result<Vec<String>, String> {
    if scopes.is_empty() {
        return Err("Debes seleccionar al menos un scope OAuth permitido.".to_string());
    }
    let mut clean = Vec::new();
    for raw in scopes {
        let s = raw.trim();
        if s.is_empty() {
            continue;
        }
        assert_no_poesessid(s, "GGG OAuth scope")?;
        if s.starts_with("service:") {
            return Err(format!(
                "Scope prohibido `{s}`: clientes públicos no pueden solicitar scopes service:*."
            ));
        }
        if s == "account:stashes" || s == "account:league_accounts" {
            return Err(format!(
                "Scope no disponible en realm=poe2: `{s}` solo existe en PoE 1."
            ));
        }
        if !GGG_ALLOWED_SCOPES.contains(&s) {
            return Err(format!(
                "Scope no permitido `{s}`. Permitidos: {}.",
                GGG_ALLOWED_SCOPES.join(", ")
            ));
        }
        if !clean.iter().any(|x: &String| x == s) {
            clean.push(s.to_string());
        }
    }
    if clean.is_empty() {
        return Err("Debes seleccionar al menos un scope OAuth permitido.".to_string());
    }
    Ok(clean)
}

pub fn build_ggg_user_agent(
    client_id: &str,
    version: &str,
    contact_email: &str,
) -> Result<String, String> {
    let cid = client_id.trim();
    let ver = version.trim();
    let email = contact_email.trim();
    assert_no_poesessid(cid, "GGG client_id")?;
    assert_no_poesessid(email, "GGG contact_email")?;
    if cid.is_empty() {
        return Err("client_id de GGG requerido para Public Client OAuth 2.1.".to_string());
    }
    if ver.is_empty() {
        return Err("Versión requerida para User-Agent OAuth.".to_string());
    }
    if email.is_empty() || !email.contains('@') || !email.contains('.') {
        return Err("Email de contacto válido requerido para header User-Agent de GGG.".to_string());
    }
    Ok(format!("OAuth {cid}/{ver} (contact: {email})"))
}

#[derive(Debug, Clone)]
pub struct GggOAuthPending {
    pub client_id: String,
    pub user_agent: String,
    pub scopes: Vec<String>,
    pub code_verifier: String,
    pub code_challenge: String,
    pub state: String,
    pub redirect_uri: String,
    pub authorize_url: String,
    pub expires_at_epoch: i64,
}

#[derive(Debug, Clone)]
pub struct GggOAuthTokenMeta {
    pub account_name: String,
    pub access_expires_at_utc: String,
    pub refresh_expires_at_utc: String,
    pub scopes: Vec<String>,
}

#[derive(Debug, Default)]
pub struct GggOAuthState {
    pending: Option<GggOAuthPending>,
}

impl GggOAuthState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn pending_info(&self) -> (Option<String>, Option<String>) {
        match &self.pending {
            Some(p) if Utc::now().timestamp() <= p.expires_at_epoch => {
                (Some(p.authorize_url.clone()), Some(p.redirect_uri.clone()))
            }
            _ => (None, None),
        }
    }

    /// Validates feature flag, Public Client rules (no `client_secret`), allowed scopes,
    /// and mandatory `User-Agent`, then prepares an Authorization Code + PKCE (`S256`) URL.
    pub fn start_authorization(
        &mut self,
        feature_enabled: bool,
        client_id: &str,
        contact_email: &str,
        scopes: &[String],
        redirect_uri: &str,
    ) -> Result<GggOAuthPending, String> {
        if !feature_enabled {
            return Err(
                "El módulo GGG OAuth 2.1 está desactivado detrás del feature flag `feature_ggg_oauth`."
                    .to_string(),
            );
        }
        assert_no_poesessid(client_id, "GGG OAuth client_id")?;
        assert_no_poesessid(redirect_uri, "GGG OAuth redirect_uri")?;
        let user_agent = build_ggg_user_agent(client_id, GGG_APP_VERSION, contact_email)?;
        let validated_scopes = validate_ggg_scopes(scopes)?;
        let (code_verifier, code_challenge) = generate_pkce_pair()?;
        let state = generate_csrf_state()?;

        let mut url = Url::parse(GGG_AUTHORIZE_URL)
            .map_err(|_| "GGG authorize URL inválida.".to_string())?;
        url.query_pairs_mut()
            .append_pair("client_id", client_id.trim())
            .append_pair("response_type", "code")
            .append_pair("scope", &validated_scopes.join(" "))
            .append_pair("state", &state)
            .append_pair("redirect_uri", redirect_uri)
            .append_pair("code_challenge", &code_challenge)
            .append_pair("code_challenge_method", "S256");

        let pending = GggOAuthPending {
            client_id: client_id.trim().to_string(),
            user_agent,
            scopes: validated_scopes,
            code_verifier,
            code_challenge,
            state,
            redirect_uri: redirect_uri.to_string(),
            authorize_url: url.to_string(),
            expires_at_epoch: Utc::now().timestamp() + GGG_LOOPBACK_TIMEOUT_SECS as i64,
        };
        self.pending = Some(pending.clone());
        Ok(pending)
    }

    pub fn complete_authorization(
        &mut self,
        code: &str,
        state: &str,
        vault: &dyn SecretVault,
    ) -> Result<GggOAuthTokenMeta, String> {
        assert_no_poesessid(code, "GGG OAuth code")?;
        let pending = self.consume_and_validate(code, state)?;
        let resp = ureq::post(GGG_TOKEN_URL)
            .set("User-Agent", &pending.user_agent)
            .timeout(Duration::from_secs(10))
            .send_form(&[
                ("client_id", pending.client_id.as_str()),
                ("grant_type", "authorization_code"),
                ("code", code),
                ("redirect_uri", pending.redirect_uri.as_str()),
                ("code_verifier", pending.code_verifier.as_str()),
                ("scope", &pending.scopes.join(" ")),
            ])
            .map_err(|e| format!("Error intercambiando token con GGG OAuth: {e}"))?;
        let body: serde_json::Value = resp
            .into_json()
            .map_err(|e| format!("Respuesta JSON inválida de GGG token endpoint: {e}"))?;

        let access_token = body
            .get("access_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "GGG no devolvió access_token.".to_string())?;
        let refresh_token = body
            .get("refresh_token")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "GGG no devolvió refresh_token.".to_string())?;
        let account_name = body
            .get("username")
            .and_then(|v| v.as_str())
            .unwrap_or("Exile#0000");
        self.persist_tokens_in_vault(vault, access_token, refresh_token, account_name, pending.scopes)
    }

    /// Offline/test completion path enforcing the same state/PKCE/TTL checks and Vault-only storage.
    pub fn complete_authorization_with_tokens(
        &mut self,
        code: &str,
        state: &str,
        vault: &dyn SecretVault,
        access_token: &str,
        refresh_token: &str,
        account_name: &str,
    ) -> Result<GggOAuthTokenMeta, String> {
        assert_no_poesessid(code, "GGG OAuth code")?;
        assert_no_poesessid(access_token, "GGG access token")?;
        assert_no_poesessid(refresh_token, "GGG refresh token")?;
        let pending = self.consume_and_validate(code, state)?;
        if !verify_pkce_s256(&pending.code_verifier, &pending.code_challenge) {
            return Err("Validación PKCE S256 de GGG falló.".to_string());
        }
        self.persist_tokens_in_vault(vault, access_token, refresh_token, account_name, pending.scopes)
    }

    fn consume_and_validate(&mut self, code: &str, state: &str) -> Result<GggOAuthPending, String> {
        let pending = self
            .pending
            .take()
            .ok_or_else(|| "No hay flujo GGG OAuth 2.1 activo.".to_string())?;
        if code.trim().is_empty() {
            return Err("Código de autorización GGG vacío.".to_string());
        }
        if Utc::now().timestamp() > pending.expires_at_epoch {
            return Err("Ventana OAuth de GGG expirada (timeout 60 s).".to_string());
        }
        if !constant_time_eq(pending.state.as_bytes(), state.as_bytes()) {
            return Err("Validación anti-CSRF `state` de GGG falló.".to_string());
        }
        Ok(pending)
    }

    fn persist_tokens_in_vault(
        &self,
        vault: &dyn SecretVault,
        access_token: &str,
        refresh_token: &str,
        account_name: &str,
        scopes: Vec<String>,
    ) -> Result<GggOAuthTokenMeta, String> {
        vault.store_secret(GGG_VAULT_SERVICE, GGG_ACCESS_KEY, access_token)?;
        vault.store_secret(GGG_VAULT_SERVICE, GGG_REFRESH_KEY, refresh_token)?;
        let now = Utc::now();
        Ok(GggOAuthTokenMeta {
            account_name: account_name.to_string(),
            access_expires_at_utc: (now + ChronoDuration::seconds(GGG_ACCESS_TTL_SECS)).to_rfc3339(),
            refresh_expires_at_utc: (now + ChronoDuration::seconds(GGG_REFRESH_TTL_SECS)).to_rfc3339(),
            scopes,
        })
    }

    pub fn logout(&mut self, vault: &dyn SecretVault) -> Result<(), String> {
        self.pending = None;
        vault.delete_secret(GGG_VAULT_SERVICE, GGG_ACCESS_KEY)?;
        vault.delete_secret(GGG_VAULT_SERVICE, GGG_REFRESH_KEY)?;
        Ok(())
    }
}
