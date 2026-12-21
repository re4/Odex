//! Integrated terminals: one pty per terminal (ConPTY on Windows), output
//! streamed to the UI and kept in a scrollback buffer for the agent's
//! `read_terminal` tool.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use once_cell::sync::Lazy;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{desktop, paths};

const MAX_BUFFER: usize = 256 * 1024;

static DEV_URL: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r#"https?://(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\]):(\d{2,5})(?:/[^\s'"<>()\[\]`]*)?"#).unwrap()
});
static ANSI: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\x1b\[[0-9;?<=>]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(\x07|\x1b\\)|\x1b[@-Z\\-_]|\r").unwrap());

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    pub id: String,
    pub thread_id: Option<String>,
    pub title: String,
    pub cwd: String,
    pub shell: String,
    pub running: bool,
    pub exit_code: Option<u32>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CreateOptions {
    pub thread_id: Option<String>,
    pub cwd: Option<String>,
    pub shell: Option<String>,
    pub cols: Option<u16>,
    pub rows: Option<u16>,
    pub title: Option<String>,
    /// Extra variables (the thread's environment).
    pub env: Option<HashMap<String, String>>,
    /// Open local dev-server URLs printed by this terminal.
    pub detect_urls: Option<bool>,
    /// Chat, project draft or home, including the remote host when applicable.
    pub browser_scope: Option<String>,
    /// `term:run` only: the command line to type into the new terminal.
    pub command: Option<String>,
    /// Set by the host for a remote window: the ssh host to open the shell on (`cwd` is a
    /// folder there).
    #[serde(skip)]
    pub remote: Option<String>,
}

struct UrlScan {
    partial: String,
    seen: HashSet<String>,
}

pub struct Term {
    scope: String,
    info: Mutex<TerminalInfo>,
    master: Mutex<Option<Box<dyn MasterPty + Send>>>,
    input: Mutex<Option<mpsc::Sender<Vec<u8>>>>,
    killer: Mutex<Option<Box<dyn ChildKiller + Send + Sync>>>,
    reader: Mutex<Option<Box<dyn Read + Send>>>,
    buffer: Mutex<String>,
    last_active: AtomicU64,
    urls: Option<Mutex<UrlScan>>,
}

#[derive(Default)]
pub struct Terminals {
    terms: Mutex<HashMap<String, Arc<Term>>>,
    counter: AtomicU32,
}

/// Local dev-server URLs (with a port) in terminal output; `0.0.0.0` becomes `localhost`.
pub fn dev_server_urls(text: &str) -> Vec<(String, String)> {
    let clean = ANSI.replace_all(text, "");
    DEV_URL
        .captures_iter(&clean)
        .map(|c| {
            let url = c[0].trim_end_matches(['.', ',', ';', ':']).replacen("0.0.0.0", "localhost", 1).replacen(
                "[::]",
                "localhost",
                1,
            );
            (c[1].to_string(), url)
        })
        .collect()
}

/// The program and arguments for a shell setting (`powershell`, `pwsh`, `cmd`, `wsl`, `gitbash`, or a path).
pub fn shell_command(shell: &str) -> (String, Vec<String>) {
    let s = shell.trim().to_lowercase();
    if cfg!(windows) {
        return match s.as_str() {
            "pwsh" => ("pwsh.exe".into(), vec!["-NoLogo".into()]),
            "cmd" => ("cmd.exe".into(), vec![]),
            "wsl" => ("wsl.exe".into(), vec![]),
            "gitbash" | "bash" => (git_bash(), vec!["--login".into(), "-i".into()]),
            _ => ("powershell.exe".into(), vec!["-NoLogo".into()]),
        };
    }
    let program = if shell.trim().is_empty() {
        std::env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
    } else {
        shell.trim().to_string()
    };
    (program, vec!["-l".into()])
}

/// Git for Windows' bash: next to the `git` on PATH, else the usual install folders.
fn git_bash() -> String {
    let mut candidates: Vec<std::path::PathBuf> = Vec::new();
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.join("git.exe").is_file() {
                // <root>\cmd\git.exe or <root>\bin\git.exe (or mingw64\bin)
                for up in [1usize, 2] {
                    if let Some(root) = dir.ancestors().nth(up) {
                        candidates.push(root.join("bin").join("bash.exe"));
                    }
                }
            }
        }
    }
    for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)", "LOCALAPPDATA"] {
        if let Some(base) = std::env::var_os(var) {
            let base = std::path::PathBuf::from(base);
            candidates.push(base.join("Git").join("bin").join("bash.exe"));
            candidates.push(base.join("Programs").join("Git").join("bin").join("bash.exe"));
        }
    }
    candidates
        .into_iter()
        .find(|c| c.is_file())
        .map(|c| c.to_string_lossy().to_string())
        .unwrap_or_else(|| "C:\\Program Files\\Git\\bin\\bash.exe".into())
}

/// Split off the longest valid UTF-8 prefix of `pending` (a read can end mid-character).
fn take_utf8(pending: &mut Vec<u8>) -> String {
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(s) => {
                out.push_str(s);
                pending.clear();
                return out;
            }
            Err(e) => {
                let valid = e.valid_up_to();
                out.push_str(std::str::from_utf8(&pending[..valid]).unwrap_or(""));
                match e.error_len() {
                    // an incomplete character at the end: keep it for the next read
                    None => {
                        pending.drain(..valid);
                        return out;
                    }
                    Some(bad) => {
                        out.push('\u{fffd}');
                        pending.drain(..valid + bad);
                    }
                }
            }
        }
    }
}

impl Term {
    fn id(&self) -> String {
        self.info.lock().unwrap().id.clone()
    }

    fn on_data(&self, data: String) {
        {
            let mut buf = self.buffer.lock().unwrap();
            buf.push_str(&data);
            if buf.len() > MAX_BUFFER {
                let mut cut = buf.len() - MAX_BUFFER;
                while !buf.is_char_boundary(cut) {
                    cut += 1;
                }
                buf.drain(..cut);
            }
        }
        self.emit("odex:terminal-data", &json!({ "id": self.id(), "data": data }));
        self.scan_urls(&data);
    }

    fn emit(&self, event: &str, payload: &Value) {
        if let Some(d) = crate::try_desktop() {
            for window in d.browser.windows_for_scope(&self.scope) {
                d.hub.emit_to(&window, event, payload);
            }
        }
    }

    /// Feed output to the URL detector; new ports open in the in-app browser (setting permitting).
    fn scan_urls(&self, data: &str) {
        let Some(scan) = &self.urls else { return };
        let mut u = scan.lock().unwrap();
        u.partial.push_str(data);
        let complete = match u.partial.rfind('\n') {
            Some(nl) => {
                let rest = u.partial.split_off(nl + 1);
                std::mem::replace(&mut u.partial, rest)
            }
            None if u.partial.len() > 4096 => std::mem::take(&mut u.partial),
            None => return,
        };
        let d = desktop();
        for (port, url) in dev_server_urls(&complete) {
            if !u.seen.insert(port) {
                continue;
            }
            if d.settings.bool("openDevServerUrls") {
                crate::browser::Browser::open_dev_url(&d, self.scope.clone(), url);
            }
        }
    }

    fn write(&self, data: &[u8]) {
        self.last_active.store(paths::now_ms(), Ordering::Relaxed);
        if let Some(tx) = self.input.lock().unwrap().as_ref() {
            let _ = tx.send(data.to_vec());
        }
    }

    /// Start streaming output. Called once the UI knows the terminal's id, so
    /// no output arrives for a terminal it hasn't heard of yet.
    pub fn start(self: &Arc<Self>, run: Option<String>) {
        let Some(reader) = self.reader.lock().unwrap().take() else { return };
        let term = self.clone();
        let _ = std::thread::Builder::new().name("odex-pty-read".into()).spawn(move || {
            #[cfg(windows)]
            let reader = odex_core::sessions::conpty_reader(reader, |reply| term.write(reply));
            let mut reader = reader;
            let mut buf = vec![0u8; 16 * 1024];
            let mut pending: Vec<u8> = Vec::new();
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        pending.extend_from_slice(&buf[..n]);
                        let text = take_utf8(&mut pending);
                        if !text.is_empty() {
                            term.on_data(text);
                        }
                    }
                }
            }
        });
        if let Some(command) = run {
            // give the shell a moment to print its prompt, then type the command
            let term = self.clone();
            let _ = std::thread::Builder::new().name("odex-pty-run".into()).spawn(move || {
                std::thread::sleep(Duration::from_millis(300));
                if term.info.lock().unwrap().running {
                    term.write(format!("{command}\r").as_bytes());
                }
            });
        }
    }

    fn kill(&self) {
        if let Some(mut k) = self.killer.lock().unwrap().take() {
            let _ = k.kill();
        }
        self.release();
    }

    /// Let go of the pty. Closing it ends the writer thread and the reader thread (the console
    /// host only reports the end of the output once the pty is closed; what it had already
    /// written is still read first). Called when the terminal is closed and when its shell
    /// exits on its own: the terminal then stays listed, with its scrollback, until its tab is
    /// closed, but no longer holds a pty and two threads.
    fn release(&self) {
        self.killer.lock().unwrap().take();
        self.input.lock().unwrap().take();
        self.master.lock().unwrap().take();
    }
}

impl Terminals {
    /// Spawn a shell in a new pty. Output starts flowing after [`Term::start`].
    pub fn create(&self, opts: CreateOptions, default_shell: &str) -> anyhow::Result<(TerminalInfo, Arc<Term>)> {
        let scope = opts.browser_scope.ok_or_else(|| anyhow::anyhow!("Missing terminal scope"))?;
        let id = format!("t{}", self.counter.fetch_add(1, Ordering::SeqCst) + 1);
        let cwd =
            opts.cwd.clone().filter(|c| !c.trim().is_empty()).unwrap_or_else(|| {
                dirs::home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| ".".into())
            });
        let (file, args, cwd) = match &opts.remote {
            // a login shell on the host, started in the thread's folder there
            Some(host) => {
                let there = opts.cwd.clone().filter(|c| !c.trim().is_empty());
                let start = match &there {
                    Some(dir) => format!("cd {} && exec \"${{SHELL:-sh}}\" -l", crate::remote::sh_quote(dir)),
                    None => "exec \"${SHELL:-sh}\" -l".to_string(),
                };
                let here = dirs::home_dir().map(|h| h.to_string_lossy().to_string()).unwrap_or_else(|| ".".into());
                (crate::remote::ssh_program(), vec!["-t".to_string(), "--".into(), host.clone(), start], here)
            }
            None => {
                if !std::path::Path::new(&cwd).is_dir() {
                    anyhow::bail!("Can't open a terminal in {cwd}: the folder does not exist");
                }
                let shell =
                    opts.shell.clone().filter(|s| !s.trim().is_empty()).unwrap_or_else(|| default_shell.to_string());
                let (file, args) = shell_command(&shell);
                (file, args, cwd)
            }
        };
        let pair = native_pty_system().openpty(PtySize {
            rows: opts.rows.filter(|r| *r > 0).unwrap_or(30),
            cols: opts.cols.filter(|c| *c > 0).unwrap_or(120),
            pixel_width: 0,
            pixel_height: 0,
        })?;
        let mut cmd = CommandBuilder::new(&file);
        cmd.args(&args);
        cmd.cwd(&cwd);
        cmd.env("TERM", "xterm-256color");
        for (k, v) in opts.env.iter().flatten() {
            cmd.env(k, v);
        }
        cmd.env("ODEX_TERMINAL", "1");
        let mut child = pair.slave.spawn_command(cmd).map_err(|e| anyhow::anyhow!("Can't start {file}: {e}"))?;
        drop(pair.slave);
        let killer = child.clone_killer();
        let reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        // one writer thread per terminal: input stays in order and a full pty never blocks the UI
        let _ = std::thread::Builder::new().name("odex-pty-write".into()).spawn(move || {
            while let Ok(data) = rx.recv() {
                if writer.write_all(&data).is_err() {
                    break;
                }
                let _ = writer.flush();
            }
        });
        let title = opts.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| {
            file.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()).unwrap_or("terminal").to_string()
        });
        let info = TerminalInfo {
            id: id.clone(),
            thread_id: opts.thread_id.clone(),
            title,
            cwd,
            shell: file,
            running: true,
            exit_code: None,
        };
        let term = Arc::new(Term {
            scope,
            info: Mutex::new(info.clone()),
            master: Mutex::new(Some(pair.master)),
            input: Mutex::new(Some(tx)),
            killer: Mutex::new(Some(killer)),
            reader: Mutex::new(Some(reader)),
            buffer: Mutex::new(String::new()),
            last_active: AtomicU64::new(paths::now_ms()),
            urls: opts
                .detect_urls
                .unwrap_or(false)
                .then(|| Mutex::new(UrlScan { partial: String::new(), seen: HashSet::new() })),
        });
        self.terms.lock().unwrap().insert(id.clone(), term.clone());
        let waiter = term.clone();
        let _ = std::thread::Builder::new().name("odex-pty-wait".into()).spawn(move || {
            let code = child.wait().map(|s| s.exit_code()).unwrap_or(1);
            // let the last output through before announcing the exit
            std::thread::sleep(Duration::from_millis(40));
            {
                let mut info = waiter.info.lock().unwrap();
                info.running = false;
                info.exit_code = Some(code);
            }
            waiter.emit("odex:terminal-exit", &json!({ "id": waiter.id(), "exitCode": code }));
            waiter.release();
        });
        Ok((info, term))
    }

    fn get(&self, scope: &str, id: &str) -> Option<Arc<Term>> {
        self.terms.lock().unwrap().get(id).filter(|t| t.scope == scope).cloned()
    }

    pub fn write(&self, scope: &str, id: &str, data: &str) {
        if let Some(t) = self.get(scope, id) {
            t.write(data.as_bytes());
        }
    }

    pub fn resize(&self, scope: &str, id: &str, cols: u16, rows: u16) {
        let Some(t) = self.get(scope, id) else { return };
        if cols == 0 || rows == 0 || !t.info.lock().unwrap().running {
            return;
        }
        let master = t.master.lock().unwrap();
        if let Some(m) = master.as_ref() {
            let _ = m.resize(PtySize { rows, cols, pixel_width: 0, pixel_height: 0 });
        }
    }

    pub fn kill(&self, scope: &str, id: &str) {
        if let Some(t) = self.get(scope, id) {
            self.terms.lock().unwrap().remove(id);
            t.kill();
        }
    }

    pub fn kill_scope(&self, scope: &str) {
        for t in self.list(scope) {
            self.kill(scope, &t.id);
        }
    }

    pub fn kill_all(&self) {
        let all: Vec<Arc<Term>> = self.terms.lock().unwrap().drain().map(|(_, t)| t).collect();
        for t in all {
            t.kill();
        }
    }

    pub fn list(&self, scope: &str) -> Vec<TerminalInfo> {
        let mut out: Vec<TerminalInfo> = self
            .terms
            .lock()
            .unwrap()
            .values()
            .filter(|t| t.scope == scope)
            .map(|t| t.info.lock().unwrap().clone())
            .collect();
        out.sort_by_key(|i| i.id[1..].parse::<u32>().unwrap_or(0));
        out
    }

    pub fn buffer(&self, scope: &str, id: &str) -> String {
        self.get(scope, id).map(|t| t.buffer.lock().unwrap().clone()).unwrap_or_default()
    }

    /// `terminal/read` for the agent's read_terminal tool.
    pub fn read_for_agent(&self, params: &Value) -> Value {
        let thread_id = params.get("threadId").and_then(Value::as_str).unwrap_or("");
        let want = params.get("terminalId").and_then(Value::as_str);
        let lines = params.get("lines").and_then(Value::as_u64).filter(|n| *n > 0).unwrap_or(200) as usize;
        let scope = crate::browser::thread_scope(thread_id);
        let mut pool: Vec<Arc<Term>> = self
            .terms
            .lock()
            .unwrap()
            .values()
            .filter(|t| !thread_id.is_empty() && t.scope == scope)
            .cloned()
            .collect();
        pool.sort_by_key(|t| std::cmp::Reverse(t.last_active.load(Ordering::Relaxed)));
        let pick = match want {
            Some(id) => pool.iter().find(|t| t.id() == id).cloned(),
            None => pool.first().cloned(),
        };
        let text = pick.as_ref().map(|t| {
            let raw = t.buffer.lock().unwrap().clone();
            let clean = ANSI.replace_all(&raw, "").into_owned();
            let all: Vec<&str> = clean.split('\n').collect();
            all[all.len().saturating_sub(lines)..].join("\n")
        });
        let terminals: Vec<Value> = pool
            .iter()
            .map(|t| {
                let i = t.info.lock().unwrap();
                json!({ "id": i.id, "title": i.title, "cwd": i.cwd, "running": i.running })
            })
            .collect();
        json!({
            "terminals": terminals,
            "terminalId": pick.as_ref().map(|t| t.id()),
            "text": text.unwrap_or_else(|| "No integrated terminal is open for this thread.".into()),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agent_with_no_terminal_cannot_read_another_chat_even_by_id() {
        let terms = Terminals::default();
        let t = Term {
            scope: "thread:one".into(),
            info: Mutex::new(TerminalInfo {
                id: "t1".into(),
                thread_id: Some("one".into()),
                title: "first".into(),
                cwd: "project".into(),
                shell: "shell".into(),
                running: true,
                exit_code: None,
            }),
            master: Mutex::new(None),
            input: Mutex::new(None),
            killer: Mutex::new(None),
            reader: Mutex::new(None),
            buffer: Mutex::new("chat one output".into()),
            last_active: AtomicU64::new(1),
            urls: None,
        };
        terms.terms.lock().unwrap().insert("t1".into(), Arc::new(t));
        assert_eq!(terms.read_for_agent(&json!({"threadId":"one"}))["text"], "chat one output");
        for args in [json!({"threadId":"two"}), json!({"threadId":"two","terminalId":"t1"}), json!({})] {
            let result = terms.read_for_agent(&args);
            assert_eq!(result["terminals"], json!([]));
            assert!(result["terminalId"].is_null());
        }
        terms.kill("thread:two", "t1");
        assert!(terms.buffer("thread:two", "t1").is_empty());
        assert_eq!(terms.list("thread:one").len(), 1);
    }

    #[test]
    fn finds_dev_server_urls() {
        let out = dev_server_urls("  \x1b[32m➜\x1b[0m  Local:   http://localhost:5173/\n  Network: http://0.0.0.0:3000.\n see https://example.com:443/");
        assert_eq!(
            out,
            vec![("5173".into(), "http://localhost:5173/".into()), ("3000".into(), "http://localhost:3000".into())]
        );
    }

    #[test]
    fn utf8_split_across_reads() {
        let bytes = "héllo ✓".as_bytes();
        let mut pending = bytes[..2].to_vec(); // "h" + first byte of "é"
        assert_eq!(take_utf8(&mut pending), "h");
        pending.extend_from_slice(&bytes[2..]);
        assert_eq!(take_utf8(&mut pending), "éllo ✓");
        assert!(pending.is_empty());
        let mut bad = vec![b'a', 0xff, b'b'];
        assert_eq!(take_utf8(&mut bad), "a\u{fffd}b");
    }
}
