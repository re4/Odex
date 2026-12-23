//! OS-wide hotkeys: the kill switch, appshots, Quick Chat and Odive.

use std::sync::Arc;

use serde_json::json;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::{desktop, engine, notify, windows, Desktop};

/// Settings store accelerators the way Electron wrote them (`CommandOrControl+Shift+A`,
/// `Control+Alt+Escape`); name the keys the hotkey parser doesn't know by that name.
fn normalize(accelerator: &str) -> String {
    accelerator
        .split('+')
        .map(|part| {
            let p = part.trim();
            match p.to_ascii_lowercase().as_str() {
                "meta" | "win" | "windows" => "Super".to_string(),
                "return" => "Enter".to_string(),
                "esc" => "Escape".to_string(),
                "plus" => "=".to_string(),
                "up" => "ArrowUp".to_string(),
                "down" => "ArrowDown".to_string(),
                "left" => "ArrowLeft".to_string(),
                "right" => "ArrowRight".to_string(),
                "del" => "Delete".to_string(),
                "ins" => "Insert".to_string(),
                "pgup" => "PageUp".to_string(),
                "pgdn" => "PageDown".to_string(),
                _ => p.to_string(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

fn bind(d: &Arc<Desktop>, accelerator: &str, action: fn(Arc<Desktop>)) {
    if accelerator.trim().is_empty() {
        return;
    }
    let r = d.app.global_shortcut().on_shortcut(normalize(accelerator).as_str(), move |_app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            action(desktop());
        }
    });
    if let Err(e) = r {
        // an unknown key or a combination another app owns
        tracing::warn!("hotkey `{accelerator}` not registered: {e}");
    }
}

/// (Re)register the hotkeys from the settings.
pub fn register(d: &Arc<Desktop>) {
    let _ = d.app.global_shortcut().unregister_all();
    bind(d, &d.settings.str("killSwitchHotkey"), |d| {
        tauri::async_runtime::spawn(async move { engine::toggle_kill_switch(&d, Some(true)).await });
    });
    bind(d, &d.settings.str("appshotHotkey"), |d| {
        tauri::async_runtime::spawn(async move {
            match d.engine.request("appshot/capture", json!({ "includeUiTree": true })).await {
                Ok(r) => {
                    windows::show_main(&d);
                    d.hub.emit_to(windows::MAIN, "odex:appshot", &r["appshot"]);
                }
                Err(e) => notify::show(&d, "Appshot failed", &e.message, None),
            }
        });
    });
    bind(d, &d.settings.str("quickChatHotkey"), |d| windows::open_quick_chat(&d));
    bind(d, &d.settings.str("odiveHotkey"), |d| windows::launch_odive(&d));
}
