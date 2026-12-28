use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Secure OS-backed secret storage for desktop session tokens.
/// Never stores secrets in SQLite or exposes raw tokens to WebView2.
pub trait SecretVault: Send + Sync {
    fn store_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String>;
    fn load_secret(&self, service: &str, account: &str) -> Result<Option<String>, String>;
    fn delete_secret(&self, service: &str, account: &str) -> Result<(), String>;
    fn backend_name(&self) -> &'static str;
}

/// Ephemeral in-memory vault used in unit tests and headless/sandboxed fallbacks.
#[derive(Default)]
pub struct InMemoryVault {
    entries: Mutex<HashMap<(String, String), String>>,
}

impl InMemoryVault {
    pub fn new() -> Self {
        Self::default()
    }
}

impl SecretVault for InMemoryVault {
    fn store_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        let mut map = self
            .entries
            .lock()
            .map_err(|_| "in-memory vault lock poisoned".to_string())?;
        map.insert((service.to_string(), account.to_string()), secret.to_string());
        Ok(())
    }

    fn load_secret(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let map = self
            .entries
            .lock()
            .map_err(|_| "in-memory vault lock poisoned".to_string())?;
        Ok(map.get(&(service.to_string(), account.to_string())).cloned())
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<(), String> {
        let mut map = self
            .entries
            .lock()
            .map_err(|_| "in-memory vault lock poisoned".to_string())?;
        map.remove(&(service.to_string(), account.to_string()));
        Ok(())
    }

    fn backend_name(&self) -> &'static str {
        "in-memory"
    }
}

#[cfg(target_os = "macos")]
pub struct MacOsKeychainVault;

#[cfg(target_os = "macos")]
impl MacOsKeychainVault {
    fn is_available() -> bool {
        std::process::Command::new("/usr/bin/security")
            .arg("list-keychains")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

#[cfg(target_os = "macos")]
impl SecretVault for MacOsKeychainVault {
    fn store_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        use std::io::Write;
        use std::process::{Command, Stdio};

        fn escape_security_arg(val: &str) -> String {
            let mut out = String::with_capacity(val.len() + 2);
            out.push('"');
            for ch in val.chars() {
                if ch == '\\' || ch == '"' {
                    out.push('\\');
                }
                out.push(ch);
            }
            out.push('"');
            out
        }

        if service.contains(['\r', '\n'])
            || account.contains(['\r', '\n'])
            || secret.contains(['\r', '\n'])
        {
            return Err("macOS Keychain rejected secret containing newline characters.".to_string());
        }

        // Use `/usr/bin/security -i` over stdin so raw secrets never appear in process argv (`ps`).
        let mut child = Command::new("/usr/bin/security")
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("macOS Keychain spawn error: {e}"))?;

        let cmd = format!(
            "add-generic-password -U -s {} -a {} -w {}\n",
            escape_security_arg(service),
            escape_security_arg(account),
            escape_security_arg(secret),
        );
        if let Some(mut stdin) = child.stdin.take() {
            stdin
                .write_all(cmd.as_bytes())
                .map_err(|e| format!("macOS Keychain stdin error: {e}"))?;
        }
        let out = child
            .wait_with_output()
            .map_err(|e| format!("macOS Keychain wait error: {e}"))?;
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() && !stderr.contains("SecKeychainItem") && !stderr.contains("security: ") {
            Ok(())
        } else {
            Err(format!("macOS Keychain store failed: {}", stderr.trim()))
        }
    }

    fn load_secret(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .output()
            .map_err(|e| format!("macOS Keychain read error: {e}"))?;
        if out.status.success() {
            let val = String::from_utf8_lossy(&out.stdout).trim_end_matches(&['\r', '\n'][..]).to_string();
            Ok(Some(val))
        } else {
            // exit status 44 = errSecItemNotFound
            if out.status.code() == Some(44) {
                Ok(None)
            } else {
                let err = String::from_utf8_lossy(&out.stderr);
                Err(format!("macOS Keychain load failed: {}", err.trim()))
            }
        }
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<(), String> {
        let out = std::process::Command::new("/usr/bin/security")
            .args(["delete-generic-password", "-s", service, "-a", account])
            .output()
            .map_err(|e| format!("macOS Keychain delete error: {e}"))?;
        if out.status.success() || out.status.code() == Some(44) {
            Ok(())
        } else {
            let err = String::from_utf8_lossy(&out.stderr);
            Err(format!("macOS Keychain delete failed: {}", err.trim()))
        }
    }

    fn backend_name(&self) -> &'static str {
        "macos-keychain"
    }
}

#[cfg(target_os = "windows")]
pub struct WindowsCredentialVault;

#[cfg(target_os = "windows")]
impl WindowsCredentialVault {
    const CRED_TYPE_GENERIC: u32 = 1;
    const CRED_PERSIST_LOCAL_MACHINE: u32 = 2;
    const ERROR_NOT_FOUND: i32 = 1168;

    fn target_name(service: &str, account: &str) -> Vec<u16> {
        format!("{service}:{account}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct FileTime {
    dw_low_date_time: u32,
    dw_high_date_time: u32,
}

#[cfg(target_os = "windows")]
#[repr(C)]
struct CredentialW {
    flags: u32,
    cred_type: u32,
    target_name: *mut u16,
    comment: *mut u16,
    last_written: FileTime,
    credential_blob_size: u32,
    credential_blob: *mut u8,
    persist: u32,
    attribute_count: u32,
    attributes: *mut core::ffi::c_void,
    target_alias: *mut u16,
    user_name: *mut u16,
}

#[cfg(target_os = "windows")]
#[link(name = "advapi32")]
extern "system" {
    fn CredWriteW(credential: *const CredentialW, flags: u32) -> i32;
    fn CredReadW(target: *const u16, cred_type: u32, flags: u32, credential: *mut *mut CredentialW) -> i32;
    fn CredDeleteW(target: *const u16, cred_type: u32, flags: u32) -> i32;
    fn CredFree(buffer: *mut core::ffi::c_void);
}

#[cfg(target_os = "windows")]
#[link(name = "kernel32")]
extern "system" {
    fn GetLastError() -> u32;
}

#[cfg(target_os = "windows")]
impl SecretVault for WindowsCredentialVault {
    fn store_secret(&self, service: &str, account: &str, secret: &str) -> Result<(), String> {
        let mut target = Self::target_name(service, account);
        let mut user: Vec<u16> = account.encode_utf16().chain(std::iter::once(0)).collect();
        let mut blob = secret.as_bytes().to_vec();
        let cred = CredentialW {
            flags: 0,
            cred_type: Self::CRED_TYPE_GENERIC,
            target_name: target.as_mut_ptr(),
            comment: std::ptr::null_mut(),
            last_written: FileTime {
                dw_low_date_time: 0,
                dw_high_date_time: 0,
            },
            credential_blob_size: blob.len() as u32,
            credential_blob: blob.as_mut_ptr(),
            persist: Self::CRED_PERSIST_LOCAL_MACHINE,
            attribute_count: 0,
            attributes: std::ptr::null_mut(),
            target_alias: std::ptr::null_mut(),
            user_name: user.as_mut_ptr(),
        };
        let ok = unsafe { CredWriteW(&cred, 0) };
        if ok != 0 {
            Ok(())
        } else {
            let err = unsafe { GetLastError() };
            Err(format!("Windows Credential Manager write failed (code {err})"))
        }
    }

    fn load_secret(&self, service: &str, account: &str) -> Result<Option<String>, String> {
        let target = Self::target_name(service, account);
        let mut ptr: *mut CredentialW = std::ptr::null_mut();
        let ok = unsafe { CredReadW(target.as_ptr(), Self::CRED_TYPE_GENERIC, 0, &mut ptr) };
        if ok == 0 {
            let err = unsafe { GetLastError() } as i32;
            if err == Self::ERROR_NOT_FOUND {
                return Ok(None);
            }
            return Err(format!("Windows Credential Manager read failed (code {err})"));
        }
        let result = unsafe {
            let cred = &*ptr;
            let bytes = if cred.credential_blob.is_null() || cred.credential_blob_size == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(cred.credential_blob, cred.credential_blob_size as usize)
            };
            String::from_utf8(bytes.to_vec())
                .map(Some)
                .map_err(|e| format!("Windows Credential Manager UTF-8 error: {e}"))
        };
        unsafe { CredFree(ptr as *mut core::ffi::c_void) };
        result
    }

    fn delete_secret(&self, service: &str, account: &str) -> Result<(), String> {
        let target = Self::target_name(service, account);
        let ok = unsafe { CredDeleteW(target.as_ptr(), Self::CRED_TYPE_GENERIC, 0) };
        if ok != 0 {
            return Ok(());
        }
        let err = unsafe { GetLastError() } as i32;
        if err == Self::ERROR_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("Windows Credential Manager delete failed (code {err})"))
        }
    }

    fn backend_name(&self) -> &'static str {
        "windows-credential-manager"
    }
}

/// Returns the platform-appropriate OS credential vault.
/// Always uses `InMemoryVault` in unit tests or when `OPEN_ATLAS_VAULT_MODE=memory`.
pub fn default_secret_vault() -> Arc<dyn SecretVault> {
    if cfg!(test)
        || std::env::var("OPEN_ATLAS_VAULT_MODE")
            .map(|v| v.eq_ignore_ascii_case("memory"))
            .unwrap_or(false)
    {
        return Arc::new(InMemoryVault::new());
    }

    #[cfg(target_os = "windows")]
    {
        return Arc::new(WindowsCredentialVault);
    }

    #[cfg(target_os = "macos")]
    {
        if MacOsKeychainVault::is_available() {
            return Arc::new(MacOsKeychainVault);
        }
    }

    Arc::new(InMemoryVault::new())
}

/// Service name in OS credential vault for BYOK AI provider API keys.
pub const BYOK_VAULT_SERVICE: &str = "open-atlas-ai-providers";

pub fn provider_api_key_account(provider_id: &str) -> String {
    format!("provider:{}:api_key", provider_id.trim())
}

pub fn store_provider_api_key(
    vault: &dyn SecretVault,
    provider_id: &str,
    api_key: &str,
) -> Result<(), String> {
    let trimmed = api_key.trim();
    if trimmed.is_empty() {
        return delete_provider_api_key(vault, provider_id);
    }
    atlas_core::assert_no_poesessid(trimmed, "BYOK provider api_key")?;
    vault.store_secret(BYOK_VAULT_SERVICE, &provider_api_key_account(provider_id), trimmed)
}

pub fn load_provider_api_key(
    vault: &dyn SecretVault,
    provider_id: &str,
) -> Result<Option<String>, String> {
    vault.load_secret(BYOK_VAULT_SERVICE, &provider_api_key_account(provider_id))
}

pub fn delete_provider_api_key(
    vault: &dyn SecretVault,
    provider_id: &str,
) -> Result<(), String> {
    vault.delete_secret(BYOK_VAULT_SERVICE, &provider_api_key_account(provider_id))
}
