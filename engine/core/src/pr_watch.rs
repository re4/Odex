//! Keeps pull-request badges current.
//!
//! A thread's PR summary (state and checks) used to change only when the PR was created or
//! opened in the Git panel. Here every recent thread whose PR is still open is re-checked in
//! the background, so a merge or a finished check shows up on its own.

use std::collections::HashMap;
use std::path::Path;
use std::time::{Duration, Instant};

use odex_protocol::*;
use tokio_util::sync::CancellationToken;

use crate::engine::Engine;

/// Seconds between rounds unless `[git] pr_poll_secs` says otherwise (`0` turns polling off).
pub const DEFAULT_POLL_SECS: u32 = 300;
/// The shortest interval honoured: a round costs up to three API requests per open PR, and
/// an anonymous client gets 60 an hour.
const MIN_POLL_SECS: u32 = 60;
/// The first round comes soon after start, so badges are fresh when the app opens.
const FIRST_ROUND_AFTER: Duration = Duration::from_secs(20);
/// Open PRs checked per round; with more, the ones checked longest ago go first.
const MAX_PER_ROUND: usize = 20;
/// Threads untouched for this long are left alone.
const RECENT_MS: i64 = 14 * 24 * 60 * 60 * 1000;

/// When each thread's PR was last checked (thread id → ms), kept across rounds.
pub type Checked = HashMap<String, i64>;

fn poll_every(engine: &Engine) -> Option<Duration> {
    let secs = engine.user_settings().raw.git.and_then(|g| g.pr_poll_secs).unwrap_or(DEFAULT_POLL_SECS);
    (secs > 0).then(|| Duration::from_secs(secs.max(MIN_POLL_SECS) as u64))
}

/// Run until `shutdown`: one round shortly after start, then one per interval. The setting is
/// read on every tick, so changing it applies without a restart.
pub async fn watch(engine: Engine, shutdown: CancellationToken) {
    let mut checked = Checked::new();
    let mut next = Instant::now() + FIRST_ROUND_AFTER;
    loop {
        tokio::select! {
            _ = shutdown.cancelled() => return,
            _ = tokio::time::sleep(Duration::from_secs(5)) => {}
        }
        let Some(every) = poll_every(&engine) else { continue };
        if Instant::now() < next {
            continue;
        }
        refresh_open(&engine, &mut checked).await;
        next = Instant::now() + every;
    }
}

/// One round: re-read the pull request of every recent thread whose PR is still open (a merged
/// or closed PR no longer changes). Returns how many badges changed.
pub async fn refresh_open(engine: &Engine, checked: &mut Checked) -> usize {
    let Ok(threads) = engine.store.list_threads(&ThreadListParams { limit: Some(500), ..Default::default() }) else {
        return 0;
    };
    let now = crate::thread::now_ms();
    let mut open: Vec<Thread> = threads
        .into_iter()
        // a loaded thread's own record is newer than the stored one
        .map(|t| engine.loaded(&t.id).map(|rt| rt.thread()).unwrap_or(t))
        .filter(|t| !t.archived && now - t.updated_at < RECENT_MS)
        .filter(|t| t.pr.as_ref().is_some_and(|pr| matches!(pr.state.as_str(), "open" | "draft")))
        .collect();
    open.sort_by_key(|t| checked.get(&t.id).copied().unwrap_or(0));
    open.truncate(MAX_PER_ROUND);
    checked.retain(|id, _| open.iter().any(|t| &t.id == id));

    let github = crate::api::github(engine);
    let mut changed = 0;
    for t in open {
        let Some(pr) = t.pr.as_ref() else { continue };
        checked.insert(t.id.clone(), now);
        let dir = t.worktree.as_ref().map(|w| w.path.as_str()).filter(|p| Path::new(p).is_dir()).unwrap_or(&t.cwd);
        if !Path::new(dir).is_dir() {
            continue;
        }
        // offline, rate-limited, or the repository is gone: the next round tries again
        let Ok(Some(found)) = odex_git::pr::status(Path::new(dir), pr.number, &github).await else { continue };
        let summary = crate::api::thread_pr_of(&found);
        // compare with the record at hand first: recording it loads the thread
        if !crate::api::same_pr(pr, &summary) && crate::api::set_thread_pr(engine, &t.id, summary) {
            changed += 1;
        }
    }
    changed
}
