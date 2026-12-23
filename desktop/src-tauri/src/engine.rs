//! The engine, linked in-process.
//!
//! The Electron build ran `odex-engine app-server` as a child process and
//! spoke JSON-RPC over its stdio. Here the engine is a library: requests are
//! plain function calls on its own Tokio runtime, notifications arrive as
//! values, and "restart" rebuilds the engine (dropping its runtime stops every
//! task and child it owns, like killing the old process did).

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use odex_core::{Engine, EngineOptions, EventSink};
use odex_protocol::ClientCapabilities;

use crate::hub::{CallError, CallResult};
use crate::{desktop, notify, secrets, tray, windows, Desktop};

/// Name prefix of the engine runtime's worker threads.
pub const THREAD_PREFIX: &str = "odex-engine";

static LAST_PANIC: Mutex<Option<String>> = Mutex::new(None);

/// Called by the panic hook for panics on engine threads.
pub fn note_panic(message: String) {
    if let Ok(mut g) = LAST_PANIC.try_lock() {
        *g = Some(message);
    }
}

struct Running {
    engine: Engine,
    handle: tokio::runtime::Handle,
    runtime: Mutex<Option<tokio::runtime::Runtime>>,
    caps: Arc<RwLock<ClientCapabilities>>,
    background: CancellationToken,
}

struct Status {
    state: &'static str,
    error: Option<String>,
    init: Value,
}

pub struct EngineHost {
    status: Mutex<Status>,
    running: RwLock<Option<Arc<Running>>>,
    /// Serializes start/stop/restart.
    lifecycle: tokio::sync::Mutex<()>,
    notifications: mpsc::UnboundedSender<(String, Value)>,
    forwarder_rx: Mutex<Option<mpsc::UnboundedReceiver<(String, Value)>>>,
}

/// The engine's view of the desktop client.
struct DesktopSink {
    caps: Arc<RwLock<ClientCapabilities>>,
    tx: mpsc::UnboundedSender<(String, Value)>,
}

#[async_trait]
impl EventSink for DesktopSink {
    fn notify(&self, method: &str, params: Value) {
        let _ = self.tx.send((method.to_string(), params));
    }

    async fn request(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        server_request(method, params).await
    }

    fn capabilities(&self) -> ClientCapabilities {
        self.caps.read().unwrap().clone()
    }
}

impl Default for EngineHost {
    fn default() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            status: Mutex::new(Status { state: "stopped", error: None, init: Value::Null }),
            running: RwLock::new(None),
            lifecycle: tokio::sync::Mutex::new(()),
            notifications: tx,
            forwarder_rx: Mutex::new(Some(rx)),
        }
    }
}

impl EngineHost {
    pub fn interrupt_odive(&self, id: &str) {
        if let Some(rt) = self.running.read().unwrap().as_ref().and_then(|r| r.engine.loaded(id)) {
            if rt.thread().kind == odex_protocol::ThreadKind::Odive {
                odex_core::turn::interrupt(&rt);
            }
        }
    }

    pub fn full_access_running(&self, thread: &str) -> bool {
        let running = self.running.read().unwrap().clone();
        running.is_some_and(|r| {
            !r.engine.kill_switch.load(Ordering::SeqCst)
                && r.engine.loaded(thread).is_some_and(|rt| {
                    rt.is_running() && rt.thread().permission_mode == odex_protocol::PermissionMode::FullAccess
                })
        })
    }

    pub fn state(&self) -> &'static str {
        self.status.lock().unwrap().state
    }

    /// `{state, error, init}` as the UI expects it.
    pub fn info(&self) -> Value {
        let s = self.status.lock().unwrap();
        json!({ "state": s.state, "error": s.error, "init": s.init })
    }

    fn set_state(&self, d: &Desktop, state: &'static str) {
        self.status.lock().unwrap().state = state;
        d.hub.emit("odex:engine-state", &self.info());
        if state == "ready" {
            tray::schedule_usage_refresh(500);
        }
    }

    /// Forward engine notifications to the windows. They are drained in
    /// batches, so a burst of streaming deltas costs one message per window.
    pub fn spawn_forwarder(&self) {
        let Some(mut rx) = self.forwarder_rx.lock().unwrap().take() else { return };
        tauri::async_runtime::spawn(async move {
            let mut batch: Vec<(String, Value)> = Vec::new();
            while let Some(first) = rx.recv().await {
                batch.push(first);
                for _ in 1..512 {
                    match rx.try_recv() {
                        Ok(m) => push_notification(&mut batch, m),
                        Err(_) => break,
                    }
                }
                let d = desktop();
                let out: Vec<UiNotification> =
                    batch.drain(..).filter_map(|(method, params)| on_notification(&d, method, params)).collect();
                d.hub.emit_many("odex:notification", &out);
            }
        });
    }

    /// Build the engine and initialize it. Failures end in the `failed` state.
    pub async fn start(&self) {
        let _guard = self.lifecycle.lock().await;
        self.start_locked().await;
    }

    async fn start_locked(&self) {
        let d = desktop();
        if self.running.read().unwrap().is_some() {
            return;
        }
        self.status.lock().unwrap().error = None;
        self.set_state(&d, "starting");
        let caps = Arc::new(RwLock::new(ClientCapabilities::default()));
        let sink = Arc::new(DesktopSink { caps: caps.clone(), tx: self.notifications.clone() });
        let built = tokio::task::spawn_blocking(move || -> anyhow::Result<(Running, BTreeMap<String, String>)> {
            let runtime =
                tokio::runtime::Builder::new_multi_thread().enable_all().thread_name(THREAD_PREFIX).build()?;
            let engine = Engine::new(EngineOptions { home: odex_config::OdexHome::resolve(), profile: None })?;
            engine.set_sink(sink);
            // The saved keys go in before the background work starts: that work begins by probing
            // the endpoints, and a probe sent without its key comes back "unauthorized".
            let secrets = secrets::all();
            engine.set_secrets(secrets.clone());
            let background = {
                let _enter = runtime.enter();
                engine.start_background(true)
            };
            let running = Running {
                engine,
                handle: runtime.handle().clone(),
                runtime: Mutex::new(Some(runtime)),
                caps,
                background,
            };
            Ok((running, secrets))
        })
        .await;
        let (running, secrets) = match built {
            Ok(Ok((r, secrets))) => (Arc::new(r), secrets),
            Ok(Err(e)) => return self.fail(&d, format!("{e:#}")),
            Err(e) => return self.fail(&d, e.to_string()),
        };
        *self.running.write().unwrap() = Some(running);
        let init = self
            .request(
                "initialize",
                json!({
                    "clientInfo": { "name": "odex-desktop", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": {
                        "approvals": true,
                        // the in-app browser speaks CDP through WebView2 (Windows); elsewhere the
                        // engine drives its own headless browser
                        "browser": cfg!(windows),
                        "elicitation": true,
                        "secrets": true,
                    },
                    "secrets": secrets,
                }),
            )
            .await;
        match init {
            Ok(v) => {
                self.status.lock().unwrap().init = v;
                self.set_state(&d, "ready");
                refresh_notify_overrides(&d).await;
            }
            Err(e) => {
                self.shutdown(Duration::from_millis(500)).await;
                self.fail(&d, e.message);
            }
        }
    }

    fn fail(&self, d: &Desktop, error: String) {
        tracing::error!("engine failed to start: {error}");
        self.status.lock().unwrap().error = Some(error);
        self.set_state(d, "failed");
    }

    /// Stop the engine: interrupt turns, fail what the UI was asked, drop the runtime.
    pub async fn stop(&self) {
        let _guard = self.lifecycle.lock().await;
        self.shutdown(Duration::from_millis(2500)).await;
        self.set_state(&desktop(), "stopped");
    }

    pub async fn restart(&self) {
        let _guard = self.lifecycle.lock().await;
        self.shutdown(Duration::from_millis(2500)).await;
        self.set_state(&desktop(), "stopped");
        self.start_locked().await;
    }

    async fn shutdown(&self, grace: Duration) {
        let Some(running) = self.running.write().unwrap().take() else { return };
        let _ = tokio::task::spawn_blocking(move || teardown(running, grace)).await;
    }

    /// Stop from the main thread while the app exits.
    pub fn stop_blocking(&self) {
        if let Some(running) = self.running.write().unwrap().take() {
            teardown(running, Duration::from_millis(2500));
        }
        self.status.lock().unwrap().state = "stopped";
    }

    /// Call an engine method.
    pub async fn request(&self, method: &str, params: Value) -> CallResult {
        let running = self.running.read().unwrap().clone().ok_or_else(|| CallError::new("engine is not running"))?;
        let method = method.to_string();
        let r = running.clone();
        let task = running
            .handle
            .spawn(async move { odex_app_server::dispatch_with(&r.engine, &r.caps, &method, Some(params)).await });
        match task.await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(CallError { message: e.message, code: Some(e.code) }),
            Err(e) if e.is_panic() => {
                let detail = LAST_PANIC.lock().ok().and_then(|g| g.clone()).unwrap_or_default();
                Err(CallError::new(format!(
                    "The engine hit an internal error ({}). Details are in ~/.odex/logs/engine.log; restart the engine if it keeps failing.",
                    detail.lines().next().unwrap_or("panic")
                )))
            }
            Err(_) => Err(CallError::new("engine stopped")),
        }
    }
}

fn teardown(running: Arc<Running>, grace: Duration) {
    running.background.cancel();
    for rt in running.engine.threads.lock().unwrap_or_else(|e| e.into_inner()).values() {
        odex_core::turn::interrupt(rt);
    }
    // whoever the engine was waiting on in the UI can stop waiting
    if let Some(d) = crate::try_desktop() {
        d.server.fail_all(&d, "engine stopped");
    }
    // let interrupted turns record their state before their tasks are dropped
    std::thread::sleep(Duration::from_millis(150));
    let runtime = running.runtime.lock().unwrap_or_else(|e| e.into_inner()).take();
    if let Some(rt) = runtime {
        rt.shutdown_timeout(grace);
    }
}

// ------------------------------------------------------------- notifications

/// Combine only consecutive text already waiting in the queue. Never wait for
/// another token, or move text across a lifecycle, retry or tool event.
fn push_notification(batch: &mut Vec<(String, Value)>, next: (String, Value)) {
    let (method, params) = &next;
    if method == "item/delta" && matches!(params["delta"]["type"].as_str(), Some("agentMessage" | "reasoning")) {
        if let Some((prev_method, prev)) = batch.last_mut() {
            if prev_method == method
                && ["threadId", "turnId", "itemId"].iter().all(|&k| params[k].is_string() && prev[k] == params[k])
                && prev["delta"]["type"] == params["delta"]["type"]
            {
                if let (Some(Value::String(text)), Some(more)) =
                    (prev["delta"].get_mut("text"), params["delta"]["text"].as_str())
                {
                    text.push_str(more);
                    return;
                }
            }
        }
    }
    batch.push(next);
}

// Move the original payload into the batch. Converting it to another JSON
// value first would copy every string, including full tool outputs.
#[derive(serde::Serialize)]
struct UiNotification {
    method: String,
    params: Value,
}

/// Host-side effects of an engine notification. Returns what to forward to the UI.
fn on_notification(d: &Arc<Desktop>, method: String, params: Value) -> Option<UiNotification> {
    match method.as_str() {
        "openUrl" => {
            let source = params.get("source").and_then(Value::as_str).unwrap_or("");
            // dev-server URLs printed by agent processes open in the browser panel only when enabled
            if source == "devServer" && !d.settings.bool("openDevServerUrls") {
                return None;
            }
            let url = params.get("url").and_then(Value::as_str).unwrap_or("");
            if params["target"] == "inApp" {
                if let Some(thread) = params["threadId"].as_str().filter(|t| !t.is_empty() && is_http(url)) {
                    crate::browser::Browser::open_dev_url(d, crate::browser::thread_scope(thread), url.to_string());
                }
                return None;
            }
            if params.get("target").and_then(Value::as_str) == Some("external") && is_http(url) {
                crate::shell::open_external(url);
            }
        }
        "thread/updated" | "thread/started" => {
            if let Some(t) = params.get("thread") {
                let id = t.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                let status = t.get("status").and_then(Value::as_str).unwrap_or("").to_string();
                let name = ["name", "preview"]
                    .iter()
                    .filter_map(|k| t.get(*k).and_then(Value::as_str))
                    .find(|s| !s.is_empty())
                    .unwrap_or("Thread")
                    .to_string();
                let archived = t.get("archived").and_then(Value::as_bool).unwrap_or(false);
                let mut threads = d.threads.lock().unwrap();
                if archived {
                    threads.remove(&id);
                } else {
                    let subagent = t["kind"] == "subagent";
                    let attention = threads.remove(&id).map(|t| t.attention).unwrap_or_default();
                    threads.insert(id, crate::ThreadStatus { status, name, subagent, attention });
                }
                drop(threads);
                tray::schedule_refresh();
            }
        }
        "thread/deleted" | "thread/archived" => {
            if let Some(id) = params.get("threadId").and_then(Value::as_str) {
                d.threads.lock().unwrap().remove(id);
                if method == "thread/deleted" {
                    d.terminals.kill_scope(&crate::browser::thread_scope(id));
                }
                tray::schedule_refresh();
            }
        }
        "item/completed" => {
            if let (Some(thread), Some(turn)) = (params["threadId"].as_str(), params["turnId"].as_str()) {
                #[cfg(windows)]
                if params["item"]["type"] == "computerUse"
                    && params["item"]["action"] == "point"
                    && d.browser.scope(windows::ODIVE) == Some(crate::browser::thread_scope(thread))
                {
                    let marker = &params["item"]["arguments"];
                    if let (Some(x), Some(y)) = (marker["screenX"].as_i64(), marker["screenY"].as_i64()) {
                        let _ = windows::point_odive(d, x as i32, y as i32);
                    }
                }
                if let Some(t) = d.threads.lock().unwrap().get_mut(thread) {
                    t.attention.observe(turn, &params["item"]);
                }
            }
        }
        "turn/completed" => {
            tray::schedule_usage_refresh(2000);
            let thread_id = params.get("threadId").and_then(Value::as_str).unwrap_or("").to_string();
            let overrides = *d.notify.lock().unwrap();
            let pref = overrides.turn_complete_pref(&d.settings.str("notifyTurnComplete"));
            if pref == "always" || (pref == "background" && !windows::any_focused(d)) {
                let id = params["turn"]["id"].as_str().unwrap_or("");
                let status = params["turn"]["status"].as_str().unwrap_or("");
                let alert = d
                    .threads
                    .lock()
                    .unwrap()
                    .get_mut(&thread_id)
                    .filter(|t| !t.subagent)
                    .and_then(|t| t.attention.finish(id, status).map(|title| (title, t.name.clone())));
                if let Some((title, name)) = alert {
                    notify::show(d, title, &name, Some(thread_id));
                }
            }
        }
        // a reminder fell due, or the assistant has news: always shown, it is what the user asked for
        "assistant/notify" => {
            let text = |k: &str| params.get(k).and_then(Value::as_str).unwrap_or("").to_string();
            notify::show(
                d,
                &text("title"),
                &text("message"),
                params.get("threadId").and_then(Value::as_str).map(String::from),
            );
        }
        _ => {}
    }
    Some(UiNotification { method, params })
}

pub fn is_http(url: &str) -> bool {
    url.starts_with("http://") || url.starts_with("https://")
}

// -------------------------------------------------- [notifications] overrides

/// `[notifications]` in config.toml. The desktop keeps its notification settings in
/// `desktop.json` (Settings → General); a value set in the config file overrides the matching
/// one, so a profile or a hand-written config can pin it. Unset values change nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct NotifyOverrides {
    pub turn_complete: Option<bool>,
    pub approval_needed: Option<bool>,
    pub keep_awake: Option<bool>,
}

impl NotifyOverrides {
    /// From a `config/read` (or `config/write`) result: the effective, layered config.
    pub fn from_config(config: &Value) -> Self {
        let flag = |key: &str| config.pointer(&format!("/effective/notifications/{key}")).and_then(Value::as_bool);
        Self {
            turn_complete: flag("turn_complete"),
            approval_needed: flag("approval_needed"),
            keep_awake: flag("keep_awake"),
        }
    }

    /// When a finished turn is announced: `never`, `background` or `always`. `false` turns the
    /// notification off; `true` turns it on, keeping "always" if that is what the setting says.
    pub fn turn_complete_pref(&self, setting: &str) -> String {
        match self.turn_complete {
            Some(false) => "never".into(),
            Some(true) if setting != "always" => "background".into(),
            _ => setting.to_string(),
        }
    }

    pub fn approvals(&self, setting: bool) -> bool {
        self.approval_needed.unwrap_or(setting)
    }

    pub fn keep_awake(&self, setting: bool) -> bool {
        self.keep_awake.unwrap_or(setting)
    }
}

/// Take `[notifications]` from a config the engine just returned.
pub fn apply_notify_overrides(d: &Desktop, config: &Value) {
    let next = NotifyOverrides::from_config(config);
    let changed = std::mem::replace(&mut *d.notify.lock().unwrap(), next) != next;
    if changed {
        // keep-awake follows the tray's refresh
        tray::schedule_refresh();
    }
}

/// Re-read `[notifications]` from the engine's effective config (it changes with the active
/// profile and with edits to config.toml).
pub async fn refresh_notify_overrides(d: &Arc<Desktop>) {
    if let Ok(config) = d.engine.request("config/read", json!({})).await {
        apply_notify_overrides(d, &config);
    }
}

// ------------------------------------------------------------ server requests

struct PendingRequest {
    method: String,
    params: Value,
    tx: oneshot::Sender<Result<Value, String>>,
}

/// Requests the engine made of the user (approvals, elicitations) that are
/// still open. They are kept here, not only broadcast, so a window that opens
/// later can still show and answer them.
#[derive(Default)]
pub struct ServerRequests {
    next: AtomicU64,
    pending: Mutex<HashMap<u64, PendingRequest>>,
}

impl ServerRequests {
    async fn ask(&self, d: &Arc<Desktop>, method: &str, params: Value) -> anyhow::Result<Value> {
        // Dropping the server request (Stop or a switch to Full access) must
        // also retire the native entry and the approval cards in other windows.
        struct PendingGuard<'a>(&'a ServerRequests, &'a Desktop, u64);
        impl Drop for PendingGuard<'_> {
            fn drop(&mut self) {
                if self.0.pending.lock().unwrap().remove(&self.2).is_some() {
                    self.1.hub.emit("odex:server-request-resolved", &self.2);
                }
            }
        }
        let id = self.next.fetch_add(1, Ordering::SeqCst) + 1;
        let _guard = PendingGuard(self, d, id);
        let (tx, rx) = oneshot::channel();
        self.pending
            .lock()
            .unwrap()
            .insert(id, PendingRequest { method: method.to_string(), params: params.clone(), tx });
        d.hub.emit("odex:server-request", &json!({ "id": id, "method": method, "params": params }));
        // nobody to ask: open the main window (it picks the request up when it loads)
        windows::ensure_main(d);
        match rx.await {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(anyhow::anyhow!(e)),
            Err(_) => Err(anyhow::anyhow!("request cancelled")),
        }
    }

    /// The UI answered request `id`.
    pub fn respond(&self, d: &Desktop, id: u64, result: Value, error: Option<String>) {
        let Some(p) = self.pending.lock().unwrap().remove(&id) else { return };
        let _ = p.tx.send(match error {
            Some(e) if !e.is_empty() => Err(e),
            _ => Ok(result),
        });
        // other windows can drop their copy of the prompt
        d.hub.emit("odex:server-request-resolved", &id);
    }

    /// Open requests, oldest first (for a window that just loaded).
    pub fn open(&self) -> Vec<Value> {
        let p = self.pending.lock().unwrap();
        let mut ids: Vec<&u64> = p.keys().collect();
        ids.sort();
        ids.into_iter().map(|id| json!({ "id": id, "method": p[id].method, "params": p[id].params })).collect()
    }

    pub fn fail_all(&self, d: &Desktop, reason: &str) {
        let drained: Vec<(u64, PendingRequest)> = self.pending.lock().unwrap().drain().collect();
        for (id, p) in drained {
            let _ = p.tx.send(Err(reason.to_string()));
            d.hub.emit("odex:server-request-resolved", &id);
        }
    }
}

/// A request from the engine: answered here, or by the user in the UI.
async fn server_request(method: &str, params: Value) -> anyhow::Result<Value> {
    let d = desktop();
    match method {
        "browser/execute" => Ok(d.browser.execute(&d, params).await),
        "terminal/read" => Ok(d.terminals.read_for_agent(&params)),
        "secrets/store" => {
            let key = params.get("key").and_then(Value::as_str).unwrap_or("");
            secrets::set(key, params.get("value").and_then(Value::as_str))?;
            Ok(json!({}))
        }
        "approval/request" => {
            let overrides = *d.notify.lock().unwrap();
            let always = overrides.turn_complete_pref(&d.settings.str("notifyTurnComplete")) == "always";
            if overrides.approvals(d.settings.bool("notifyApprovals")) && (always || !windows::any_focused(&d)) {
                let thread_id = params.get("threadId").and_then(Value::as_str).unwrap_or("").to_string();
                let name = d
                    .threads
                    .lock()
                    .unwrap()
                    .get(&thread_id)
                    .map(|t| t.name.clone())
                    .unwrap_or_else(|| "A thread is waiting for you".into());
                notify::show(&d, "Approval needed", &name, Some(thread_id));
            }
            d.server.ask(&d, method, params).await
        }
        _ => d.server.ask(&d, method, params).await,
    }
}

// ----------------------------------------------------------------- kill switch

static KILL_BUSY: AtomicBool = AtomicBool::new(false);

/// Engage, release or toggle the kill switch (stops computer and browser use).
pub async fn toggle_kill_switch(d: &Arc<Desktop>, force: Option<bool>) {
    let on = force.unwrap_or(!d.kill_switch.load(Ordering::SeqCst));
    d.kill_switch.store(on, Ordering::SeqCst);
    #[cfg(windows)]
    if on {
        windows::clear_odive_point(d);
    }
    d.browser.set_kill_switch(d, on);
    if !KILL_BUSY.swap(true, Ordering::SeqCst) {
        let _ = d.engine.request("computerUse/killSwitch", json!({ "engaged": on })).await;
        KILL_BUSY.store(false, Ordering::SeqCst);
        // a toggle that raced with the request above wins
        let now = d.kill_switch.load(Ordering::SeqCst);
        if now != on {
            let _ = d.engine.request("computerUse/killSwitch", json!({ "engaged": now })).await;
        }
    }
    d.hub.emit("odex:kill-switch", &d.kill_switch.load(Ordering::SeqCst));
    tray::schedule_refresh();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_consecutive_text_for_the_same_item_is_combined() {
        let mut batch = vec![];
        let delta = |id: &str, kind: &str, text: &str| {
            (
                "item/delta".into(),
                json!({
                    "threadId":"t","turnId":"turn","itemId":id,"delta":{"type":kind,"text":text}
                }),
            )
        };
        push_notification(&mut batch, delta("1", "agentMessage", "a"));
        push_notification(&mut batch, delta("1", "agentMessage", "🪐"));
        push_notification(&mut batch, delta("2", "agentMessage", "b"));
        push_notification(&mut batch, delta("2", "reasoning", "why"));
        push_notification(&mut batch, ("item/completed".into(), json!({})));
        push_notification(&mut batch, delta("2", "reasoning", "next"));
        assert_eq!(batch.len(), 5);
        assert_eq!(batch[0].1["delta"]["text"], "a🪐");
        assert_eq!(batch[4].1["delta"]["text"], "next");
    }

    #[test]
    fn config_notifications_override_the_desktop_settings() {
        let none = NotifyOverrides::from_config(&json!({ "effective": {} }));
        assert_eq!(none, NotifyOverrides::default());
        // nothing set: the desktop settings stand
        assert_eq!(none.turn_complete_pref("always"), "always");
        assert_eq!(none.turn_complete_pref("never"), "never");
        assert!(none.approvals(true) && !none.approvals(false));
        assert!(none.keep_awake(true) && !none.keep_awake(false));

        let off = NotifyOverrides::from_config(&json!({
            "effective": { "notifications": { "turn_complete": false, "approval_needed": false, "keep_awake": false } }
        }));
        assert_eq!(off.turn_complete_pref("always"), "never");
        assert!(!off.approvals(true) && !off.keep_awake(true));

        let on = NotifyOverrides::from_config(&json!({
            "effective": { "notifications": { "turn_complete": true, "approval_needed": true, "keep_awake": true } },
            // only the effective (layered) config counts
            "user": { "notifications": { "turn_complete": false } }
        }));
        assert_eq!(on.turn_complete_pref("never"), "background");
        assert_eq!(on.turn_complete_pref("background"), "background");
        assert_eq!(on.turn_complete_pref("always"), "always");
        assert!(on.approvals(false) && on.keep_awake(false));
    }
}
