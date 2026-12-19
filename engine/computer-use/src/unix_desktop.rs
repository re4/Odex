//! Optional local helper for macOS and X11. Never execute a script from the project.
//! Requests (including typed text) go over stdin, never into source or argv.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::time::Instant;

use base64::Engine as _;
use serde::de::DeserializeOwned;
use serde_json::{json, Value};

use super::*;

fn fail(e: impl std::fmt::Display) -> Error {
    Error::Other(format!("Desktop adapter: {e}"))
}

fn call<T: DeserializeOwned>(op: &str, args: Value) -> Result<T> {
    kill_switch::check()?;
    let input = serde_json::to_vec(&json!([op, args])).map_err(fail)?;
    let python = std::env::var_os("ODEX_DESKTOP_PYTHON")
        .filter(|p| std::path::Path::new(p).is_absolute())
        .unwrap_or_else(|| "python3".into());
    let mut proc = Command::new(python)
        .current_dir("/")
        .args(["-I", "-c", include_str!("desktop.py")])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(fail)?;
    let mut writer = proc.stdin.take().unwrap();
    let reader = proc.stdout.take().unwrap();
    std::thread::spawn(move || writer.write_all(&input));
    let read = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        reader.take(48 * 1024 * 1024).read_to_end(&mut bytes)?;
        Ok::<_, std::io::Error>(bytes)
    });
    let until = Instant::now() + Duration::from_secs(20);
    loop {
        if kill_switch::is_engaged() || Instant::now() >= until {
            let _ = proc.kill();
            let _ = proc.wait();
            kill_switch::check()?;
            return Err(fail("operation timed out"));
        }
        if proc.try_wait().map_err(fail)?.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    let bytes = read.join().map_err(|_| fail("response failed"))?.map_err(fail)?;
    let mut res: Value = serde_json::from_slice(&bytes).map_err(|_| fail("check Python 3 and desktop dependencies"))?;
    if let Some(e) = res["error"].as_str() {
        return Err(match e {
            "password" => Error::PasswordField,
            "security prompt" => Error::SecureDesktop(e.into()),
            _ => fail(e),
        });
    }
    serde_json::from_value(res["result"].take()).map_err(fail)
}

pub fn available(notes: &mut Vec<String>) -> bool {
    notes.push("Requires Python 3, PyWinCtl, PyAutoGUI, Pillow, MSS and Pyperclip. Use AT-SPI on X11 or grant Accessibility and Screen Recording on macOS. Wayland is unsupported.".into());
    match call::<()>("check", Value::Null) {
        Ok(()) => true,
        Err(e) => {
            notes.push(e.to_string());
            false
        }
    }
}

pub fn init_dpi_awareness() {}
pub fn list_windows(allowed_apps: &[String]) -> Result<Vec<WindowInfo>> {
    let mut windows: Vec<WindowInfo> = call("list", Value::Null)?;
    for w in &mut windows {
        w.allowed = is_allowed(w, allowed_apps);
    }
    Ok(windows)
}
pub fn foreground_window() -> Option<WindowInfo> {
    list_windows(&[]).ok()?.into_iter().find(|w| w.focused)
}
pub fn window_info(hwnd: isize, allowed: &[String]) -> Result<WindowInfo> {
    list_windows(allowed)?
        .into_iter()
        .find(|w| w.handle == hwnd.to_string())
        .ok_or_else(|| Error::NotFound("window".into()))
}
pub fn window_at(x: i32, y: i32, allowed: &[String]) -> Result<Option<WindowInfo>> {
    let mut window: Option<WindowInfo> = call("at", json!([x, y]))?;
    if let Some(w) = window.as_mut() {
        w.allowed = is_allowed(w, allowed);
    }
    Ok(window)
}
pub fn monitors() -> Result<Vec<MonitorInfo>> {
    call("monitors", Value::Null)
}
pub fn screenshot(target: CaptureTarget, max_edge_px: u32) -> Result<Screenshot> {
    #[derive(Deserialize)]
    struct Image {
        data: String,
        width: u32,
        height: u32,
        rect: Rect,
        window: Option<WindowInfo>,
    }
    let shot: Image = call("capture", json!([target, max_edge_px]))?;
    if shot.width == 0 || shot.height == 0 {
        return Err(fail("empty capture"));
    }
    Ok(Screenshot {
        png: base64::engine::general_purpose::STANDARD.decode(shot.data).map_err(fail)?,
        width: shot.width,
        height: shot.height,
        scale_x: shot.rect.width / shot.width as f64,
        scale_y: shot.rect.height / shot.height as f64,
        origin_x: shot.rect.x as i32,
        origin_y: shot.rect.y as i32,
        window: shot.window,
        note: Some("Desktop coordinates. Keep the target visible for input.".into()),
    })
}
pub fn ui_tree(hwnd: isize, depth: u32, filter: Option<&str>, max_chars: usize) -> Result<UiTree> {
    let (window, mut nodes, clipped): (WindowInfo, Vec<UiNode>, bool) = call("tree", json!([hwnd, depth.min(32)]))?;
    if let Some(query) = filter {
        let mut stack = Vec::new();
        let mut parents = Vec::new();
        let mut matches = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            stack.truncate(node.depth as usize);
            parents.push(stack.last().copied());
            matches.push(matches_query(node, query));
            stack.push(i);
        }
        let mut keep = select_with_ancestors(&parents, &matches).into_iter();
        nodes.retain(|_| keep.next().unwrap_or(false));
    }
    let (text, truncated) = render_tree_text(&nodes, max_chars);
    Ok(UiTree { window, nodes, text, truncated: clipped || truncated })
}
pub fn find_elements(hwnd: isize, query: &str) -> Result<Vec<UiNode>> {
    Ok(ui_tree(hwnd, 32, None, 0)?.nodes.into_iter().filter(|n| matches_query(n, query)).collect())
}
pub fn ui_action(hwnd: isize, id: &str, action: UiActionKind) -> Result<String> {
    call("action", json!([hwnd, id, action]))
}
pub fn mouse(action: MouseAction, x: i32, y: i32) -> Result<()> {
    call("mouse", json!([x, y, action]))
}
pub fn post_click(_: isize, _: i32, _: i32, _: MouseButton, _: bool) -> Result<()> {
    Err(fail("background mouse messages are Windows-only, use an accessibility action"))
}
pub fn keyboard_type(text: &str) -> Result<()> {
    call("type", json!(text))
}
pub fn keyboard_keys(combos: &[KeyCombo]) -> Result<()> {
    call("keys", json!(combos.iter().map(ToString::to_string).collect::<Vec<_>>()))
}
pub fn window_op(hwnd: isize, op: WindowOp) -> Result<()> {
    call("window", json!([hwnd, op]))
}
pub fn expect_foreground(hwnd: isize) -> Result<()> {
    if window_info(hwnd, &[])?.focused {
        Ok(())
    } else {
        Err(fail("target is no longer in the foreground"))
    }
}
pub fn launch(app: &str, args: &[String]) -> Result<u32> {
    kill_switch::check()?;
    let mut cmd = if cfg!(target_os = "macos") && !app.starts_with('/') {
        let mut c = Command::new("/usr/bin/open");
        c.args(["-a", app, "--args"]);
        c
    } else {
        Command::new(app)
    };
    let mut child = cmd
        .args(args)
        .current_dir("/")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(fail)?;
    let pid = child.id();
    std::thread::spawn(move || child.wait());
    Ok(pid)
}
pub fn wait_for_window(target: &WindowMatch, timeout: Duration) -> Result<WindowInfo> {
    let start = Instant::now();
    loop {
        if let Some(w) = list_windows(&[])?.into_iter().find(|w| match target {
            WindowMatch::Pid(pid) => w.pid == *pid,
            WindowMatch::App(app) => app_matches(&w.app, std::slice::from_ref(app)),
        }) {
            return Ok(w);
        }
        if start.elapsed() >= timeout {
            return Err(Error::NotFound("window did not open in time".into()));
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}
pub fn launch_and_wait(app: &str, args: &[String], timeout: Duration) -> Result<WindowInfo> {
    let pid = launch(app, args)?;
    let target = if cfg!(target_os = "macos") && !app.starts_with('/') {
        WindowMatch::App(app.into())
    } else {
        WindowMatch::Pid(pid)
    };
    wait_for_window(&target, timeout)
}
pub fn clipboard_get() -> Result<String> {
    call("clipboardGet", Value::Null)
}
pub fn clipboard_set(text: &str) -> Result<()> {
    call("clipboardSet", json!(text))
}
pub fn security_check() -> Result<()> {
    call("secure", Value::Null)
}
