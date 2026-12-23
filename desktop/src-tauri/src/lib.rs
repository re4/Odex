//! The Odex desktop app.
//!
//! A native shell (Tauri on the OS webview: WebView2, WKWebView, WebKitGTK)
//! that hosts the React UI and links the engine in-process. It replaces the
//! Electron main process: windows, tray, terminals, the in-app browser, file
//! access, secrets, notifications and updates all live here.

mod browser;
mod dialogs;
mod e2e;
mod editor;
mod engine;
mod fsx;
mod hub;
mod ipc;
mod logging;
mod notify;
mod paths;
mod power;
mod preview;
mod remote;
mod rogue;
mod scheduler;
mod secrets;
mod settings;
mod shell;
mod shortcuts;
#[cfg(windows)]
mod speech;
mod terminals;
mod tray;
mod updater;
mod windows;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use tauri::{AppHandle, RunEvent};

pub struct ThreadStatus {
    pub status: String,
    pub name: String,
    pub subagent: bool,
    pub attention: notify::Attention,
}

/// Everything the host keeps, shared by every module.
pub struct Desktop {
    pub app: AppHandle,
    pub hub: hub::Hub,
    pub settings: settings::Settings,
    pub engine: engine::EngineHost,
    pub server: engine::ServerRequests,
    /// Windows whose engine runs on another machine, over ssh.
    pub remotes: remote::Remotes,
    pub terminals: terminals::Terminals,
    pub browser: browser::Browser,
    pub watchers: fsx::Watchers,
    pub preview: preview::Preview,
    pub updater: updater::Updater,
    pub tray: tray::Tray,
    pub wins: windows::Wins,
    pub e2e: e2e::Hooks,
    /// Status and name of the threads the engine told us about (tray, notifications).
    pub threads: Mutex<HashMap<String, ThreadStatus>>,
    /// `[notifications]` from config.toml: what is set there overrides the desktop settings.
    pub notify: Mutex<engine::NotifyOverrides>,
    pub kill_switch: AtomicBool,
    pub quitting: AtomicBool,
}

static DESKTOP: OnceLock<Arc<Desktop>> = OnceLock::new();

/// The app state. Available from `setup` on.
pub fn desktop() -> Arc<Desktop> {
    DESKTOP.get().expect("the app is not set up yet").clone()
}

pub fn try_desktop() -> Option<Arc<Desktop>> {
    DESKTOP.get().cloned()
}

const HOTKEY_SETTINGS: [&str; 4] = ["killSwitchHotkey", "appshotHotkey", "quickChatHotkey", "odiveHotkey"];

/// Merge a settings patch, save it, tell every window and apply what the host acts on.
pub fn apply_settings(d: &Arc<Desktop>, patch: settings::SettingsMap) -> settings::SettingsMap {
    let hotkeys_changed =
        HOTKEY_SETTINGS.iter().any(|k| patch.get(*k).is_some_and(|v| v.as_str() != Some(d.settings.str(k).as_str())));
    let next = d.settings.patch(patch);
    d.hub.emit("odex:settings", &next);
    windows::update_backgrounds(d);
    if hotkeys_changed {
        shortcuts::register(d);
    }
    tray::schedule_refresh();
    d.updater.on_settings(d);
    next
}

/// `odex://` links open the app. Packaged builds register themselves at startup
/// (a registry write on Windows); a dev build only when `ODEX_REGISTER_PROTOCOL` is set.
fn register_protocol() {
    #[cfg(windows)]
    {
        if !paths::is_packaged() && std::env::var_os("ODEX_REGISTER_PROTOCOL").is_none() {
            return;
        }
        if paths::e2e() {
            return;
        }
        let Ok(exe) = std::env::current_exe() else { return };
        std::thread::spawn(move || {
            use std::os::windows::process::CommandExt;
            let reg = |args: &[&str]| {
                let _ = std::process::Command::new("reg.exe").args(args).creation_flags(0x0800_0000).output();
            };
            let command = format!("\"{}\" \"%1\"", exe.display());
            reg(&["add", r"HKCU\Software\Classes\odex", "/ve", "/d", "URL:odex", "/f"]);
            reg(&["add", r"HKCU\Software\Classes\odex", "/v", "URL Protocol", "/d", "", "/f"]);
            reg(&["add", r"HKCU\Software\Classes\odex\shell\open\command", "/ve", "/d", &command, "/f"]);
        });
    }
}

fn setup(app: &AppHandle) {
    let d = Arc::new(Desktop {
        app: app.clone(),
        hub: Default::default(),
        settings: settings::Settings::load(),
        engine: Default::default(),
        server: Default::default(),
        remotes: Default::default(),
        terminals: Default::default(),
        browser: Default::default(),
        watchers: Default::default(),
        preview: Default::default(),
        updater: Default::default(),
        tray: Default::default(),
        wins: Default::default(),
        e2e: Default::default(),
        threads: Default::default(),
        notify: Default::default(),
        kill_switch: AtomicBool::new(false),
        quitting: AtomicBool::new(false),
    });
    if DESKTOP.set(d.clone()).is_err() {
        return;
    }
    scheduler::take_over();
    register_protocol();
    // before the engine is built: it opens the MCP token store when it starts
    secrets::install_token_sealer();
    d.engine.spawn_forwarder();
    {
        let d = d.clone();
        tauri::async_runtime::spawn(async move { d.engine.start().await });
    }
    d.updater.init(&d);
    if let Err(e) = windows::create_window(&d, windows::WindowOptions { thread_id: None, popout: false, panel: None }) {
        tracing::error!("could not create the main window: {e}");
    }
    tray::init(&d);
    shortcuts::register(&d);
    // a link that started the app waits for the main window to take it
    if let Some(link) = windows::find_deep_link(&std::env::args().collect::<Vec<_>>()) {
        windows::deliver_deep_link(&d, link);
    }
}

fn shutdown(d: &Arc<Desktop>) {
    use tauri_plugin_global_shortcut::GlobalShortcutExt;
    let _ = d.app.global_shortcut().unregister_all();
    power::set_keep_awake(false);
    d.terminals.kill_all();
    d.browser.flush_history();
    d.engine.stop_blocking();
    if d.settings.bool("keepSchedulingOnQuit") {
        if let Err(e) = scheduler::handoff() {
            tracing::error!("Unable to start scheduler: {e}");
        }
    }
}

pub fn run() {
    logging::init();
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--scheduler")) {
        if let Err(e) = scheduler::run() {
            tracing::error!("Scheduler failed: {e}");
        }
        return;
    }
    let mut builder = tauri::Builder::default();
    // Tests and side-by-side dev runs (ODEX_USER_DATA) are their own instance.
    if paths::user_data_override().is_none() {
        builder = builder.plugin(tauri_plugin_single_instance::init(|_app, argv, _cwd| {
            let Some(d) = try_desktop() else { return };
            match windows::find_deep_link(&argv) {
                Some(link) => windows::deliver_deep_link(&d, link),
                None => {
                    windows::show_main(&d);
                }
            }
        }));
    }
    let app = builder
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .register_asynchronous_uri_scheme_protocol(preview::SCHEME, |_ctx, request, responder| {
            // files are read off the UI thread
            tauri::async_runtime::spawn_blocking(move || match try_desktop() {
                Some(d) => responder.respond(d.preview.handle(&request)),
                None => responder.respond(tauri::http::Response::builder().status(503).body(Vec::new()).unwrap()),
            });
        })
        .invoke_handler(tauri::generate_handler![ipc::odex_attach, ipc::odex_call])
        .setup(|app| {
            setup(app.handle());
            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while starting Odex");

    app.run(|_app, event| {
        let Some(d) = try_desktop() else { return };
        match event {
            RunEvent::WindowEvent { label, event, .. } => windows::on_window_event(&d, &label, &event),
            RunEvent::ExitRequested { api, code, .. } => {
                // the last window closed: stay in the tray unless the user quit
                let stay = code.is_none()
                    && d.settings.bool("keepRunningInTray")
                    && !d.quitting.load(Ordering::SeqCst)
                    && !paths::e2e();
                if stay {
                    api.prevent_exit();
                } else {
                    d.quitting.store(true, Ordering::SeqCst);
                }
            }
            RunEvent::Exit => shutdown(&d),
            #[cfg(target_os = "macos")]
            RunEvent::Opened { urls } => {
                for url in urls.into_iter().map(|u| u.to_string()).filter(|u| u.starts_with("odex://")) {
                    windows::deliver_deep_link(&d, url);
                }
            }
            #[cfg(target_os = "macos")]
            RunEvent::Reopen { .. } => {
                windows::show_main(&d);
            }
            _ => {}
        }
    });
}
