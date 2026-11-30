//! Remote engines over SSH.
//!
//! A remote window is an ordinary Odex window whose engine runs on another machine:
//! `ssh <host> odex-engine app-server`, speaking the same newline-delimited JSON-RPC the
//! headless engine speaks on stdio. Everything the window asks of "the engine" goes down that
//! connection, and what comes back goes to that window only. Projects, threads, tools, the
//! sandbox and the model endpoints are the remote machine's; nothing of the local engine
//! (and none of its secrets) is sent there.
//!
//! Authentication is ssh's own business and must work without a prompt (keys, an agent, or a
//! control socket): the connection runs with `BatchMode=yes`.

use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use crate::hub::{CallError, CallResult};
use crate::{desktop, Desktop};

/// Label prefix of remote windows.
pub const LABEL_PREFIX: &str = "remote-";
/// What runs on the remote machine unless the user names another command.
pub const DEFAULT_COMMAND: &str = "odex-engine app-server";
/// Lines of ssh's stderr kept for error messages.
const STDERR_LINES: usize = 12;

/// The ssh client to run: `ODEX_SSH`, else `ssh` from `PATH`.
pub fn ssh_program() -> String {
    std::env::var("ODEX_SSH").ok().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "ssh".into())
}

/// An ssh destination the user typed: `host`, `user@host`, an ssh-config alias, optionally
/// `ssh://user@host:port`. Anything that ssh could read as an option, or that carries
/// characters with a meaning to a shell, is refused.
pub fn check_host(host: &str) -> Result<String, String> {
    let h = host.trim();
    if h.is_empty() {
        return Err("Enter an SSH host, like user@server or a name from your ssh config.".into());
    }
    if h.starts_with('-') {
        return Err("An SSH host cannot start with '-'.".into());
    }
    if h.len() > 255 || !h.chars().all(|c| c.is_ascii_alphanumeric() || "._-@:[]%/".contains(c)) {
        return Err(format!("\"{h}\" is not a valid SSH host (letters, digits and . _ - @ : [ ] % only)."));
    }
    // `/` only as part of the ssh:// scheme
    if h.contains('/') && !(h.starts_with("ssh://") && !h["ssh://".len()..].contains('/')) {
        return Err(format!("\"{h}\" is not a valid SSH host."));
    }
    Ok(h.to_string())
}

/// A path quoted for a POSIX shell on the remote side.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

struct Status {
    state: &'static str,
    error: Option<String>,
    init: Value,
}

struct Asked {
    /// The request id the remote engine used.
    remote_id: Value,
    method: String,
    params: Value,
}

/// One connection, bound to one window.
pub struct Remote {
    pub host: String,
    pub command: String,
    label: String,
    status: Mutex<Status>,
    out: Mutex<Option<mpsc::UnboundedSender<String>>>,
    pending: Mutex<HashMap<i64, oneshot::Sender<CallResult>>>,
    next_id: AtomicI64,
    /// What the remote engine asked the user (approvals, questions), by the id the UI knows.
    asked: Mutex<HashMap<u64, Asked>>,
    next_ask: AtomicU64,
    stop: Mutex<CancellationToken>,
}

impl Remote {
    fn new(label: &str, host: &str, command: &str) -> Remote {
        Remote {
            host: host.to_string(),
            command: command.to_string(),
            label: label.to_string(),
            status: Mutex::new(Status { state: "starting", error: None, init: Value::Null }),
            out: Mutex::new(None),
            pending: Mutex::new(HashMap::new()),
            next_id: AtomicI64::new(1),
            asked: Mutex::new(HashMap::new()),
            next_ask: AtomicU64::new(1),
            stop: Mutex::new(CancellationToken::new()),
        }
    }

    /// `{state, error, init, remote}` as the UI expects it from `engineInfo`.
    pub fn info(&self) -> Value {
        let s = self.status.lock().unwrap();
        json!({ "state": s.state, "error": s.error, "init": s.init, "remote": { "host": self.host, "command": self.command } })
    }

    fn set_state(&self, d: &Desktop, state: &'static str, error: Option<String>) {
        {
            let mut s = self.status.lock().unwrap();
            s.state = state;
            s.error = error;
        }
        d.hub.emit_to(&self.label, "odex:engine-state", &self.info());
    }

    fn send(&self, line: String) -> Result<(), CallError> {
        match self.out.lock().unwrap().as_ref() {
            Some(tx) if tx.send(line).is_ok() => Ok(()),
            _ => Err(CallError::new(format!("not connected to {}", self.host))),
        }
    }

    async fn call(&self, method: &str, params: Value) -> CallResult {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let line = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
        if let Err(e) = self.send(line) {
            self.pending.lock().unwrap().remove(&id);
            return Err(e);
        }
        rx.await.unwrap_or_else(|_| Err(CallError::new(format!("the connection to {} closed", self.host))))
    }

    /// Call a method of the remote engine.
    pub async fn request(&self, method: &str, params: Value) -> CallResult {
        if self.status.lock().unwrap().state != "ready" {
            let s = self.status.lock().unwrap();
            return Err(CallError::new(match &s.error {
                Some(e) => format!("not connected to {}: {e}", self.host),
                None => format!("still connecting to {}", self.host),
            }));
        }
        self.call(method, params).await
    }

    /// The UI answered something the remote engine asked.
    pub fn respond(&self, d: &Desktop, id: u64, result: Value, error: Option<String>) {
        let Some(asked) = self.asked.lock().unwrap().remove(&id) else { return };
        let line = match error.filter(|e| !e.is_empty()) {
            Some(e) => json!({ "jsonrpc": "2.0", "id": asked.remote_id, "error": { "code": -32000, "message": e } }),
            None => json!({ "jsonrpc": "2.0", "id": asked.remote_id, "result": result }),
        };
        let _ = self.send(line.to_string());
        d.hub.emit_to(&self.label, "odex:server-request-resolved", &id);
    }

    /// What the remote engine is still waiting on, oldest first.
    pub fn open_requests(&self) -> Vec<Value> {
        let a = self.asked.lock().unwrap();
        let mut ids: Vec<&u64> = a.keys().collect();
        ids.sort();
        ids.into_iter().map(|id| json!({ "id": id, "method": a[id].method, "params": a[id].params })).collect()
    }

    fn drop_everything(&self, d: &Desktop, why: &str) {
        *self.out.lock().unwrap() = None;
        for (_, tx) in self.pending.lock().unwrap().drain() {
            let _ = tx.send(Err(CallError::new(why.to_string())));
        }
        let asked: Vec<u64> = self.asked.lock().unwrap().drain().map(|(id, _)| id).collect();
        for id in asked {
            d.hub.emit_to(&self.label, "odex:server-request-resolved", &id);
        }
    }

    /// One line from the remote engine.
    fn on_line(&self, d: &Desktop, line: &str, notifications: &mut Vec<Value>) {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            // not protocol: a login banner or a shell's complaint
            tracing::debug!("remote {}: {line}", self.host);
            return;
        };
        let method = msg.get("method").and_then(Value::as_str);
        let id = msg.get("id").filter(|v| !v.is_null());
        match (method, id) {
            (Some(method), Some(remote_id)) => {
                let ui_id = self.next_ask.fetch_add(1, Ordering::SeqCst);
                let params = msg.get("params").cloned().unwrap_or(Value::Null);
                self.asked.lock().unwrap().insert(
                    ui_id,
                    Asked { remote_id: remote_id.clone(), method: method.to_string(), params: params.clone() },
                );
                d.hub.emit_to(
                    &self.label,
                    "odex:server-request",
                    &json!({ "id": ui_id, "method": method, "params": params }),
                );
            }
            (Some(method), None) => {
                notifications
                    .push(json!({ "method": method, "params": msg.get("params").cloned().unwrap_or(Value::Null) }));
            }
            (None, Some(id)) => {
                let Some(tx) = id.as_i64().and_then(|id| self.pending.lock().unwrap().remove(&id)) else { return };
                let _ = tx.send(match msg.get("error").filter(|e| !e.is_null()) {
                    Some(e) => Err(CallError {
                        message: e.get("message").and_then(Value::as_str).unwrap_or("remote error").to_string(),
                        code: e.get("code").and_then(Value::as_i64),
                    }),
                    None => Ok(msg.get("result").cloned().unwrap_or(Value::Null)),
                });
            }
            (None, None) => {}
        }
    }
}

/// Why a connection ended, from what ssh printed.
fn explain(host: &str, command: &str, stderr: &[String], code: Option<i32>) -> String {
    let said = stderr.join("\n");
    let lower = said.to_lowercase();
    let hint = if lower.contains("permission denied") || lower.contains("host key verification failed") {
        format!(
            " Check that `ssh {host}` works in a terminal without asking for a password (Odex cannot answer prompts)."
        )
    } else if lower.contains("command not found") || lower.contains("not recognized") || code == Some(127) {
        format!(" `{command}` was not found on {host}: install odex-engine there, or give its full path.")
    } else if lower.contains("could not resolve") || lower.contains("timed out") || lower.contains("refused") {
        format!(" {host} could not be reached.")
    } else {
        String::new()
    };
    match (said.trim().is_empty(), code) {
        (true, Some(c)) => format!("ssh exited with code {c}.{hint}"),
        (true, None) => format!("The connection closed.{hint}"),
        (false, _) => format!("{}{hint}", said.trim()),
    }
}

/// Run one connection until it ends. Returns the reason it ended.
async fn run(d: Arc<Desktop>, r: Arc<Remote>, stop: CancellationToken) -> String {
    let mut cmd = tokio::process::Command::new(ssh_program());
    cmd.args(["-T", "-o", "BatchMode=yes", "-o", "ServerAliveInterval=30", "--", &r.host, &r.command]);
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return format!("Could not start {}: {e}", ssh_program()),
    };
    let (mut stdin, stdout, stderr) = match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
        (Some(i), Some(o), Some(e)) => (i, o, e),
        _ => return "Could not open the connection's pipes.".into(),
    };
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    *r.out.lock().unwrap() = Some(tx);
    let writer = tokio::spawn(async move {
        while let Some(line) = rx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.write_all(b"\n").await.is_err() {
                break;
            }
            let _ = stdin.flush().await;
        }
    });
    let said = Arc::new(Mutex::new(VecDeque::<String>::new()));
    let said2 = said.clone();
    let errors = tokio::spawn(async move {
        let mut lines = BufReader::new(stderr).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let mut s = said2.lock().unwrap();
            if s.len() == STDERR_LINES {
                s.pop_front();
            }
            s.push_back(line);
        }
    });

    // the handshake, like the local engine's, but without this machine's secrets
    let (r2, d2) = (r.clone(), d.clone());
    let handshake = tokio::spawn(async move {
        let init = r2
            .call(
                "initialize",
                json!({
                    "clientInfo": { "name": "odex-desktop", "version": env!("CARGO_PKG_VERSION") },
                    "capabilities": { "approvals": true, "browser": false, "elicitation": true, "secrets": false },
                }),
            )
            .await;
        match init {
            Ok(v) => {
                r2.status.lock().unwrap().init = v;
                r2.set_state(&d2, "ready", None);
            }
            Err(e) => r2.set_state(&d2, "failed", Some(e.message)),
        }
    });

    let mut lines = BufReader::new(stdout).lines();
    let mut batch: Vec<Value> = Vec::new();
    loop {
        let line = tokio::select! {
            _ = stop.cancelled() => break,
            l = lines.next_line() => match l {
                Ok(Some(l)) => l,
                _ => break,
            },
        };
        r.on_line(&d, &line, &mut batch);
        if !batch.is_empty() {
            let json: Vec<Value> = std::mem::take(&mut batch);
            d.hub.emit_many_to(&r.label, "odex:notification", &json);
        }
    }
    handshake.abort();
    writer.abort();
    let _ = child.start_kill();
    let code = tokio::time::timeout(std::time::Duration::from_secs(3), child.wait())
        .await
        .ok()
        .and_then(|s| s.ok())
        .and_then(|s| s.code());
    let _ = tokio::time::timeout(std::time::Duration::from_millis(300), errors).await;
    let stderr: Vec<String> = said.lock().unwrap().iter().cloned().collect();
    explain(&r.host, &r.command, &stderr, code)
}

/// The remote windows and their connections.
#[derive(Default)]
pub struct Remotes {
    next: AtomicU64,
    by_label: Mutex<HashMap<String, Arc<Remote>>>,
}

impl Remotes {
    pub fn get(&self, label: &str) -> Option<Arc<Remote>> {
        if !label.starts_with(LABEL_PREFIX) {
            return None;
        }
        self.by_label.lock().unwrap().get(label).cloned()
    }

    /// The label for the next remote window.
    pub fn next_label(&self) -> String {
        format!("{LABEL_PREFIX}{}", self.next.fetch_add(1, Ordering::SeqCst) + 1)
    }

    /// Bind a window to a host and connect.
    pub fn open(&self, d: &Arc<Desktop>, label: &str, host: &str, command: &str) -> Arc<Remote> {
        let r = Arc::new(Remote::new(label, host, command));
        self.by_label.lock().unwrap().insert(label.to_string(), r.clone());
        connect(d.clone(), r.clone());
        r
    }

    /// The window is gone: end its connection.
    pub fn close(&self, label: &str) {
        if let Some(r) = self.by_label.lock().unwrap().remove(label) {
            r.stop.lock().unwrap().cancel();
        }
    }

    pub fn close_all(&self) {
        for (_, r) in self.by_label.lock().unwrap().drain() {
            r.stop.lock().unwrap().cancel();
        }
    }
}

/// Start (or restart) a connection in the background.
pub fn connect(d: Arc<Desktop>, r: Arc<Remote>) {
    let stop = {
        let mut s = r.stop.lock().unwrap();
        s.cancel();
        *s = CancellationToken::new();
        s.clone()
    };
    r.set_state(&d, "starting", None);
    tauri::async_runtime::spawn(async move {
        let why = run(d.clone(), r.clone(), stop.clone()).await;
        r.drop_everything(&d, &format!("the connection to {} closed", r.host));
        if stop.is_cancelled() {
            r.set_state(&d, "stopped", None);
        } else {
            tracing::warn!("remote {}: {why}", r.host);
            r.set_state(&d, "failed", Some(why));
        }
    });
}

/// Reconnect a window's remote (the UI's "restart engine").
pub fn reconnect(label: &str) {
    let d = desktop();
    if let Some(r) = d.remotes.get(label) {
        connect(d.clone(), r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_that_could_be_options_or_shell_text_are_refused() {
        for ok in ["server", "me@server.example.com", "dev-box_2", "[::1]", "me@[fe80::1%eth0]", "ssh://me@host:2222"] {
            assert_eq!(check_host(&format!(" {ok} ")).as_deref(), Ok(ok), "{ok}");
        }
        for bad in [
            "",
            "  ",
            "-oProxyCommand=calc",
            "host; rm -rf ~",
            "host name",
            "host`id`",
            "$(id)",
            "a|b",
            "host/../x",
            "ssh://host/path",
            "h\nx",
        ] {
            assert!(check_host(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn remote_paths_are_quoted_for_the_shell() {
        assert_eq!(sh_quote("/home/me/app"), "'/home/me/app'");
        assert_eq!(sh_quote("it's here; rm -rf /"), "'it'\\''s here; rm -rf /'");
    }

    #[test]
    fn connection_errors_say_what_to_do() {
        let e = explain("box", DEFAULT_COMMAND, &["me@box: Permission denied (publickey).".into()], Some(255));
        assert!(e.contains("Permission denied") && e.contains("without asking for a password"), "{e}");
        let e = explain("box", DEFAULT_COMMAND, &["bash: line 1: odex-engine: command not found".into()], Some(127));
        assert!(e.contains("install odex-engine there"), "{e}");
        let e = explain("box", DEFAULT_COMMAND, &["ssh: Could not resolve hostname box".into()], Some(255));
        assert!(e.contains("could not be reached"), "{e}");
        assert_eq!(explain("box", DEFAULT_COMMAND, &[], Some(1)), "ssh exited with code 1.");
    }
}
