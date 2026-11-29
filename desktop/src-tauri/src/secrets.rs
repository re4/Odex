//! Secrets (endpoint API keys, the GitHub token) in `~/.odex/secrets.json`,
//! encrypted with the OS: DPAPI on Windows, a Keychain / libsecret master key
//! elsewhere. Decrypted values only ever reach the in-process engine.
//!
//! Values written by the Electron builds (`enc:`, Chromium's OSCrypt format)
//! are still readable on Windows and are re-encrypted on first load.

use std::collections::BTreeMap;

use base64::Engine as _;

use crate::paths;

type Store = BTreeMap<String, String>;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn file() -> std::path::PathBuf {
    paths::odex_home().join("secrets.json")
}

fn load() -> Store {
    std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save(s: &Store) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(s)?;
    paths::write_atomic(&file(), text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(file(), std::fs::Permissions::from_mode(0o600));
    }
    Ok(())
}

fn enc(value: &str) -> anyhow::Result<String> {
    platform::encrypt(value.as_bytes()).map_err(|e| {
        anyhow::anyhow!(
            "OS secret storage is unavailable ({e}); set the key via an environment variable instead (api_key_env)."
        )
    })
}

fn dec(value: &str) -> Option<String> {
    let bytes = if value.starts_with(platform::PREFIX) {
        platform::decrypt(value)
    } else if let Some(rest) = value.strip_prefix("enc:") {
        platform::decrypt_legacy(&B64.decode(rest).ok()?)
    } else {
        None
    }?;
    String::from_utf8(bytes).ok()
}

pub fn set(key: &str, value: Option<&str>) -> anyhow::Result<()> {
    let mut s = load();
    match value {
        Some(v) if !v.is_empty() => {
            s.insert(key.to_string(), enc(v)?);
        }
        _ => {
            s.remove(key);
        }
    }
    save(&s)
}

pub fn has(key: &str) -> bool {
    load().contains_key(key)
}

/// Every secret that can be decrypted, for the engine. Legacy values are
/// re-encrypted in the current format along the way.
pub fn all() -> BTreeMap<String, String> {
    let mut store = load();
    let mut out = BTreeMap::new();
    let mut migrated = false;
    for (k, v) in store.clone() {
        let Some(plain) = dec(&v) else { continue };
        if v.starts_with("enc:") {
            if let Ok(e) = enc(&plain) {
                store.insert(k.clone(), e);
                migrated = true;
            }
        }
        out.insert(k, plain);
    }
    if migrated {
        let _ = save(&store);
    }
    out
}

/// Have the engine encrypt its MCP OAuth token file (`~/.odex/mcp_tokens.json`) with the OS.
/// Windows only for now: elsewhere the file stays plain JSON readable by the user only.
pub fn install_token_sealer() {
    #[cfg(windows)]
    {
        struct Dpapi;
        impl odex_mcp_client::TokenSealer for Dpapi {
            fn seal(&self, plain: &[u8]) -> Option<String> {
                platform::encrypt(plain).ok()
            }
            fn open(&self, sealed: &str) -> Option<Vec<u8>> {
                platform::decrypt(sealed)
            }
        }
        odex_mcp_client::set_token_sealer(std::sync::Arc::new(Dpapi));
    }
}

#[cfg(windows)]
mod platform {
    use super::B64;
    use base64::Engine as _;
    use windows::Win32::Foundation::{LocalFree, HLOCAL};
    use windows::Win32::Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB};

    pub const PREFIX: &str = "dpapi:";

    fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
        let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
        let mut output = CRYPT_INTEGER_BLOB::default();
        // SAFETY: `input` points at `data` for the duration of the call; `output` is freed below.
        unsafe {
            let r = if protect {
                CryptProtectData(&input, None, None, None, None, 0, &mut output)
            } else {
                CryptUnprotectData(&input, None, None, None, None, 0, &mut output)
            };
            r.ok()?;
            let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
            let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
            Some(out)
        }
    }

    pub fn encrypt(plain: &[u8]) -> Result<String, String> {
        dpapi(plain, true).map(|b| format!("{PREFIX}{}", B64.encode(b))).ok_or_else(|| "DPAPI failed".to_string())
    }

    pub fn decrypt(value: &str) -> Option<Vec<u8>> {
        dpapi(&B64.decode(value.strip_prefix(PREFIX)?).ok()?, false)
    }

    /// Electron `safeStorage` on Windows: `v10` + 12-byte nonce + AES-256-GCM
    /// ciphertext, under a key kept (DPAPI-protected) in the profile's
    /// `Local State`; older values are plain DPAPI blobs.
    pub fn decrypt_legacy(blob: &[u8]) -> Option<Vec<u8>> {
        use aes_gcm::aead::{Aead, KeyInit};
        use aes_gcm::{Aes256Gcm, Nonce};
        if !blob.starts_with(b"v10") {
            return dpapi(blob, false);
        }
        if blob.len() < 3 + 12 + 16 {
            return None;
        }
        let key = legacy_key()?;
        let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
        cipher.decrypt(Nonce::from_slice(&blob[3..15]), &blob[15..]).ok()
    }

    fn legacy_key() -> Option<Vec<u8>> {
        // the Electron profile: %APPDATA%\Odex (`ODEX_LEGACY_USER_DATA` points somewhere else)
        let dir = std::env::var_os("ODEX_LEGACY_USER_DATA")
            .map(std::path::PathBuf::from)
            .or_else(|| dirs::config_dir().map(|d| d.join("Odex")))?;
        let state: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(dir.join("Local State")).ok()?).ok()?;
        let wrapped = B64.decode(state["os_crypt"]["encrypted_key"].as_str()?).ok()?;
        dpapi(wrapped.strip_prefix(b"DPAPI")?, false)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use aes_gcm::aead::{Aead, KeyInit};
        use aes_gcm::{Aes256Gcm, Nonce};

        /// Opt-in check against this machine's real `~/.odex/secrets.json` (read only; prints
        /// counts, never values): `cargo test -p odex-desktop -- --ignored real_profile`.
        #[test]
        #[ignore]
        fn real_profile_secrets_are_readable() {
            let Some(home) = dirs::home_dir() else { return };
            let Ok(text) = std::fs::read_to_string(home.join(".odex").join("secrets.json")) else {
                println!("no secrets.json");
                return;
            };
            let store: std::collections::BTreeMap<String, String> = serde_json::from_str(&text).unwrap();
            let (mut legacy, mut current, mut unreadable) = (0, 0, 0);
            for value in store.values() {
                let plain = if let Some(rest) = value.strip_prefix("enc:") {
                    legacy += 1;
                    B64.decode(rest).ok().and_then(|b| decrypt_legacy(&b))
                } else {
                    current += 1;
                    decrypt(value)
                };
                if plain.is_none_or(|p| p.is_empty()) {
                    unreadable += 1;
                }
            }
            println!(
                "secrets: {} total, {legacy} in the Electron format, {current} current, {unreadable} unreadable",
                store.len()
            );
            assert_eq!(unreadable, 0);
        }

        #[test]
        fn round_trips_through_dpapi() {
            let stored = encrypt("sk-current-format".as_bytes()).unwrap();
            assert!(stored.starts_with(PREFIX));
            assert!(!stored.contains("sk-current-format"));
            assert_eq!(decrypt(&stored).unwrap(), b"sk-current-format");
            assert!(decrypt("dpapi:not-base64!").is_none());
        }

        /// A value as the Electron builds wrote it: AES-256-GCM under a key that sits,
        /// DPAPI-wrapped, in the Chromium profile's `Local State`.
        #[test]
        fn reads_values_written_by_the_electron_builds() {
            let dir = std::env::temp_dir().join(format!("odex-legacy-secrets-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let key = [7u8; 32];
            let mut wrapped = b"DPAPI".to_vec();
            wrapped.extend(dpapi(&key, true).unwrap());
            let state = serde_json::json!({ "os_crypt": { "encrypted_key": B64.encode(wrapped) } });
            std::fs::write(dir.join("Local State"), state.to_string()).unwrap();
            std::env::set_var("ODEX_LEGACY_USER_DATA", &dir);

            let nonce = [3u8; 12];
            let cipher = Aes256Gcm::new_from_slice(&key).unwrap();
            let mut blob = b"v10".to_vec();
            blob.extend(nonce);
            blob.extend(cipher.encrypt(Nonce::from_slice(&nonce), b"sk-from-electron".as_ref()).unwrap());
            assert_eq!(decrypt_legacy(&blob).unwrap(), b"sk-from-electron");

            // a tampered value is rejected, not returned as garbage
            let last = blob.len() - 1;
            blob[last] ^= 1;
            assert!(decrypt_legacy(&blob).is_none());
            // older values were plain DPAPI blobs
            assert_eq!(decrypt_legacy(&dpapi(b"plain", true).unwrap()).unwrap(), b"plain");

            std::env::remove_var("ODEX_LEGACY_USER_DATA");
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

#[cfg(not(windows))]
mod platform {
    //! Each secret is its own item in the OS keyring (macOS Keychain through
    //! `security`, libsecret through `secret-tool`); the file only keeps a
    //! reference to it.
    use std::process::{Command, Stdio};

    pub const PREFIX: &str = "keyring:";
    const SERVICE: &str = "dev.odex.app";

    fn account(id: &str) -> String {
        format!("secret-{id}")
    }

    fn new_id() -> String {
        let mut b = [0u8; 12];
        rand::fill(&mut b);
        hex::encode(b)
    }

    #[cfg(target_os = "macos")]
    fn store(id: &str, value: &[u8]) -> Result<(), String> {
        let v = String::from_utf8(value.to_vec()).map_err(|e| e.to_string())?;
        let st = Command::new("security")
            .args(["add-generic-password", "-U", "-s", SERVICE, "-a", &account(id), "-w", &v])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        st.success().then_some(()).ok_or_else(|| "Keychain refused the item".to_string())
    }

    #[cfg(target_os = "macos")]
    fn fetch(id: &str) -> Option<Vec<u8>> {
        let out = Command::new("security")
            .args(["find-generic-password", "-s", SERVICE, "-a", &account(id), "-w"])
            .output()
            .ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').as_bytes().to_vec())
    }

    #[cfg(not(target_os = "macos"))]
    fn store(id: &str, value: &[u8]) -> Result<(), String> {
        use std::io::Write;
        let mut child = Command::new("secret-tool")
            .args(["store", "--label", "Odex secret", "service", SERVICE, "account", &account(id)])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("secret-tool: {e}"))?;
        child.stdin.take().ok_or("no stdin")?.write_all(value).map_err(|e| e.to_string())?;
        let st = child.wait().map_err(|e| e.to_string())?;
        st.success().then_some(()).ok_or_else(|| "the keyring refused the item".to_string())
    }

    #[cfg(not(target_os = "macos"))]
    fn fetch(id: &str) -> Option<Vec<u8>> {
        let out =
            Command::new("secret-tool").args(["lookup", "service", SERVICE, "account", &account(id)]).output().ok()?;
        out.status.success().then_some(out.stdout)
    }

    pub fn encrypt(plain: &[u8]) -> Result<String, String> {
        let id = new_id();
        store(&id, plain)?;
        Ok(format!("{PREFIX}{id}"))
    }

    pub fn decrypt(value: &str) -> Option<Vec<u8>> {
        fetch(value.strip_prefix(PREFIX)?)
    }

    /// Electron `safeStorage` values can't be read without Chromium's key derivation: re-enter them.
    pub fn decrypt_legacy(_blob: &[u8]) -> Option<Vec<u8>> {
        None
    }
}
