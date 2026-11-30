//! App updates from the GitHub releases page.
//!
//! A release carries `latest.yml` (version, installer name, SHA-512) next to
//! the installer. The app checks it at startup and every few hours, downloads
//! a newer installer in the background, verifies the checksum, and then asks
//! before quitting to run it. `ODEX_UPDATE_URL` points at another feed (any
//! folder served over HTTP with `latest.yml` and the installer): mirrors, tests.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine as _;
use serde::Serialize;
use sha2::{Digest, Sha512};

use crate::{logging, notify, paths, tray, windows, Desktop};

const RELEASES: &str = "https://github.com/re4/Odex/releases";
const FIRST_CHECK: Duration = Duration::from_secs(15);
const CHECK_EVERY: Duration = Duration::from_secs(4 * 60 * 60);

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub percent: f64,
    pub transferred: u64,
    pub total: u64,
    pub bytes_per_second: f64,
}

/// Pushed to the UI on `odex:update-state` (`UpdateState` in shared-types/src/desktop.ts).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    pub status: String,
    pub current_version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_date: Option<String>,
    pub release_url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<Progress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<u64>,
}

/// What `latest.yml` advertises.
#[derive(Debug, Clone, PartialEq)]
struct Release {
    version: String,
    file: String,
    sha512: String,
    release_date: Option<String>,
}

pub struct Updater {
    state: Mutex<UpdateState>,
    supported: AtomicBool,
    auto: AtomicBool,
    found: Mutex<Option<Release>>,
    installer: Mutex<Option<PathBuf>>,
    schedule_generation: AtomicU64,
}

impl Default for Updater {
    fn default() -> Self {
        Self {
            state: Mutex::new(UpdateState {
                status: "idle".into(),
                current_version: env!("CARGO_PKG_VERSION").into(),
                reason: None,
                version: None,
                release_date: None,
                release_url: RELEASES.into(),
                progress: None,
                error: None,
                checked_at: None,
            }),
            supported: AtomicBool::new(false),
            auto: AtomicBool::new(true),
            found: Mutex::new(None),
            installer: Mutex::new(None),
            schedule_generation: AtomicU64::new(0),
        }
    }
}

fn feed() -> Option<String> {
    std::env::var("ODEX_UPDATE_URL").ok().map(|u| u.trim().to_string()).filter(|u| !u.is_empty())
}

fn log(level: &str, msg: &str) {
    logging::append("updater.log", &format!("{level} {msg}"));
}

/// a > b for x.y.z versions (pre-release suffixes ignored).
fn newer(a: &str, b: &str) -> bool {
    let parts = |v: &str| -> Vec<u64> { v.split(['.', '+', '-']).map(|p| p.parse().unwrap_or(0)).collect() };
    let (pa, pb) = (parts(a), parts(b));
    for i in 0..3 {
        let (x, y) = (pa.get(i).copied().unwrap_or(0), pb.get(i).copied().unwrap_or(0));
        if x != y {
            return x > y;
        }
    }
    false
}

fn release_url(version: &str) -> String {
    if feed().is_some() {
        RELEASES.into()
    } else {
        format!("{RELEASES}/tag/v{version}")
    }
}

fn metadata_name() -> &'static str {
    if cfg!(target_os = "macos") {
        "latest-mac.yml"
    } else if cfg!(windows) {
        "latest.yml"
    } else {
        "latest-linux.yml"
    }
}

/// The few `key: value` lines of `latest.yml` we need (it is flat apart from the `files` list).
fn parse_release(yml: &str) -> Option<Release> {
    let unquote = |v: &str| v.trim().trim_matches(['\'', '"']).to_string();
    let (mut version, mut path, mut sha, mut date, mut url, mut url_sha) = (None, None, None, None, None, None);
    for line in yml.lines() {
        let top = !line.starts_with([' ', '\t', '-']);
        let Some((k, v)) = line.trim().trim_start_matches("- ").split_once(':') else { continue };
        let (k, v) = (k.trim(), unquote(v));
        if v.is_empty() {
            continue;
        }
        match (top, k) {
            (true, "version") => version = Some(v),
            (true, "path") => path = Some(v),
            (true, "sha512") => sha = Some(v),
            (true, "releaseDate") => date = Some(v),
            (false, "url") if url.is_none() => url = Some(v),
            (false, "sha512") if url_sha.is_none() => url_sha = Some(v),
            _ => {}
        }
    }
    Some(Release { version: version?, file: path.or(url)?, sha512: sha.or(url_sha)?, release_date: date })
}

fn first_line(e: &str) -> String {
    let first = e.lines().next().unwrap_or("").trim();
    if first.chars().count() > 300 {
        format!("{}…", first.chars().take(300).collect::<String>())
    } else {
        first.to_string()
    }
}

/// Where downloaded installers wait (the folder the Electron builds used too).
fn pending_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(dirs::data_local_dir)
        .unwrap_or_else(std::env::temp_dir);
    base.join("odex-desktop-updater").join("pending")
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .user_agent(concat!("Odex/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(20))
        .build()
}

impl Updater {
    pub fn state(&self) -> UpdateState {
        self.state.lock().unwrap().clone()
    }

    fn status(&self) -> String {
        self.state.lock().unwrap().status.clone()
    }

    fn set(&self, d: &Desktop, f: impl FnOnce(&mut UpdateState)) {
        let (state, changed) = {
            let mut s = self.state.lock().unwrap();
            let before = s.status.clone();
            f(&mut s);
            (s.clone(), before != s.status)
        };
        d.hub.emit("odex:update-state", &state);
        if changed {
            // the tray offers "Restart to update" once an update is downloaded
            tray::schedule_refresh();
        }
    }

    fn unsupported(&self, reason: &str) {
        let mut s = self.state.lock().unwrap();
        s.status = "unsupported".into();
        s.reason = Some(reason.into());
    }

    /// Set up the updater. Call once at startup.
    pub fn init(&self, d: &Arc<Desktop>) {
        if !paths::is_packaged() && feed().is_none() {
            return self.unsupported("Development builds don’t update themselves.");
        }
        if let Err(why) = install_kind() {
            return self.unsupported(&why);
        }
        self.supported.store(true, Ordering::SeqCst);
        self.auto.store(d.settings.bool("autoUpdate"), Ordering::SeqCst);
        self.schedule(d);
        let d2 = d.clone();
        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(FIRST_CHECK).await;
            if d2.settings.bool("autoUpdate") {
                d2.updater.check(&d2).await;
            }
        });
    }

    /// Periodic checks while automatic updates are on.
    fn schedule(&self, d: &Arc<Desktop>) {
        let generation = self.schedule_generation.fetch_add(1, Ordering::SeqCst) + 1;
        if !self.supported.load(Ordering::SeqCst) || !d.settings.bool("autoUpdate") {
            return;
        }
        let d = d.clone();
        tauri::async_runtime::spawn(async move {
            loop {
                tokio::time::sleep(CHECK_EVERY).await;
                if d.updater.schedule_generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                d.updater.check(&d).await;
            }
        });
    }

    /// The settings changed: follow the "update automatically" switch.
    pub fn on_settings(&self, d: &Arc<Desktop>) {
        let auto = d.settings.bool("autoUpdate");
        if self.auto.swap(auto, Ordering::SeqCst) == auto || !self.supported.load(Ordering::SeqCst) {
            return;
        }
        self.schedule(d);
        if !auto {
            return;
        }
        let d = d.clone();
        tauri::async_runtime::spawn(async move {
            match d.updater.status().as_str() {
                "available" => d.updater.download(&d).await,
                "downloading" | "downloaded" => {}
                _ => {
                    d.updater.check(&d).await;
                }
            }
        });
    }

    fn fail(&self, d: &Desktop, error: String) {
        log("ERROR", &error);
        self.set(d, |s| {
            s.status = "error".into();
            s.error = Some(first_line(&error));
            s.progress = None;
            s.checked_at = Some(paths::now_ms());
        });
    }

    /// Check now. Resolves once the check is done (a download may continue in the background).
    pub async fn check(&self, d: &Arc<Desktop>) -> UpdateState {
        let busy = matches!(self.status().as_str(), "checking" | "downloading" | "downloaded");
        if !self.supported.load(Ordering::SeqCst) || busy {
            return self.state();
        }
        self.set(d, |s| {
            s.status = "checking".into();
            s.error = None;
        });
        match self.fetch_release().await {
            Ok(Some(r)) if newer(&r.version, env!("CARGO_PKG_VERSION")) => {
                log("INFO", &format!("update available: {}", r.version));
                *self.found.lock().unwrap() = Some(r.clone());
                self.set(d, |s| {
                    s.status = "available".into();
                    s.version = Some(r.version.clone());
                    s.release_date = r.release_date.clone();
                    s.release_url = release_url(&r.version);
                    s.error = None;
                    s.checked_at = Some(paths::now_ms());
                });
                if d.settings.bool("autoUpdate") {
                    let d = d.clone();
                    tauri::async_runtime::spawn(async move { d.updater.download(&d).await });
                }
            }
            Ok(_) => self.set(d, |s| {
                s.status = "not-available".into();
                s.version = None;
                s.progress = None;
                s.error = None;
                s.checked_at = Some(paths::now_ms());
            }),
            Err(e) => self.fail(d, e),
        }
        self.state()
    }

    /// `Ok(None)`: the latest release has no update information but isn't newer than this build anyway.
    async fn fetch_release(&self) -> Result<Option<Release>, String> {
        let client = client().map_err(|e| e.to_string())?;
        let name = metadata_name();
        let url = match feed() {
            Some(base) => format!("{}/{name}", base.trim_end_matches('/')),
            None => format!("{RELEASES}/latest/download/{name}"),
        };
        let resp = client.get(&url).send().await.map_err(|e| format!("Couldn’t reach the update server: {e}"))?;
        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            // A release without latest.yml. If it isn't newer than this build there is nothing to offer anyway.
            let tag = match feed() {
                Some(_) => None,
                None => match client.get(format!("{RELEASES}/latest")).send().await {
                    Ok(r) => r.url().path().rsplit_once("/tag/").map(|(_, t)| t.trim_start_matches('v').to_string()),
                    Err(_) => None,
                },
            };
            return match tag {
                Some(t) if !newer(&t, env!("CARGO_PKG_VERSION")) => Ok(None),
                t => Err(format!(
                    "The latest release{} has no update information ({name}), so it can't be installed from here. Download it from the releases page.",
                    t.map(|t| format!(" ({t})")).unwrap_or_default()
                )),
            };
        }
        if !resp.status().is_success() {
            return Err(format!("The update server answered {} for {name}", resp.status()));
        }
        let text = resp.text().await.map_err(|e| e.to_string())?;
        parse_release(&text).map(Some).ok_or_else(|| format!("{name} is not valid update information"))
    }

    /// Download the update that the last check found and verify its SHA-512.
    pub async fn download(&self, d: &Arc<Desktop>) {
        if !self.supported.load(Ordering::SeqCst) || self.status() != "available" {
            return;
        }
        let Some(release) = self.found.lock().unwrap().clone() else { return };
        self.set(d, |s| {
            s.status = "downloading".into();
            s.progress = Some(Progress { percent: 0.0, transferred: 0, total: 0, bytes_per_second: 0.0 });
        });
        match self.fetch_installer(d, &release).await {
            Ok(path) => {
                log("INFO", &format!("update {} downloaded to {}", release.version, path.display()));
                *self.installer.lock().unwrap() = Some(path);
                self.set(d, |s| {
                    s.status = "downloaded".into();
                    s.version = Some(release.version.clone());
                    s.release_url = release_url(&release.version);
                    s.progress = None;
                    s.error = None;
                });
                if !windows::any_focused(d) {
                    let body =
                        format!("Odex {} has been downloaded. Open Odex to restart and install it.", release.version);
                    notify::show(d, "Update ready", &body, None);
                }
            }
            Err(e) => self.fail(d, e),
        }
    }

    async fn fetch_installer(&self, d: &Arc<Desktop>, release: &Release) -> Result<PathBuf, String> {
        // a bare file name only: the feed never chooses where the installer lands
        let name = release.file.rsplit(['/', '\\']).next().unwrap_or("").to_string();
        if name.is_empty() || name == "." || name == ".." {
            return Err("the update information names no installer".into());
        }
        let url = match feed() {
            Some(base) => format!("{}/{}", base.trim_end_matches('/'), release.file),
            None => format!("{RELEASES}/download/v{}/{}", release.version, release.file),
        };
        let dir = pending_dir();
        tokio::fs::create_dir_all(&dir).await.map_err(|e| e.to_string())?;
        let dest = dir.join(&name);
        let part = dir.join(format!("{name}.part"));
        let client = client().map_err(|e| e.to_string())?;
        let mut resp = client.get(&url).send().await.map_err(|e| format!("Couldn’t download the update: {e}"))?;
        if !resp.status().is_success() {
            return Err(format!("Couldn’t download the update: the server answered {}", resp.status()));
        }
        let total = resp.content_length().unwrap_or(0);
        let mut file = tokio::fs::File::create(&part).await.map_err(|e| e.to_string())?;
        let mut hasher = Sha512::new();
        let (mut transferred, started, mut last_emit) = (0u64, Instant::now(), Instant::now());
        loop {
            let chunk = match resp.chunk().await {
                Ok(Some(c)) => c,
                Ok(None) => break,
                Err(e) => {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(format!("Couldn’t download the update: {e}"));
                }
            };
            hasher.update(&chunk);
            tokio::io::AsyncWriteExt::write_all(&mut file, &chunk).await.map_err(|e| e.to_string())?;
            transferred += chunk.len() as u64;
            if last_emit.elapsed() >= Duration::from_millis(150) {
                last_emit = Instant::now();
                let secs = started.elapsed().as_secs_f64().max(0.001);
                self.set(d, |s| {
                    s.progress = Some(Progress {
                        percent: if total > 0 { transferred as f64 * 100.0 / total as f64 } else { 0.0 },
                        transferred,
                        total,
                        bytes_per_second: transferred as f64 / secs,
                    });
                });
            }
        }
        tokio::io::AsyncWriteExt::flush(&mut file).await.map_err(|e| e.to_string())?;
        drop(file);
        let actual = base64::engine::general_purpose::STANDARD.encode(hasher.finalize());
        if actual != release.sha512 {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(format!("sha512 checksum mismatch, expected {}, got {actual}", release.sha512));
        }
        let _ = tokio::fs::remove_file(&dest).await;
        tokio::fs::rename(&part, &dest).await.map_err(|e| e.to_string())?;
        Ok(dest)
    }
}

/// Quit and run the downloaded installer, which starts the new version.
pub fn install(d: &Arc<Desktop>) {
    if d.updater.status() != "downloaded" {
        return;
    }
    let Some(installer) = d.updater.installer.lock().unwrap().clone() else { return };
    if !installer.is_file() {
        return d.updater.fail(d, "The downloaded update is gone; check for updates again.".into());
    }
    log("INFO", &format!("installing {}", installer.display()));
    let started = match install_kind() {
        // Silent: the installer reuses the current install folder and options. /R: start Odex afterwards.
        Ok(InstallKind::Nsis) => std::process::Command::new(&installer)
            .args(["/S", "/R", "/UPDATE"])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Couldn’t start the installer: {e}")),
        // The running AppImage is replaced in place and started again.
        Ok(InstallKind::AppImage(target)) => replace_file(&installer, &target)
            .map_err(|e| format!("Couldn’t replace {}: {e}", target.display()))
            .and_then(|()| {
                std::process::Command::new(&target)
                    .spawn()
                    .map(|_| ())
                    .map_err(|e| format!("The update is installed, but Odex couldn’t be started again: {e}"))
            }),
        // The disk image opens in Finder; dragging Odex to Applications finishes the update.
        Ok(InstallKind::DiskImage) => std::process::Command::new("open")
            .arg(&installer)
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Couldn’t open the downloaded update: {e}")),
        Err(why) => Err(why),
    };
    match started {
        Ok(()) => windows::quit(d),
        Err(e) => d.updater.fail(d, e),
    }
}

/// How this build installs an update it downloaded.
#[derive(Debug, Clone, PartialEq, Eq)]
enum InstallKind {
    /// Windows: run the NSIS installer silently.
    Nsis,
    /// Linux: swap the AppImage this process was started from.
    AppImage(PathBuf),
    /// macOS: open the downloaded disk image for the user.
    DiskImage,
}

/// The way this build updates itself, or why it cannot.
fn install_kind() -> Result<InstallKind, String> {
    if cfg!(windows) {
        Ok(InstallKind::Nsis)
    } else if cfg!(target_os = "macos") {
        Ok(InstallKind::DiskImage)
    } else {
        appimage_target(std::env::var_os("APPIMAGE").map(PathBuf::from))
    }
}

/// The AppImage to replace: the file the AppImage runtime names in `APPIMAGE`, when its folder
/// can be written to. Other Linux packages (deb, rpm, a distro's own) are updated by their
/// package manager.
fn appimage_target(appimage: Option<PathBuf>) -> Result<InstallKind, String> {
    const ELSEWHERE: &str = "Download new versions from the releases page.";
    let Some(path) = appimage.filter(|p| p.is_file()) else {
        return Err(format!("Only the AppImage can update itself. {ELSEWHERE}"));
    };
    let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
    // the new file is written beside the old one and renamed over it
    let probe = folder.join(format!(".odex-update-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            Ok(InstallKind::AppImage(path))
        }
        Err(_) => {
            Err(format!("Odex can’t write to {}, so it can’t update itself there. {ELSEWHERE}", folder.display()))
        }
    }
}

/// Put `new` in the place of `target`: copied next to it (the download may be on another
/// file system), made executable, then renamed over it, so `target` is always a whole file.
/// A program running from the old file keeps running: the old file lives until it exits.
fn replace_file(new: &Path, target: &Path) -> std::io::Result<()> {
    let staged = target.with_extension("update");
    std::fs::copy(new, &staged)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&staged, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&staged, target).inspect_err(|_| {
        let _ = std::fs::remove_file(&staged);
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_appimage_is_replaced_in_place() {
        let dir = std::env::temp_dir().join(format!("odex-appimage-{}-{}", std::process::id(), paths::now_ms()));
        std::fs::create_dir_all(dir.join("downloads")).unwrap();
        let target = dir.join("Odex.AppImage");
        std::fs::write(&target, "old build").unwrap();
        let new = dir.join("downloads").join("Odex-0.3.0.AppImage");
        std::fs::write(&new, "new build").unwrap();

        // the AppImage this process "runs from" is the one to replace
        assert_eq!(appimage_target(Some(target.clone())), Ok(InstallKind::AppImage(target.clone())));
        assert!(std::fs::read_dir(&dir).unwrap().count() == 2, "the write probe is cleaned up");
        // not an AppImage (no APPIMAGE, or it names nothing): updates come from elsewhere
        for none in [None, Some(dir.join("gone.AppImage"))] {
            let why = appimage_target(none).unwrap_err();
            assert!(why.contains("Only the AppImage can update itself"), "{why}");
        }

        replace_file(&new, &target).unwrap();
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new build");
        assert!(new.is_file(), "the download is left for the cache to clean up");
        assert!(!dir.join("Odex.update").exists(), "nothing staged is left behind");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        }
        // a download that is gone leaves the installed file alone
        assert!(replace_file(&dir.join("downloads").join("missing"), &target).is_err());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "new build");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn compares_versions() {
        assert!(newer("0.2.0", "0.1.9"));
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("0.1.2", "0.1.2"));
        assert!(!newer("0.1.2-beta.1", "0.1.2"));
        assert!(!newer("0.1", "0.1.0"));
    }

    #[test]
    fn parses_latest_yml() {
        let yml = "version: 99.0.0\nfiles:\n  - url: Odex-Setup-99.0.0-x64.exe\n    sha512: AAA=\n    size: 524288\npath: Odex-Setup-99.0.0-x64.exe\nsha512: BBB=\nreleaseDate: '2026-10-01T00:00:00.000Z'\n";
        assert_eq!(
            parse_release(yml).unwrap(),
            Release {
                version: "99.0.0".into(),
                file: "Odex-Setup-99.0.0-x64.exe".into(),
                sha512: "BBB=".into(),
                release_date: Some("2026-10-01T00:00:00.000Z".into()),
            }
        );
        // only the files list
        let r = parse_release("version: 1.2.3\nfiles:\n  - url: a.exe\n    sha512: CCC=\n").unwrap();
        assert_eq!((r.file.as_str(), r.sha512.as_str()), ("a.exe", "CCC="));
        assert!(parse_release("nothing: here\n").is_none());
    }
}
