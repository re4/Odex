//! A stand-in for the GitHub CLI, for tests of the `gh` code paths.
//!
//! Put first on `PATH` as `gh`, it answers the commands `odex-git` runs from canned files in
//! `$ODEX_FAKE_GH_DIR` and appends every invocation (arguments, stdin, `GH_TOKEN`, working
//! directory) to `calls.jsonl` there. A canned file that is missing means "nothing there":
//! no pull request for the branch, an empty list, an empty log.

use std::io::{Read, Write};
use std::path::PathBuf;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = PathBuf::from(std::env::var("ODEX_FAKE_GH_DIR").unwrap_or_else(|_| ".".into()));
    let canned = |name: &str| std::fs::read_to_string(dir.join(name)).ok();
    let has = |flag: &str| args.iter().any(|a| a == flag);

    // stdin is only read when the command says its input comes from there
    let reads_stdin = args.windows(2).any(|w| matches!(w[0].as_str(), "--body-file" | "--input") && w[1] == "-");
    let mut stdin = String::new();
    if reads_stdin {
        let _ = std::io::stdin().read_to_string(&mut stdin);
    }
    let call = serde_json::json!({
        "args": args,
        "stdin": stdin,
        "token": std::env::var("GH_TOKEN").ok(),
        "cwd": std::env::current_dir().ok().map(|p| p.to_string_lossy().to_string()),
    });
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("calls.jsonl")) {
        let _ = writeln!(log, "{call}");
    }

    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let (out, code): (String, i32) = match words.as_slice() {
        ["--version"] => ("gh version 2.99.0 (fake)\n".into(), 0),
        ["pr", "view", ..] => match canned("pr_view.json") {
            Some(json) => (json, 0),
            None => {
                eprintln!("no pull requests found for branch \"feature\"");
                (String::new(), 1)
            }
        },
        ["pr", "diff", ..] => (canned("pr_diff.txt").unwrap_or_default(), 0),
        ["pr", "list", ..] => (canned("pr_list.json").unwrap_or_else(|| "[]".into()), 0),
        ["pr", "create", ..] => {
            ("Creating pull request for feature into main in o/r\n\nhttps://github.com/o/r/pull/9\n".into(), 0)
        }
        ["api", ..] => {
            let path = words.iter().skip(1).find(|w| w.starts_with("repos/")).copied().unwrap_or("");
            if path.ends_with("/reviews") && has("POST") {
                ("{\"id\":700,\"html_url\":\"https://github.com/o/r/pull/7#pullrequestreview-700\"}".into(), 0)
            } else if path.contains("/comments") {
                (canned("api_comments.json").unwrap_or_else(|| "[]".into()), 0)
            } else if path.contains("/check-runs/") {
                (canned("check_run.json").unwrap_or_else(|| "{}".into()), 0)
            } else {
                eprintln!("fake gh: no answer for api {path}");
                (String::new(), 1)
            }
        }
        ["run", "view", ..] if has("--log-failed") => (canned("log_failed.txt").unwrap_or_default(), 0),
        ["run", "view", ..] => (canned("log.txt").unwrap_or_default(), 0),
        _ => {
            eprintln!("fake gh: unknown command {args:?}");
            (String::new(), 2)
        }
    };
    print!("{out}");
    let _ = std::io::stdout().flush();
    std::process::exit(code);
}
