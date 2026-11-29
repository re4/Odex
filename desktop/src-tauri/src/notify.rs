//! Desktop notifications. Clicking one brings Odex forward (and opens the thread).

use std::sync::Arc;

use crate::{windows, Desktop};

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
pub fn show(_d: &Arc<Desktop>, title: &str, body: &str, thread_id: Option<String>) {
    use tauri_winrt_notification::Toast;
    // Toasts need the AppUserModelID of an installed shortcut; a build run from
    // the target directory borrows PowerShell's so its toasts still show.
    let exe_dir = std::env::current_exe().ok().and_then(|p| p.parent().map(|d| d.to_string_lossy().to_lowercase()));
    let dev =
        exe_dir.as_deref().map(|d| d.ends_with("\\target\\debug") || d.ends_with("\\target\\release")).unwrap_or(true);
    let app_id = if dev { Toast::POWERSHELL_APP_ID } else { "dev.odex.app" };
    let r = Toast::new(app_id)
        .title(title)
        .text1(body)
        .on_activated(move |_action| {
            activated(thread_id.clone());
            Ok(())
        })
        .show();
    if let Err(e) = r {
        tracing::debug!("notification failed: {e}");
    }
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
