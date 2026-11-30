//! Background pull-request status checks (`pr_watch`), against a fake GitHub REST API.
//!
//! One test only: it points the engine's GitHub client at the fake through the process-wide
//! `ODEX_GITHUB_API`.

mod common;

use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{Request, State};
use axum::response::Response;
use axum::Router;
use common::*;
use odex_core::pr_watch::{refresh_open, Checked};
use odex_protocol::*;
use serde_json::{json, Value};

#[derive(Clone, Default)]
struct Fake {
    /// What `/pulls/7` and its head commit's check runs answer.
    pr: Arc<Mutex<(Value, Value)>>,
    hits: Arc<Mutex<Vec<String>>>,
}

impl Fake {
    fn set(&self, state: &str, merged: bool, checks: Value) {
        let pr = json!({
            "number": 7, "title": "Add run()", "state": state, "draft": false, "merged": merged,
            "html_url": "https://github.com/o/r/pull/7", "user": {"login": "alice"},
            "head": {"ref": "feature", "sha": "abc123"}, "base": {"ref": "main"}
        });
        *self.pr.lock().unwrap() = (pr, json!({ "check_runs": checks }));
    }
    fn hits(&self) -> usize {
        self.hits.lock().unwrap().len()
    }
}

async fn handle(State(f): State<Fake>, req: Request) -> Response {
    let path = req.uri().path().to_string();
    f.hits.lock().unwrap().push(path.clone());
    let (pr, runs) = f.pr.lock().unwrap().clone();
    let body = match path.as_str() {
        "/repos/o/r/pulls/7" => pr,
        "/repos/o/r/commits/abc123/check-runs" => runs,
        _ => json!([]),
    };
    Response::builder().header("content-type", "application/json").body(Body::from(body.to_string())).unwrap()
}

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.email=e2e@odex.test", "-c", "user.name=e2e"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn open_pull_requests_are_rechecked_in_the_background() {
    let fake = Fake::default();
    fake.set("open", false, json!([{ "id": 1, "name": "test", "status": "in_progress", "conclusion": null }]));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    std::env::set_var("ODEX_GITHUB_API", format!("http://{}", listener.local_addr().unwrap()));
    let app = Router::new().fallback(handle).with_state(fake.clone());
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let h = harness(32768, "").await;
    let work = h.work.path();
    std::fs::write(work.join("a.txt"), "a\n").unwrap();
    git(work, &["init", "-q", "-b", "feature"]);
    git(work, &["add", "."]);
    git(work, &["commit", "-q", "-m", "init"]);
    git(work, &["remote", "add", "origin", "https://github.com/o/r.git"]);

    // a thread whose pull request was just created: open, no checks known yet
    let tid = h.thread(PermissionMode::Auto).await;
    let rt = h.engine.thread(&tid).unwrap();
    let pr = |rt: &odex_core::thread::ThreadRt| rt.thread().pr.expect("the thread has a PR");
    h.engine.update_thread(&rt, |t| {
        t.pr = Some(ThreadPr {
            number: 7,
            state: "open".into(),
            url: "https://github.com/o/r/pull/7".into(),
            title: Some("Add run()".into()),
            checks: None,
            failed_checks: 0,
            updated_at: 0,
        })
    });
    // a second thread without a PR is never asked about
    h.thread(PermissionMode::Auto).await;
    let mut checked = Checked::new();

    // checks are running
    assert_eq!(refresh_open(&h.engine, &mut checked).await, 1);
    assert_eq!((pr(&rt).state.as_str(), pr(&rt).checks.as_deref()), ("open", Some("pending")));
    assert_eq!(fake.hits(), 3, "the pull request, its check runs and its commit status");

    // nothing new: asked again, nothing published
    let published = h.sink.count(notification::THREAD_UPDATED);
    assert_eq!(refresh_open(&h.engine, &mut checked).await, 0);
    assert_eq!(h.sink.count(notification::THREAD_UPDATED), published);
    assert_eq!(fake.hits(), 6);

    // a check fails
    fake.set("open", false, json!([{ "id": 1, "name": "test", "status": "completed", "conclusion": "failure" }]));
    assert_eq!(refresh_open(&h.engine, &mut checked).await, 1);
    assert_eq!((pr(&rt).checks.as_deref(), pr(&rt).failed_checks), (Some("failure"), 1));
    let last = h.sink.events.lock().unwrap().iter().rev().find(|(m, _)| m == notification::THREAD_UPDATED).cloned();
    assert_eq!(last.unwrap().1["thread"]["pr"]["checks"], "failure", "the UI is told");

    // fixed and merged
    fake.set("closed", true, json!([{ "id": 2, "name": "test", "status": "completed", "conclusion": "success" }]));
    assert_eq!(refresh_open(&h.engine, &mut checked).await, 1);
    assert_eq!(
        (pr(&rt).state.as_str(), pr(&rt).checks.as_deref(), pr(&rt).failed_checks),
        ("merged", Some("success"), 0)
    );

    // a merged pull request no longer changes: it is not asked about again
    let asked = fake.hits();
    assert_eq!(refresh_open(&h.engine, &mut checked).await, 0);
    assert_eq!(fake.hits(), asked);

    // the summary survives a reload from the store
    let stored = h.engine.store.list_threads(&ThreadListParams::default()).unwrap();
    let stored = stored.iter().find(|t| t.id == tid).and_then(|t| t.pr.clone()).unwrap();
    assert_eq!(stored.state, "merged");
}
