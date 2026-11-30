//! Where things live on disk.

use std::path::{Path, PathBuf};

/// `~/.odex` (or `$ODEX_HOME`): the same resolution as the engine's `OdexHome`.
pub fn odex_home() -> PathBuf {
    odex_config::OdexHome::resolve().root().to_path_buf()
}

pub fn logs_dir() -> PathBuf {
    odex_home().join("logs")
}

/// Tests and side-by-side dev runs get their own webview profile (`ODEX_USER_DATA`).
pub fn user_data_override() -> Option<PathBuf> {
    std::env::var_os("ODEX_USER_DATA").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Per-user app data that is not part of `~/.odex`: the webview profiles and downloaded updates.
pub fn app_data_dir() -> PathBuf {
    if let Some(p) = user_data_override() {
        return p;
    }
    dirs::data_local_dir().unwrap_or_else(std::env::temp_dir).join("dev.odex.app")
}

/// A release build with the UI embedded (as opposed to `tauri dev`).
pub fn is_packaged() -> bool {
    !tauri::is_dev()
}

pub fn e2e() -> bool {
    std::env::var_os("ODEX_E2E").is_some_and(|v| !v.is_empty())
}

pub fn downloads_dir() -> PathBuf {
    dirs::download_dir().or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("."))
}

/// Absolute form of `p` (relative paths resolve against the current directory).
pub fn absolute(p: &str) -> PathBuf {
    let path = Path::new(p);
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// What the renderer calls `process.platform`.
pub fn node_platform() -> &'static str {
    if cfg!(windows) {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

/// Milliseconds since the epoch.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// File modification time in (fractional) milliseconds, like Node's `mtimeMs`.
pub fn mtime_ms(meta: &std::fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64() * 1000.0)
        .unwrap_or(0.0)
}

/// Write a file through a temporary sibling so a crash never leaves it half-written.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // unique per call: two writers of one file must not share (and truncate) a temporary file
    static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = path.with_extension(format!("{}-{n}.tmp", std::process::id()));
    std::fs::write(&tmp, data)?;
    match std::fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(_) => {
            // e.g. the target is open elsewhere on Windows: fall back to a plain write
            let r = std::fs::write(path, data);
            let _ = std::fs::remove_file(&tmp);
            r
        }
    }
}
