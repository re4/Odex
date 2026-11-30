//! The in-app browser.
//!
//! Tabs are child webviews in their own profile (separate from the app and
//! from the user's browser). The agent drives tabs over CDP (WebView2's
//! DevTools protocol bridge) via `browser/execute` requests from the engine;
//! users browse, annotate and inspect them.
//!
//! The UI reports where the browser panel is (`set_bounds`, CSS pixels) and
//! which tab it shows (`show_tab`). A window's active tab sits over the panel
//! while the panel is visible and nothing overlays it; every other tab is
//! parked: hidden if only the user browses it, kept rendering off-screen if an
//! agent works in it (so pages lay out and can still be captured).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tauri::webview::{NewWindowResponse, PageLoadEvent, WebviewBuilder};
use tauri::{LogicalPosition, LogicalSize, Manager, Webview, WebviewUrl};

use crate::{paths, windows, Desktop};

/// A tab counts as "agent active" this long after its last agent command.
const AGENT_ACTIVE_MS: u64 = 4000;
/// Size given to tabs that have never been shown, so pages lay out for the agent.
const DEFAULT_SIZE: (f64, f64) = (1280.0, 800.0);
/// Where parked tabs that must keep rendering sit (clipped away by their window).
const OFFSCREEN: f64 = -20000.0;
const MAX_EVENTS: usize = 800;
const MAX_HISTORY: usize = 5000;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    pub title: String,
    pub at: u64,
}

/// CDP events buffered for the engine (`events` action).
pub type EventQueue = Arc<Mutex<VecDeque<Value>>>;

struct Tab {
    id: String,
    webview: Webview,
    thread_id: Option<String>,
    /// The window whose panel shows this tab (`None` while parked).
    window: Option<String>,
    /// The window the webview currently lives in.
    host: String,
    agent_at: u64,
    crashed: bool,
    url: String,
    title: String,
    loading: bool,
    can_go_back: bool,
    can_go_forward: bool,
    navigations: u32,
    events: EventQueue,
    /// CDP domains are enabled and events are being collected.
    attached: bool,
    listening: bool,
    hidden: bool,
}

impl Tab {
    /// Whether an agent thread opened this tab. Tabs the user opened belong to no thread.
    fn belongs_to(&self, thread_id: &str) -> bool {
        !thread_id.is_empty() && self.thread_id.as_deref() == Some(thread_id)
    }
}

#[derive(Default)]
struct Inner {
    tabs: HashMap<String, Tab>,
    order: Vec<String>,
    active_by_window: HashMap<String, String>,
    /// Panel rectangle per window in logical pixels (`None` = hidden).
    bounds_by_window: HashMap<String, Option<Rect>>,
    visible_by_window: HashSet<String>,
    agent_tab_by_thread: HashMap<String, String>,
}

#[derive(Default)]
struct History {
    loaded: bool,
    entries: Vec<HistoryEntry>,
    dirty: bool,
    save_scheduled: bool,
}

#[derive(Default)]
pub struct Browser {
    inner: Mutex<Inner>,
    history: Mutex<History>,
    counter: AtomicU32,
    killed: AtomicBool,
    agent_timer: AtomicBool,
}

fn label_for(id: &str) -> String {
    format!("browser-{id}")
}

// ------------------------------------------------------------------- input

static RE_PORT: Lazy<Regex> = Lazy::new(|| Regex::new(r"^:?\d{2,5}([/?#].*)?$").unwrap());
static RE_LOCAL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(
        r"(?i)^(localhost|[\w-]+\.localhost|0\.0\.0\.0|\[[0-9a-f:]+\]|(\d{1,3}\.){3}\d{1,3})(:\d{1,5})?([/?#].*)?$",
    )
    .unwrap()
});
static RE_KNOWN_SCHEME: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^(https?|file|about|data|view-source|blob):").unwrap());
static RE_ANY_SCHEME: Lazy<Regex> = Lazy::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").unwrap());
static RE_DOMAIN: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?i)^[\w-]+(\.[\w-]+)*\.[a-z]{2,}(:\d{1,5})?([/?#].*)?$").unwrap());

/// Turn what the user typed into a URL: `3000` / `:3000` → localhost, loopback
/// and LAN hosts → http, `example.com` → https, anything else → a web search.
pub fn normalize_url(raw: &str) -> String {
    let u = raw.trim();
    if u.is_empty() {
        return "about:blank".into();
    }
    if RE_PORT.is_match(u) {
        return format!("http://localhost{}{u}", if u.starts_with(':') { "" } else { ":" });
    }
    if RE_LOCAL.is_match(u) {
        return format!("http://{u}");
    }
    if RE_KNOWN_SCHEME.is_match(u) || RE_ANY_SCHEME.is_match(u) {
        return u.to_string();
    }
    if !u.chars().any(char::is_whitespace) && RE_DOMAIN.is_match(u) {
        return format!("https://{u}");
    }
    let q: String = url::form_urlencoded::byte_serialize(u.as_bytes()).collect();
    format!("https://duckduckgo.com/?q={}", q.replace('+', "%20"))
}

/// Pages a tab may load: the web, never the app's own origin or its private schemes.
fn tab_may_load(url: &tauri::Url) -> bool {
    match url.scheme() {
        "http" | "https" => {
            let host = url.host_str().unwrap_or("");
            !(host == "tauri.localhost" || host == "ipc.localhost" || host.starts_with("odex-preview."))
        }
        "about" | "data" | "blob" | "file" | "view-source" => true,
        _ => false,
    }
}

fn parse_url(url: &str) -> tauri::Url {
    normalize_url(url).parse().unwrap_or_else(|_| "about:blank".parse().unwrap())
}

// -------------------------------------------------------------------- history

fn history_file() -> std::path::PathBuf {
    paths::odex_home().join("browser-history.json")
}

impl Browser {
    fn with_history<T>(&self, f: impl FnOnce(&mut History) -> T) -> T {
        let mut h = self.history.lock().unwrap();
        if !h.loaded {
            h.loaded = true;
            h.entries = std::fs::read_to_string(history_file())
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or_default();
        }
        f(&mut h)
    }

    /// Write the history soon (navigations come in bursts; the file is rewritten at most every 2 s).
    fn schedule_history_save(&self) {
        let schedule = self.with_history(|h| {
            h.dirty = true;
            !std::mem::replace(&mut h.save_scheduled, true)
        });
        if schedule {
            tauri::async_runtime::spawn(async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                if let Some(d) = crate::try_desktop() {
                    d.browser.flush_history();
                }
            });
        }
    }

    /// Save unsaved history now (also called when the app exits).
    pub fn flush_history(&self) {
        let text = self.with_history(|h| {
            h.save_scheduled = false;
            if !std::mem::take(&mut h.dirty) {
                return None;
            }
            serde_json::to_string(&h.entries).ok()
        });
        if let Some(t) = text {
            let _ = paths::write_atomic(&history_file(), t.as_bytes());
        }
    }

    pub fn read_history(&self) -> Vec<HistoryEntry> {
        self.with_history(|h| h.entries.clone())
    }

    fn push_history(&self, url: &str, title: &str) {
        if url.is_empty() || ["about:", "devtools:", "data:"].iter().any(|p| url.starts_with(p)) {
            return;
        }
        self.with_history(|h| {
            h.entries.push(HistoryEntry { url: url.to_string(), title: title.to_string(), at: paths::now_ms() });
            if h.entries.len() > MAX_HISTORY {
                let extra = h.entries.len() - MAX_HISTORY;
                h.entries.drain(..extra);
            }
        });
        self.schedule_history_save();
    }

    /// Update the title of the latest entry for `url` (titles arrive after navigation).
    fn title_history(&self, url: &str, title: &str) {
        if title.is_empty() || url.is_empty() {
            return;
        }
        let changed = self.with_history(|h| {
            let n = h.entries.len();
            for e in h.entries[n.saturating_sub(20)..].iter_mut().rev() {
                if e.url == url {
                    if e.title == title {
                        return false;
                    }
                    e.title = title.to_string();
                    return true;
                }
            }
            false
        });
        if changed {
            self.schedule_history_save();
        }
    }

    /// Clear all history, or only entries visited at or after `since_ms`.
    pub fn clear_history(&self, since_ms: Option<u64>) {
        self.with_history(|h| match since_ms.filter(|s| *s > 0) {
            Some(since) => h.entries.retain(|e| e.at < since),
            None => h.entries.clear(),
        });
        self.with_history(|h| h.dirty = true);
        self.flush_history();
    }

    /// Cookies, storage and cache of the browser profile.
    pub async fn clear_browsing_data(&self) -> Result<(), String> {
        let any = self.inner.lock().unwrap().tabs.values().next().map(|t| t.webview.clone());
        match any {
            Some(w) => w.clear_all_browsing_data().map_err(|e| e.to_string()),
            None => {
                // no tab holds the profile open: remove it from disk
                let dir = profile_dir();
                for _ in 0..10 {
                    if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                        return Ok(());
                    }
                    tokio::time::sleep(Duration::from_millis(300)).await;
                }
                Err("the browser profile is still in use; try again in a moment".into())
            }
        }
    }
}

/// The browser's own webview profile.
fn profile_dir() -> std::path::PathBuf {
    paths::app_data_dir().join("browser")
}

// ----------------------------------------------------------------------- tabs

fn tab_info(inner: &Inner, t: &Tab) -> Value {
    let active = t.window.as_ref().is_some_and(|w| inner.active_by_window.get(w) == Some(&t.id));
    let agent_active = t.thread_id.is_some() && paths::now_ms().saturating_sub(t.agent_at) < AGENT_ACTIVE_MS;
    json!({
        "id": t.id,
        "url": t.url,
        "title": if t.title.is_empty() { &t.url } else { &t.title },
        "active": active,
        "threadId": t.thread_id,
        "agentActive": agent_active,
        "loading": t.loading,
        "crashed": t.crashed,
        "canGoBack": t.can_go_back,
        "canGoForward": t.can_go_forward,
    })
}

impl Browser {
    /// `BrowserState` for one window (tabs are shared; active tab and placement are per window).
    pub fn state(&self, window: Option<&str>) -> Value {
        let inner = self.inner.lock().unwrap();
        let tabs: Vec<Value> =
            inner.order.iter().filter_map(|id| inner.tabs.get(id)).map(|t| tab_info(&inner, t)).collect();
        let visible = window.is_some_and(|w| inner.visible_by_window.contains(w));
        json!({
            "tabs": tabs,
            "activeId": window.and_then(|w| inner.active_by_window.get(w)),
            // the active tab's view is on screen in this window
            "visible": visible,
            "bounds": if visible { window.and_then(|w| inner.bounds_by_window.get(w).copied().flatten()) } else { None },
        })
    }

    pub fn broadcast_state(&self, d: &Desktop) {
        for w in windows::app_windows(d) {
            d.hub.emit_to(w.label(), "odex:browser-state", &self.state(Some(w.label())));
        }
    }

    /// Take a tab off screen. Agent tabs keep rendering; others are hidden to save CPU.
    fn park(inner: &mut Inner, id: &str) {
        let keep_rendering = inner.agent_tab_by_thread.values().any(|t| t == id);
        let Some(t) = inner.tabs.get_mut(id) else { return };
        if keep_rendering || t.thread_id.is_some() {
            if t.hidden {
                let _ = t.webview.show();
                t.hidden = false;
            }
            let _ = t.webview.set_position(LogicalPosition::new(OFFSCREEN, OFFSCREEN));
        } else if !t.hidden {
            let _ = t.webview.hide();
            t.hidden = true;
        }
    }

    /// Put the window's active tab over the panel if the panel has room for it, else park it.
    fn place(&self, d: &Desktop, inner: &mut Inner, window: &str) {
        let id = inner.active_by_window.get(window).cloned();
        let bounds = inner.bounds_by_window.get(window).copied().flatten().filter(|b| b.width > 0.0 && b.height > 0.0);
        let (Some(id), Some(b)) = (id.clone(), bounds) else {
            if let Some(id) = id {
                let was_visible = inner.visible_by_window.contains(window);
                Self::park(inner, &id);
                if was_visible {
                    focus_ui(d, window);
                }
            }
            inner.visible_by_window.remove(window);
            return;
        };
        // `show_tab` moved the webview into this window already
        let Some(t) = inner.tabs.get_mut(&id).filter(|t| t.host == window) else {
            inner.visible_by_window.remove(window);
            return;
        };
        let _ = t.webview.set_bounds(tauri::Rect {
            position: LogicalPosition::new(b.x, b.y).into(),
            size: LogicalSize::new(b.width, b.height).into(),
        });
        if t.hidden {
            let _ = t.webview.show();
            t.hidden = false;
        }
        inner.visible_by_window.insert(window.to_string());
    }

    /// Open a tab. Must not run on the main thread (creating a webview waits for it).
    pub fn create_tab(
        &self,
        d: &Arc<Desktop>,
        url: &str,
        thread_id: Option<String>,
        window: Option<&str>,
    ) -> Result<String, String> {
        let host = window
            .map(String::from)
            .filter(|w| d.app.get_window(w).is_some())
            .or_else(|| {
                windows::app_windows(d).iter().find(|w| w.is_focused().unwrap_or(false)).map(|w| w.label().to_string())
            })
            .or_else(|| d.app.get_window(windows::MAIN).map(|_| windows::MAIN.to_string()))
            .or_else(|| windows::app_windows(d).first().map(|w| w.label().to_string()))
            .ok_or("no window to open a browser tab in")?;
        let host_window = d.app.get_window(&host).ok_or("no window to open a browser tab in")?;
        let id = format!("b{}", self.counter.fetch_add(1, Ordering::SeqCst) + 1);
        let target =
            if url.is_empty() || url == "about:blank" { "about:blank".parse().unwrap() } else { parse_url(url) };
        // give never-shown tabs a real viewport so the agent can lay out and click
        let size = self
            .inner
            .lock()
            .unwrap()
            .bounds_by_window
            .get(&host)
            .copied()
            .flatten()
            .map(|b| (b.width, b.height))
            .unwrap_or(DEFAULT_SIZE);
        let events: EventQueue = Arc::default();

        let (nav_id, load_id, title_id, new_id, perm_tab) =
            (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
        let mut builder = WebviewBuilder::new(label_for(&id), WebviewUrl::External(target.clone()))
            .data_directory(profile_dir())
            .additional_browser_args(platform::BROWSER_ARGS)
            .devtools(true)
            .general_autofill_enabled(false)
            .on_navigation(move |u| {
                let _ = &nav_id;
                tab_may_load(u)
            })
            .on_page_load(move |_w, payload| {
                let Some(d) = crate::try_desktop() else { return };
                d.browser.on_page_load(
                    &d,
                    &load_id,
                    payload.url().as_str(),
                    payload.event() == PageLoadEvent::Finished,
                );
            })
            .on_document_title_changed(move |_w, title| {
                let Some(d) = crate::try_desktop() else { return };
                d.browser.on_title(&d, &title_id, &title);
            })
            .on_new_window(move |u, _features| {
                // links that want a new window open as a new tab next to this one
                let (parent, url) = (new_id.clone(), u.to_string());
                tauri::async_runtime::spawn_blocking(move || {
                    let Some(d) = crate::try_desktop() else { return };
                    let (thread, window) = {
                        let inner = d.browser.inner.lock().unwrap();
                        inner.tabs.get(&parent).map(|t| (t.thread_id.clone(), t.window.clone())).unwrap_or((None, None))
                    };
                    if let Ok(id) = d.browser.create_tab(&d, &url, thread, window.as_deref()) {
                        if let Some(w) = window {
                            d.browser.show_tab(&d, &w, Some(&id));
                        }
                    }
                });
                NewWindowResponse::Deny
            })
            // deny permission prompts (camera, geolocation, …) by default
            .on_permission_request(move |_w, _kind| {
                let _ = &perm_tab;
                tauri::webview::PermissionResponse::Deny
            });
        #[cfg(not(windows))]
        {
            builder = builder.on_download(|_w, event| {
                // the save dialog is the approval: nothing downloads unless the user picks a location
                if let tauri::webview::DownloadEvent::Requested { url, destination } = event {
                    let name = destination
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "download".into());
                    let host = url.host_str().unwrap_or(url.as_str()).to_string();
                    match rfd::FileDialog::new()
                        .set_title(format!("Download {name} from {host}?"))
                        .set_directory(paths::downloads_dir())
                        .set_file_name(name)
                        .save_file()
                    {
                        Some(path) => *destination = path,
                        None => return false,
                    }
                }
                true
            });
        }
        #[cfg(windows)]
        {
            builder = builder.zoom_hotkeys_enabled(true);
        }
        let webview = host_window
            .add_child(builder, LogicalPosition::new(OFFSCREEN, OFFSCREEN), LogicalSize::new(size.0, size.1))
            .map_err(|e| e.to_string())?;
        platform::attach(&webview, &id);
        let tab = Tab {
            id: id.clone(),
            webview,
            thread_id,
            window: None,
            host: host.clone(),
            agent_at: 0,
            crashed: false,
            url: target.to_string(),
            title: String::new(),
            loading: target.as_str() != "about:blank",
            can_go_back: false,
            can_go_forward: false,
            navigations: 0,
            events,
            attached: false,
            listening: false,
            hidden: false,
        };
        {
            let mut inner = self.inner.lock().unwrap();
            inner.tabs.insert(id.clone(), tab);
            inner.order.push(id.clone());
            Self::park(&mut inner, &id);
        }
        if window.is_some() {
            self.show_tab(d, &host, Some(&id));
        } else {
            self.broadcast_state(d);
        }
        Ok(id)
    }

    /// The window whose panel shows a tab.
    pub fn window_of(&self, id: &str) -> Option<String> {
        self.inner.lock().unwrap().tabs.get(id).and_then(|t| t.window.clone())
    }

    /// Show a tab in a window's browser panel (`None` shows no tab).
    pub fn show_tab(&self, d: &Desktop, window: &str, id: Option<&str>) {
        // Move the webview into this window first. Reparenting waits for the UI
        // thread, so it happens before the state lock is taken.
        if let Some(id) = id {
            let moving =
                self.inner.lock().unwrap().tabs.get(id).filter(|t| t.host != window).map(|t| t.webview.clone());
            if let (Some(webview), Some(target)) = (moving, d.app.get_window(window)) {
                if webview.reparent(&target).is_ok() {
                    if let Some(t) = self.inner.lock().unwrap().tabs.get_mut(id) {
                        t.host = window.to_string();
                    }
                }
            }
        }
        {
            let mut inner = self.inner.lock().unwrap();
            let prev = inner.active_by_window.get(window).cloned();
            if let Some(prev) = prev.filter(|p| Some(p.as_str()) != id) {
                Self::park(&mut inner, &prev);
                if let Some(pt) = inner.tabs.get_mut(&prev) {
                    if pt.window.as_deref() == Some(window) {
                        pt.window = None;
                    }
                }
            }
            match id {
                None => {
                    if inner.visible_by_window.remove(window) {
                        focus_ui(d, window);
                    }
                    inner.active_by_window.remove(window);
                }
                Some(id) => {
                    let Some(current) = inner.tabs.get(id).map(|t| t.window.clone()) else { return };
                    // move it out of another window if needed
                    if let Some(other) = current.filter(|w| w != window) {
                        inner.visible_by_window.remove(&other);
                        inner.active_by_window.remove(&other);
                    }
                    if let Some(t) = inner.tabs.get_mut(id) {
                        t.window = Some(window.to_string());
                    }
                    inner.active_by_window.insert(window.to_string(), id.to_string());
                    self.place(d, &mut inner, window);
                }
            }
        }
        self.broadcast_state(d);
    }

    /// The UI reports where the browser panel is, in CSS pixels (`None` = hidden).
    /// Views are positioned in logical pixels, so scale by the UI zoom factor.
    pub fn set_bounds(&self, d: &Desktop, window: &str, b: Option<Rect>) {
        let changed = {
            let mut inner = self.inner.lock().unwrap();
            let was_visible = inner.visible_by_window.contains(window);
            let scaled = b.filter(|b| b.width > 0.0 && b.height > 0.0).map(|b| {
                let z = windows::zoom_of(d, window);
                let (x, y) = ((b.x * z).round(), (b.y * z).round());
                Rect { x, y, width: ((b.x + b.width) * z).round() - x, height: ((b.y + b.height) * z).round() - y }
            });
            inner.bounds_by_window.insert(window.to_string(), scaled);
            self.place(d, &mut inner, window);
            was_visible != inner.visible_by_window.contains(window)
        };
        if changed {
            self.broadcast_state(d);
        }
    }

    pub fn close_tab(&self, d: &Desktop, id: &str) {
        let webview = {
            let mut inner = self.inner.lock().unwrap();
            let Some(t) = inner.tabs.remove(id) else { return };
            inner.order.retain(|x| x != id);
            if let Some(w) = &t.window {
                if inner.active_by_window.get(w).map(String::as_str) == Some(id) {
                    inner.active_by_window.remove(w);
                    if inner.visible_by_window.remove(w) {
                        focus_ui(d, w);
                    }
                }
            }
            inner.agent_tab_by_thread.retain(|_, tid| tid != id);
            t.webview
        };
        let _ = webview.close();
        self.broadcast_state(d);
    }

    fn webview(&self, id: &str) -> Option<Webview> {
        self.inner.lock().unwrap().tabs.get(id).map(|t| t.webview.clone())
    }

    pub fn navigate(&self, id: &str, url: &str) {
        if let Some(w) = self.webview(id) {
            let target = parse_url(url);
            if tab_may_load(&target) {
                let _ = w.navigate(target);
            }
        }
    }

    pub fn command(&self, id: &str, cmd: &str) {
        let Some(w) = self.webview(id) else { return };
        match cmd {
            "back" => platform::go_back(&w),
            "forward" => platform::go_forward(&w),
            "reload" => {
                let _ = w.reload();
            }
            "hardReload" => platform::hard_reload(&w),
            "stop" => platform::stop(&w),
            "devtools" => {
                if w.is_devtools_open() {
                    w.close_devtools();
                } else {
                    w.open_devtools();
                }
            }
            _ => {}
        }
    }

    // ------------------------------------------------------------ page events

    fn update(&self, d: &Desktop, id: &str, f: impl FnOnce(&mut Tab)) {
        {
            let mut inner = self.inner.lock().unwrap();
            let Some(t) = inner.tabs.get_mut(id) else { return };
            f(t);
        }
        self.broadcast_state(d);
    }

    fn on_page_load(&self, d: &Desktop, id: &str, url: &str, finished: bool) {
        let mut record: Option<(String, String)> = None;
        self.update(d, id, |t| {
            t.url = url.to_string();
            t.loading = !finished;
            if finished {
                t.crashed = false;
                t.navigations += 1;
                if !cfg!(windows) {
                    t.can_go_back = t.navigations > 1;
                }
                record = Some((t.url.clone(), t.title.clone()));
            } else {
                t.title.clear();
            }
        });
        if let Some((url, title)) = record {
            self.push_history(&url, &title);
        }
    }

    fn on_title(&self, d: &Desktop, id: &str, title: &str) {
        let mut url = String::new();
        self.update(d, id, |t| {
            t.title = title.to_string();
            url = t.url.clone();
        });
        self.title_history(&url, title);
    }

    /// The address changed (including same-document navigations) or history moved.
    pub fn on_source(&self, d: &Desktop, id: &str, url: Option<String>, back: bool, forward: bool) {
        self.update(d, id, |t| {
            if let Some(u) = url {
                t.url = u;
            }
            t.can_go_back = back;
            t.can_go_forward = forward;
        });
    }

    pub fn on_crashed(&self, d: &Desktop, id: &str) {
        self.update(d, id, |t| {
            t.crashed = true;
            t.loading = false;
        });
    }

    /// An app shortcut was pressed while a page had focus: hand it to the UI.
    pub fn forward_key(&self, d: &Desktop, id: &str, keys: &str) {
        let window = self.inner.lock().unwrap().tabs.get(id).and_then(|t| t.window.clone());
        let Some(window) = window else { return };
        focus_ui(d, &window);
        d.hub.emit_to(&window, "odex:browser-key", &json!({ "tabId": id, "keys": keys }));
    }

    // ------------------------------------------------------- window lifecycle

    /// A window is about to close: its tabs move to another window (parked).
    pub fn window_closing(&self, d: &Desktop, label: &str) {
        let refuge = [windows::MAIN.to_string()]
            .into_iter()
            .chain(windows::app_windows(d).iter().map(|w| w.label().to_string()))
            .find(|l| l != label && d.app.get_window(l).is_some());
        let mut inner = self.inner.lock().unwrap();
        let ids: Vec<String> = inner.tabs.values().filter(|t| t.host == label).map(|t| t.id.clone()).collect();
        for id in ids {
            match refuge.as_ref().and_then(|r| d.app.get_window(r).map(|w| (r.clone(), w))) {
                Some((r, w)) => {
                    if let Some(t) = inner.tabs.get_mut(&id) {
                        if t.webview.reparent(&w).is_ok() {
                            t.host = r;
                        }
                        t.window = None;
                    }
                    Self::park(&mut inner, &id);
                }
                None => {
                    // the last window: the tabs go with it
                    inner.tabs.remove(&id);
                    inner.order.retain(|x| x != &id);
                    inner.agent_tab_by_thread.retain(|_, tid| tid != &id);
                }
            }
        }
    }

    /// Forget a closed window's placement (its tabs were moved in `window_closing`).
    pub fn window_closed(&self, d: &Desktop, label: &str) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.active_by_window.remove(label);
            inner.bounds_by_window.remove(label);
            inner.visible_by_window.remove(label);
            let gone: Vec<String> = inner.tabs.values().filter(|t| t.host == label).map(|t| t.id.clone()).collect();
            for id in gone {
                inner.tabs.remove(&id);
                inner.order.retain(|x| x != &id);
                inner.agent_tab_by_thread.retain(|_, tid| tid != &id);
            }
            for t in inner.tabs.values_mut() {
                if t.window.as_deref() == Some(label) {
                    t.window = None;
                }
            }
        }
        self.broadcast_state(d);
    }

    pub fn window_moved(&self, _label: &str) {}

    // ------------------------------------------------------------------- agent

    /// Note agent activity on a tab (drives the "agent is using this tab" indicator).
    fn mark_agent(&self, d: &Arc<Desktop>, id: &str) {
        let was = {
            let mut inner = self.inner.lock().unwrap();
            let Some(t) = inner.tabs.get_mut(id) else { return };
            let was = paths::now_ms().saturating_sub(t.agent_at) < AGENT_ACTIVE_MS;
            t.agent_at = paths::now_ms();
            was
        };
        if !was {
            self.broadcast_state(d);
        }
        if !self.agent_timer.swap(true, Ordering::SeqCst) {
            let d = d.clone();
            tauri::async_runtime::spawn(async move {
                // tick until no tab is agent-active, so the indicator turns off
                loop {
                    tokio::time::sleep(Duration::from_millis(AGENT_ACTIVE_MS + 50)).await;
                    d.browser.broadcast_state(&d);
                    let now = paths::now_ms();
                    let busy = d
                        .browser
                        .inner
                        .lock()
                        .unwrap()
                        .tabs
                        .values()
                        .any(|t| now.saturating_sub(t.agent_at) < AGENT_ACTIVE_MS);
                    if !busy {
                        d.browser.agent_timer.store(false, Ordering::SeqCst);
                        return;
                    }
                }
            });
        }
    }

    /// The tab an agent thread works in (created on first use).
    fn agent_tab(&self, d: &Arc<Desktop>, thread_id: &str) -> Result<String, String> {
        {
            let inner = self.inner.lock().unwrap();
            if let Some(id) = inner.agent_tab_by_thread.get(thread_id).filter(|id| inner.tabs.contains_key(*id)) {
                return Ok(id.clone());
            }
        }
        let focused =
            windows::app_windows(d).iter().find(|w| w.is_focused().unwrap_or(false)).map(|w| w.label().to_string());
        let id =
            self.create_tab(d, "about:blank", Some(thread_id.to_string()), focused.as_deref().or(Some(windows::MAIN)))?;
        self.inner.lock().unwrap().agent_tab_by_thread.insert(thread_id.to_string(), id.clone());
        Ok(id)
    }

    /// Enable the CDP domains the agent relies on and start collecting their events.
    async fn ensure_debugger(&self, id: &str) -> Result<Webview, String> {
        let (webview, events, attached, listening) = {
            let mut inner = self.inner.lock().unwrap();
            // an agent tab must keep rendering while parked
            let parked = inner.tabs.get(id).is_some_and(|t| t.hidden);
            if parked {
                Self::park_visible(&mut inner, id);
            }
            let t = inner.tabs.get_mut(id).ok_or("no such tab")?;
            let r = (t.webview.clone(), t.events.clone(), t.attached, t.listening);
            t.attached = true;
            t.listening = true;
            r
        };
        if !listening {
            platform::listen_events(&webview, events);
        }
        if !attached {
            for domain in ["Page.enable", "Runtime.enable", "Network.enable", "DOM.enable"] {
                let _ = platform::cdp(&webview, domain, &json!({})).await;
            }
        }
        Ok(webview)
    }

    fn park_visible(inner: &mut Inner, id: &str) {
        if let Some(t) = inner.tabs.get_mut(id) {
            let _ = t.webview.show();
            t.hidden = false;
            let _ = t.webview.set_position(LogicalPosition::new(OFFSCREEN, OFFSCREEN));
        }
    }

    /// Kill switch: stop and refuse all agent browser actions.
    pub fn set_kill_switch(&self, d: &Desktop, on: bool) {
        self.killed.store(on, Ordering::SeqCst);
        if !on {
            return;
        }
        let stop: Vec<(Webview, bool, bool)> = {
            let mut inner = self.inner.lock().unwrap();
            inner
                .tabs
                .values_mut()
                .map(|t| {
                    let was_attached = std::mem::take(&mut t.attached);
                    t.agent_at = 0;
                    t.events.lock().unwrap().clear();
                    (t.webview.clone(), t.thread_id.is_some(), was_attached)
                })
                .collect()
        };
        for (w, agent, attached) in stop {
            if agent {
                platform::stop(&w);
            }
            if attached {
                tauri::async_runtime::spawn(async move {
                    for domain in ["Network.disable", "Runtime.disable", "Page.disable", "DOM.disable"] {
                        let _ = platform::cdp(&w, domain, &json!({})).await;
                    }
                });
            }
        }
        self.broadcast_state(d);
    }

    /// Handle the engine's `browser/execute` server request (CDP transport).
    pub async fn execute(&self, d: &Arc<Desktop>, params: Value) -> Value {
        if self.killed.load(Ordering::SeqCst) {
            return json!({ "ok": false, "error": "the kill switch is engaged; browser actions are stopped" });
        }
        match self.execute_inner(d, &params).await {
            Ok(v) => json!({ "ok": true, "text": v.to_string() }),
            Err(e) => json!({ "ok": false, "error": e }),
        }
    }

    async fn execute_inner(&self, d: &Arc<Desktop>, params: &Value) -> Result<Value, String> {
        if !platform::SUPPORTS_CDP {
            return Err("browser use is not available in this build".into());
        }
        let thread_id = params.get("threadId").and_then(Value::as_str).unwrap_or("").to_string();
        let args = params.get("args").cloned().unwrap_or_else(|| json!({}));
        let arg_str = |k: &str| args.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        match params.get("action").and_then(Value::as_str).unwrap_or("") {
            "cdp" => {
                let d2 = d.clone();
                let (this, tid) = (d.clone(), thread_id.clone());
                let id = tauri::async_runtime::spawn_blocking(move || this.browser.agent_tab(&d2, &tid))
                    .await
                    .map_err(|e| e.to_string())??;
                let webview = self.ensure_debugger(&id).await?;
                self.mark_agent(d, &id);
                let method = arg_str("method");
                let cdp_params = args.get("params").cloned().filter(|p| !p.is_null()).unwrap_or_else(|| json!({}));
                let call = platform::cdp(&webview, &method, &cdp_params);
                if method == "Page.captureScreenshot" {
                    // a tab that is not on screen can be slow to produce a frame: never wait forever
                    return tokio::time::timeout(Duration::from_secs(15), call)
                        .await
                        .map_err(|_| "screenshot timed out".to_string())?;
                }
                call.await
            }
            "events" => {
                let inner = self.inner.lock().unwrap();
                let Some(t) = inner.agent_tab_by_thread.get(&thread_id).and_then(|id| inner.tabs.get(id)) else {
                    return Ok(json!([]));
                };
                let ev: Vec<Value> = t.events.lock().unwrap().drain(..).collect();
                Ok(Value::Array(ev))
            }
            "tabs" => {
                let inner = self.inner.lock().unwrap();
                let current = inner.agent_tab_by_thread.get(&thread_id);
                let mine: Vec<Value> = inner
                    .order
                    .iter()
                    .filter_map(|id| inner.tabs.get(id))
                    .filter(|t| t.thread_id.as_deref() == Some(thread_id.as_str()))
                    .map(|t| json!({ "id": t.id, "url": t.url, "title": t.title, "active": Some(&t.id) == current }))
                    .collect();
                Ok(Value::Array(mine))
            }
            "new_tab" => {
                let url = Some(arg_str("url")).filter(|u| !u.is_empty()).unwrap_or_else(|| "about:blank".into());
                let (d2, this, tid, u) = (d.clone(), d.clone(), thread_id.clone(), url.clone());
                let id = tauri::async_runtime::spawn_blocking(move || {
                    let focused = windows::app_windows(&d2)
                        .iter()
                        .find(|w| w.is_focused().unwrap_or(false))
                        .map(|w| w.label().to_string());
                    this.browser.create_tab(&d2, &u, Some(tid), focused.as_deref().or(Some(windows::MAIN)))
                })
                .await
                .map_err(|e| e.to_string())??;
                self.inner.lock().unwrap().agent_tab_by_thread.insert(thread_id, id.clone());
                self.ensure_debugger(&id).await?;
                self.mark_agent(d, &id);
                Ok(json!({ "id": id, "url": url, "title": "", "active": true }))
            }
            "select_tab" => {
                let id = arg_str("id");
                {
                    let mut inner = self.inner.lock().unwrap();
                    // only this thread's own tabs (the ones `tabs` lists): never a tab the user,
                    // or another thread, is working in
                    if !inner.tabs.get(&id).is_some_and(|t| t.belongs_to(&thread_id)) {
                        return Err("no such tab".into());
                    }
                    inner.agent_tab_by_thread.insert(thread_id, id.clone());
                    if inner.tabs.get(&id).is_some_and(|t| t.hidden) {
                        Self::park_visible(&mut inner, &id);
                    }
                }
                self.mark_agent(d, &id);
                Ok(json!({}))
            }
            "close_tab" => {
                let id = arg_str("id");
                let own = self.inner.lock().unwrap().tabs.get(&id).is_some_and(|t| t.belongs_to(&thread_id));
                if !own {
                    return Err("no such tab".into());
                }
                self.close_tab(d, &id);
                Ok(json!({}))
            }
            other => Err(format!("unknown browser action {other}")),
        }
    }

    // ------------------------------------------------------------ comment mode

    /// Let the user pick an element or drag a region; returns selector, bounds and a screenshot.
    pub async fn pick_for_comment(&self, id: &str) -> Value {
        let Some(webview) = self.webview(id) else { return Value::Null };
        if !platform::SUPPORTS_CDP {
            return Value::Null;
        }
        let _ = webview.set_focus();
        let run = platform::cdp(
            &webview,
            "Runtime.evaluate",
            &json!({ "expression": PICKER, "awaitPromise": true, "returnByValue": true, "userGesture": true }),
        )
        .await;
        // a navigation or a closed tab interrupts the pick
        let Ok(r) = run else { return Value::Null };
        let picked = r.pointer("/result/value").cloned().unwrap_or(Value::Null);
        let Some(bounds) = picked.get("bounds").cloned().filter(Value::is_object) else { return Value::Null };
        let num = |k: &str| bounds.get(k).and_then(Value::as_f64).unwrap_or(0.0);
        let scroll = platform::cdp(
            &webview,
            "Runtime.evaluate",
            &json!({ "expression": "[scrollX, scrollY]", "returnByValue": true }),
        )
        .await
        .ok();
        let s = |i: usize| {
            scroll
                .as_ref()
                .and_then(|v| v.pointer(&format!("/result/value/{i}")))
                .and_then(Value::as_f64)
                .unwrap_or(0.0)
        };
        let pad = 8.0;
        let clip = json!({
            "x": (num("x") - pad).floor().max(0.0) + s(0),
            "y": (num("y") - pad).floor().max(0.0) + s(1),
            "width": (num("width") + pad * 2.0).ceil().max(1.0),
            "height": (num("height") + pad * 2.0).ceil().max(1.0),
            "scale": 1,
        });
        let shot = tokio::time::timeout(
            Duration::from_secs(10),
            platform::cdp(&webview, "Page.captureScreenshot", &json!({ "format": "png", "clip": clip })),
        )
        .await
        .ok()
        .and_then(Result::ok)
        .and_then(|v| v.get("data").and_then(Value::as_str).map(|b| format!("data:image/png;base64,{b}")));
        let (url, title) = {
            let inner = self.inner.lock().unwrap();
            inner.tabs.get(id).map(|t| (t.url.clone(), t.title.clone())).unwrap_or_default()
        };
        json!({
            "url": url,
            "title": title,
            "selector": picked.get("selector"),
            "bounds": bounds,
            "text": picked.get("text"),
            "screenshotUrl": shot,
        })
    }

    /// Abort a running pick (the page script resolves with null).
    pub fn cancel_pick(&self, id: &str) {
        if let Some(w) = self.webview(id) {
            let _ = w.eval("window.__odexPickCancel && window.__odexPickCancel()");
        }
    }

    /// Run a script in a tab and return its value (tests).
    pub async fn eval_in_tab(&self, id: &str, expression: &str) -> Result<Value, String> {
        let webview = self.webview(id).ok_or("no such tab")?;
        let r = platform::cdp(
            &webview,
            "Runtime.evaluate",
            &json!({ "expression": expression, "awaitPromise": true, "returnByValue": true }),
        )
        .await?;
        if let Some(e) = r.get("exceptionDetails") {
            return Err(e.to_string());
        }
        Ok(r.pointer("/result/value").cloned().unwrap_or(Value::Null))
    }

    /// Where each tab's webview really is (tests): `onScreen` means shown inside its window.
    pub fn views(&self) -> Vec<Value> {
        let tabs: Vec<(String, String, String, bool, Webview)> = {
            let inner = self.inner.lock().unwrap();
            inner
                .order
                .iter()
                .filter_map(|id| inner.tabs.get(id))
                .map(|t| (t.id.clone(), t.url.clone(), t.host.clone(), t.hidden, t.webview.clone()))
                .collect()
        };
        tabs.into_iter()
            .map(|(id, url, host, hidden, webview)| {
                let scale = webview.window().scale_factor().unwrap_or(1.0);
                let (pos, size) = webview
                    .bounds()
                    .map(|b| (b.position.to_logical::<f64>(scale), b.size.to_logical::<f64>(scale)))
                    .unwrap_or((LogicalPosition::new(OFFSCREEN, OFFSCREEN), LogicalSize::new(0.0, 0.0)));
                json!({
                    "id": id,
                    "url": url,
                    "window": host,
                    "hidden": hidden,
                    "onScreen": !hidden && pos.x > OFFSCREEN / 2.0 && pos.y > OFFSCREEN / 2.0,
                    "bounds": { "x": pos.x, "y": pos.y, "width": size.width, "height": size.height },
                })
            })
            .collect()
    }

    /// Raw CDP call on a tab (tests).
    pub async fn cdp_in_tab(&self, id: &str, method: &str, params: &Value) -> Result<Value, String> {
        let webview = self.webview(id).ok_or("no such tab")?;
        platform::cdp(&webview, method, params).await
    }
}

/// Give keyboard focus back to a window's UI.
fn focus_ui(d: &Desktop, window: &str) {
    if let Some(ui) = windows::ui_webview(d, window) {
        let _ = ui.set_focus();
    }
}

const PICKER: &str = r#"(() => new Promise((resolve) => {
  if (window.__odexPickCancel) window.__odexPickCancel();
  const box = document.createElement('div');
  box.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #4f6bed;background:rgba(79,107,237,.12);border-radius:3px;transition:all .05s;left:-10px;top:-10px;width:0;height:0';
  document.documentElement.appendChild(box);
  const prevCursor = document.documentElement.style.cursor;
  document.documentElement.style.cursor = 'crosshair';
  let start = null;
  const sel = (el) => {
    if (!el || el === document.body) return 'body';
    if (el.id) return '#' + CSS.escape(el.id);
    const parts = [];
    while (el && el.nodeType === 1 && parts.length < 5 && el !== document.body) {
      let p = el.tagName.toLowerCase();
      if (el.id) { parts.unshift('#' + CSS.escape(el.id)); break; }
      if (el.classList.length) p += '.' + [...el.classList].slice(0, 2).map(c => CSS.escape(c)).join('.');
      const sib = el.parentElement ? [...el.parentElement.children].filter(c => c.tagName === el.tagName) : [];
      if (sib.length > 1) p += ':nth-of-type(' + (sib.indexOf(el) + 1) + ')';
      parts.unshift(p); el = el.parentElement;
    }
    return parts.join(' > ');
  };
  const move = (e) => {
    if (start) { const x = Math.min(start.x, e.clientX), y = Math.min(start.y, e.clientY);
      Object.assign(box.style, { left: x + 'px', top: y + 'px', width: Math.abs(e.clientX - start.x) + 'px', height: Math.abs(e.clientY - start.y) + 'px' }); return; }
    const el = document.elementFromPoint(e.clientX, e.clientY); if (!el) return;
    const r = el.getBoundingClientRect();
    Object.assign(box.style, { left: r.left + 'px', top: r.top + 'px', width: r.width + 'px', height: r.height + 'px' });
  };
  const block = (e) => { e.preventDefault(); e.stopPropagation(); };
  const down = (e) => { block(e); start = { x: e.clientX, y: e.clientY }; };
  const up = (e) => {
    block(e);
    const dragged = start && (Math.abs(e.clientX - start.x) > 6 || Math.abs(e.clientY - start.y) > 6);
    let result;
    if (dragged) {
      const x = Math.min(start.x, e.clientX), y = Math.min(start.y, e.clientY);
      result = { selector: null, bounds: { x, y, width: Math.abs(e.clientX - start.x), height: Math.abs(e.clientY - start.y) }, text: '' };
    } else {
      const el = document.elementFromPoint(e.clientX, e.clientY) || document.body;
      const r = el.getBoundingClientRect();
      result = { selector: sel(el), bounds: { x: r.left, y: r.top, width: r.width, height: r.height }, text: (el.innerText || '').slice(0, 300) };
    }
    cleanup(); resolve(result);
  };
  const key = (e) => { if (e.key === 'Escape') { block(e); cleanup(); resolve(null); } };
  const cleanup = () => {
    box.remove(); document.documentElement.style.cursor = prevCursor; delete window.__odexPickCancel;
    removeEventListener('mousemove', move, true); removeEventListener('mousedown', down, true); removeEventListener('mouseup', up, true);
    removeEventListener('keydown', key, true);
    // the click that follows the final mouseup must not reach the page either
    setTimeout(() => removeEventListener('click', block, true), 300);
  };
  window.__odexPickCancel = () => { cleanup(); resolve(null); };
  addEventListener('mousemove', move, true); addEventListener('mousedown', down, true); addEventListener('mouseup', up, true);
  addEventListener('click', block, true); addEventListener('keydown', key, true);
}))()"#;

#[cfg(windows)]
#[path = "browser_win.rs"]
pub mod platform;

#[cfg(not(windows))]
pub mod platform {
    //! Without WebView2 there is no DevTools protocol bridge: tabs still work
    //! for browsing, and agent browser use goes through the engine's own
    //! headless browser instead (`capabilities.browser = false`).
    use super::EventQueue;
    use serde_json::Value;
    use tauri::Webview;

    pub const SUPPORTS_CDP: bool = false;
    pub const BROWSER_ARGS: &str = "";

    pub fn attach(_w: &Webview, _id: &str) {}
    pub fn listen_events(_w: &Webview, _events: EventQueue) {}
    pub fn go_back(w: &Webview) {
        let _ = w.eval("history.back()");
    }
    pub fn go_forward(w: &Webview) {
        let _ = w.eval("history.forward()");
    }
    pub fn hard_reload(w: &Webview) {
        let _ = w.reload();
    }
    pub fn stop(w: &Webview) {
        let _ = w.eval("window.stop()");
    }
    pub async fn cdp(_w: &Webview, _method: &str, _params: &Value) -> Result<Value, String> {
        Err("the DevTools protocol is not available on this platform".into())
    }
    pub fn press_key(_id: &str, _vk: u32, _ctrl: bool, _shift: bool, _alt: bool) -> bool {
        false
    }
    pub async fn ui_settings(_ui: &Webview) -> Value {
        Value::Null
    }
    /// Paths of files dropped on the UI (not available without WebView2).
    pub async fn dropped_paths(_token: &str) -> Vec<String> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_url;

    #[test]
    fn normalizes_what_the_user_typed() {
        assert_eq!(normalize_url(""), "about:blank");
        assert_eq!(normalize_url("3000"), "http://localhost:3000");
        assert_eq!(normalize_url(":5173/app"), "http://localhost:5173/app");
        assert_eq!(normalize_url("localhost:8080/x"), "http://localhost:8080/x");
        assert_eq!(normalize_url("192.168.1.5"), "http://192.168.1.5");
        assert_eq!(normalize_url("example.com/a?b=1"), "https://example.com/a?b=1");
        assert_eq!(normalize_url("https://example.com"), "https://example.com");
        assert_eq!(normalize_url("about:blank"), "about:blank");
        assert_eq!(normalize_url("rust async traits"), "https://duckduckgo.com/?q=rust%20async%20traits");
        assert_eq!(normalize_url("what is c++?"), "https://duckduckgo.com/?q=what%20is%20c%2B%2B%3F");
    }
}
