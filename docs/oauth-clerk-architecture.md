# Open Atlas — Arquitectura de Identidad (Clerk), Zero-Config Sin OAuth y GGG OAuth 2.1 Opcional (PoE 2)

Documento de referencia implementado en la rama `100x/zero-config-oauth-clerk`.

## 1. Separación estricta de dos planos

| Plano | Mecanismo | Qué controla | Requerido en Modo Local ($0) |
|---|---|---|---|
| **Identidad Interna** | **Clerk** + *Desktop Auth Handoff* (PKCE `S256` + `openatlas://auth/callback` / fallback `127.0.0.1`) | Cuentas de usuario, *Cloud LLM Credits Gateway*, caché no sensible `CreditAccountCache`. | **No** |
| **Datos de Juego (PoE 2)** | **Zero-Config Local** (PoB2 + `Client.txt` + `.filter` + APIs públicas) y módulo futuro **`feature_ggg_oauth`** | Estado del personaje (`source_origin`), precios y filtros. **No pasa por Clerk.** | **Sí** |

**Regla de seguridad innegociable:** Queda estrictamente prohibido solicitar, leer o almacenar `POESESSID`. Enforzado en `src-tauri/src/auth.rs` (`assert_no_poesessid`), `src-tauri/src/db.rs`, `src-tauri/src/pob2.rs` y `src-tauri/src/guild.rs` (`audit_text_output`).

## 2. Almacenamiento seguro de tokens (`src-tauri/src/vault.rs`)

- **Windows:** Windows Credential Manager vía Win32 `advapi32.dll` (`CredWriteW` / `CredReadW` / `CredDeleteW`).
- **macOS:** macOS Keychain vía `/usr/bin/security`.
- **Tests / headless:** `InMemoryVault` (`OPEN_ATLAS_VAULT_MODE=memory` o `#[cfg(test)]`).
- Ningún token (ni Clerk ni GGG OAuth) se persiste en SQLite ni se devuelve en `WorkspaceSnapshot`.

## 3. Trazabilidad en `CharacterProfile`

Columna `character_profile.source_origin` en SQLite (`pob2`, `client_log`, `clipboard`, `oauth`, `seed`). Todos los campos numéricos no observados (`level`, `life`, `energy_shield`, `spirit_used`, `spirit_max`, `res_fire`, `res_cold`, `res_lightning`, `res_chaos`) son `Option<T>` y permanecen `NULL` (`None`), nunca `0`.

## 4. Módulo GGG OAuth 2.1 opcional (`feature_ggg_oauth=false`)

- Public Client obligatorio (sin `client_secret`).
- Authorization Code + PKCE (`S256`) + validación estricta de `state` anti-CSRF.
- Socket TCP efímero en `127.0.0.1` (`EphemeralLoopbackCapture`) abierto únicamente durante el login (timeout 60 s) y cerrado inmediatamente tras capturar el `code`.
- Scopes permitidos: `account:profile`, `account:leagues`, `account:characters`, `account:item_filter`. Prohibidos: `service:*`, `account:stashes`, `account:league_accounts`.
- Header obligatorio: `User-Agent: OAuth {clientId}/{version} (contact: {email})`.
- Vigencia: Access token 10 h / Refresh token 7 días.
- Modo B (WGC/OCR): `mode_b_strict_hotkey=true` por defecto (1 acción humana = 1 captura).
