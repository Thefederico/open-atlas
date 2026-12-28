use crate::error::AtlasError;

/// Non-negotiable security guard: strictly forbids requesting, reading, or storing POESESSID.
pub fn assert_no_poesessid(text: &str, context: &str) -> Result<(), String> {
    if text.to_ascii_lowercase().contains("poesessid") {
        return Err(format!(
            "Regla de seguridad: prohibido solicitar, leer o almacenar POESESSID ({context})."
        ));
    }
    Ok(())
}

/// Typed `AtlasError` variant of [`assert_no_poesessid`].
pub fn check_no_poesessid(text: &str, context: &str) -> Result<(), AtlasError> {
    assert_no_poesessid(text, context)
        .map_err(|msg| AtlasError::security("POESESSID_FORBIDDEN", msg))
}

/// Checks whether two HTTP(S) URLs share the exact same scheme, host, and effective port.
/// Prevents leaking a stored API key to a different origin during edit/probe flows.
pub fn same_url_origin(a: &str, b: &str) -> bool {
    let parse = |raw: &str| -> Option<(String, String, u16)> {
        let trimmed = raw.trim();
        let (scheme, rest) = trimmed.split_once("://")?;
        let scheme = scheme.to_ascii_lowercase();
        if scheme != "http" && scheme != "https" {
            return None;
        }
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        if authority.is_empty() || authority.contains('@') {
            return None;
        }
        let host_port = authority;
        let default_port: u16 = if scheme == "https" { 443 } else { 80 };
        let (host, port) = if let Some(stripped) = host_port.strip_prefix('[') {
            let (ipv6, after) = stripped.split_once(']')?;
            let port = if let Some(p) = after.strip_prefix(':') {
                p.parse::<u16>().ok()?
            } else {
                default_port
            };
            (ipv6.to_ascii_lowercase(), port)
        } else if let Some((h, p)) = host_port.rsplit_once(':') {
            (h.to_ascii_lowercase(), p.parse::<u16>().ok()?)
        } else {
            (host_port.to_ascii_lowercase(), default_port)
        };
        if host.is_empty() {
            return None;
        }
        Some((scheme, host, port))
    };

    match (parse(a), parse(b)) {
        (Some(pa), Some(pb)) => pa == pb,
        _ => false,
    }
}
