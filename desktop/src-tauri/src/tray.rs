//! The tray icon: thread counts, today's token usage, quick actions.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

use crate::{desktop, engine, power, updater, windows, Desktop};

const TRAY_ID: &str = "odex";

#[derive(Default)]
pub struct Tray {
    usage_today: Mutex<Option<u64>>,
    refresh_pending: AtomicBool,
    usage_generation: AtomicU64,
    /// What the tray currently shows (read by the e2e tests).
    shown: Mutex<Value>,
}

impl Tray {
    pub fn shown(&self) -> Value {
        self.shown.lock().unwrap().clone()
    }
}

fn format_tokens(n: u64) -> String {
    let f = n as f64;
    if n >= 1_000_000 {
        format!("{:.1}M", f / 1_000_000.0)
    } else if n >= 10_000 {
        format!("{}k", (f / 1000.0).round() as u64)
    } else if n >= 1000 {
        format!("{:.1}k", f / 1000.0)
    } else {
        n.to_string()
    }
}

pub fn init(d: &Arc<Desktop>) {
    let Some(icon) = d.app.default_window_icon().cloned() else { return };
    let built = TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon)
        .tooltip("Odex")
        .show_menu_on_left_click(false)
        .on_menu_event(|_app, event| on_menu(event.id().as_ref()))
        .on_tray_icon_event(|_tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                windows::show_main(&desktop());
            }
        })
        .build(&d.app);
    if let Err(e) = built {
        tracing::warn!("no tray icon: {e}");
        return;
    }
    refresh(d);
    // today's token usage: refreshed every few minutes and after turns
    tauri::async_runtime::spawn(async {
        loop {
            tokio::time::sleep(Duration::from_secs(5 * 60)).await;
            refresh_usage().await;
        }
    });
}

fn on_menu(id: &str) {
    let d = desktop();
    match id {
        "show" => {
            windows::show_main(&d);
        }
        "new-thread" => windows::command_main(&d, "newThread", None),
        "quick-chat" => windows::open_quick_chat(&d),
        "odive" => windows::launch_odive(&d),
        "attention" => windows::command_main(&d, "nextAttention", None),
        "kill" => {
            tauri::async_runtime::spawn(async move { engine::toggle_kill_switch(&d, None).await });
        }
        "update" => updater::install(&d),
        "quit" => windows::quit(&d),
        _ => {}
    }
}

/// Coalesce bursts of updates (thread status changes) into one rebuild.
pub fn schedule_refresh() {
    let Some(d) = crate::try_desktop() else { return };
    if d.tray.refresh_pending.swap(true, Ordering::SeqCst) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(120)).await;
        d.tray.refresh_pending.store(false, Ordering::SeqCst);
        refresh(&d);
    });
}

pub fn refresh(d: &Arc<Desktop>) {
    let (running, waiting) = {
        let threads = d.threads.lock().unwrap();
        let running =
            threads.values().filter(|t| matches!(t.status.as_str(), "running" | "compacting" | "reconnecting")).count();
        let waiting = threads.values().filter(|t| t.status == "waitingApproval").count();
        (running, waiting)
    };
    let usage_label = d.tray.usage_today.lock().unwrap().map(|n| format!("{} tokens today", format_tokens(n)));
    let update = d.updater.state();
    let kill = d.kill_switch.load(Ordering::SeqCst);
    let mut tooltip = format!("Odex — {running} running");
    if waiting > 0 {
        tooltip.push_str(&format!(", {waiting} need approval"));
    }
    if let Some(u) = &usage_label {
        tooltip.push_str(&format!(" · {u}"));
    }
    *d.tray.shown.lock().unwrap() =
        json!({ "tooltip": tooltip, "usageLabel": usage_label, "running": running, "waiting": waiting });

    // keep the machine awake while threads run
    let keep_awake = d.notify.lock().unwrap().keep_awake(d.settings.bool("keepAwake"));
    power::set_keep_awake(keep_awake && running > 0);

    let Some(tray) = d.app.tray_by_id(TRAY_ID) else { return };
    let _ = tray.set_tooltip(Some(&tooltip));
    let app = &d.app;
    let build = || -> tauri::Result<tauri::menu::Menu<tauri::Wry>> {
        let mut m = MenuBuilder::new(app)
            .text("show", "Show Odex")
            .text("new-thread", "New thread")
            .text("quick-chat", "Quick chat")
            .text("odive", "Open Odive")
            .separator()
            .item(&MenuItemBuilder::with_id("running", format!("Running: {running}")).enabled(false).build(app)?);
        if let Some(u) = &usage_label {
            m = m.item(&MenuItemBuilder::with_id("usage", format!("Usage: {u}")).enabled(false).build(app)?);
        }
        m = m
            .item(
                &MenuItemBuilder::with_id("attention", format!("Needs approval: {waiting}"))
                    .enabled(waiting > 0)
                    .build(app)?,
            )
            .separator()
            .text("kill", if kill { "Release kill switch" } else { "Kill switch (stop computer & browser use)" })
            .separator();
        if update.status == "downloaded" {
            let version = update.version.clone().unwrap_or_default();
            m = m.text("update", format!("Restart to update to {version}"));
        }
        m.text("quit", "Quit Odex").build()
    };
    if let Ok(menu) = build() {
        let _ = tray.set_menu(Some(menu));
    }
}

/// Refresh today's usage after `delay_ms` (later calls replace earlier ones).
pub fn schedule_usage_refresh(delay_ms: u64) {
    let Some(d) = crate::try_desktop() else { return };
    let generation = d.tray.usage_generation.fetch_add(1, Ordering::SeqCst) + 1;
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(delay_ms)).await;
        if d.tray.usage_generation.load(Ordering::SeqCst) == generation {
            refresh_usage().await;
        }
    });
}

async fn refresh_usage() {
    let d = desktop();
    if d.engine.state() != "ready" {
        return;
    }
    let today = jiff::ZonedDateTime::now().date().to_string();
    let Ok(r) = d.engine.request("usage/stats", json!({ "since": today })).await else { return };
    let total: u64 = r
        .get("rows")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter(|x| x.get("date").and_then(Value::as_str) == Some(today.as_str()))
                .filter_map(|x| x.pointer("/usage/totalTokens").and_then(Value::as_u64))
                .sum()
        })
        .unwrap_or(0);
    *d.tray.usage_today.lock().unwrap() = Some(total);
    refresh(&d);
}
