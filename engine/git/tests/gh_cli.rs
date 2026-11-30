//! The GitHub CLI code paths of `odex_git::pr`, against a fake `gh` put first on `PATH`
//! (`tests/support/fake_gh.rs`). The REST paths have their own fake in `src/pr.rs`.
//!
//! One test only: it changes the process-wide `PATH`.

use std::path::{Path, PathBuf};

use odex_git::pr::{self, GithubConfig};
use odex_protocol::ReviewComment;
use serde_json::{json, Value};

const DIFF: &str = "diff --git a/src/app.rs b/src/app.rs\nindex 1..2 100644\n--- a/src/app.rs\n+++ b/src/app.rs\n@@ -1,2 +1,3 @@\n fn main() {\n+    run();\n }\n";

fn git(dir: &Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.email=t@odex.test", "-c", "user.name=t"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

struct Fake {
    data: PathBuf,
}

impl Fake {
    fn put(&self, name: &str, text: &str) {
        std::fs::write(self.data.join(name), text).unwrap();
    }

    /// Every invocation so far, `--version` probes aside.
    fn calls(&self) -> Vec<Value> {
        std::fs::read_to_string(self.data.join("calls.jsonl"))
            .unwrap_or_default()
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter(|c| c["args"] != json!(["--version"]))
            .collect()
    }

    fn last(&self) -> Value {
        self.calls().pop().expect("gh was called")
    }
}

fn args(call: &Value) -> Vec<String> {
    call["args"].as_array().unwrap().iter().map(|a| a.as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn pull_request_flows_through_the_gh_cli() {
    let tmp = tempfile::tempdir().unwrap();
    let (bin, data, repo) = (tmp.path().join("bin"), tmp.path().join("data"), tmp.path().join("repo"));
    for d in [&bin, &data, &repo] {
        std::fs::create_dir_all(d).unwrap();
    }
    let gh = bin.join(format!("gh{}", std::env::consts::EXE_SUFFIX));
    std::fs::copy(env!("CARGO_BIN_EXE_odex-fake-gh"), &gh).unwrap();
    let path = std::env::join_paths(
        std::iter::once(bin.clone()).chain(std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())),
    )
    .unwrap();
    std::env::set_var("PATH", path);
    std::env::set_var("ODEX_FAKE_GH_DIR", &data);
    std::env::remove_var("ODEX_GITHUB_API");
    let fake = Fake { data };

    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["init", "-q", "-b", "feature"]);
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "init"]);
    git(&repo, &["remote", "add", "origin", "https://github.com/o/r.git"]);

    assert!(pr::gh_available().await, "the fake gh is found on PATH");
    let cfg = GithubConfig { token: Some("t0k".into()), api_base: None };

    // no pull request for the branch yet: `gh pr view` fails with its usual message
    assert!(pr::view(&repo, None, &cfg).await.unwrap().is_none());
    assert_eq!(args(&fake.last())[..2], ["pr", "view"]);

    // the full view: `pr view --json`, then the diff and the review comments
    fake.put(
        "pr_view.json",
        &json!({
            "number": 7, "title": "Add run()", "body": "Calls run.", "state": "OPEN", "isDraft": false,
            "url": "https://github.com/o/r/pull/7", "author": {"login": "alice"},
            "headRefName": "feature", "baseRefName": "main", "additions": 1, "deletions": 0,
            "createdAt": "2024-05-01T10:00:00Z",
            "comments": [{"author": {"login": "bob"}, "body": "nice", "createdAt": "2024-05-01T11:00:00Z"}],
            "reviews": [], "commits": [],
            "statusCheckRollup": [
                {"__typename": "CheckRun", "name": "test", "status": "COMPLETED", "conclusion": "FAILURE",
                 "detailsUrl": "https://github.com/o/r/actions/runs/5/job/55"},
                {"__typename": "CheckRun", "name": "lint", "status": "COMPLETED", "conclusion": "SUCCESS", "detailsUrl": null}
            ]
        })
        .to_string(),
    );
    fake.put("pr_diff.txt", DIFF);
    fake.put(
        "api_comments.json",
        &json!([{ "id": 70, "user": {"login": "carol"}, "body": "Why run here?", "path": "src/app.rs", "line": 2,
                  "side": "RIGHT", "created_at": "2024-05-01T12:00:00Z" }])
        .to_string(),
    );
    let before = fake.calls().len();
    let found = pr::view(&repo, None, &cfg).await.unwrap().expect("the branch's pull request");
    assert_eq!((found.number, found.state.as_str(), found.author.as_str()), (7, "open", "alice"));
    assert_eq!((found.head.as_str(), found.base.as_str()), ("feature", "main"));
    assert_eq!(found.files.len(), 1);
    assert_eq!((found.files[0].path.as_str(), found.files[0].additions), ("src/app.rs", 1));
    assert_eq!(found.review_comments.len(), 1);
    assert_eq!((found.review_comments[0].path.as_str(), found.review_comments[0].line), ("src/app.rs", Some(2)));
    assert_eq!(found.checks.iter().map(|c| c.state.as_str()).collect::<Vec<_>>(), ["failure", "success"]);
    assert_eq!(found.checks[0].id.as_deref(), Some("55"), "the job id comes from the details URL");
    assert_eq!(pr::summarize_checks(&found.checks), (Some("failure".into()), 1));
    let calls = fake.calls();
    let kinds: Vec<String> = calls[before..].iter().map(|c| args(c)[..2].join(" ")).collect();
    assert_eq!(kinds, ["pr view", "pr diff", "api repos/{owner}/{repo}/pulls/7/comments?per_page=100"]);
    assert!(args(&calls[before]).contains(&"--json".to_string()));
    assert_eq!(args(&calls[before + 1]), ["pr", "diff", "7", "--color=never"]);

    // the badge only: one `pr view` for that number, no diff and no comments
    let before = fake.calls().len();
    let badge = pr::status(&repo, 7, &cfg).await.unwrap().expect("pr 7");
    assert_eq!((badge.number, badge.state.as_str()), (7, "open"));
    assert_eq!(pr::summarize_checks(&badge.checks), (Some("failure".into()), 1));
    assert!(badge.files.is_empty());
    let calls = fake.calls();
    assert_eq!(calls.len() - before, 1);
    let asked = args(&calls[before]);
    assert_eq!(asked[..4], ["pr", "view", "7", "--json"]);
    assert!(asked[4].contains("statusCheckRollup") && !asked[4].contains("comments"), "{asked:?}");

    // the inbox: drafts are marked, the most recently updated first
    fake.put(
        "pr_list.json",
        &json!([
            { "number": 3, "title": "Older", "state": "OPEN", "isDraft": true, "author": {"login": "bob"},
              "headRefName": "old", "baseRefName": "main", "url": "https://github.com/o/r/pull/3", "updatedAt": "2024-04-01T00:00:00Z" },
            { "number": 7, "title": "Add run()", "state": "OPEN", "isDraft": false, "author": {"login": "alice"},
              "headRefName": "feature", "baseRefName": "main", "url": "https://github.com/o/r/pull/7", "updatedAt": "2024-05-02T10:00:00Z" }
        ])
        .to_string(),
    );
    let prs = pr::list(&repo, &cfg).await.unwrap();
    assert_eq!(prs.iter().map(|p| (p.number, p.state.as_str())).collect::<Vec<_>>(), [(7, "open"), (3, "draft")]);

    // create: the body goes through stdin, never the command line
    let (url, number) =
        pr::create(&repo, "T", "Body with \"quotes\"\nand lines", Some("main"), true, &cfg).await.unwrap();
    assert_eq!((url.as_str(), number), ("https://github.com/o/r/pull/9", Some(9)));
    let created = fake.last();
    assert_eq!(args(&created), ["pr", "create", "--title", "T", "--body-file", "-", "--base", "main", "--draft"]);
    assert_eq!(created["stdin"], "Body with \"quotes\"\nand lines");
    // without a base or the draft flag, neither is passed
    pr::create(&repo, "T2", "B", None, false, &cfg).await.unwrap();
    assert_eq!(args(&fake.last()), ["pr", "create", "--title", "T2", "--body-file", "-"]);

    // a review with an inline comment: the payload goes to the reviews endpoint through stdin
    let comments = vec![ReviewComment {
        path: "src/app.rs".into(),
        line: Some(2),
        end_line: None,
        side: Some("new".into()),
        body: "Handle the error from run().".into(),
        snippet: None,
    }];
    let review = pr::submit_review(&repo, 7, &comments, Some("Needs work"), "requestChanges", &cfg).await.unwrap();
    assert!(review.ends_with("#pullrequestreview-700"), "{review}");
    let posted = fake.last();
    assert_eq!(args(&posted), ["api", "--method", "POST", "repos/{owner}/{repo}/pulls/7/reviews", "--input", "-"]);
    let payload: Value = serde_json::from_str(posted["stdin"].as_str().unwrap()).unwrap();
    assert_eq!((payload["event"].as_str(), payload["body"].as_str()), (Some("REQUEST_CHANGES"), Some("Needs work")));
    assert_eq!(
        payload["comments"],
        json!([{ "path": "src/app.rs", "body": "Handle the error from run().", "side": "RIGHT", "line": 2 }])
    );

    // a failing check: its summary, then the failed steps' log (timestamps stripped)
    fake.put(
        "check_run.json",
        &json!({ "id": 55, "output": { "title": "1 test failed", "summary": "math::add failed" } }).to_string(),
    );
    fake.put(
        "log_failed.txt",
        "2024-05-01T10:00:00.0000000Z running tests\n2024-05-01T10:00:01.0000000Z ##[error]expected 2, got 3\n",
    );
    let (text, truncated) = pr::check_log(&repo, Some("55"), None, &cfg).await.unwrap();
    assert!(!truncated);
    assert!(text.starts_with("1 test failed\n\nmath::add failed"), "{text}");
    assert!(text.ends_with("##[error]expected 2, got 3"), "{text}");
    assert!(!text.contains("2024-05-01T10"), "{text}");
    assert_eq!(args(&fake.last()), ["run", "view", "--job", "55", "--log-failed"]);
    // nothing in the failed-steps log: the whole log is asked for
    fake.put("log_failed.txt", "");
    fake.put("log.txt", "2024-05-01T10:00:00.0000000Z all the output\n");
    let (text, _) =
        pr::check_log(&repo, None, Some("https://github.com/o/r/actions/runs/5/job/55"), &cfg).await.unwrap();
    assert!(text.ends_with("all the output"), "{text}");
    assert_eq!(args(&fake.last()), ["run", "view", "--job", "55", "--log"]);

    // every call ran in the repository, with the configured token
    let calls = fake.calls();
    assert!(calls.len() > 10);
    for call in &calls {
        assert_eq!(call["token"], "t0k", "{call}");
        let cwd = PathBuf::from(call["cwd"].as_str().unwrap());
        assert_eq!(cwd.canonicalize().unwrap(), repo.canonicalize().unwrap(), "{call}");
    }
}
