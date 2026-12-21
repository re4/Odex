//! WebView2 specifics: the DevTools protocol bridge, navigation state, key
//! forwarding and downloads for browser tabs, plus the hooks app windows need.
//!
//! WebView2 objects belong to the UI thread: every COM call here runs inside
//! `with_webview` (which hops to it), and handlers that need to call back into
//! the app do so from a spawned task rather than from inside the COM callback.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tauri::Webview;
use tokio::sync::oneshot;
use webview2_com::Microsoft::Web::WebView2::Win32::*;
use webview2_com::{
    take_pwstr, AcceleratorKeyPressedEventHandler, CallDevToolsProtocolMethodCompletedHandler,
    DevToolsProtocolEventReceivedEventHandler, DownloadStartingEventHandler, HistoryChangedEventHandler,
    ProcessFailedEventHandler, SourceChangedEventHandler, WebMessageReceivedEventHandler,
};
use windows::core::{Interface, BOOL, HSTRING, PWSTR};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_CONTROL, VK_MENU, VK_SHIFT};

use super::EventQueue;
use crate::{desktop, dialogs};

pub const SUPPORTS_CDP: bool = true;

/// Tabs keep rendering while parked off-screen or behind other windows.
pub const BROWSER_ARGS: &str =
    "--disable-features=msWebOOUI,msPdfOOUI,CalculateNativeWinOcclusion --disable-backgrounding-occluded-windows";

/// CDP events the engine's browser bridge folds into its page log.
const CDP_EVENTS: &[&str] = &[
    "Runtime.consoleAPICalled",
    "Runtime.exceptionThrown",
    "Log.entryAdded",
    "Network.requestWillBeSent",
    "Network.responseReceived",
    "Network.loadingFinished",
    "Network.loadingFailed",
    "Page.frameNavigated",
    "Page.frameStartedLoading",
    "Page.navigatedWithinDocument",
    "Page.loadEventFired",
    "Page.javascriptDialogOpening",
    "Page.javascriptDialogClosed",
    "Inspector.targetCrashed",
    "Target.targetCrashed",
];

/// App shortcuts that keep working while a page has focus (forwarded to the UI).
const FORWARDED_KEYS: &[&str] = &[
    "Mod+K",
    "Mod+Shift+P",
    "Mod+T",
    "Mod+W",
    "Mod+L",
    "Mod+N",
    "Mod+B",
    "Mod+J",
    "Mod+,",
    "Mod+/",
    "Mod+`",
    "Mod+Shift+B",
    "Mod+Shift+E",
    "F11",
];

type Com<T> = windows::core::Result<T>;

fn core_of(pw: &tauri::webview::PlatformWebview) -> Com<ICoreWebView2> {
    // SAFETY: called on the UI thread that owns the controller.
    unsafe { pw.controller().CoreWebView2() }
}

fn read_string(f: impl FnOnce(*mut PWSTR) -> Com<()>) -> String {
    let mut s = PWSTR::null();
    match f(&mut s) {
        Ok(()) => take_pwstr(s),
        Err(_) => String::new(),
    }
}

fn read_bool(f: impl FnOnce(*mut BOOL) -> Com<()>) -> bool {
    let mut b = BOOL::default();
    f(&mut b).is_ok() && b.as_bool()
}

/// Run on a worker: COM callbacks must not call back into the window system re-entrantly.
fn later(f: impl FnOnce() + Send + 'static) {
    tauri::async_runtime::spawn_blocking(f);
}

// ---------------------------------------------------------------- tab hooks

fn key_name(vk: u32) -> Option<String> {
    Some(match vk {
        0x30..=0x39 | 0x41..=0x5A => char::from_u32(vk)?.to_string(),
        0x70..=0x7B => format!("F{}", vk - 0x6F),
        0xBC => ",".into(),
        0xBF => "/".into(),
        0xC0 => "`".into(),
        _ => return None,
    })
}

enum KeyAction {
    Command(&'static str),
    Forward(String),
}

/// What an accelerator pressed in a page does in Odex (`None`: leave it to the page).
fn key_action(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<KeyAction> {
    const VK_LEFT: u32 = 0x25;
    const VK_RIGHT: u32 = 0x27;
    const VK_F5: u32 = 0x74;
    const VK_F12: u32 = 0x7B;
    if vk == VK_F5 || (ctrl && !alt && vk == 'R' as u32) {
        return Some(KeyAction::Command(if shift { "hardReload" } else { "reload" }));
    }
    if vk == VK_F12 || (ctrl && shift && vk == 'I' as u32) {
        return Some(KeyAction::Command("devtools"));
    }
    if alt && !ctrl && (vk == VK_LEFT || vk == VK_RIGHT) {
        return Some(KeyAction::Command(if vk == VK_LEFT { "back" } else { "forward" }));
    }
    let mut keys = String::new();
    if ctrl {
        keys.push_str("Mod+");
    }
    if alt {
        keys.push_str("Alt+");
    }
    if shift {
        keys.push_str("Shift+");
    }
    keys.push_str(&key_name(vk)?);
    FORWARDED_KEYS.contains(&keys.as_str()).then_some(KeyAction::Forward(keys))
}

fn run_key_action(id: String, action: KeyAction) {
    later(move || {
        let d = desktop();
        match action {
            KeyAction::Command(c) => d.browser.command(&id, c),
            KeyAction::Forward(k) => d.browser.forward_key(&d, &id, &k),
        }
    });
}

/// Apply an accelerator as if it had been pressed in a tab (tests: the OS key
/// delivery itself is not simulated). Returns whether Odex handles the key.
pub fn press_key(id: &str, vk: u32, ctrl: bool, shift: bool, alt: bool) -> bool {
    match key_action(vk, ctrl, shift, alt) {
        Some(action) => {
            run_key_action(id.to_string(), action);
            true
        }
        None => false,
    }
}

thread_local! {
    /// Downloads waiting for the user's answer (COM objects stay on the UI thread).
    static DOWNLOADS: RefCell<HashMap<u64, (ICoreWebView2DownloadStartingEventArgs, ICoreWebView2Deferral)>> = RefCell::new(HashMap::new());
}
static NEXT_DOWNLOAD: AtomicU64 = AtomicU64::new(1);

/// Hook a new tab: address and history state, crashes, keys and downloads.
pub fn attach(webview: &Webview, id: &str) {
    let id = id.to_string();
    let _ = webview.with_webview(move |pw| {
        let hook = || -> Com<()> {
            let core = core_of(&pw)?;
            let controller = pw.controller();
            let mut token = 0i64;
            // SAFETY: registering handlers on the UI thread; the closures only run there.
            unsafe {
                let report = {
                    let id = id.clone();
                    move |core: Option<ICoreWebView2>, with_url: bool| {
                        let Some(core) = core else { return };
                        let url = with_url.then(|| read_string(|s| core.Source(s)));
                        let back = read_bool(|b| core.CanGoBack(b));
                        let forward = read_bool(|b| core.CanGoForward(b));
                        let id = id.clone();
                        later(move || {
                            let d = desktop();
                            d.browser.on_source(&d, &id, url, back, forward);
                        });
                    }
                };
                let on_source = report.clone();
                core.add_SourceChanged(
                    &SourceChangedEventHandler::create(Box::new(move |core, _| {
                        on_source(core, true);
                        Ok(())
                    })),
                    &mut token,
                )?;
                core.add_HistoryChanged(
                    &HistoryChangedEventHandler::create(Box::new(move |core, _| {
                        report(core, false);
                        Ok(())
                    })),
                    &mut token,
                )?;
                let crashed = id.clone();
                core.add_ProcessFailed(
                    &ProcessFailedEventHandler::create(Box::new(move |_, _| {
                        let id = crashed.clone();
                        later(move || {
                            let d = desktop();
                            d.browser.on_crashed(&d, &id);
                        });
                        Ok(())
                    })),
                    &mut token,
                )?;
                let keys = id.clone();
                controller.add_AcceleratorKeyPressed(
                    &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                        args.KeyEventKind(&mut kind)?;
                        if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                            && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                        {
                            return Ok(());
                        }
                        let mut vk = 0u32;
                        args.VirtualKey(&mut vk)?;
                        let down = |key: u16| GetKeyState(key as i32) < 0;
                        let Some(action) = key_action(vk, down(VK_CONTROL.0), down(VK_SHIFT.0), down(VK_MENU.0)) else {
                            return Ok(());
                        };
                        args.SetHandled(true)?;
                        run_key_action(keys.clone(), action);
                        Ok(())
                    })),
                    &mut token,
                )?;
                let download_tab = id.clone();
                core.cast::<ICoreWebView2_4>()?.add_DownloadStarting(
                    &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let url = read_string(|s| args.DownloadOperation().and_then(|op| op.Uri(s)));
                        let suggested = read_string(|s| args.ResultFilePath(s));
                        let filename = Path::new(&suggested)
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "download".into());
                        // Defer while the destination is chosen off the UI thread.
                        let deferral = args.GetDeferral()?;
                        let key = NEXT_DOWNLOAD.fetch_add(1, Ordering::SeqCst);
                        DOWNLOADS.with(|m| m.borrow_mut().insert(key, (args, deferral)));
                        let tab = download_tab.clone();
                        tauri::async_runtime::spawn(async move {
                            let d = desktop();
                            let window = d.browser.window_of(&tab).unwrap_or_else(|| crate::windows::MAIN.to_string());
                            let dest = if d.browser.automatic_download(&d, &tab) {
                                crate::browser::download_destination(&crate::paths::downloads_dir(), &filename)
                                    .map_err(|e| tracing::warn!("Could not save agent download: {e}"))
                                    .ok()
                            } else {
                                dialogs::ask_download(&d, &window, &url, &filename).await
                            };
                            let _ = d.app.run_on_main_thread(move || {
                                let Some((args, deferral)) = DOWNLOADS.with(|m| m.borrow_mut().remove(&key)) else {
                                    return;
                                };
                                // back on the UI thread that owns these objects
                                match dest {
                                    Some(path) => {
                                        if args.SetResultFilePath(&HSTRING::from(path.as_os_str())).is_err() {
                                            let _ = args.SetCancel(true);
                                        }
                                    }
                                    None => {
                                        let _ = args.SetCancel(true);
                                    }
                                }
                                let _ = deferral.Complete();
                            });
                        });
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            Ok(())
        };
        if let Err(e) = hook() {
            tracing::warn!("browser tab hooks failed: {e}");
        }
    });
}

/// Start collecting the CDP events the engine reads with the `events` action.
pub fn listen_events(webview: &Webview, events: EventQueue) {
    let _ = webview.with_webview(move |pw| {
        let Ok(core) = core_of(&pw) else { return };
        for name in CDP_EVENTS {
            let events = events.clone();
            // SAFETY: UI thread; the receiver and handler stay owned by the webview.
            unsafe {
                let Ok(receiver) = core.GetDevToolsProtocolEventReceiver(&HSTRING::from(*name)) else { continue };
                let mut token = 0i64;
                let _ = receiver.add_DevToolsProtocolEventReceived(
                    &DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let json = read_string(|s| args.ParameterObjectAsJson(s));
                        let params = serde_json::from_str::<Value>(&json).unwrap_or(Value::Null);
                        let mut q = events.lock().unwrap_or_else(|e| e.into_inner());
                        q.push_back(serde_json::json!({ "method": name, "params": params }));
                        while q.len() > super::MAX_EVENTS {
                            q.pop_front();
                        }
                        Ok(())
                    })),
                    &mut token,
                );
            }
        }
    });
}

/// Send a DevTools protocol command to a tab and return its result.
pub async fn cdp(webview: &Webview, method: &str, params: &Value) -> Result<Value, String> {
    let (tx, rx) = oneshot::channel::<Result<String, String>>();
    let tx = Arc::new(Mutex::new(Some(tx)));
    let (method_s, params_s) = (method.to_string(), params.to_string());
    let tx_call = tx.clone();
    let dispatched = webview.with_webview(move |pw| {
        let reply = tx_call.clone();
        let call = || -> Com<()> {
            let core = core_of(&pw)?;
            let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json: String| {
                if let Some(tx) = reply.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    let _ = tx.send(match result {
                        Ok(()) => Ok(json),
                        // the protocol error rides in the JSON; the HRESULT only says "failed"
                        Err(e) => Err(serde_json::from_str::<Value>(&json)
                            .ok()
                            .and_then(|v| v.get("message").and_then(Value::as_str).map(String::from))
                            .unwrap_or_else(|| e.message())),
                    });
                }
                Ok(())
            }));
            // SAFETY: UI thread; the handler is released by WebView2 after it runs.
            unsafe {
                core.CallDevToolsProtocolMethod(
                    &HSTRING::from(method_s.as_str()),
                    &HSTRING::from(params_s.as_str()),
                    &handler,
                )
            }
        };
        if let Err(e) = call() {
            if let Some(tx) = tx_call.lock().unwrap_or_else(|e| e.into_inner()).take() {
                let _ = tx.send(Err(e.message()));
            }
        }
    });
    if dispatched.is_err() {
        return Err("the tab is closed".into());
    }
    drop(tx);
    match rx.await {
        Ok(Ok(json)) => Ok(serde_json::from_str(&json).unwrap_or(Value::Null)),
        Ok(Err(e)) => Err(if e.is_empty() { format!("{method} failed") } else { e }),
        Err(_) => Err("the tab is closed".into()),
    }
}

fn with_core(webview: &Webview, f: impl FnOnce(&ICoreWebView2) -> Com<()> + Send + 'static) {
    let _ = webview.with_webview(move |pw| {
        if let Ok(core) = core_of(&pw) {
            let _ = f(&core);
        }
    });
}

pub fn go_back(w: &Webview) {
    // SAFETY (here and below): the closure runs on the UI thread.
    with_core(w, |c| unsafe {
        if read_bool(|b| c.CanGoBack(b)) {
            c.GoBack()?;
        }
        Ok(())
    });
}

pub fn go_forward(w: &Webview) {
    with_core(w, |c| unsafe {
        if read_bool(|b| c.CanGoForward(b)) {
            c.GoForward()?;
        }
        Ok(())
    });
}

pub fn stop(w: &Webview) {
    with_core(w, |c| unsafe { c.Stop() });
}

/// Reload ignoring the cache.
pub fn hard_reload(w: &Webview) {
    let w = w.clone();
    tauri::async_runtime::spawn(async move {
        if cdp(&w, "Page.reload", &serde_json::json!({ "ignoreCache": true })).await.is_err() {
            let _ = w.reload();
        }
    });
}

// ------------------------------------------------------------- app windows

static DROPS: Mutex<Option<HashMap<String, Vec<String>>>> = Mutex::new(None);

/// Hooks for a window that hosts the Odex UI.
///
/// - Browser accelerators (F5, Ctrl+R, Ctrl+F, Ctrl+P, …) are turned off: the UI has its own shortcuts.
/// - Dropped or pasted `File` objects reach the host through
///   `postMessageWithAdditionalObjects`, which is how the UI learns their paths. The message
///   itself must be a string: the webview stops at the first handler that fails, and Tauri's
///   own (earlier) handler rejects anything else.
pub fn watch_file_drops(ui: &Webview) {
    let _ = ui.with_webview(|pw| {
        let hook = || -> Com<()> {
            let core = core_of(&pw)?;
            // SAFETY: UI thread.
            unsafe {
                if let Ok(s3) = core.Settings()?.cast::<ICoreWebView2Settings3>() {
                    s3.SetAreBrowserAcceleratorKeysEnabled(false)?;
                }
                let mut token = 0i64;
                core.add_WebMessageReceived(
                    &WebMessageReceivedEventHandler::create(Box::new(|_, args| {
                        let Some(args) = args else { return Ok(()) };
                        let Ok(args2) = args.cast::<ICoreWebView2WebMessageReceivedEventArgs2>() else { return Ok(()) };
                        // the message is a string (see `pathForFile` in the bridge) holding JSON
                        let json = read_string(|s| args.WebMessageAsJson(s));
                        let msg = match serde_json::from_str::<Value>(&json) {
                            Ok(Value::String(inner)) => serde_json::from_str::<Value>(&inner).unwrap_or(Value::Null),
                            Ok(v) => v,
                            Err(_) => return Ok(()),
                        };
                        let Some(key) = msg.pointer("/payload/odexFiles").and_then(Value::as_str) else {
                            return Ok(());
                        };
                        let mut paths = Vec::new();
                        if let Ok(objects) = args2.AdditionalObjects() {
                            let mut count = 0u32;
                            objects.Count(&mut count)?;
                            for i in 0..count {
                                let path = objects
                                    .GetValueAtIndex(i)
                                    .ok()
                                    .and_then(|o| o.cast::<ICoreWebView2File>().ok())
                                    .map(|f| read_string(|s| f.Path(s)))
                                    .unwrap_or_default();
                                paths.push(path);
                            }
                        }
                        DROPS
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .get_or_insert_with(HashMap::new)
                            .insert(key.to_string(), paths);
                        Ok(())
                    })),
                    &mut token,
                )?;
            }
            Ok(())
        };
        if let Err(e) = hook() {
            tracing::warn!("window hooks failed: {e}");
        }
    });
}

/// A UI webview's settings as WebView2 reports them (tests: the window hooks really applied).
pub async fn ui_settings(ui: &Webview) -> Value {
    let (tx, rx) = oneshot::channel();
    let _ = ui.with_webview(move |pw| {
        let read = || -> Com<Value> {
            let core = core_of(&pw)?;
            // SAFETY: UI thread.
            unsafe {
                let settings = core.Settings()?;
                let accelerators = settings
                    .cast::<ICoreWebView2Settings3>()
                    .ok()
                    .map(|s| read_bool(|b| s.AreBrowserAcceleratorKeysEnabled(b)));
                let non_client = settings
                    .cast::<ICoreWebView2Settings9>()
                    .ok()
                    .map(|s| read_bool(|b| s.IsNonClientRegionSupportEnabled(b)));
                Ok(serde_json::json!({
                    "browserAcceleratorKeys": accelerators,
                    "nonClientRegionSupport": non_client,
                    "statusBar": read_bool(|b| settings.IsStatusBarEnabled(b)),
                }))
            }
        };
        let _ = tx.send(read().unwrap_or(Value::Null));
    });
    rx.await.unwrap_or(Value::Null)
}

/// Paths of the files the UI posted under `token` (empty strings for in-memory files).
pub async fn dropped_paths(token: &str) -> Vec<String> {
    for _ in 0..40 {
        if let Some(paths) = DROPS.lock().unwrap_or_else(|e| e.into_inner()).as_mut().and_then(|m| m.remove(token)) {
            return paths;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forwarded(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<String> {
        match key_action(vk, ctrl, shift, alt) {
            Some(KeyAction::Forward(k)) => Some(k),
            _ => None,
        }
    }

    fn command(vk: u32, ctrl: bool, shift: bool, alt: bool) -> Option<&'static str> {
        match key_action(vk, ctrl, shift, alt) {
            Some(KeyAction::Command(c)) => Some(c),
            _ => None,
        }
    }

    #[test]
    fn maps_page_shortcuts() {
        assert_eq!(command(0x74, false, false, false), Some("reload"));
        assert_eq!(command('R' as u32, true, true, false), Some("hardReload"));
        assert_eq!(command('I' as u32, true, true, false), Some("devtools"));
        assert_eq!(command(0x25, false, false, true), Some("back"));
        assert_eq!(forwarded('K' as u32, true, false, false).as_deref(), Some("Mod+K"));
        assert_eq!(forwarded('P' as u32, true, true, false).as_deref(), Some("Mod+Shift+P"));
        assert_eq!(forwarded(0xBC, true, false, false).as_deref(), Some("Mod+,"));
        assert_eq!(forwarded(0x7A, false, false, false).as_deref(), Some("F11"));
        // not ours: the page keeps it
        assert!(key_action('C' as u32, true, false, false).is_none());
        assert!(key_action('K' as u32, true, false, true).is_none());
    }
}
