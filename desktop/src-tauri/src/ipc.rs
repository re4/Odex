//! The UI's calls into the host.
//!
//! The UI's `window.odex` bridge sends `odex_call(id, cmd, args)`; the result
//! comes back on the window's ordered channel (see [`crate::hub`]). Commands
//! that are cheap and order-sensitive (typing into a terminal, moving the
//! browser view) run inline, in the order they were sent; everything that can
//! take time runs on the async runtime.

use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use futures::FutureExt;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};
use tauri::ipc::Channel;
use tauri::{Manager, Webview};

use crate::hub::{CallError, CallResult};
use crate::terminals::CreateOptions;
use crate::windows::WindowOptions;
use crate::{browser, desktop, dialogs, editor, engine, fsx, paths, remote, secrets, shell, updater, windows, Desktop};

struct Args(Vec<Value>);

impl Args {
    fn get(&self, i: usize) -> &Value {
        self.0.get(i).unwrap_or(&Value::Null)
    }
    fn str(&self, i: usize) -> Result<&str, CallError> {
        self.get(i).as_str().ok_or_else(|| CallError::new(format!("argument {i} must be a string")))
    }
    fn opt_str(&self, i: usize) -> Option<&str> {
        self.get(i).as_str()
    }
    fn f64(&self, i: usize) -> Option<f64> {
        self.get(i).as_f64()
    }
    fn u64(&self, i: usize) -> Option<u64> {
        self.get(i).as_u64().or_else(|| self.get(i).as_f64().filter(|f| *f >= 0.0).map(|f| f as u64))
    }
    fn bool(&self, i: usize) -> Option<bool> {
        self.get(i).as_bool()
    }
    fn parse<T: DeserializeOwned + Default>(&self, i: usize) -> Result<T, CallError> {
        match self.get(i) {
            Value::Null => Ok(T::default()),
            v => serde_json::from_value(v.clone()).map_err(|e| CallError::new(format!("argument {i}: {e}"))),
        }
    }
}

fn allowed(webview: &Webview) -> Result<String, String> {
    // Only windows that host the Odex UI may call the host. Browser tabs are remote
    // content: Tauri's ACL already refuses them, this is the second lock.
    let label = webview.label().to_string();
    if windows::is_app_label(&label) {
        Ok(label)
    } else {
        Err("not allowed".into())
    }
}

/// A window attaches the channel the host talks to it on.
#[tauri::command]
pub fn odex_attach(webview: Webview, channel: Channel) -> Result<(), String> {
    let label = allowed(&webview)?;
    let d = desktop();
    d.hub.attach(&label, channel);
    windows::on_attached(&d, &label);
    Ok(())
}

/// Call a host command; the result arrives on the window's channel as `{r: id, …}`.
#[tauri::command]
pub fn odex_call(webview: Webview, id: u64, cmd: String, args: Vec<Value>) -> Result<(), String> {
    let label = allowed(&webview)?;
    let d = desktop();
    let args = Args(args);
    // a panic in a handler must not take the UI thread (or the app) down with it
    let inlined = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| inline(&d, &label, &cmd, &args)));
    match inlined {
        Ok(Some(result)) => d.hub.respond(&label, id, &result),
        Err(_) => d.hub.respond(&label, id, &Err(CallError::new(format!("{cmd} failed unexpectedly")))),
        Ok(None) => {
            tauri::async_runtime::spawn(async move {
                if cmd == "term:create" || cmd == "term:run" {
                    return create_terminal(&d, &label, id, &cmd, &args).await;
                }
                let result = match std::panic::AssertUnwindSafe(route(&d, &label, &cmd, &args)).catch_unwind().await {
                    Ok(r) => r,
                    Err(_) => Err(CallError::new(format!("{cmd} failed unexpectedly"))),
                };
                d.hub.respond(&label, id, &result);
            });
        }
    }
    Ok(())
}

fn done() -> Option<CallResult> {
    Some(Ok(Value::Null))
}

fn ok(v: Value) -> Option<CallResult> {
    Some(Ok(v))
}

/// Commands answered immediately on the UI thread, in call order. `None`: not an inline command.
fn inline(d: &Arc<Desktop>, label: &str, cmd: &str, a: &Args) -> Option<CallResult> {
    let window = || d.app.get_window(label);
    let terminal_scope = || d.browser.scope(label).unwrap_or_default();
    match cmd {
        // a remote window's engine is the one at the other end of its ssh connection
        "odex:server-response" => {
            if let Some(id) = a.u64(0) {
                let (result, error) = (a.get(1).clone(), a.opt_str(2).map(String::from));
                match d.remotes.get(label) {
                    Some(r) => r.respond(d, id, result, error),
                    None => d.server.respond(d, id, result, error),
                }
            }
            done()
        }
        "odex:server-requests" => ok(Value::Array(match d.remotes.get(label) {
            Some(r) => r.open_requests(),
            None => d.server.open(),
        })),
        "odex:engine-info" => ok(match d.remotes.get(label) {
            Some(r) => r.info(),
            None => d.engine.info(),
        }),

        "settings:get" => ok(Value::Object(d.settings.all())),
        "settings:set" => {
            ok(Value::Object(crate::apply_settings(d, a.get(0).as_object().cloned().unwrap_or_default())))
        }
        // this machine's key store says nothing about a remote engine's keys
        "secrets:has" => ok(json!(d.remotes.get(label).is_none() && a.opt_str(0).is_some_and(secrets::has))),

        "term:write" => {
            if let (Some(id), Some(data)) = (a.opt_str(0), a.opt_str(1)) {
                d.terminals.write(&terminal_scope(), id, data);
            }
            done()
        }
        "term:resize" => {
            if let (Some(id), Some(cols), Some(rows)) = (a.opt_str(0), a.u64(1), a.u64(2)) {
                d.terminals.resize(
                    &terminal_scope(),
                    id,
                    cols.min(u16::MAX as u64) as u16,
                    rows.min(u16::MAX as u64) as u16,
                );
            }
            done()
        }
        "term:kill" => {
            if let Some(id) = a.opt_str(0) {
                d.terminals.kill(&terminal_scope(), id);
            }
            done()
        }
        "term:list" => {
            let mut list = d.terminals.list(&terminal_scope());
            if let Some(thread) = a.opt_str(0) {
                list.retain(|t| t.thread_id.as_deref() == Some(thread));
            }
            ok(json!(list))
        }
        "term:buffer" => {
            ok(json!(a.opt_str(0).map(|id| d.terminals.buffer(&terminal_scope(), id)).unwrap_or_default()))
        }

        "browser:scope" => {
            if let Some(scope) = a.opt_str(0) {
                d.browser.set_scope(d, label, scope);
            }
            done()
        }
        "browser:state" => ok(d.browser.state(label)),
        "browser:show" => {
            if d.browser.scope(label).as_deref() == a.opt_str(1) {
                d.browser.show_tab(d, label, a.opt_str(0));
            }
            done()
        }
        "browser:bounds" => {
            if d.browser.scope(label).as_deref() == a.opt_str(1) {
                let b: Option<browser::Rect> = serde_json::from_value(a.get(0).clone()).ok();
                d.browser.set_bounds(d, label, b);
            }
            done()
        }
        "browser:navigate" | "browser:command" | "browser:close" | "browser:pickCancel"
            if !a.opt_str(0).is_some_and(|id| d.browser.owns(label, id)) =>
        {
            done()
        }
        "browser:navigate" => {
            if let (Some(id), Some(url)) = (a.opt_str(0), a.opt_str(1)) {
                d.browser.navigate(id, url);
            }
            done()
        }
        "browser:command" => {
            if let (Some(id), Some(c)) = (a.opt_str(0), a.opt_str(1)) {
                d.browser.command(id, c);
            }
            done()
        }
        "browser:close" => {
            if let Some(id) = a.opt_str(0) {
                d.browser.close_tab(d, id);
            }
            done()
        }
        "browser:pickCancel" => {
            if let Some(id) = a.opt_str(0) {
                d.browser.cancel_pick(id);
            }
            done()
        }
        "browser:history" => ok(json!(d.browser.scope(label).map(|s| d.browser.read_history(&s)).unwrap_or_default())),
        "browser:clearHistory" => {
            if let Some(scope) = d.browser.scope(label).filter(|s| Some(s.as_str()) == a.opt_str(1)) {
                d.browser.clear_history(&scope, a.u64(0));
            }
            done()
        }

        "fs:exists" => ok(json!(a.opt_str(0).is_some_and(|p| Path::new(p).exists()))),
        "fs:watch" => {
            let ignore: Vec<String> = a.parse(1).unwrap_or_default();
            ok(json!(a.opt_str(0).and_then(|p| d.watchers.watch(label, p, ignore))))
        }
        "fs:unwatch" => {
            if let Some(p) = a.opt_str(0) {
                d.watchers.unwatch(label, p);
            }
            done()
        }
        "preview:url" => ok(json!(a.opt_str(0).map(|f| d.preview.url(f)).unwrap_or_default())),

        "win:alwaysOnTop" => {
            if let Some(w) = window() {
                let _ = w.set_always_on_top(a.bool(0).unwrap_or(false));
            }
            done()
        }
        "win:odiveHeight" if label == windows::ODIVE => {
            if let Some(h) = a.f64(0) {
                windows::size_odive(d, h);
            }
            done()
        }
        "win:odiveSettings" if label == windows::ODIVE => {
            if let Some(w) = window() {
                let _ = w.minimize();
            }
            let command = if a.opt_str(0) == Some("models") { "modelsSettings" } else { "computerUseSettings" };
            windows::command_main(d, command, None);
            done()
        }
        "win:odiveClear" if label == windows::ODIVE => {
            #[cfg(windows)]
            windows::clear_odive_point(d);
            done()
        }
        "win:close" => {
            if let Some(w) = window() {
                let _ = w.close();
            }
            done()
        }
        "win:zoom" => {
            if let Some(factor) = a.f64(0).filter(|f| f.is_finite() && *f > 0.0) {
                windows::set_zoom(d, label, factor);
                crate::apply_settings(d, [("zoom".to_string(), json!(factor))].into_iter().collect());
            }
            done()
        }
        "win:fullscreen" => {
            if let Some(w) = window() {
                let _ = w.set_fullscreen(!w.is_fullscreen().unwrap_or(false));
            }
            done()
        }
        "win:minimize" => {
            if let Some(w) = window() {
                let _ = w.minimize();
            }
            done()
        }
        "win:toggleMaximize" => {
            if let Some(w) = window() {
                let _ = if w.is_maximized().unwrap_or(false) { w.unmaximize() } else { w.maximize() };
            }
            done()
        }
        "win:startDrag" => {
            if let Some(w) = window() {
                let _ = w.start_dragging();
            }
            done()
        }
        "win:state" => ok(window().map(|w| windows::window_state(&w)).unwrap_or(Value::Null)),
        // e.g. "Open in Odex" from the Quick Chat window
        "win:openInMain" => {
            windows::command_main(d, "openThread", a.opt_str(0));
            done()
        }

        "app:info" => ok(json!({
            "version": env!("CARGO_PKG_VERSION"),
            "platform": paths::node_platform(),
            "odexHome": paths::odex_home().to_string_lossy(),
            "isPackaged": paths::is_packaged(),
            "logs": paths::logs_dir().to_string_lossy(),
        })),
        "app:quit" => {
            windows::quit(d);
            done()
        }
        "app:killSwitchState" => ok(json!(d.kill_switch.load(Ordering::SeqCst))),
        "app:theme" => ok(json!(windows::native_theme(d))),

        "update:state" => ok(json!(d.updater.state())),
        _ => None,
    }
}

/// `term:create` / `term:run`: answer with the terminal's info first, then start streaming its output.
async fn create_terminal(d: &Arc<Desktop>, label: &str, id: u64, cmd: &str, a: &Args) {
    let mut opts: CreateOptions = match a.parse(0) {
        Ok(o) => o,
        Err(e) => return d.hub.respond(label, id, &Err(e)),
    };
    let run = if cmd == "term:run" {
        // project actions: open the URLs their dev servers print, unless told otherwise
        opts.detect_urls = Some(opts.detect_urls.unwrap_or(true));
        Some(opts.command.take().unwrap_or_default())
    } else {
        None
    };
    // a remote window's terminal is a shell on its host
    opts.remote = d.remotes.get(label).map(|r| r.host.clone());
    // A project action can finish after a window has switched to another chat.
    // Resolve ownership once, before sending the spawn to a worker.
    let scope = d.browser.scope(label).unwrap_or_default();
    let prefix = opts.remote.as_ref().map(|host| format!("remote:{}:", json!(host))).unwrap_or_default();
    let local = scope.strip_prefix(&prefix).unwrap_or_default();
    let owner = local.strip_prefix("thread:").filter(|id| !id.is_empty());
    if opts.browser_scope.as_deref() != Some(&scope)
        || (owner.is_none() && local != "home" && !local.starts_with("project:"))
        || opts.thread_id.as_deref().is_some_and(|id| Some(id) != owner)
    {
        return d.hub.respond(label, id, &Err(CallError::new("Terminal context changed")));
    }
    opts.thread_id = owner.map(str::to_owned);
    let (d2, default_shell) = (d.clone(), d.settings.str("defaultTerminalShell"));
    let created = tokio::task::spawn_blocking(move || d2.terminals.create(opts, &default_shell)).await;
    match created {
        Ok(Ok((info, term))) => {
            d.hub.respond(label, id, &Ok(json!(info)));
            term.start(run);
        }
        Ok(Err(e)) => d.hub.respond(label, id, &Err(CallError::new(e.to_string()))),
        Err(e) => d.hub.respond(label, id, &Err(CallError::new(e.to_string()))),
    }
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, CallError> {
    tokio::task::spawn_blocking(f).await.map_err(|e| CallError::new(e.to_string()))
}

/// Commands that can take time.
async fn route(d: &Arc<Desktop>, label: &str, cmd: &str, a: &Args) -> CallResult {
    match cmd {
        "rogue:connect" | "rogue:cancel" | "rogue:account" | "rogue:disconnect" => {
            if d.remotes.get(label).is_some() {
                return Err(CallError::new("Connect your RogueIntelligence account from a local Odex window."));
            }
            crate::rogue::command(d, label, cmd).await
        }
        #[cfg(windows)]
        "speech:transcribe" | "speech:preview" | "speech:warm" => {
            let dir = d.app.path().resource_dir().map_err(|_| CallError::new("Odex resource folder unavailable."))?;
            let dir = dir.join("speech");
            let gpu = d.settings.bool("speechGpu");
            if cmd == "speech:warm" {
                crate::speech::warm(&dir, gpu).await;
                return Ok(Value::Null);
            }
            crate::speech::Request {
                window: label,
                id: a.opt_str(3).unwrap_or_default(),
                language: a.opt_str(2).unwrap_or("auto"),
                preview: cmd == "speech:preview",
                live: a.bool(1).unwrap_or(false),
                offset: a.u64(4).unwrap_or(0) as usize,
                gpu,
            }
            .transcribe(&dir, a.str(0)?)
            .await
            .map_err(CallError::new)
        }
        #[cfg(windows)]
        "notifications:test" => {
            blocking(crate::notify::test_notification).await?.map_err(CallError::new)?;
            Ok(Value::Null)
        }
        "odex:request" => {
            let method = a.str(0)?.to_string();
            let params = match a.get(1) {
                Value::Null => json!({}),
                v => v.clone(),
            };
            if let Some(r) = d.remotes.get(label) {
                return r.request(&method, params).await;
            }
            let forgotten: Vec<String> = match method.as_str() {
                "thread/delete" | "thread/archive" => params
                    .get("threadId")
                    .and_then(Value::as_str)
                    .map(|s| vec![s.to_string()])
                    .or_else(|| {
                        params
                            .get("ids")
                            .and_then(Value::as_array)
                            .map(|ids| ids.iter().filter_map(Value::as_str).map(String::from).collect())
                    })
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            let odive_turn = (label == windows::ODIVE && method == "turn/start")
                .then(|| params["threadId"].as_str().map(String::from))
                .flatten();
            let result = d.engine.request(&method, params).await;
            // Also cover a window closed while turn/start was still in flight.
            if let Some(id) = odive_turn {
                if d.browser.scope(label) != Some(browser::thread_scope(&id)) {
                    d.engine.interrupt_odive(&id);
                }
            }
            if let ("config/write", Ok(config)) = (method.as_str(), &result) {
                // `[notifications]` may have changed
                engine::apply_notify_overrides(d, config);
                // Odive can keep listening while settings are changed in another window.
                if label != windows::ODIVE {
                    d.hub.emit_to(windows::ODIVE, "odex:command", &json!({"command": "refreshOdive"}));
                }
            }
            if result.is_ok() && !forgotten.is_empty() {
                // the tray counts threads by status: forget the ones that are gone
                let mut threads = d.threads.lock().unwrap();
                for id in forgotten {
                    threads.remove(&id);
                }
                drop(threads);
                crate::tray::schedule_refresh();
            }
            result
        }
        "odex:engine-restart" => {
            if d.remotes.get(label).is_some() {
                remote::reconnect(label);
            } else {
                d.engine.restart().await;
            }
            Ok(Value::Null)
        }
        "remote:open" => {
            let host = remote::check_host(a.str(0)?).map_err(CallError::new)?;
            let command =
                a.opt_str(1).map(str::trim).filter(|c| !c.is_empty()).unwrap_or(remote::DEFAULT_COMMAND).to_string();
            if command.contains(['\n', '\r', '\0']) {
                return Err(CallError::new("The remote command must be a single line."));
            }
            let d2 = d.clone();
            let label = blocking(move || windows::create_remote_window(&d2, &host, &command)).await??;
            Ok(json!(label))
        }

        "secrets:set" => {
            if let Some(r) = d.remotes.get(label) {
                // a key typed here must not be stored on this machine for a server elsewhere,
                // and is not sent over the connection
                return Err(CallError::new(format!(
                    "Keys for {} are set on that machine: use `api_key_env` (or `api_key`) in its ~/.odex/config.toml.",
                    r.host
                )));
            }
            let key = a.str(0)?.to_string();
            let value = a.opt_str(1).filter(|v| !v.is_empty()).map(String::from);
            secrets::set(&key, value.as_deref())?;
            // the running engine picks the change up without a restart (it never logs values)
            if d.engine.state() == "ready" {
                let _ = d.engine.request("secrets/set", json!({ "key": key, "value": value })).await;
            }
            Ok(Value::Null)
        }

        "browser:new" => {
            let scope = a.str(1)?.to_string();
            if d.browser.scope(label).as_deref() != Some(&scope) {
                return Ok(Value::Null);
            }
            let url = a
                .opt_str(0)
                .filter(|u| !u.is_empty())
                .map(String::from)
                .unwrap_or_else(|| d.settings.str("browserHome"));
            let (d2, l) = (d.clone(), label.to_string());
            let id = blocking(move || d2.browser.create_tab(&d2, &url, scope, None, Some(&l))).await??;
            Ok(json!(id))
        }
        "browser:pick" => {
            let id = a.str(0)?;
            if !d.browser.owns(label, id) {
                return Ok(Value::Null);
            }
            let result = d.browser.pick_for_comment(id).await;
            Ok(if d.browser.owns(label, id) { result } else { Value::Null })
        }
        "browser:clearData" => {
            let scope = a.str(0)?;
            if d.browser.scope(label).as_deref() != Some(scope) {
                return Err(CallError::new("The active browser changed."));
            }
            d.browser.clear_browsing_data(scope).await?;
            Ok(Value::Null)
        }

        "dialog:openFolder" => {
            let multi = a.get(0).get("multi").and_then(Value::as_bool).unwrap_or(false);
            Ok(json!(dialogs::open_folder(d, label, multi).await))
        }
        "dialog:openFiles" => Ok(json!(dialogs::open_files(d, label).await)),
        "dialog:saveFile" => {
            let o = a.get(0);
            let name = o.get("defaultName").and_then(Value::as_str).unwrap_or("file");
            let saved = dialogs::save_file(
                d,
                label,
                name,
                o.get("dataUrl").and_then(Value::as_str),
                o.get("text").and_then(Value::as_str),
            )
            .await?;
            Ok(json!(saved))
        }
        "dialog:saveCopy" => {
            Ok(json!(dialogs::save_copy(d, label, a.str(0)?, a.get(1).get("title").and_then(Value::as_str)).await?))
        }

        "shell:openExternal" => {
            let url = a.str(0)?;
            if engine::is_http(url) || url.starts_with("mailto:") {
                shell::open_external(url);
            }
            Ok(Value::Null)
        }
        "shell:openPath" => {
            let p = a.str(0)?.to_string();
            Ok(json!(blocking(move || shell::open_path(&p)).await?))
        }
        "shell:showItem" => {
            let p = a.str(0)?.to_string();
            blocking(move || shell::show_item(&p)).await?;
            Ok(Value::Null)
        }
        "shell:trashItem" => {
            let p = a.str(0)?.to_string();
            blocking(move || shell::trash_item(&p)).await??;
            Ok(Value::Null)
        }
        "shell:openInEditor" => Ok(json!(editor::open_in_editor(d, a.str(0)?, a.u64(1).map(|l| l as u32)).await)),

        "fs:read" => {
            let p = a.str(0)?.to_string();
            let max = a.u64(1).unwrap_or(5 * 1024 * 1024);
            Ok(blocking(move || fsx::read(&p, max)).await??)
        }
        "fs:write" => {
            let (p, text) = (a.str(0)?.to_string(), a.str(1)?.to_string());
            Ok(json!(blocking(move || fsx::write(&p, &text)).await??))
        }
        "fs:list" => {
            let dir = a.str(0)?.to_string();
            Ok(json!(blocking(move || fsx::list_dir(&dir)).await??))
        }
        "fs:stat" => {
            let p = a.str(0)?.to_string();
            Ok(blocking(move || fsx::stat_path(&p)).await?)
        }
        "fs:droppedPaths" => Ok(json!(browser::platform::dropped_paths(a.str(0)?).await)),

        "win:new" => {
            let opts = WindowOptions {
                thread_id: a.opt_str(0).map(String::from),
                popout: true,
                // detached review is the only panel-only window
                panel: a.opt_str(1).filter(|p| *p == "review").map(String::from),
            };
            let d2 = d.clone();
            blocking(move || windows::create_window(&d2, opts).map(|_| ())).await??;
            Ok(Value::Null)
        }
        "win:quickChat" => {
            let d2 = d.clone();
            blocking(move || windows::open_quick_chat(&d2)).await?;
            Ok(Value::Null)
        }
        "win:odive" => {
            let d2 = d.clone();
            blocking(move || windows::open_odive(&d2)).await??;
            Ok(Value::Null)
        }

        "app:killSwitch" => {
            engine::toggle_kill_switch(d, a.bool(0)).await;
            Ok(Value::Null)
        }

        "update:check" => Ok(json!(d.updater.check(d).await)),
        "update:download" => {
            d.updater.download(d).await;
            Ok(Value::Null)
        }
        "update:install" => {
            updater::install(d);
            Ok(Value::Null)
        }

        _ if cmd.starts_with("e2e:") && paths::e2e() => e2e(d, label, cmd, a).await,
        _ => Err(CallError::new(format!("unknown command `{cmd}`"))),
    }
}

/// Test-only commands (`ODEX_E2E=1`): what the Playwright suite used to reach
/// through Electron's main process for.
async fn e2e(d: &Arc<Desktop>, label: &str, cmd: &str, a: &Args) -> CallResult {
    match cmd {
        "e2e:webviewSettings" => Ok(match windows::ui_webview(d, label) {
            Some(ui) => browser::platform::ui_settings(&ui).await,
            None => Value::Null,
        }),
        "e2e:setDialog" => {
            d.e2e.set_dialog(a.str(0)?, a.parse(1)?);
            Ok(Value::Null)
        }
        "e2e:recorded" => Ok(json!(d.e2e.recorded(a.str(0)?))),
        "e2e:tray" => Ok(d.tray.shown()),
        "e2e:windows" => {
            let list: Vec<Value> = windows::app_windows(d)
                .iter()
                .map(|w| {
                    let s = w.scale_factor().unwrap_or(1.0);
                    let size = w.inner_size().map(|z| (z.width as f64 / s, z.height as f64 / s)).unwrap_or((0.0, 0.0));
                    json!({
                        "label": w.label(),
                        "url": windows::ui_webview(d, w.label()).and_then(|v| v.url().ok()).map(|u| u.to_string()).unwrap_or_default(),
                        "width": size.0.round(),
                        "height": size.1.round(),
                        "alwaysOnTop": w.is_always_on_top().unwrap_or(false),
                        "visible": w.is_visible().unwrap_or(false),
                    })
                })
                .collect();
            Ok(Value::Array(list))
        }
        "e2e:deeplink" => {
            windows::deliver_deep_link(d, a.str(0)?.to_string());
            Ok(Value::Null)
        }
        "e2e:browserViews" => {
            let d2 = d.clone();
            Ok(Value::Array(blocking(move || d2.browser.views()).await?))
        }
        "e2e:browserKey" => {
            let m = a.get(2);
            let flag = |k: &str| m.get(k).and_then(Value::as_bool).unwrap_or(false);
            let vk = a.u64(1).unwrap_or(0) as u32;
            Ok(json!(browser::platform::press_key(a.str(0)?, vk, flag("ctrl"), flag("shift"), flag("alt"))))
        }
        "e2e:browserEval" => Ok(d.browser.eval_in_tab(a.str(0)?, a.str(1)?).await?),
        "e2e:browserCdp" => Ok(d.browser.cdp_in_tab(a.str(0)?, a.str(1)?, a.get(2)).await?),
        "e2e:clipboard" => {
            let text = blocking(read_clipboard).await?;
            Ok(json!(text))
        }
        _ => Err(CallError::new(format!("unknown command `{cmd}`"))),
    }
}

fn read_clipboard() -> String {
    #[cfg(windows)]
    let out = {
        use std::os::windows::process::CommandExt;
        std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-Command", "Get-Clipboard -Raw"])
            .creation_flags(0x0800_0000)
            .output()
    };
    #[cfg(target_os = "macos")]
    let out = std::process::Command::new("pbpaste").output();
    #[cfg(all(unix, not(target_os = "macos")))]
    let out = std::process::Command::new("xclip").args(["-selection", "clipboard", "-o"]).output();
    out.map(|o| String::from_utf8_lossy(&o.stdout).trim_end_matches(['\r', '\n']).to_string()).unwrap_or_default()
}
