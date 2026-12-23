//! App windows: the main window, pop-outs, Quick Chat and Odive.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::webview::{NewWindowResponse, PageLoadEvent};
use tauri::window::Color;
use tauri::{Manager, Webview, WebviewUrl, WebviewWindow, WebviewWindowBuilder, Window, WindowEvent};

use crate::{engine, paths, settings, Desktop};

pub const MAIN: &str = "main";
pub const QUICK_CHAT: &str = "quickchat";
pub const ODIVE: &str = "odive";
const ODIVE_WIDTH: f64 = 510.0;
const POPOUT_PREFIX: &str = "popout-";

/// Windows that host the Odex UI (as opposed to in-app browser tabs).
pub fn is_app_label(label: &str) -> bool {
    label == MAIN
        || label == QUICK_CHAT
        || label == ODIVE
        || label.starts_with(POPOUT_PREFIX)
        || label.starts_with(crate::remote::LABEL_PREFIX)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct Bounds {
    #[serde(skip_serializing_if = "Option::is_none")]
    x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    y: Option<f64>,
    width: f64,
    height: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    maximized: Option<bool>,
}

#[derive(Default)]
pub struct Wins {
    popouts: AtomicU32,
    #[cfg(windows)]
    marker: AtomicU32,
    /// The main window's last restored (not maximized) bounds, in logical pixels.
    normal: Mutex<Option<Bounds>>,
    /// Deep links that arrived before the main window could take them.
    pending_links: Mutex<Vec<String>>,
    /// UI zoom factor per window (a zoom change applies to the window it was made in).
    zoom: Mutex<std::collections::HashMap<String, f64>>,
}

pub struct WindowOptions {
    pub thread_id: Option<String>,
    pub popout: bool,
    pub panel: Option<String>,
}

fn dark(d: &Desktop, w: Option<&Window>) -> bool {
    match d.settings.str("theme").as_str() {
        "dark" => true,
        "light" => false,
        _ => w.and_then(|w| w.theme().ok()).map(|t| t == tauri::Theme::Dark).unwrap_or_else(system_dark),
    }
}

/// Whether the OS uses a dark app theme. Needed before any window exists, so a new
/// window's background matches the theme from its first frame.
fn system_dark() -> bool {
    #[cfg(windows)]
    {
        use windows::core::w;
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
        let mut light: u32 = 1;
        let mut size = std::mem::size_of::<u32>() as u32;
        // SAFETY: `light` and `size` outlive the call and describe a 4-byte buffer.
        let read = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut light as *mut u32 as *mut core::ffi::c_void),
                Some(&mut size),
            )
        };
        read.is_ok() && light == 0
    }
    #[cfg(not(windows))]
    {
        false
    }
}

fn background(dark: bool) -> Color {
    if dark {
        Color(0x16, 0x17, 0x1c, 0xff)
    } else {
        Color(0xfb, 0xfb, 0xfd, 0xff)
    }
}

/// The OS theme as the UI names it.
pub fn native_theme(d: &Desktop) -> &'static str {
    let dark = d.app.get_window(MAIN).and_then(|w| w.theme().ok()).map(|t| t == tauri::Theme::Dark).unwrap_or(false);
    if dark {
        "dark"
    } else {
        "light"
    }
}

/// Repaint window backgrounds after a theme change (avoids a flash on resize).
pub fn update_backgrounds(d: &Desktop) {
    for w in app_windows(d) {
        let _ = w.set_background_color(Some(background(dark(d, Some(&w)))));
    }
}

/// The windows that host the Odex UI.
///
/// Looked up by label, not through `webview_windows()`: once a window hosts a
/// browser tab (a second webview) Tauri no longer counts it as a "webview window".
pub fn app_windows(d: &Desktop) -> Vec<Window> {
    d.app.windows().into_iter().filter(|(l, _)| is_app_label(l)).map(|(_, w)| w).collect()
}

/// The webview showing the Odex UI in a window (it carries the window's label).
pub fn ui_webview(d: &Desktop, label: &str) -> Option<Webview> {
    d.app.get_webview(label)
}

pub fn any_focused(d: &Desktop) -> bool {
    app_windows(d).iter().any(|w| w.is_focused().unwrap_or(false))
}

/// Extra WebView2 arguments: Tauri's defaults plus anything tests ask for (`ODEX_WEBVIEW_ARGS`).
fn browser_args() -> String {
    merge_browser_args(&std::env::var("ODEX_WEBVIEW_ARGS").unwrap_or_default())
}

/// Chromium keeps only the last `--disable-features` switch, so extra ones are folded into ours.
fn merge_browser_args(extra: &str) -> String {
    let mut features = vec!["msWebOOUI", "msPdfOOUI", "msSmartScreenProtection"];
    let mut rest = Vec::new();
    for arg in extra.split_whitespace() {
        match arg.strip_prefix("--disable-features=") {
            Some(list) => features.extend(list.split(',').filter(|f| !f.is_empty())),
            None => rest.push(arg),
        }
    }
    let mut args = format!("--disable-features={}", features.join(","));
    for arg in rest {
        args.push(' ');
        args.push_str(arg);
    }
    args
}

fn is_app_url(url: &tauri::Url) -> bool {
    match url.scheme() {
        "tauri" | "about" | "blob" | "data" => true,
        "http" | "https" => {
            let host = url.host_str().unwrap_or("");
            // the bundled UI, or the Vite dev server
            host == "tauri.localhost" || (tauri::is_dev() && (host == "localhost" || host == "127.0.0.1"))
        }
        _ => false,
    }
}

fn builder<'a>(
    d: &'a Desktop,
    label: &str,
    query: &[(&str, &str)],
) -> WebviewWindowBuilder<'a, tauri::Wry, tauri::AppHandle> {
    let mut path = String::from("index.html");
    if !query.is_empty() {
        let q = url::form_urlencoded::Serializer::new(String::new()).extend_pairs(query.iter().copied()).finish();
        path.push('?');
        path.push_str(&q);
    }
    let boot = json!({
        "platform": paths::node_platform(),
        "label": label,
        "e2e": paths::e2e(),
        "dev": cfg!(debug_assertions),
        "version": env!("CARGO_PKG_VERSION"),
    });
    let mut b = WebviewWindowBuilder::new(&d.app, label, WebviewUrl::App(path.into()))
        .title("Odex")
        .visible(false)
        .background_color(background(dark(d, None)))
        .zoom_hotkeys_enabled(false)
        .general_autofill_enabled(false)
        // HTML5 drag and drop (file drops on the composer, tab and tree drags) instead of the native handler
        .disable_drag_drop_handler()
        .additional_browser_args(&browser_args())
        .initialization_script(format!("window.__ODEX_BOOT__ = {boot};"))
        // never navigate an app window away from the UI
        .on_navigation(|url| {
            if is_app_url(url) {
                return true;
            }
            if engine::is_http(url.as_str()) {
                crate::shell::open_external(url.as_str());
            }
            false
        })
        .on_new_window(|url, _features| {
            if engine::is_http(url.as_str()) {
                crate::shell::open_external(url.as_str());
            }
            NewWindowResponse::Deny
        })
        .on_page_load(|w, payload| {
            if payload.event() == PageLoadEvent::Finished && std::env::var_os("ODEX_HIDDEN").is_none() {
                let _ = w.show();
            }
        });
    #[cfg(target_os = "macos")]
    {
        b = b.title_bar_style(tauri::TitleBarStyle::Overlay).hidden_title(true);
    }
    #[cfg(not(target_os = "macos"))]
    {
        // the UI draws its own title bar and caption buttons
        b = b.decorations(false);
    }
    if let Some(dir) = paths::user_data_override() {
        b = b.data_directory(dir.join("webview"));
    }
    b
}

/// Set a window's UI zoom factor.
pub fn set_zoom(d: &Desktop, label: &str, factor: f64) {
    if let Some(w) = ui_webview(d, label) {
        let _ = w.set_zoom(factor);
    }
    d.wins.zoom.lock().unwrap().insert(label.to_string(), factor);
}

/// A window's UI zoom factor (the browser view is positioned in unzoomed pixels).
pub fn zoom_of(d: &Desktop, label: &str) -> f64 {
    d.wins.zoom.lock().unwrap().get(label).copied().unwrap_or(1.0)
}

fn finish(d: &Desktop, w: &WebviewWindow) {
    set_zoom(d, w.label(), d.settings.zoom());
    let _ = w.set_background_color(Some(background(dark(d, d.app.get_window(w.label()).as_ref()))));
    #[cfg(windows)]
    if let Some(ui) = ui_webview(d, w.label()) {
        crate::browser::platform::watch_file_drops(&ui);
    }
}

fn load_bounds(d: &Desktop) -> Bounds {
    let fallback = Bounds { x: None, y: None, width: 1360.0, height: 880.0, maximized: None };
    let Ok(text) = std::fs::read_to_string(settings::window_state_file()) else { return fallback };
    let Ok(b) = serde_json::from_str::<Bounds>(&text) else { return fallback };
    let (w, h) = (if b.width >= 200.0 { b.width } else { 1360.0 }, if b.height >= 150.0 { b.height } else { 880.0 });
    // only restore a position that is still on a screen
    let visible = match (b.x, b.y) {
        (Some(x), Some(y)) => d.app.available_monitors().unwrap_or_default().iter().any(|m| {
            let s = m.scale_factor();
            let (ax, ay) = (m.position().x as f64 / s, m.position().y as f64 / s);
            let (aw, ah) = (m.size().width as f64 / s, m.size().height as f64 / s);
            x < ax + aw - 50.0 && y < ay + ah - 50.0 && x + w > ax + 50.0 && y + h > ay + 20.0
        }),
        _ => false,
    };
    if visible {
        Bounds { width: w, height: h, ..b }
    } else {
        Bounds { x: None, y: None, width: w, height: h, maximized: b.maximized }
    }
}

fn current_bounds(w: &Window) -> Option<Bounds> {
    let s = w.scale_factor().ok()?;
    let p = w.outer_position().ok()?;
    let z = w.inner_size().ok()?;
    Some(Bounds {
        x: Some(p.x as f64 / s),
        y: Some(p.y as f64 / s),
        width: z.width as f64 / s,
        height: z.height as f64 / s,
        maximized: None,
    })
}

fn track_normal_bounds(d: &Desktop, w: &Window) {
    let restored =
        !w.is_maximized().unwrap_or(false) && !w.is_minimized().unwrap_or(false) && !w.is_fullscreen().unwrap_or(false);
    if restored {
        if let Some(b) = current_bounds(w) {
            if b.width >= 200.0 && b.height >= 150.0 {
                *d.wins.normal.lock().unwrap() = Some(b);
            }
        }
    }
}

fn save_bounds(d: &Desktop, w: &Window) {
    let Some(mut b) = (*d.wins.normal.lock().unwrap()).or_else(|| current_bounds(w)) else { return };
    b.maximized = Some(w.is_maximized().unwrap_or(false));
    if let Ok(text) = serde_json::to_string(&b) {
        let _ = paths::write_atomic(&settings::window_state_file(), text.as_bytes());
    }
}

/// Create the main window (first call) or a pop-out.
pub fn create_window(d: &Arc<Desktop>, opts: WindowOptions) -> tauri::Result<()> {
    let is_main = !opts.popout && d.app.get_window(MAIN).is_none();
    let mut query: Vec<(&str, &str)> = Vec::new();
    if let Some(t) = opts.thread_id.as_deref() {
        query.push(("thread", t));
    }
    if opts.popout {
        query.push(("popout", "1"));
    }
    if let Some(p) = opts.panel.as_deref() {
        query.push(("panel", p));
    }
    if is_main {
        let b = load_bounds(d);
        let mut wb = builder(d, MAIN, &query).inner_size(b.width, b.height).min_inner_size(520.0, 400.0);
        if let (Some(x), Some(y)) = (b.x, b.y) {
            wb = wb.position(x, y);
        }
        if b.maximized == Some(true) {
            wb = wb.maximized(true);
        }
        let w = wb.build()?;
        finish(d, &w);
        Ok(())
    } else {
        let label = format!("{POPOUT_PREFIX}{}", d.wins.popouts.fetch_add(1, Ordering::SeqCst) + 1);
        let w = builder(d, &label, &query).inner_size(900.0, 800.0).min_inner_size(520.0, 400.0).build()?;
        finish(d, &w);
        Ok(())
    }
}

/// A full window whose engine runs on `host`, reached over ssh (see [`crate::remote`]).
pub fn create_remote_window(d: &Arc<Desktop>, host: &str, command: &str) -> tauri::Result<String> {
    let label = d.remotes.next_label();
    // bound before the page loads, so its first `engineInfo` already answers for the remote
    d.remotes.open(d, &label, host, command);
    let built = builder(d, &label, &[("remote", host)]).inner_size(1180.0, 800.0).min_inner_size(520.0, 400.0).build();
    match built {
        Ok(w) => {
            finish(d, &w);
            Ok(label)
        }
        Err(e) => {
            d.remotes.close(&label);
            Err(e)
        }
    }
}

/// The small Quick Chat window (one at a time): a projectless chat, thread view and composer only.
pub fn open_quick_chat(d: &Arc<Desktop>) {
    if let Some(w) = d.app.get_window(QUICK_CHAT) {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
        return;
    }
    let built = builder(d, QUICK_CHAT, &[("quickchat", "1")])
        .title("Odex Quick Chat")
        .inner_size(520.0, 640.0)
        .min_inner_size(380.0, 360.0)
        .always_on_top(d.settings.bool("quickChatOnTop"))
        .build();
    if let Ok(w) = built {
        finish(d, &w);
    }
}

/// WebView2 creation has to run off the UI thread, including from tray and hotkey callbacks.
pub fn launch_odive(d: &Arc<Desktop>) {
    let d = d.clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = open_odive(&d) {
            tracing::warn!("Could not open Odive: {e}");
        }
    });
}

pub fn open_odive(d: &Arc<Desktop>) -> tauri::Result<()> {
    if let Some(w) = d.app.get_window(ODIVE) {
        w.unminimize()?;
        w.show()?;
        w.set_focus()?;
        d.hub.emit_to(ODIVE, "odex:command", &json!({"command": "focusOdive"}));
        return Ok(());
    }
    let zoom = d.settings.zoom();
    let mut b = builder(d, ODIVE, &[("odive", "1")])
        .title("Odive")
        .decorations(false)
        .always_on_top(true)
        .resizable(false)
        .maximizable(false)
        .inner_size(ODIVE_WIDTH * zoom, 148.0 * zoom);
    let screen = d.app.cursor_position().ok().and_then(|p| d.app.monitor_from_point(p.x, p.y).ok().flatten());
    if let Some(m) = screen.or_else(|| d.app.primary_monitor().ok().flatten()) {
        let area = m.work_area();
        let s = m.scale_factor();
        b = b.position(
            area.position.x as f64 / s + (area.size.width as f64 / s - ODIVE_WIDTH * zoom).max(0.) / 2.,
            area.position.y as f64 / s + 18.,
        );
    }
    let w = b.build()?;
    finish(d, &w);
    Ok(())
}

/// Match the native window to the compact bar or expanded transcript.
pub fn size_odive(d: &Desktop, height: f64) {
    if let Some(w) = d.app.get_window(ODIVE) {
        let zoom = zoom_of(d, ODIVE);
        let mut size = tauri::LogicalSize::new(ODIVE_WIDTH * zoom, height.clamp(90., 560.) * zoom);
        if let Ok(Some(m)) = w.current_monitor() {
            let area = m.work_area();
            let scale = m.scale_factor();
            size.width = size.width.min(area.size.width as f64 / scale);
            size.height = size.height.min(area.size.height as f64 / scale - 24.);
            // Keep the composer reachable when a reply expands a bar dragged near the bottom.
            if let Ok(pos) = w.outer_position() {
                let bottom = area.position.y + area.size.height as i32;
                let y = pos.y.min(bottom - (size.height * scale).ceil() as i32).max(area.position.y);
                if y != pos.y {
                    let _ = w.set_position(tauri::PhysicalPosition::new(pos.x, y));
                }
            }
        }
        let _ = w.set_size(size);
    }
}

/// This click-through ring has no host bridge or app capability. The screenshot
/// in the transcript remains available on all platforms after the ring fades.
#[cfg(windows)]
pub fn point_odive(d: &Arc<Desktop>, x: i32, y: i32) -> tauri::Result<()> {
    let generation = d.wins.marker.fetch_add(1, Ordering::SeqCst) + 1;
    let w = match d.app.get_webview_window("odive-marker") {
        Some(w) => w,
        None => {
            let mut b = WebviewWindowBuilder::new(&d.app, "odive-marker", WebviewUrl::App("odive-marker.html".into()))
                .title("")
                .decorations(false)
                .transparent(true)
                .shadow(false)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .focused(false)
                .focusable(false)
                .visible(false)
                .inner_size(56., 56.)
                .additional_browser_args(&browser_args());
            if let Some(dir) = paths::user_data_override() {
                b = b.data_directory(dir.join("webview"));
            }
            b.build()?
        }
    };
    if d.app.get_window(ODIVE).is_none() {
        return w.destroy();
    }
    w.set_ignore_cursor_events(true)?;
    let scale = d.app.monitor_from_point(x.into(), y.into())?.map(|m| m.scale_factor()).unwrap_or(1.);
    let half = (28. * scale).round() as i32;
    w.set_position(tauri::PhysicalPosition::new(x - half, y - half))?;
    if d.wins.marker.load(Ordering::SeqCst) == generation && !d.kill_switch.load(Ordering::SeqCst) {
        w.show()?;
    }
    let d = d.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(7)).await;
        if d.wins.marker.load(Ordering::SeqCst) == generation {
            let _ = w.hide();
        }
    });
    Ok(())
}

#[cfg(windows)]
pub fn clear_odive_point(d: &Desktop) {
    d.wins.marker.fetch_add(1, Ordering::SeqCst);
    if let Some(w) = d.app.get_window("odive-marker") {
        let _ = w.hide();
    }
}

/// Show (creating it if needed) and focus the main window.
pub fn show_main(d: &Arc<Desktop>) -> Option<Window> {
    let w = match d.app.get_window(MAIN) {
        Some(w) => w,
        None => {
            create_window(d, WindowOptions { thread_id: None, popout: false, panel: None }).ok()?;
            d.app.get_window(MAIN)?
        }
    };
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
    Some(w)
}

/// Make sure some window can show a prompt.
pub fn ensure_main(d: &Arc<Desktop>) {
    if app_windows(d).is_empty() {
        let d = d.clone();
        let _ = d.app.clone().run_on_main_thread(move || {
            let _ = create_window(&d, WindowOptions { thread_id: None, popout: false, panel: None });
        });
    }
}

/// Send a command to the main window's UI (`newThread`, `openThread`, `nextAttention`).
pub fn command_main(d: &Arc<Desktop>, command: &str, thread_id: Option<&str>) {
    show_main(d);
    let mut payload = json!({ "command": command });
    if let Some(t) = thread_id {
        payload["threadId"] = json!(t);
    }
    d.hub.emit_to(MAIN, "odex:command", &payload);
}

// ------------------------------------------------------------------ deep links

pub fn find_deep_link(argv: &[String]) -> Option<String> {
    argv.iter().find(|a| a.starts_with("odex://")).cloned()
}

/// Hand an `odex://` link to the main window; it is kept until the window can take it.
pub fn deliver_deep_link(d: &Arc<Desktop>, url: String) {
    show_main(d);
    if d.hub.is_attached(MAIN) {
        d.hub.emit_to(MAIN, "odex:deeplink", &url);
    } else {
        d.wins.pending_links.lock().unwrap().push(url);
    }
}

/// A window attached its channel: deliver what was waiting for it.
pub fn on_attached(d: &Arc<Desktop>, label: &str) {
    if label == MAIN {
        let links: Vec<String> = std::mem::take(&mut *d.wins.pending_links.lock().unwrap());
        for l in links {
            d.hub.emit_to(MAIN, "odex:deeplink", &l);
        }
    }
}

// ---------------------------------------------------------------------- events

fn emit_window_state(d: &Desktop, w: &Window) {
    d.hub.emit_to(
        w.label(),
        "odex:window-state",
        &json!({
            "maximized": w.is_maximized().unwrap_or(false),
            "fullscreen": w.is_fullscreen().unwrap_or(false),
            "focused": w.is_focused().unwrap_or(false),
        }),
    );
}

pub fn window_state(w: &Window) -> serde_json::Value {
    json!({
        "maximized": w.is_maximized().unwrap_or(false),
        "fullscreen": w.is_fullscreen().unwrap_or(false),
        "focused": w.is_focused().unwrap_or(false),
    })
}

pub fn on_window_event(d: &Arc<Desktop>, label: &str, event: &WindowEvent) {
    if !is_app_label(label) {
        return;
    }
    let window = d.app.get_window(label);
    match event {
        WindowEvent::CloseRequested { api, .. } => {
            if label == MAIN {
                if let Some(w) = &window {
                    save_bounds(d, w);
                    let quitting = d.quitting.load(Ordering::SeqCst);
                    if d.settings.bool("keepRunningInTray") && !quitting && !paths::e2e() {
                        api.prevent_close();
                        let _ = w.hide();
                        return;
                    }
                }
            }
            // browser tabs outlive the window that showed them
            d.browser.window_closing(d, label);
        }
        WindowEvent::Destroyed => {
            if label == ODIVE {
                if let Some(scope) = d.browser.scope(label) {
                    if let Some(id) = scope.strip_prefix("thread:") {
                        d.engine.interrupt_odive(id);
                    }
                }
                #[cfg(windows)]
                {
                    clear_odive_point(d);
                    if let Some(marker) = d.app.get_window("odive-marker") {
                        let _ = marker.destroy();
                    }
                }
            }
            d.wins.zoom.lock().unwrap().remove(label);
            d.hub.detach(label);
            d.remotes.close(label);
            d.watchers.drop_owner(label);
            d.browser.window_closed(d, label);
        }
        WindowEvent::Moved(_) => {
            if let Some(w) = &window {
                if label == MAIN {
                    track_normal_bounds(d, w);
                }
                d.browser.window_moved(label);
            }
        }
        WindowEvent::Resized(_) => {
            if let Some(w) = &window {
                if label == MAIN {
                    track_normal_bounds(d, w);
                }
                emit_window_state(d, w);
            }
        }
        WindowEvent::Focused(_) => {
            if let Some(w) = &window {
                emit_window_state(d, w);
            }
        }
        WindowEvent::ThemeChanged(_) => {
            update_backgrounds(d);
            if label == MAIN {
                d.hub.emit("odex:native-theme", &native_theme(d));
            }
        }
        _ => {}
    }
}

/// Quit for real (the tray's Quit, the UI's Quit, an update install).
pub fn quit(d: &Arc<Desktop>) {
    d.quitting.store(true, Ordering::SeqCst);
    d.remotes.close_all();
    if let Some(w) = d.app.get_window(MAIN) {
        save_bounds(d, &w);
    }
    d.app.exit(0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folds_extra_disabled_features_into_one_switch() {
        assert_eq!(merge_browser_args(""), "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection");
        assert_eq!(
            merge_browser_args("--remote-debugging-port=9222 --disable-features=CalculateNativeWinOcclusion"),
            "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion --remote-debugging-port=9222"
        );
    }

    #[test]
    fn knows_its_own_windows() {
        assert!(is_app_label("main") && is_app_label("quickchat") && is_app_label("popout-3"));
        assert!(is_app_label("remote-1"));
        assert!(is_app_label(ODIVE));
        assert!(!is_app_label("odive-marker"));
        assert!(!is_app_label("browser-b1"));
    }
}
