//! Handing things to the OS: URLs, files, the file manager, the Recycle Bin.

use std::path::Path;

use crate::paths;

/// Tests must never launch a browser or file manager: record instead.
fn record(kind: &str, target: &str) -> bool {
    if !paths::e2e() {
        return false;
    }
    if let Some(d) = crate::try_desktop() {
        d.e2e.record(kind, target);
    }
    true
}

/// Open a URL in the user's browser. Callers check the scheme.
pub fn open_external(url: &str) {
    if let Err(e) = try_open_external(url) {
        tracing::warn!("could not open external link: {e}");
    }
}

pub fn try_open_external(url: &str) -> std::io::Result<()> {
    if record("external", url) {
        return Ok(());
    }
    open::that_detached(url)
}

/// Open a file or folder with its default app. Returns `""` or an error message.
pub fn open_path(p: &str) -> String {
    if record("path", p) {
        return String::new();
    }
    if !Path::new(p).exists() {
        return format!("{p} does not exist");
    }
    match open::that_detached(p) {
        Ok(()) => String::new(),
        Err(e) => e.to_string(),
    }
}

/// Reveal a file in Explorer / Finder / the file manager.
pub fn show_item(p: &str) {
    if record("reveal", p) {
        return;
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // explorer wants backslashes and its own quoting for `/select,`
        let path = p.replace('/', "\\");
        let _ = std::process::Command::new("explorer.exe").raw_arg(format!("/select,\"{path}\"")).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").args(["-R", p]).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let dir = Path::new(p).parent().map(|d| d.to_path_buf()).unwrap_or_else(|| Path::new(p).to_path_buf());
        let _ = open::that_detached(dir);
    }
}

/// Move a file to the Recycle Bin / Trash so it can be restored (tests delete their temp files instead).
pub fn trash_item(p: &str) -> Result<(), String> {
    if paths::e2e() {
        let path = Path::new(p);
        let r = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        return match r {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
    }
    trash::delete(p).map_err(|e| e.to_string())
}
