//! A stand-in for the `ssh` client, for tests of Odex's remote windows.
//!
//! Called the way Odex calls ssh (`ssh [-T|-t] [-o opt]... -- <host> <command>`), it runs the
//! command on this machine instead, with `ODEX_HOME` set to `$ODEX_FAKE_SSH_HOME` so the
//! "remote" engine has a home of its own. Every invocation is appended to
//! `$ODEX_FAKE_SSH_DIR/calls.jsonl` (arguments, host, command, pids). A host that starts with
//! `denied` fails the way a real server refusing the key does.

use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // options first, then `--`, the host and the command
    let mut rest = args.iter().peekable();
    while let Some(a) = rest.peek() {
        match a.as_str() {
            "--" => {
                rest.next();
                break;
            }
            "-o" => {
                rest.next();
                rest.next();
            }
            s if s.starts_with('-') => {
                rest.next();
            }
            _ => break,
        }
    }
    let host = rest.next().cloned().unwrap_or_default();
    let command: Vec<String> = rest.cloned().collect();
    let command = command.join(" ");

    let dir = std::env::var_os("ODEX_FAKE_SSH_DIR").map(PathBuf::from);
    let log = |entry: serde_json::Value| {
        let Some(dir) = &dir else { return };
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("calls.jsonl")) {
            let _ = writeln!(f, "{entry}");
        }
    };

    if host.starts_with("denied") {
        log(serde_json::json!({ "args": args, "host": host, "command": command, "refused": true }));
        eprintln!("{host}: Permission denied (publickey).");
        std::process::exit(255);
    }

    // no shell: the command is a program and its arguments
    let mut words = command.split_whitespace();
    let Some(program) = words.next() else {
        eprintln!("fake ssh: no command");
        std::process::exit(2);
    };
    let mut cmd = Command::new(program);
    cmd.args(words).stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
    if let Some(home) = std::env::var_os("ODEX_FAKE_SSH_HOME") {
        cmd.env("ODEX_HOME", home);
    }
    match cmd.spawn() {
        Ok(mut child) => {
            log(serde_json::json!({
                "args": args, "host": host, "command": command,
                "pid": std::process::id(), "childPid": child.id(),
            }));
            let code = child.wait().ok().and_then(|s| s.code()).unwrap_or(1);
            std::process::exit(code);
        }
        Err(e) => {
            log(serde_json::json!({ "args": args, "host": host, "command": command, "error": e.to_string() }));
            eprintln!("bash: line 1: {program}: command not found");
            std::process::exit(127);
        }
    }
}
