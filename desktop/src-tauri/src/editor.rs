//! "Open in editor": command templates (`code -g {file}:{line}`, `vim +{line} {file}`),
//! per-argument quoting and per-project overrides (Edit project → General).

use std::path::Path;
use std::sync::Arc;

use serde_json::{json, Value};

use crate::{shell, Desktop};

/// Editors that open `file:line` with `-g` when the command has no `{file}` placeholder.
fn is_goto_editor(program: &str) -> bool {
    let name = Path::new(program).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let stem = name.strip_suffix(".cmd").or_else(|| name.strip_suffix(".exe")).unwrap_or(&name);
    matches!(stem, "code" | "code-insiders" | "cursor" | "windsurf" | "codium" | "vscodium")
}

/// Split a command line into words, honoring "double" and 'single' quotes
/// (backslashes stay literal for Windows paths).
pub fn split_command(cmd: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quote: Option<char> = None;
    let mut started = false;
    for ch in cmd.chars() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else {
                cur.push(ch);
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
            started = true;
        } else if ch.is_whitespace() {
            if started || !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            started = false;
        } else {
            cur.push(ch);
        }
    }
    if started || !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// argv for an editor command. `{file}`, `{line}` and `{col}` are replaced in each word (a word
/// stays one argument even when the path has spaces). Without `{file}`, VS Code-style editors
/// get `-g file:line` and others get the file appended.
pub fn editor_argv(template: &str, file: &str, line: Option<u32>) -> Vec<String> {
    let words = split_command(template.trim());
    if words.is_empty() {
        return Vec::new();
    }
    let ln = line.filter(|l| *l > 0).unwrap_or(1).to_string();
    let has_file = words.iter().any(|w| w.contains("{file}"));
    let mut out: Vec<String> =
        words.iter().map(|w| w.replace("{file}", file).replace("{line}", &ln).replace("{col}", "1")).collect();
    if !has_file {
        if is_goto_editor(&words[0]) {
            out.push("-g".into());
            out.push(format!("{file}:{ln}"));
        } else {
            out.push(file.to_string());
        }
    }
    out
}

/// Quote one argument for a cmd.exe command line.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn quote_win(arg: &str) -> String {
    if arg.is_empty() {
        return "\"\"".into();
    }
    if !arg.chars().any(|c| c.is_whitespace() || "\"&|<>^(),;=!".contains(c)) {
        return arg.to_string();
    }
    format!("\"{}\"", arg.replace('"', "\"\""))
}

fn inside(file: &str, dir: &str) -> bool {
    let norm = |p: &str| {
        let abs = crate::paths::absolute(p).to_string_lossy().trim_end_matches(['\\', '/']).to_string();
        if cfg!(windows) {
            abs.to_lowercase()
        } else {
            abs
        }
    };
    let (f, d) = (norm(file), norm(dir));
    f == d || f.starts_with(&format!("{d}{}", std::path::MAIN_SEPARATOR))
}

/// The per-project editor override for a file: by project folder, else by the worktree of a thread in that project.
async fn project_editor(d: &Desktop, file: &str) -> Option<String> {
    let map: Vec<(String, String)> =
        d.settings.string_map("projectEditors").into_iter().filter(|(_, v)| !v.trim().is_empty()).collect();
    if map.is_empty() {
        return None;
    }
    let lookup = |id: &str| map.iter().find(|(k, _)| k == id).map(|(_, v)| v.clone());
    let projects = d.engine.request("project/list", json!({})).await.ok()?;
    let mut best: Option<(String, usize)> = None;
    for p in projects.get("projects").and_then(Value::as_array).into_iter().flatten() {
        let id = p.get("id").and_then(Value::as_str).unwrap_or("");
        if lookup(id).is_none() {
            continue;
        }
        for f in p.get("folders").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            if inside(file, f) && best.as_ref().is_none_or(|(_, len)| f.len() > *len) {
                best = Some((id.to_string(), f.len()));
            }
        }
    }
    if let Some((id, _)) = best {
        return lookup(&id);
    }
    let threads = d.engine.request("thread/list", json!({ "limit": 5000 })).await.ok()?;
    threads.get("threads").and_then(Value::as_array).into_iter().flatten().find_map(|t| {
        let pid = t.get("projectId").and_then(Value::as_str)?;
        let wt = t.pointer("/worktree/path").and_then(Value::as_str)?;
        if inside(file, wt) {
            lookup(pid)
        } else {
            None
        }
    })
}

/// Open a file (at a line) with the configured editor command. Returns `""` or an error message.
pub async fn open_in_editor(d: &Arc<Desktop>, file: &str, line: Option<u32>) -> String {
    let editor = match project_editor(d, file).await {
        Some(e) => e,
        None => d.settings.str("editor"),
    };
    let editor = editor.trim();
    if editor.is_empty() || editor == "system" {
        return shell::open_path(file);
    }
    let argv = editor_argv(editor, file, line);
    if argv.is_empty() {
        return shell::open_path(file);
    }
    match spawn_detached(&argv) {
        Ok(()) => String::new(),
        Err(e) => e.to_string(),
    }
}

#[cfg(windows)]
fn spawn_detached(argv: &[String]) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    use std::process::{Command, Stdio};
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const CREATE_NEW_PROCESS_GROUP: u32 = 0x0000_0200;
    // cmd.exe resolves .cmd shims (code.cmd) and PATHEXT; every argument is quoted for it
    let line = argv.iter().map(|a| quote_win(a)).collect::<Vec<_>>().join(" ");
    Command::new("cmd.exe")
        .raw_arg(format!("/d /s /c \"{line}\""))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP)
        .spawn()
        .map(|_| ())
}

#[cfg(not(windows))]
fn spawn_detached(argv: &[String]) -> std::io::Result<()> {
    use std::os::unix::process::CommandExt;
    use std::process::{Command, Stdio};
    Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_quoted_words() {
        assert_eq!(split_command(r#"code -g "{file}:{line}""#), vec!["code", "-g", "{file}:{line}"]);
        assert_eq!(
            split_command(r#""C:\Program Files\Vim\gvim.exe" +{line} {file}"#),
            vec![r"C:\Program Files\Vim\gvim.exe", "+{line}", "{file}"]
        );
        assert_eq!(split_command("  a   'b c'  \"\" "), vec!["a", "b c", ""]);
    }

    #[test]
    fn builds_argv() {
        assert_eq!(editor_argv("code", r"C:\a b\x.rs", Some(12)), vec!["code", "-g", r"C:\a b\x.rs:12"]);
        assert_eq!(editor_argv("vim +{line} {file}", "/x y/z", None), vec!["vim", "+1", "/x y/z"]);
        assert_eq!(editor_argv("notepad", "f.txt", Some(3)), vec!["notepad", "f.txt"]);
        assert_eq!(editor_argv("Cursor.EXE", "f", Some(0)), vec!["Cursor.EXE", "-g", "f:1"]);
    }

    #[test]
    fn quotes_for_cmd() {
        assert_eq!(quote_win("plain"), "plain");
        assert_eq!(quote_win("a b"), "\"a b\"");
        assert_eq!(quote_win("a&b"), "\"a&b\"");
        assert_eq!(quote_win(""), "\"\"");
    }
}
