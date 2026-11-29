//! File access for the Files panel and editor: reads, writes, listings, stat
//! and change watchers (ref-counted per window).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine as _;
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::Serialize;
use serde_json::{json, Value};

use crate::paths;

const MAX_NAMES: usize = 500;

fn media_mime(path: &Path) -> Option<&'static str> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    Some(match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// Read a path for the UI: a directory listing, an image/PDF as a data URL, or text.
pub fn read(p: &str, max_bytes: u64) -> std::io::Result<Value> {
    let path = Path::new(p);
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        let entries: Vec<Value> = std::fs::read_dir(path)?
            .flatten()
            .map(|e| {
                let dir = e.file_type().map(|t| t.is_dir()).unwrap_or(false);
                json!({ "name": e.file_name().to_string_lossy(), "dir": dir })
            })
            .collect();
        return Ok(json!({ "kind": "dir", "entries": entries }));
    }
    let size = meta.len();
    if let Some(mime) = media_mime(path) {
        if size > 30 * 1024 * 1024 {
            return Ok(json!({ "kind": "binary", "size": size }));
        }
        let b = std::fs::read(path)?;
        let data = base64::engine::general_purpose::STANDARD.encode(b);
        return Ok(
            json!({ "kind": "media", "mime": mime, "dataUrl": format!("data:{mime};base64,{data}"), "size": size }),
        );
    }
    if size > max_bytes {
        return Ok(json!({ "kind": "tooLarge", "size": size }));
    }
    let buf = std::fs::read(path)?;
    if buf[..buf.len().min(8000)].contains(&0) {
        return Ok(json!({ "kind": "binary", "size": size }));
    }
    let text = match String::from_utf8(buf) {
        Ok(s) => s,
        Err(e) => String::from_utf8_lossy(e.as_bytes()).into_owned(),
    };
    Ok(json!({ "kind": "text", "text": text, "size": size, "mtime": paths::mtime_ms(&meta) }))
}

/// Write a text file; returns its new modification time (ms).
pub fn write(p: &str, text: &str) -> std::io::Result<f64> {
    std::fs::write(p, text)?;
    Ok(paths::mtime_ms(&std::fs::metadata(p)?))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DirEntry {
    name: String,
    path: String,
    is_dir: bool,
    is_symlink: bool,
    size: u64,
    mtime: f64,
}

/// Every entry of `dir` (nothing is filtered: the UI decides what to hide).
pub fn list_dir(dir: &str) -> std::io::Result<Vec<DirEntry>> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir)?.flatten() {
        let full = e.path();
        let ft = e.file_type().ok();
        let mut entry = DirEntry {
            name: e.file_name().to_string_lossy().to_string(),
            path: full.to_string_lossy().to_string(),
            is_dir: ft.map(|t| t.is_dir()).unwrap_or(false),
            is_symlink: ft.map(|t| t.is_symlink()).unwrap_or(false),
            size: 0,
            mtime: 0.0,
        };
        // follows symlinks; a broken link or locked system file keeps the dirent info
        if let Ok(st) = std::fs::metadata(&full) {
            entry.is_dir = st.is_dir();
            entry.size = st.len();
            entry.mtime = paths::mtime_ms(&st);
        }
        out.push(entry);
    }
    Ok(out)
}

/// `std::fs::canonicalize` without the `\\?\` prefix Windows adds.
fn real_path(p: &Path) -> String {
    let c = std::fs::canonicalize(p)
        .map(|c| c.to_string_lossy().to_string())
        .unwrap_or_else(|_| p.to_string_lossy().to_string());
    if let Some(unc) = c.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = c.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        c
    }
}

pub fn stat_path(p: &str) -> Value {
    match std::fs::metadata(p) {
        // `real`: the canonical path (symlinks and Windows short names resolved)
        Ok(st) => {
            json!({ "exists": true, "isDir": st.is_dir(), "size": st.len(), "mtime": paths::mtime_ms(&st), "real": real_path(Path::new(p)) })
        }
        Err(_) => json!({ "exists": false, "isDir": false, "size": 0, "mtime": 0, "real": p }),
    }
}

// -------------------------------------------------------------------- watchers

#[derive(Default)]
struct Pending {
    names: HashSet<String>,
    all: bool,
    scheduled: bool,
}

enum Handle {
    Dir(#[allow(dead_code)] RecommendedWatcher),
    File,
    None,
}

struct Watch {
    kind: Option<&'static str>,
    refs: usize,
    handle: Handle,
    pending: Arc<Mutex<Pending>>,
    ignore: Arc<HashSet<String>>,
    /// Polled files: (size, mtime, exists).
    last: Option<(u64, f64, bool)>,
}

#[derive(Default)]
pub struct Watchers {
    /// window label → watched path → watch
    by_owner: Arc<Mutex<HashMap<String, HashMap<String, Watch>>>>,
    poller: Mutex<bool>,
}

/// `path.resolve`: absolute, without a trailing separator.
fn watch_key(p: &str) -> String {
    let abs = paths::absolute(p).to_string_lossy().to_string();
    let trimmed = abs.trim_end_matches(['\\', '/']);
    // keep roots like `C:\` and `/`
    if trimmed.is_empty() || trimmed.ends_with(':') {
        abs
    } else {
        trimmed.to_string()
    }
}

/// Batch events: flush 150 ms after the first one (no reset, so steady churn still flushes).
fn schedule(owner: &str, key: &str, pending: &Arc<Mutex<Pending>>) {
    {
        let mut p = pending.lock().unwrap();
        if p.scheduled {
            return;
        }
        p.scheduled = true;
    }
    let (owner, key, pending) = (owner.to_string(), key.to_string(), pending.clone());
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        let (names, all) = {
            let mut p = pending.lock().unwrap();
            p.scheduled = false;
            let all = std::mem::take(&mut p.all);
            let names: Vec<String> = p.names.drain().collect();
            (if all { Vec::new() } else { names }, all)
        };
        if let Some(d) = crate::try_desktop() {
            d.hub.emit_to(&owner, "odex:fs-changed", &json!({ "path": key, "names": names, "all": all }));
        }
    });
}

fn file_signature(key: &str) -> (u64, f64, bool) {
    match std::fs::metadata(key) {
        Ok(m) => (m.len(), paths::mtime_ms(&m), true),
        Err(_) => (0, 0.0, false),
    }
}

impl Watchers {
    fn arm(&self, owner: &str, key: &str, w: &mut Watch) {
        let Ok(meta) = std::fs::metadata(key) else { return };
        if !meta.is_dir() {
            // Files are polled (stat only): no handle is held, so the agent can still
            // rename or delete folders on Windows, and atomic replaces are seen.
            w.kind = Some("file");
            w.handle = Handle::File;
            w.last = Some(file_signature(key));
            self.ensure_poller();
            return;
        }
        // One recursive watcher per root where the OS supports it natively (a single
        // handle on the root keeps sub-folders renameable on Windows); flat elsewhere.
        let recursive = cfg!(any(windows, target_os = "macos"));
        let root = PathBuf::from(key);
        let (owner_s, key_s) = (owner.to_string(), key.to_string());
        let (pending, ignore) = (w.pending.clone(), w.ignore.clone());
        let by_owner = self.by_owner.clone();
        let handler = move |res: notify::Result<notify::Event>| match res {
            Ok(ev) => {
                let mut touched = false;
                let mut p = pending.lock().unwrap();
                for path in &ev.paths {
                    let rel = path.strip_prefix(&root).map(|r| r.to_string_lossy().to_string()).unwrap_or_default();
                    if !rel.is_empty() && rel.split(['\\', '/']).any(|seg| ignore.contains(seg)) {
                        continue;
                    }
                    if rel.is_empty() || p.names.len() >= MAX_NAMES {
                        p.all = true;
                    } else {
                        p.names.insert(rel);
                    }
                    touched = true;
                }
                if ev.paths.is_empty() {
                    p.all = true;
                    touched = true;
                }
                drop(p);
                if touched {
                    schedule(&owner_s, &key_s, &pending);
                }
            }
            Err(_) => {
                // the watcher broke (e.g. the folder was removed): drop it and tell the UI to re-read
                if let Some(w) = by_owner.lock().unwrap().get_mut(&owner_s).and_then(|m| m.get_mut(&key_s)) {
                    w.handle = Handle::None;
                    w.kind = None;
                }
                if let Some(d) = crate::try_desktop() {
                    d.hub.emit_to(&owner_s, "odex:fs-changed", &json!({ "path": key_s, "names": [], "all": true }));
                }
            }
        };
        let Ok(mut watcher) = notify::recommended_watcher(handler) else { return };
        let mode = if recursive { RecursiveMode::Recursive } else { RecursiveMode::NonRecursive };
        if watcher.watch(Path::new(key), mode).is_ok() {
            w.kind = Some(if recursive { "recursive" } else { "flat" });
            w.handle = Handle::Dir(watcher);
        }
    }

    fn ensure_poller(&self) {
        let mut started = self.poller.lock().unwrap();
        if *started {
            return;
        }
        *started = true;
        let by_owner = self.by_owner.clone();
        let _ = std::thread::Builder::new().name("odex-file-poll".into()).spawn(move || loop {
            std::thread::sleep(Duration::from_millis(1000));
            let mut changed: Vec<(String, String, Arc<Mutex<Pending>>)> = Vec::new();
            {
                let mut owners = by_owner.lock().unwrap();
                for (owner, map) in owners.iter_mut() {
                    for (key, w) in map.iter_mut() {
                        if !matches!(w.handle, Handle::File) {
                            continue;
                        }
                        let now = file_signature(key);
                        if w.last != Some(now) {
                            w.last = Some(now);
                            changed.push((owner.clone(), key.clone(), w.pending.clone()));
                        }
                    }
                }
            }
            for (owner, key, pending) in changed {
                schedule(&owner, &key, &pending);
            }
        });
    }

    /// Watch a file or directory for a window; changes arrive as `odex:fs-changed`
    /// `{path, names (relative to path), all}`. Path segments in `ignore` (e.g.
    /// node_modules, target) are skipped. Returns how the path is watched.
    pub fn watch(&self, owner: &str, p: &str, ignore: Vec<String>) -> Option<&'static str> {
        let key = watch_key(p);
        let mut owners = self.by_owner.lock().unwrap();
        let map = owners.entry(owner.to_string()).or_default();
        if let Some(cur) = map.get_mut(&key) {
            cur.refs += 1;
            if cur.kind.is_none() {
                let mut w = map.remove(&key).unwrap();
                drop(owners);
                self.arm(owner, &key, &mut w);
                let kind = w.kind;
                self.by_owner.lock().unwrap().entry(owner.to_string()).or_default().insert(key, w);
                return kind;
            }
            return cur.kind;
        }
        drop(owners);
        let mut set: HashSet<String> = ignore.into_iter().collect();
        set.insert(".git".into());
        let mut w = Watch {
            kind: None,
            refs: 1,
            handle: Handle::None,
            pending: Arc::default(),
            ignore: Arc::new(set),
            last: None,
        };
        self.arm(owner, &key, &mut w);
        let kind = w.kind;
        self.by_owner.lock().unwrap().entry(owner.to_string()).or_default().insert(key, w);
        kind
    }

    pub fn unwatch(&self, owner: &str, p: &str) {
        let key = watch_key(p);
        let mut owners = self.by_owner.lock().unwrap();
        let Some(map) = owners.get_mut(owner) else { return };
        let Some(w) = map.get_mut(&key) else { return };
        w.refs = w.refs.saturating_sub(1);
        if w.refs == 0 {
            map.remove(&key);
        }
    }

    /// A window closed: drop everything it watched.
    pub fn drop_owner(&self, owner: &str) {
        self.by_owner.lock().unwrap().remove(owner);
    }
}
