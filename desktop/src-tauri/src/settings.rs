//! Desktop-only preferences in `~/.odex/desktop.json` (engine settings live in
//! `config.toml`). The UI owns the schema (`shared-types/src/desktop.ts`); the
//! host keeps the whole object and reads the few keys it acts on.

use std::sync::RwLock;

use serde_json::{json, Map, Value};

use crate::paths;

pub type SettingsMap = Map<String, Value>;

fn defaults() -> SettingsMap {
    let shell =
        if cfg!(windows) { "powershell".to_string() } else { std::env::var("SHELL").unwrap_or_else(|_| "bash".into()) };
    let v = json!({
        "theme": "system",
        "accent": "#4f6bed",
        "uiFont": "Inter, \"Segoe UI Variable\", \"Segoe UI\", system-ui, sans-serif",
        "codeFont": "\"Cascadia Code\", \"JetBrains Mono\", Consolas, monospace",
        "fontSize": 13,
        "density": "comfortable",
        "enterSends": true,
        "followUpBehavior": "queue",
        "terminalLocation": "bottom",
        "defaultTerminalShell": shell,
        "notifyTurnComplete": if cfg!(windows) { "always" } else { "background" },
        "notifyApprovals": true,
        "keepAwake": false,
        "keepRunningInTray": true,
        "keepSchedulingOnQuit": false,
        "shortcuts": {},
        "editor": "code",
        "reviewDelivery": "inline",
        "killSwitchHotkey": "Control+Alt+Escape",
        "appshotHotkey": "Control+Alt+Shift+A",
        "onboarded": false,
        "reducedMotion": "system",
        "showReasoning": true,
        "browserHome": "about:blank",
        "zoom": 1,
        "bgColor": "",
        "fgColor": "",
        "quickChatHotkey": "",
        "odiveHotkey": "Control+Shift+Space",
        "odiveModel": "",
        "speechLanguage": "auto",
        "speechGpu": true,
        "quickChatOnTop": false,
        "openDevServerUrls": true,
        "remoteHosts": [],
        "projectEditors": {},
        "autoUpdate": true,
    });
    match v {
        Value::Object(m) => m,
        _ => Map::new(),
    }
}

fn file() -> std::path::PathBuf {
    paths::odex_home().join("desktop.json")
}

/// Per-window UI state persisted between runs.
pub fn window_state_file() -> std::path::PathBuf {
    paths::odex_home().join("window-state.json")
}

pub struct Settings {
    cache: RwLock<SettingsMap>,
    save: std::sync::Mutex<()>,
}

impl Settings {
    pub fn load() -> Self {
        let mut m = defaults();
        if let Ok(text) = std::fs::read_to_string(file()) {
            if let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) {
                m.extend(saved);
            }
        }
        Self { cache: RwLock::new(m), save: Default::default() }
    }

    pub fn all(&self) -> SettingsMap {
        self.cache.read().unwrap().clone()
    }

    /// Merge `patch` into the settings and save them. Returns the new settings.
    pub fn patch(&self, patch: SettingsMap) -> SettingsMap {
        // Serialize patches and disk writes together. Otherwise a slow older
        // write can roll back preferences after another window changes them.
        let _save = self.save.lock().unwrap();
        let next = {
            let mut c = self.cache.write().unwrap();
            if patch.iter().all(|(k, v)| c.get(k) == Some(v)) {
                return c.clone();
            }
            c.extend(patch);
            c.clone()
        };
        if let Ok(bytes) = serde_json::to_vec_pretty(&next) {
            if let Err(e) = paths::write_atomic(&file(), &bytes) {
                tracing::warn!("could not save desktop settings: {e}");
            }
        }
        next
    }

    pub fn str(&self, key: &str) -> String {
        self.cache.read().unwrap().get(key).and_then(Value::as_str).unwrap_or("").to_string()
    }

    pub fn bool(&self, key: &str) -> bool {
        self.cache.read().unwrap().get(key).and_then(Value::as_bool).unwrap_or(false)
    }

    pub fn f64(&self, key: &str) -> Option<f64> {
        self.cache.read().unwrap().get(key).and_then(Value::as_f64)
    }

    /// UI zoom factor (1 when unset or invalid).
    pub fn zoom(&self) -> f64 {
        self.f64("zoom").filter(|z| z.is_finite() && *z > 0.0).unwrap_or(1.0)
    }

    /// A string-to-string map setting (e.g. `projectEditors`).
    pub fn string_map(&self, key: &str) -> Vec<(String, String)> {
        self.cache
            .read()
            .unwrap()
            .get(key)
            .and_then(Value::as_object)
            .map(|m| m.iter().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect())
            .unwrap_or_default()
    }
}
