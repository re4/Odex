//! Desktop notifications. Clicking one brings Odex forward (and opens the thread).

use std::sync::Arc;

use crate::{windows, Desktop};

/// Turn completion carries no transcript. Remember only the kind of the last
/// finished item so that a toast never needs to copy a reply or tool output.
#[derive(Default)]
pub struct Attention {
    turn: String,
    work: bool,
    prompt: Option<&'static str>,
    delivered: bool,
}

impl Attention {
    fn select(&mut self, id: &str) {
        if self.turn != id {
            *self = Self { turn: id.to_owned(), ..Default::default() };
        }
    }

    pub fn observe(&mut self, id: &str, item: &serde_json::Value) {
        self.select(id);
        match item["type"].as_str() {
            Some("agentMessage") => {
                let text = item["text"]
                    .as_str()
                    .unwrap_or("")
                    .trim_end_matches(|c: char| c.is_whitespace() || "*_".contains(c));
                self.prompt = text.ends_with(['?', '？', '؟']).then_some("Odex has a question");
            }
            Some("proposedPlan") => self.prompt = Some("Plan ready for review"),
            Some("commandExecution" | "fileChange" | "toolCall" | "mcpToolCall" | "agentToolCall") => {
                self.work = true;
                self.prompt = None;
            }
            _ => {}
        }
    }

    pub fn finish(&mut self, id: &str, status: &str) -> Option<&'static str> {
        self.select(id);
        if self.delivered {
            return None;
        }
        self.delivered = true;
        match status {
            "failed" => Some("Odex task failed"),
            "completed" => self.prompt.or(Some(if self.work { "Odex task complete" } else { "Odex reply ready" })),
            _ => None,
        }
    }
}

fn activated(thread_id: Option<String>) {
    let Some(d) = crate::try_desktop() else { return };
    match thread_id.as_deref() {
        Some(t) if !t.is_empty() => windows::command_main(&d, "openThread", Some(t)),
        _ => {
            windows::show_main(&d);
        }
    }
}

#[cfg(windows)]
fn windows_toast(title: &str, body: &str, thread_id: Option<String>) -> Result<(), String> {
    use tauri_winrt_notification::Toast;
    // Toasts need the AppUserModelID of an installed shortcut; a build run from
    // the target directory borrows PowerShell's so its toasts still show.
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_string_lossy().to_lowercase()));
    let dev =
        exe_dir.as_deref().map(|d| d.ends_with("\\target\\debug") || d.ends_with("\\target\\release")).unwrap_or(true);
    let app_id = if dev { Toast::POWERSHELL_APP_ID } else { "dev.odex.app" };
    Toast::new(app_id)
        .title(title)
        .text1(body)
        .on_activated(move |_action| {
            activated(thread_id.clone());
            Ok(())
        })
        .show()
        .map_err(|e| e.to_string())
}

#[cfg(windows)]
pub fn show(_d: &Arc<Desktop>, title: &str, body: &str, thread_id: Option<String>) {
    let (title, body) = (title.to_owned(), body.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(e) = windows_toast(&title, &body, thread_id) {
            tracing::warn!("notification failed: {e}");
        }
    });
}

#[cfg(windows)]
pub fn test_notification() -> Result<(), String> {
    windows_toast("Odex notifications", "Task updates and questions will appear here.", None)
}

#[cfg(not(windows))]
pub fn show(_d: &Arc<Desktop>, title: &str, body: &str, thread_id: Option<String>) {
    let (title, body) = (title.to_string(), body.to_string());
    // showing (and, on Linux, waiting for the click) can block: keep it off the caller's thread
    std::thread::spawn(move || {
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname("Odex");
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            n.icon("odex").action("default", "Open");
            if let Ok(handle) = n.show() {
                handle.wait_for_action(|action| {
                    if action == "default" {
                        activated(thread_id);
                    }
                });
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = thread_id;
            let _ = n.show();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::Attention;
    use serde_json::json;

    #[test]
    fn only_one_alert_for_a_finished_turn() {
        let mut attention = Attention::default();
        attention.observe("one", &json!({"type":"agentMessage","text":"Choose a branch?  "}));
        assert_eq!(attention.finish("one", "completed"), Some("Odex has a question"));
        assert_eq!(attention.finish("one", "completed"), None);
        assert_eq!(attention.finish("two", "interrupted"), None);
        attention.observe("three", &json!({"type":"commandExecution"}));
        assert_eq!(attention.finish("three", "completed"), Some("Odex task complete"));
        assert_eq!(attention.finish("four", "completed"), Some("Odex reply ready"));
        assert_eq!(attention.finish("five", "failed"), Some("Odex task failed"));
        attention.observe("six", &json!({"type":"proposedPlan"}));
        assert_eq!(attention.finish("six", "completed"), Some("Plan ready for review"));
    }
}
