//! Secrets (endpoint API keys, the GitHub token) in `~/.odex/secrets.json`,
//! encrypted with the OS: DPAPI on Windows, a Keychain / libsecret master key
//! elsewhere. Decrypted values only ever reach the in-process engine.
//!
//! Values written by the Electron builds (`enc:`, Chromium's OSCrypt format)
//! are still readable and are re-encrypted on first load: with DPAPI on
//! Windows, with the key Chromium kept in the Keychain or libsecret elsewhere
//! (see [`oscrypt`]).

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

use base64::Engine as _;

use crate::paths;

type Store = BTreeMap<String, String>;

const B64: base64::engine::GeneralPurpose = base64::engine::general_purpose::STANDARD;

fn file() -> std::path::PathBuf {
    paths::odex_home().join("secrets.json")
}

/// One writer at a time: saving is read, change, write back, and two saves that interleave
/// would each drop the other's key.
static WRITE: Mutex<()> = Mutex::new(());

enum Loaded {
    Missing,
    Store(Store),
    /// The file is there but is not a secrets store (damaged, or not readable right now).
    Unreadable,
}

fn read(path: &Path) -> Loaded {
    match std::fs::read_to_string(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Loaded::Missing,
        Err(_) => Loaded::Unreadable,
        Ok(text) if text.trim().is_empty() => Loaded::Missing,
        Ok(text) => serde_json::from_str(&text).map(Loaded::Store).unwrap_or(Loaded::Unreadable),
    }
}

/// The store for reading: an unreadable file has no usable secrets (and is left as it is).
fn load(path: &Path) -> Store {
    match read(path) {
        Loaded::Store(s) => s,
        Loaded::Missing | Loaded::Unreadable => Store::default(),
    }
}

/// The store to change and write back. A file that can't be read is never overwritten: it is
/// set aside first (it may still hold keys that can be recovered by hand), and if that fails
/// the save fails rather than replace it with a store holding only the new key.
fn load_for_write(path: &Path) -> anyhow::Result<Store> {
    match read(path) {
        Loaded::Store(s) => Ok(s),
        Loaded::Missing => Ok(Store::default()),
        Loaded::Unreadable => {
            let aside = path.with_extension(format!("json.unreadable-{}", paths::now_ms()));
            std::fs::rename(path, &aside).map_err(|e| {
                anyhow::anyhow!(
                    "{} can't be read and could not be set aside ({e}). Nothing was saved: fix or remove the file.",
                    path.display()
                )
            })?;
            tracing::warn!("{} could not be read; it was kept as {}", path.display(), aside.display());
            Ok(Store::default())
        }
    }
}

fn save(path: &Path, s: &Store) -> anyhow::Result<()> {
    let text = serde_json::to_string_pretty(s)?;
    paths::write_atomic(path, text.as_bytes())?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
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
    set_in(&file(), key, value)
}

fn set_in(path: &Path, key: &str, value: Option<&str>) -> anyhow::Result<()> {
    // encrypt before taking the lock: the OS call can be slow
    let sealed = match value {
        Some(v) if !v.is_empty() => Some(enc(v)?),
        _ => None,
    };
    let _writer = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = load_for_write(path)?;
    match sealed {
        Some(v) => {
            s.insert(key.to_string(), v);
        }
        None => {
            s.remove(key);
        }
    }
    save(path, &s)
}

pub fn has(key: &str) -> bool {
    load(&file()).contains_key(key)
}

pub fn get(key: &str) -> Option<String> {
    load(&file()).get(key).and_then(|value| dec(value))
}

/// Every secret that can be decrypted, for the engine. Legacy values are
/// re-encrypted in the current format along the way.
pub fn all() -> BTreeMap<String, String> {
    let path = file();
    let _writer = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let mut store = load(&path);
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
        let _ = save(&path, &store);
    }
    out
}

/// The store itself (not the OS encryption under it, which has its own tests per platform).
#[cfg(all(test, windows))]
mod store_tests {
    use super::*;

    fn temp_store(name: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("odex-secrets-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("secrets.json");
        (dir, file)
    }

    #[test]
    fn setting_one_key_keeps_the_others() {
        let (dir, file) = temp_store("keeps");
        set_in(&file, "a", Some("one")).unwrap();
        set_in(&file, "b", Some("two")).unwrap();
        set_in(&file, "a", None).unwrap();
        let store = load(&file);
        assert_eq!(store.keys().collect::<Vec<_>>(), vec!["b"]);
        assert_eq!(dec(&store["b"]).as_deref(), Some("two"));
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A damaged file used to read as an empty store, so the next save replaced it with a file
    /// holding only the new key.
    #[test]
    fn an_unreadable_file_is_set_aside_not_overwritten() {
        let (dir, file) = temp_store("unreadable");
        let damaged = "{ \"provider:main\": \"dpapi:AAAA\", \"github\": ";
        std::fs::write(&file, damaged).unwrap();
        assert!(load(&file).is_empty());
        assert_eq!(std::fs::read_to_string(&file).unwrap(), damaged, "reading leaves the file alone");

        set_in(&file, "new", Some("value")).unwrap();
        assert_eq!(load(&file).keys().collect::<Vec<_>>(), vec!["new"]);
        let kept: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("secrets.json.unreadable-"))
            .collect();
        assert_eq!(kept.len(), 1, "the damaged file is kept beside the new one");
        assert_eq!(std::fs::read_to_string(kept[0].path()).unwrap(), damaged);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Saves are read, change, write back: without a lock, saves from different threads each
    /// wrote back a copy that lacked the others' keys.
    #[test]
    fn concurrent_saves_all_land() {
        let (dir, file) = temp_store("concurrent");
        let workers: Vec<_> = (0..12)
            .map(|i| {
                let file = file.clone();
                std::thread::spawn(move || set_in(&file, &format!("key{i}"), Some("v")).unwrap())
            })
            .collect();
        for w in workers {
            w.join().unwrap();
        }
        assert_eq!(load(&file).len(), 12);
        let leftovers = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.path() != file).count();
        assert_eq!(leftovers, 0, "no temporary files left behind");
        let _ = std::fs::remove_dir_all(dir);
    }
}

/// Have the engine encrypt its MCP OAuth token file (`~/.odex/mcp_tokens.json`) with the OS.
/// Other platforms use the MCP client’s native credential store by default.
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
        use aes_gcm::Aes256Gcm;
        if !blob.starts_with(b"v10") {
            return dpapi(blob, false);
        }
        if blob.len() < 3 + 12 + 16 {
            return None;
        }
        let key = legacy_key()?;
        let cipher = Aes256Gcm::new_from_slice(&key).ok()?;
        let nonce: [u8; 12] = blob[3..15].try_into().ok()?;
        cipher.decrypt(&nonce.into(), &blob[15..]).ok()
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
        use aes_gcm::Aes256Gcm;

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
            blob.extend(cipher.encrypt(&nonce.into(), b"sk-from-electron".as_ref()).unwrap());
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

    /// Names the Electron build may have registered its storage key under.
    const LEGACY_APPS: [&str; 4] = ["Odex", "odex", "odex-desktop", "Electron"];

    /// Passwords Chromium may have derived the key for `blob` from.
    #[cfg(target_os = "macos")]
    fn legacy_passwords(_blob: &[u8]) -> Vec<Vec<u8>> {
        // the Keychain item "<app> Safe Storage" (macOS may ask to allow reading it, once)
        LEGACY_APPS
            .iter()
            .filter_map(|app| {
                let out = Command::new("security")
                    .args(["find-generic-password", "-w", "-s", &format!("{app} Safe Storage")])
                    .stderr(Stdio::null())
                    .output()
                    .ok()?;
                out.status
                    .success()
                    .then(|| String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').as_bytes().to_vec())
            })
            .filter(|p| !p.is_empty())
            .collect()
    }

    #[cfg(not(target_os = "macos"))]
    fn legacy_passwords(blob: &[u8]) -> Vec<Vec<u8>> {
        // `v10`: Chromium's fixed password. `v11`: a password kept in the keyring under the
        // app's name; the fixed one is tried last for profiles made without a keyring.
        let mut out: Vec<Vec<u8>> = Vec::new();
        if blob.starts_with(b"v11") {
            for app in LEGACY_APPS {
                let found =
                    Command::new("secret-tool").args(["lookup", "application", app]).stderr(Stdio::null()).output();
                if let Ok(o) = found {
                    if o.status.success() && !o.stdout.is_empty() {
                        out.push(o.stdout);
                    }
                }
            }
        }
        out.push(super::oscrypt::LINUX_V10_PASSWORD.to_vec());
        out
    }

    /// Electron `safeStorage` values: Chromium OSCrypt under a key derived from a password in
    /// the Keychain (macOS) or libsecret (Linux). `None` when the key is gone: re-enter the value.
    pub fn decrypt_legacy(blob: &[u8]) -> Option<Vec<u8>> {
        let rounds = if cfg!(target_os = "macos") { super::oscrypt::MAC_ROUNDS } else { super::oscrypt::LINUX_ROUNDS };
        legacy_passwords(blob).iter().find_map(|password| super::oscrypt::decrypt(blob, password, rounds))
    }
}

/// Chromium OSCrypt as Electron's `safeStorage` used it on macOS and Linux: a `v10` / `v11`
/// tag, then AES-128-CBC (IV: sixteen spaces, PKCS#7 padding) under
/// PBKDF2-HMAC-SHA1(password, "saltysalt", rounds, 16 bytes). Compiled on every platform so the
/// decoder is tested wherever the tests run; only macOS and Linux call it.
#[allow(dead_code)] // each platform uses its own part
mod oscrypt {
    use aes::cipher::{Block, BlockCipherDecrypt, KeyInit};
    use sha1::{Digest, Sha1};

    pub const MAC_ROUNDS: u32 = 1003;
    pub const LINUX_ROUNDS: u32 = 1;
    /// What Chromium on Linux uses when there is no keyring (`v10`).
    pub const LINUX_V10_PASSWORD: &[u8] = b"peanuts";
    const SALT: &[u8] = b"saltysalt";
    const BLOCK: usize = 16;

    fn sha1(parts: &[&[u8]]) -> [u8; 20] {
        let mut h = Sha1::new();
        for p in parts {
            h.update(p);
        }
        h.finalize().into()
    }

    fn hmac_sha1(key: &[u8], message: &[&[u8]]) -> [u8; 20] {
        let mut k = [0u8; 64];
        if key.len() > 64 {
            k[..20].copy_from_slice(&sha1(&[key]));
        } else {
            k[..key.len()].copy_from_slice(key);
        }
        let ipad: Vec<u8> = k.iter().map(|b| b ^ 0x36).collect();
        let opad: Vec<u8> = k.iter().map(|b| b ^ 0x5c).collect();
        let mut inner: Vec<&[u8]> = vec![&ipad];
        inner.extend_from_slice(message);
        let inner = sha1(&inner);
        sha1(&[&opad, &inner])
    }

    /// PBKDF2-HMAC-SHA1 for a 16-byte key (one output block is enough).
    pub fn derive_key(password: &[u8], rounds: u32) -> [u8; BLOCK] {
        let mut u = hmac_sha1(password, &[SALT, &1u32.to_be_bytes()]);
        let mut t = u;
        for _ in 1..rounds.max(1) {
            u = hmac_sha1(password, &[&u]);
            for (a, b) in t.iter_mut().zip(u.iter()) {
                *a ^= b;
            }
        }
        let mut key = [0u8; BLOCK];
        key.copy_from_slice(&t[..BLOCK]);
        key
    }

    /// Decrypt a `v10` / `v11` value. `None` unless the result is what a saved key looks like:
    /// a wrong password yields noise, and about one time in 256 noise has valid padding.
    pub fn decrypt(blob: &[u8], password: &[u8], rounds: u32) -> Option<Vec<u8>> {
        let data = blob.strip_prefix(b"v10").or_else(|| blob.strip_prefix(b"v11"))?;
        if data.is_empty() || data.len() % BLOCK != 0 {
            return None;
        }
        let cipher = aes::Aes128::new(&derive_key(password, rounds).into());
        let mut out = Vec::with_capacity(data.len());
        let mut previous = [b' '; BLOCK];
        for chunk in data.chunks(BLOCK) {
            let mut block = Block::<aes::Aes128>::try_from(chunk).ok()?;
            cipher.decrypt_block(&mut block);
            out.extend(block.iter().zip(previous.iter()).map(|(a, b)| a ^ b));
            previous.copy_from_slice(chunk);
        }
        let pad = *out.last()? as usize;
        if pad == 0 || pad > BLOCK || !out[out.len() - pad..].iter().all(|b| *b as usize == pad) {
            return None;
        }
        out.truncate(out.len() - pad);
        let text = std::str::from_utf8(&out).ok()?;
        (!text.is_empty() && text.chars().all(|c| !c.is_control())).then_some(out)
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn unhex(s: &str) -> Vec<u8> {
            hex::decode(s).unwrap()
        }

        fn tagged(tag: &[u8], cipher_hex: &str) -> Vec<u8> {
            [tag, &unhex(cipher_hex)].concat()
        }

        // Reference values from other implementations: keys from Python's
        // hashlib.pbkdf2_hmac, ciphertexts from `openssl enc -aes-128-cbc`.
        #[test]
        fn keys_match_pbkdf2_hmac_sha1() {
            assert_eq!(hex::encode(derive_key(b"peanuts", 1)), "fd621fe5a2b402539dfa147ca9272778");
            assert_eq!(hex::encode(derive_key(b"mac-keychain-pw", 1003)), "834051a5801d3ffc3cb3b11c07605666");
            assert_eq!(hex::encode(derive_key(b"", 1)), "d0d0ec9c7d77d43ac54187fa4818d17f");
        }

        #[test]
        fn reads_what_electron_wrote_on_linux_and_macos() {
            let linux = tagged(b"v10", "e719891f21752254e7ce297559fef0bb204b02beb75fed913e57d4b33f33bf39");
            assert_eq!(decrypt(&linux, LINUX_V10_PASSWORD, LINUX_ROUNDS).unwrap(), b"sk-from-electron-linux");
            // a keyring password (`v11`) is the same scheme
            let v11 = [b"v11".as_slice(), &linux[3..]].concat();
            assert_eq!(decrypt(&v11, LINUX_V10_PASSWORD, LINUX_ROUNDS).unwrap(), b"sk-from-electron-linux");
            // macOS: 1003 rounds; this plaintext spans three blocks
            let mac = tagged(
                b"v10",
                "41906dabd7b779b4edaa64f098321ea49c06bbe762f3927eccca8119c30424091b554466071c55612d8e71213020ad52",
            );
            assert_eq!(decrypt(&mac, b"mac-keychain-pw", MAC_ROUNDS).unwrap(), b"sk-from-electron-mac-0123456789ab");
            // a value that fills its last block gets a whole block of padding
            let full = tagged(b"v10", "0b9cf0a6eee9cf1aaac601b85ca37cf9848f6a150b749c98d2881c0fa9453f76");
            assert_eq!(decrypt(&full, LINUX_V10_PASSWORD, LINUX_ROUNDS).unwrap(), b"0123456789abcdef");
        }

        #[test]
        fn a_wrong_password_or_a_damaged_value_yields_nothing() {
            let linux = tagged(b"v10", "e719891f21752254e7ce297559fef0bb204b02beb75fed913e57d4b33f33bf39");
            // never garbage: every wrong password is refused, not "decrypted" to noise
            for i in 0..600u32 {
                let wrong = format!("wrong-{i}");
                assert!(decrypt(&linux, wrong.as_bytes(), LINUX_ROUNDS).is_none(), "{wrong}");
            }
            assert!(decrypt(&linux, LINUX_V10_PASSWORD, MAC_ROUNDS).is_none(), "the other platform's rounds");
            assert!(decrypt(&linux[..linux.len() - 1], LINUX_V10_PASSWORD, LINUX_ROUNDS).is_none(), "cut short");
            assert!(decrypt(b"v10", LINUX_V10_PASSWORD, LINUX_ROUNDS).is_none(), "nothing after the tag");
            assert!(decrypt(&linux[3..], LINUX_V10_PASSWORD, LINUX_ROUNDS).is_none(), "no tag");
            assert!(decrypt(b"v12AAAAAAAAAAAAAAAA", LINUX_V10_PASSWORD, LINUX_ROUNDS).is_none(), "unknown tag");
        }
    }
}
