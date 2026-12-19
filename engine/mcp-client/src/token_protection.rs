//! OAuth storage for the standalone engine and native app.
use super::oauth::TokenSealer;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};

#[derive(Default)]
pub(crate) struct OsSealer {
    #[cfg(unix)]
    account: std::sync::OnceLock<String>,
}

#[cfg(windows)]
impl TokenSealer for OsSealer {
    fn seal(&self, plain: &[u8]) -> Option<String> {
        Some(format!("dpapi:{}", B64.encode(dpapi(plain, true)?)))
    }
    fn open(&self, sealed: &str) -> Option<Vec<u8>> {
        dpapi(&B64.decode(sealed.strip_prefix("dpapi:")?).ok()?, false)
    }
}
#[cfg(windows)]
use windows::Win32::{
    Foundation::{LocalFree, HLOCAL},
    Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB},
};
#[cfg(windows)]
fn dpapi(data: &[u8], protect: bool) -> Option<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: `input` points at `data` for the duration of the call; `output` is freed below.
    unsafe {
        let r = if protect {
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        } else {
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut output)
        };
        r.ok()?;
        let out = std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec();
        let _ = LocalFree(Some(HLOCAL(output.pbData as *mut core::ffi::c_void)));
        Some(out)
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use aes_gcm::{
        aead::{Aead, KeyInit},
        Aes256Gcm,
    };
    const SERVICE: &str = "dev.odex.app.mcp";

    #[cfg(target_os = "macos")]
    fn key(account: &str, new_key: Option<&[u8]>) -> Option<Vec<u8>> {
        use security_framework::passwords::{get_generic_password, set_generic_password};
        if let Some(bytes) = new_key {
            set_generic_password(SERVICE, account, bytes).ok()?;
        }
        get_generic_password(SERVICE, account).ok()
    }
    #[cfg(not(target_os = "macos"))]
    fn key(account: &str, new_key: Option<&[u8]>) -> Option<Vec<u8>> {
        use std::{
            io::Write,
            process::{Command, Stdio},
        };
        let attrs = ["service", SERVICE, "account", account];
        if let Some(bytes) = new_key {
            let mut child = Command::new("secret-tool")
                .args(["store", "--label=Odex MCP OAuth"])
                .args(attrs)
                .stdin(Stdio::piped())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .ok()?;
            let wrote = child.stdin.take()?.write_all(B64.encode(bytes).as_bytes());
            if !child.wait().ok()?.success() || wrote.is_err() {
                return None;
            }
        }
        let output = Command::new("secret-tool").arg("lookup").args(attrs).stdin(Stdio::null()).output().ok()?;
        if !output.status.success() {
            return None;
        }
        B64.decode(std::str::from_utf8(&output.stdout).ok()?.trim()).ok()
    }

    impl TokenSealer for OsSealer {
        fn seal(&self, plain: &[u8]) -> Option<String> {
            let (account, bytes) = if let Some(id) = self.account.get() {
                (id.clone(), key(id, None)?)
            } else {
                let mut id = [0u8; 16];
                let mut bytes = [0u8; 32];
                rand::fill(&mut id);
                rand::fill(&mut bytes);
                let account = hex::encode(id);
                let stored = key(&account, Some(&bytes))?;
                if stored != bytes {
                    return None;
                }
                self.account.set(account.clone()).ok()?;
                (account, stored)
            };
            let cipher = Aes256Gcm::new_from_slice(&bytes).ok()?;
            let mut nonce = [0u8; 12];
            rand::fill(&mut nonce);
            let mut body = nonce.to_vec();
            body.extend(cipher.encrypt(&nonce.into(), plain).ok()?);
            Some(format!("keyring:{account}:{}", B64.encode(body)))
        }
        fn open(&self, sealed: &str) -> Option<Vec<u8>> {
            let (account, payload) = sealed.strip_prefix("keyring:")?.split_once(':')?;
            if account.len() != 32 || !account.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            let data = B64.decode(payload).ok()?;
            let nonce: [u8; 12] = data.get(..12)?.try_into().ok()?;
            let cipher = Aes256Gcm::new_from_slice(&key(account, None)?).ok()?;
            let plain = cipher.decrypt(&nonce.into(), &data[12..]).ok()?;
            let _ = self.account.set(account.to_owned());
            Some(plain)
        }
    }
}
