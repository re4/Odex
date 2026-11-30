//! The IDE context bridge (`/ide-context`).
//!
//! An editor plugin writes what the editor is showing to a small JSON file in
//! `~/.odex/ide/` (one file per editor window, rewritten on every change and at least once a
//! minute). A thread with the IDE context turned on gets the freshest report whose workspace
//! covers the thread's folder attached to each message: the active file, the selection and
//! the other open files. Files are the whole protocol: any editor that can write a file can
//! take part, and nothing listens on a port.
//!
//! ```json
//! { "editor": "vscode", "workspaceFolders": ["/home/me/app"], "activeFile": "/home/me/app/src/main.rs",
//!   "selection": { "startLine": 10, "endLine": 14, "text": "…" },
//!   "openFiles": ["/home/me/app/Cargo.toml"], "updatedAt": 1764500000000 }
//! ```

use std::path::{Path, PathBuf};

use odex_protocol::*;

use crate::engine::Engine;
use crate::thread::now_ms;

/// A report older than this is a closed or crashed editor (plugins refresh every minute).
pub const STALE_AFTER_MS: i64 = 3 * 60 * 1000;
/// Selected text beyond this is cut (the model can read the file for more).
pub const MAX_SELECTION_CHARS: usize = 6000;
/// Open files listed for the model.
pub const MAX_OPEN_FILES: usize = 20;
/// Report files larger than this are ignored (a plugin gone wrong).
const MAX_REPORT_BYTES: u64 = 512 * 1024;

/// Where editors write their reports.
pub fn bridge_dir(engine: &Engine) -> PathBuf {
    engine.home.root().join("ide")
}

fn norm(p: &Path) -> String {
    odex_config::normalize_path(p)
}

/// Whether `inner` is `outer` or inside it (both already normalized).
fn within(inner: &str, outer: &str) -> bool {
    if inner == outer {
        return true;
    }
    let sep = if cfg!(windows) { '\\' } else { '/' };
    inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with(sep) || outer.ends_with(sep))
}

/// Every fresh report in `dir`, newest first.
pub fn reports(dir: &Path, now: i64) -> Vec<IdeContext> {
    let mut out: Vec<IdeContext> = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return out };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if entry.metadata().map(|m| m.len() > MAX_REPORT_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let Ok(ctx) = serde_json::from_str::<IdeContext>(&text) else { continue };
        if now - ctx.updated_at > STALE_AFTER_MS {
            // a closed editor's file: tidy up once it is a day old
            if now - ctx.updated_at > 24 * 3600 * 1000 {
                let _ = std::fs::remove_file(&path);
            }
            continue;
        }
        out.push(ctx);
    }
    out.sort_by_key(|c| std::cmp::Reverse(c.updated_at));
    out
}

/// The freshest report from an editor that has one of `roots` open (the same folder, a
/// folder inside it, or one that contains it), trimmed to what a message should carry.
pub fn pick(reports: Vec<IdeContext>, roots: &[PathBuf]) -> Option<IdeContext> {
    let roots: Vec<String> = roots.iter().map(|r| norm(r)).collect();
    let mut ctx = reports.into_iter().find(|c| {
        c.workspace_folders.iter().any(|w| {
            let w = norm(Path::new(w));
            roots.iter().any(|r| within(r, &w) || within(&w, r))
        })
    })?;
    if let Some(sel) = &mut ctx.selection {
        if sel.text.trim().is_empty() {
            ctx.selection = None;
        } else if sel.text.chars().count() > MAX_SELECTION_CHARS {
            sel.text = sel.text.chars().take(MAX_SELECTION_CHARS).collect::<String>() + "\n… (selection cut)";
        }
    }
    let active = ctx.active_file.clone();
    ctx.open_files.retain(|f| Some(f) != active.as_ref());
    ctx.open_files.truncate(MAX_OPEN_FILES);
    Some(ctx)
}

/// The folders a thread works in: its worktree or project folders, and its working directory.
fn thread_roots(engine: &Engine, t: &Thread) -> Vec<PathBuf> {
    let mut roots = vec![engine.thread_root(t), PathBuf::from(&t.cwd)];
    if let Some(wt) = &t.worktree {
        // an editor is far more likely to have the local checkout open than the worktree
        roots.push(PathBuf::from(&wt.repo_root));
    }
    if let Some(p) = t.project_id.as_deref().and_then(|id| engine.project(id).ok()) {
        roots.extend(p.folders.iter().map(PathBuf::from));
    }
    roots
}

/// What the editor reports for this thread's workspace right now.
pub fn for_thread(engine: &Engine, t: &Thread) -> Option<IdeContext> {
    pick(reports(&bridge_dir(engine), now_ms()), &thread_roots(engine, t))
}

/// What the editor reports for a folder.
pub fn for_folder(engine: &Engine, cwd: &Path) -> Option<IdeContext> {
    pick(reports(&bridge_dir(engine), now_ms()), &[cwd.to_path_buf()])
}

/// A path as the model should see it: relative to the thread's folder when inside it.
fn display_path(path: &str, base: &Path) -> String {
    let raw = Path::new(path);
    let slashed = |rel: &Path| rel.to_string_lossy().replace('\\', "/");
    if let Ok(rel) = raw.strip_prefix(base) {
        if !rel.as_os_str().is_empty() {
            return slashed(rel);
        }
    }
    // the same folder spelled differently (case, separators, short names): keep the path's
    // own last components, as many as it is deeper than the base
    let (p, b) = (norm(raw), norm(base));
    if p != b && within(&p, &b) {
        let depth = Path::new(&p).components().count().saturating_sub(Path::new(&b).components().count());
        let parts: Vec<_> = raw.components().collect();
        if depth > 0 && depth <= parts.len() {
            return slashed(&parts[parts.len() - depth..].iter().collect::<PathBuf>());
        }
    }
    path.to_string()
}

/// The context as text for the model, placed before the user's message.
pub fn render(ctx: &IdeContext, base: &Path) -> String {
    let mut out = String::from("<ide_context>\n");
    out.push_str("What the user's editor shows right now. It is background for their message, not a request.\n");
    if let Some(f) = &ctx.active_file {
        out.push_str(&format!("Active file: {}\n", display_path(f, base)));
    }
    if let Some(sel) = &ctx.selection {
        let lines = if sel.start_line == sel.end_line {
            format!("line {}", sel.start_line)
        } else {
            format!("lines {}-{}", sel.start_line, sel.end_line)
        };
        // a fence longer than any run of backticks in the selection
        let longest = sel.text.split(|c| c != '`').map(str::len).max().unwrap_or(0);
        let fence = "`".repeat(longest.max(2) + 1);
        out.push_str(&format!("Selection ({lines}):\n{fence}\n{}\n{fence}\n", sel.text.trim_end_matches('\n')));
    }
    if !ctx.open_files.is_empty() {
        out.push_str("Other open files:\n");
        for f in &ctx.open_files {
            out.push_str(&format!("- {}\n", display_path(f, base)));
        }
    }
    out.push_str("</ide_context>");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(dir: &Path, name: &str, ctx: &IdeContext) {
        std::fs::write(dir.join(name), serde_json::to_string(ctx).unwrap()).unwrap();
    }

    fn ctx(folder: &Path, file: &str, at: i64) -> IdeContext {
        IdeContext {
            editor: "vscode".into(),
            workspace_folders: vec![folder.to_string_lossy().into_owned()],
            active_file: Some(folder.join(file).to_string_lossy().into_owned()),
            selection: None,
            open_files: vec![],
            updated_at: at,
        }
    }

    #[test]
    fn the_freshest_report_for_the_workspace_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let (bridge, app, other) = (tmp.path().join("ide"), tmp.path().join("app"), tmp.path().join("other"));
        for d in [&bridge, &app, &other] {
            std::fs::create_dir_all(d).unwrap();
        }
        let now = 1_000_000_000;
        report(&bridge, "a.json", &ctx(&app, "old.rs", now - 60_000));
        report(&bridge, "b.json", &ctx(&app, "new.rs", now - 1_000));
        report(&bridge, "c.json", &ctx(&other, "elsewhere.rs", now));
        report(&bridge, "stale.json", &ctx(&app, "stale.rs", now - STALE_AFTER_MS - 1));
        std::fs::write(bridge.join("broken.json"), "{ nope").unwrap();
        std::fs::write(bridge.join("notes.txt"), "not a report").unwrap();

        let all = reports(&bridge, now);
        assert_eq!(all.len(), 3, "stale, broken and non-JSON files are skipped");
        let picked = pick(all.clone(), std::slice::from_ref(&app)).expect("an editor has the folder open");
        assert!(picked.active_file.as_deref().unwrap().ends_with("new.rs"));
        // a thread working in a subfolder of the editor's workspace, or the other way round
        assert!(pick(all.clone(), &[app.join("src")]).is_some());
        assert!(pick(all.clone(), &[tmp.path().to_path_buf()]).is_some());
        // a sibling folder whose name merely starts the same is not "inside"
        assert!(pick(all, &[tmp.path().join("app2")]).is_none());
        // a report older than a day is removed from disk
        report(&bridge, "ancient.json", &ctx(&app, "x.rs", now - 25 * 3600 * 1000));
        reports(&bridge, now);
        assert!(!bridge.join("ancient.json").exists());
        assert!(bridge.join("stale.json").exists());
    }

    #[test]
    fn rendering_is_bounded_and_uses_relative_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let app = tmp.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        let mut c = ctx(&app, "src/main.rs", 5);
        c.selection = Some(IdeSelection { start_line: 3, end_line: 4, text: "let fence = \"```\";\nrun();\n".into() });
        c.open_files = std::iter::once(c.active_file.clone().unwrap())
            .chain((0..40).map(|i| app.join(format!("f{i}.rs")).to_string_lossy().into_owned()))
            .collect();
        let picked = pick(vec![c.clone()], std::slice::from_ref(&app)).unwrap();
        assert_eq!(picked.open_files.len(), MAX_OPEN_FILES, "capped, and the active file is not repeated");
        let text = render(&picked, &app);
        assert!(text.starts_with("<ide_context>") && text.ends_with("</ide_context>"), "{text}");
        assert!(text.contains("Active file: src/main.rs"), "{text}");
        assert!(text.contains("Selection (lines 3-4):\n````\nlet fence = \"```\";\nrun();\n````"), "{text}");
        assert!(text.contains("- f0.rs") && !text.contains("- f20.rs"), "{text}");

        // an empty selection is no selection; a huge one is cut
        c.selection = Some(IdeSelection { start_line: 1, end_line: 1, text: "  \n".into() });
        assert!(pick(vec![c.clone()], std::slice::from_ref(&app)).unwrap().selection.is_none());
        c.selection = Some(IdeSelection { start_line: 1, end_line: 900, text: "x".repeat(MAX_SELECTION_CHARS * 2) });
        let cut = pick(vec![c], std::slice::from_ref(&app)).unwrap().selection.unwrap().text;
        assert!(cut.chars().count() < MAX_SELECTION_CHARS + 40 && cut.ends_with("(selection cut)"));

        // a file outside the thread's folder keeps its full path
        let outside = tmp.path().join("lib.rs").to_string_lossy().into_owned();
        assert_eq!(display_path(&outside, &app), outside);
    }
}
