//! Thread sections, permanent worktree projects and the IDE context bridge.

mod common;

use std::path::{Path, PathBuf};
use std::process::Command;

use common::*;
use odex_core::api;
use odex_mock_vllm::MockReply;
use odex_protocol::*;

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args(["-c", "user.email=t@odex.test", "-c", "user.name=t"])
        .args(args)
        .current_dir(dir)
        .output()
        .expect("git");
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn init_repo(dir: &Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    git(dir, &["config", "core.autocrlf", "false"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    git(dir, &["add", "."]);
    git(dir, &["commit", "-q", "-m", "init"]);
}

async fn add_project(h: &Harness, folder: &Path) -> Project {
    api::project_add(
        &h.engine,
        ProjectAddParams {
            folders: vec![folder.to_string_lossy().to_string()],
            name: None,
            primary: None,
            create: false,
        },
    )
    .await
    .unwrap()
    .project
}

async fn thread_in(h: &Harness, project: &Project) -> String {
    api::thread_start(
        &h.engine,
        ThreadStartParams {
            project_id: Some(project.id.clone()),
            permission_mode: Some(PermissionMode::FullAccess),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .thread
    .id
}

fn thread(h: &Harness, id: &str) -> Thread {
    h.engine.thread(id).unwrap().thread()
}

fn section(name: &str) -> ThreadSection {
    ThreadSection { id: String::new(), name: name.into(), collapsed: false }
}

fn set_sections(h: &Harness, project: &str, sections: Vec<ThreadSection>) -> Result<Project, String> {
    api::project_update(
        &h.engine,
        ProjectUpdateParams { id: project.into(), sections: Some(sections), ..Default::default() },
    )
    .map(|r| r.project)
    .map_err(|e| e.message)
}

async fn file_under(h: &Harness, thread_id: &str, section_id: &str) -> Result<Thread, String> {
    api::thread_update(
        &h.engine,
        ThreadUpdateParams { thread_id: thread_id.into(), section_id: Some(section_id.into()), ..Default::default() },
    )
    .await
    .map(|r| r.thread)
    .map_err(|e| e.message)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sections_group_a_projects_threads() {
    let h = harness(32768, "").await;
    let project = add_project(&h, h.work.path()).await;
    assert!(project.sections.is_empty());
    let (a, b) = (thread_in(&h, &project).await, thread_in(&h, &project).await);

    // create two sections: ids are assigned, names are trimmed, order is kept
    let p = set_sections(&h, &project.id, vec![section("  Bugs "), section("Ideas")]).unwrap();
    let names: Vec<&str> = p.sections.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["Bugs", "Ideas"]);
    let (bugs, ideas) = (p.sections[0].id.clone(), p.sections[1].id.clone());
    assert!(!bugs.is_empty() && bugs != ideas);

    // file threads, move one, take one out
    assert_eq!(file_under(&h, &a, &bugs).await.unwrap().section_id.as_deref(), Some(bugs.as_str()));
    assert_eq!(file_under(&h, &b, &bugs).await.unwrap().section_id.as_deref(), Some(bugs.as_str()));
    assert_eq!(file_under(&h, &b, &ideas).await.unwrap().section_id.as_deref(), Some(ideas.as_str()));
    assert_eq!(file_under(&h, &b, "").await.unwrap().section_id, None);
    assert_eq!(file_under(&h, &b, &ideas).await.unwrap().section_id.as_deref(), Some(ideas.as_str()));
    // a section of another project, or one that does not exist, is refused
    let err = file_under(&h, &a, "sec_nope").await.unwrap_err();
    assert!(err.contains("not in this thread's project"), "{err}");
    assert_eq!(thread(&h, &a).section_id.as_deref(), Some(bugs.as_str()), "a refused move changes nothing");

    // rename, reorder and collapse: the same ids, so threads stay filed
    let p = set_sections(
        &h,
        &project.id,
        vec![
            ThreadSection { id: ideas.clone(), name: "Later".into(), collapsed: true },
            ThreadSection { id: bugs.clone(), name: "Bugs".into(), collapsed: false },
        ],
    )
    .unwrap();
    assert_eq!(
        p.sections.iter().map(|s| (s.name.as_str(), s.collapsed)).collect::<Vec<_>>(),
        [("Later", true), ("Bugs", false)]
    );
    assert_eq!(thread(&h, &b).section_id.as_deref(), Some(ideas.as_str()));

    // bad lists are refused as a whole
    for (bad, why) in [
        (vec![section("  ")], "needs a name"),
        (vec![section("Bugs"), section("bugs")], "already a section named"),
        (
            vec![
                ThreadSection { id: bugs.clone(), name: "One".into(), collapsed: false },
                ThreadSection { id: bugs.clone(), name: "Two".into(), collapsed: false },
            ],
            "same id",
        ),
    ] {
        let err = set_sections(&h, &project.id, bad).unwrap_err();
        assert!(err.contains(why), "{err}");
    }
    assert_eq!(h.engine.project(&project.id).unwrap().sections.len(), 2, "a refused list changes nothing");

    // deleting a section puts its threads back in the ungrouped list, loaded or not
    let stored_only = thread_in(&h, &project).await;
    file_under(&h, &stored_only, &ideas).await.unwrap();
    let p =
        set_sections(&h, &project.id, vec![ThreadSection { id: bugs.clone(), name: "Bugs".into(), collapsed: false }])
            .unwrap();
    assert_eq!(p.sections.len(), 1);
    assert_eq!(thread(&h, &b).section_id, None);
    assert_eq!(thread(&h, &stored_only).section_id, None);
    assert_eq!(thread(&h, &a).section_id.as_deref(), Some(bugs.as_str()), "other sections are untouched");
    let listed = h
        .engine
        .store
        .list_threads(&ThreadListParams { project_id: Some(project.id.clone()), ..Default::default() })
        .unwrap();
    assert!(listed.iter().all(|t| t.section_id.as_deref() != Some(ideas.as_str())), "the store agrees");

    // moving a thread to another project takes it out of its section
    let other_dir = tempfile::tempdir().unwrap();
    let other = add_project(&h, other_dir.path()).await;
    let moved = api::thread_update(
        &h.engine,
        ThreadUpdateParams { thread_id: a.clone(), project_id: Some(other.id.clone()), ..Default::default() },
    )
    .await
    .unwrap()
    .thread;
    assert_eq!((moved.project_id.as_deref(), moved.section_id), (Some(other.id.as_str()), None));

    // the long-name limit
    let long = "x".repeat(200);
    let p = set_sections(&h, &project.id, vec![section(&long)]).unwrap();
    assert_eq!(p.sections[0].name.chars().count(), 60);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_permanent_worktree_is_a_project_of_its_own() {
    let h = harness(32768, "").await;
    let repo = h.work.path();
    init_repo(repo);
    std::fs::write(repo.join(".gitignore"), ".env\n").unwrap();
    std::fs::write(repo.join(".worktreeinclude"), ".env\n").unwrap();
    std::fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    git(repo, &["add", ".gitignore", ".worktreeinclude"]);
    git(repo, &["commit", "-q", "-m", "ignore"]);
    let parent = add_project(&h, repo).await;
    assert!(parent.trusted && parent.worktree.is_none());

    // a new branch from the current one
    let made = api::project_add_worktree(
        &h.engine,
        ProjectAddWorktreeParams { project_id: parent.id.clone(), branch: "release/1.x".into(), ..Default::default() },
    )
    .await
    .unwrap()
    .project;
    let wt = made.worktree.clone().expect("a worktree project");
    assert_eq!((wt.branch.as_str(), wt.base.as_deref()), ("release/1.x", Some("main")));
    assert_eq!(wt.parent_project_id.as_deref(), Some(parent.id.as_str()));
    assert_eq!(made.name, format!("{} (release/1.x)", parent.name));
    let path = PathBuf::from(made.primary_folder());
    assert!(path.join("README.md").is_file(), "the worktree is checked out at {}", path.display());
    assert_eq!(git(&path, &["rev-parse", "--abbrev-ref", "HEAD"]), "release/1.x");
    assert!(path.join(".env").is_file(), ".worktreeinclude files are copied");
    assert!(made.is_git && made.trusted, "the same repository, already trusted");
    // outside the thread-worktree layout, so retention never looks at it
    let worktrees = h.engine.user_settings().worktrees_dir;
    assert!(path.starts_with(worktrees.join("_projects")), "{}", path.display());
    assert!(api::project_list(&h.engine).unwrap().projects.iter().any(|p| p.id == made.id));

    // threads in it work in the worktree, on its branch, without a worktree of their own
    let tid = thread_in(&h, &made).await;
    let t = thread(&h, &tid);
    assert_eq!(odex_config::normalize_path(Path::new(&t.cwd)), odex_config::normalize_path(&path));
    assert!(t.worktree.is_none());
    h.server.push_all([
        MockReply::tool("write_file", serde_json::json!({"path": "notes.txt", "content": "from the worktree\n"})),
        MockReply::text("done"),
    ]);
    let turn = h.run(&tid, "write notes").await;
    assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
    assert!(path.join("notes.txt").is_file() && !repo.join("notes.txt").exists());
    // retention leaves it alone even with keep = 0
    assert!(odex_core::worktrees::prune(&h.engine, 0).await.is_empty());
    assert!(path.is_dir());

    // an existing branch is checked out as it is; one that is checked out elsewhere is refused
    git(repo, &["branch", "hotfix"]);
    let existing = api::project_add_worktree(
        &h.engine,
        ProjectAddWorktreeParams {
            project_id: parent.id.clone(),
            branch: "hotfix".into(),
            name: Some("Hotfixes".into()),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .project;
    assert_eq!(existing.name, "Hotfixes");
    assert_eq!(existing.worktree.as_ref().unwrap().base, None);
    let twice = api::project_add_worktree(
        &h.engine,
        ProjectAddWorktreeParams { project_id: parent.id.clone(), branch: "hotfix".into(), ..Default::default() },
    )
    .await;
    assert!(twice.is_err(), "git refuses a branch that is checked out in another worktree");
    for bad in ["", "  ", "bad name", "-x"] {
        let r = api::project_add_worktree(
            &h.engine,
            ProjectAddWorktreeParams { project_id: parent.id.clone(), branch: bad.into(), ..Default::default() },
        )
        .await;
        assert!(r.is_err(), "branch {bad:?} is refused");
    }

    // deleting: uncommitted work stops it unless forced; the branch survives; threads are archived
    let dirty =
        api::project_remove_worktree(&h.engine, ProjectRemoveWorktreeParams { id: made.id.clone(), force: false })
            .await
            .unwrap_err();
    assert!(dirty.message.contains("uncommitted changes"), "{}", dirty.message);
    assert!(path.is_dir() && h.engine.project(&made.id).is_ok(), "nothing was removed");
    api::project_remove_worktree(&h.engine, ProjectRemoveWorktreeParams { id: made.id.clone(), force: true })
        .await
        .unwrap();
    assert!(!path.exists(), "the worktree folder is gone");
    assert!(h.engine.project(&made.id).is_err());
    assert!(thread(&h, &tid).archived, "its threads are archived");
    assert!(git(repo, &["branch", "--list", "release/1.x"]).contains("release/1.x"), "the branch is kept");
    assert!(!git(repo, &["worktree", "list"]).contains("release"), "git no longer lists the worktree");

    // an ordinary project is not a worktree to delete
    let not_wt =
        api::project_remove_worktree(&h.engine, ProjectRemoveWorktreeParams { id: parent.id.clone(), force: true })
            .await
            .unwrap_err();
    assert!(not_wt.message.contains("not a permanent worktree"), "{}", not_wt.message);
    assert!(repo.join("README.md").is_file());

    // a worktree folder deleted by hand can still be removed from the list
    let gone = PathBuf::from(existing.primary_folder());
    std::fs::remove_dir_all(&gone).unwrap();
    api::project_remove_worktree(&h.engine, ProjectRemoveWorktreeParams { id: existing.id.clone(), force: false })
        .await
        .unwrap();
    assert!(h.engine.project(&existing.id).is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ide_context_reaches_the_model_only_when_turned_on() {
    let h = harness(32768, "").await;
    let work = h.work.path();
    std::fs::create_dir_all(work.join("src")).unwrap();
    std::fs::write(work.join("src/app.rs"), "fn main() {}\n").unwrap();
    let tid = h.thread(PermissionMode::FullAccess).await;

    // nothing reported yet
    let ask = || api::ide_context(&h.engine, IdeContextParams { thread_id: Some(tid.clone()), cwd: None }).unwrap();
    let empty = ask();
    assert!(empty.context.is_none());
    let bridge = PathBuf::from(&empty.bridge_dir);
    assert_eq!(bridge, h.home.path().join("ide"));

    // an editor with the folder open reports its state
    std::fs::create_dir_all(&bridge).unwrap();
    let report = IdeContext {
        editor: "vscode".into(),
        workspace_folders: vec![work.to_string_lossy().into_owned()],
        active_file: Some(work.join("src").join("app.rs").to_string_lossy().into_owned()),
        selection: Some(IdeSelection { start_line: 1, end_line: 1, text: "fn main() {}".into() }),
        open_files: vec![work.join("Cargo.toml").to_string_lossy().into_owned()],
        updated_at: odex_core::thread::now_ms(),
    };
    std::fs::write(bridge.join("vscode-1.json"), serde_json::to_string(&report).unwrap()).unwrap();
    let seen = ask().context.expect("the editor's report");
    assert_eq!(seen.editor, "vscode");
    assert!(seen.active_file.as_deref().unwrap().ends_with("app.rs"));
    let by_folder =
        api::ide_context(&h.engine, IdeContextParams { thread_id: None, cwd: Some(work.to_string_lossy().into()) })
            .unwrap();
    assert!(by_folder.context.is_some());
    assert!(api::ide_context(&h.engine, IdeContextParams::default()).is_err());

    // off (the default): the model sees nothing of it
    h.server.push_all([MockReply::text("one"), MockReply::text("two"), MockReply::text("three")]);
    assert!(!thread(&h, &tid).ide_context);
    h.run(&tid, "first question").await;
    let sent = h.server.requests().last().unwrap().last_user_text();
    assert!(!sent.contains("<ide_context>"), "{sent}");

    // on: the next message carries the active file, the selection and the open files
    let on = api::thread_update(
        &h.engine,
        ThreadUpdateParams { thread_id: tid.clone(), ide_context: Some(true), ..Default::default() },
    )
    .await
    .unwrap()
    .thread;
    assert!(on.ide_context);
    h.run(&tid, "second question").await;
    let sent = h.server.requests().last().unwrap().last_user_text();
    assert!(sent.contains("<ide_context>") && sent.contains("second question"), "{sent}");
    assert!(sent.contains("Active file: src/app.rs"), "{sent}");
    assert!(sent.contains("Selection (line 1):") && sent.contains("fn main() {}"), "{sent}");
    assert!(sent.contains("- Cargo.toml"), "{sent}");
    assert!(sent.find("<ide_context>").unwrap() < sent.find("second question").unwrap(), "context comes first");
    // the transcript shows what the user typed, not the attached context
    let shown = h.sink.items().iter().any(|i| match i {
        ThreadItem::UserMessage { content, .. } => {
            content.iter().any(|c| matches!(c, UserInput::Text { text } if text.contains("<ide_context>")))
        }
        _ => false,
    });
    assert!(!shown, "the context is for the model only");

    // the editor went away (no fresh report): nothing is attached, and the turn still runs
    let mut stale = report.clone();
    stale.updated_at -= odex_core::ide_context::STALE_AFTER_MS + 1000;
    std::fs::write(bridge.join("vscode-1.json"), serde_json::to_string(&stale).unwrap()).unwrap();
    assert!(ask().context.is_none());
    let turn = h.run(&tid, "third question").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    let sent = h.server.requests().last().unwrap().last_user_text();
    assert!(sent.contains("third question") && !sent.contains("<ide_context>"), "{sent}");
}
