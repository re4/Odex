//! Request handlers: one function per protocol method.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;

use odex_git::Git;
use odex_llm::types::{ChatMessage, ChatRequest, StructuredOutput};
use odex_protocol::*;

use crate::engine::{EResult, Engine, EngineError};
use crate::rollout::RolloutLine;
use crate::thread::{new_id, now_ms, ThreadRt};
pub use crate::transfer::{thread_handoff, workspace_file};
use crate::turn::{self, TurnOpts};

fn bad(msg: impl Into<String>) -> EngineError {
    EngineError::new(jsonrpc::error_codes::INVALID_PARAMS, msg)
}

fn git_err(e: impl std::fmt::Display) -> EngineError {
    EngineError::new(jsonrpc::error_codes::GIT_ERROR, e.to_string())
}

// =================================================================== threads

pub fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
        if out.len() >= 40 {
            break;
        }
    }
    out.trim_end_matches('-').to_string()
}

/// `[git] branch_prefix` made safe for a ref name (default `odex/`; empty means no prefix).
pub fn branch_prefix(configured: Option<&str>) -> String {
    let Some(raw) = configured else { return "odex/".into() };
    let mut out = String::new();
    for c in raw.trim().chars() {
        let ok = c.is_alphanumeric() || matches!(c, '/' | '-' | '_' | '.');
        let c = if ok { c } else { '-' };
        // no `//`, `..` or leading separators
        if (c == '/' || c == '.') && (out.is_empty() || out.ends_with('/') || out.ends_with('.')) {
            continue;
        }
        out.push(c);
    }
    out
}

/// Create a thread (and its worktree in worktree mode). Shared by `thread/start`,
/// subagents and automations.
pub async fn start_thread_inner(engine: &Engine, p: ThreadStartParams) -> EResult<Arc<ThreadRt>> {
    let run_mode = p.run_mode.unwrap_or_default();
    let base_branch = p.base_branch.clone();
    if let Some(pid) = p.project_id.as_deref().filter(|_| p.environment_id.as_deref().is_some_and(|e| !e.is_empty())) {
        let root = PathBuf::from(engine.project(pid)?.primary_folder());
        crate::worktrees::validate_environment_id(engine, &root, p.environment_id.as_deref())?;
    }
    let rt = engine.create_thread(p)?;
    if run_mode == RunMode::Worktree {
        let carry = match base_branch.as_deref() {
            Some("current-with-changes") => crate::worktrees::Carry::CurrentWithChanges,
            base => crate::worktrees::Carry::Base(base),
        };
        if let Err(e) = crate::worktrees::create_worktree(engine, &rt, carry).await {
            // The new thread has no turns and was never handed to the caller.
            if let Err(err) = thread_delete(engine, ThreadIdParams { thread_id: rt.thread().id }).await {
                tracing::warn!("failed to discard an incomplete thread: {}", err.message);
            }
            return Err(e);
        }
    } else {
        let cwd = rt.thread().cwd;
        if let Ok(Some(b)) = Git::new(&cwd).current_branch().await {
            engine.update_thread(&rt, |t| t.branch = Some(b));
        }
    }
    let t = rt.thread();
    engine.emitter().thread_started(&t);
    let e2 = engine.clone();
    let rt2 = rt.clone();
    tokio::spawn(async move {
        let _ = crate::hooks_rt::run(&e2, &rt2, HookEvent::SessionStart, json!({"source": "startup"}), None).await;
    });
    Ok(rt)
}

pub async fn thread_start(engine: &Engine, p: ThreadStartParams) -> EResult<ThreadResponse> {
    let rt = start_thread_inner(engine, p).await?;
    Ok(ThreadResponse { thread: rt.thread() })
}

pub async fn thread_read(engine: &Engine, p: ThreadIdParams) -> EResult<ThreadReadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    crate::model_watch::check(engine, &rt);
    let (ctx, summary) = {
        let c = rt.ctx.lock().await;
        (engine.context_status(&rt, &c), engine.summary_card(&c))
    };
    let mut r = engine.read_response(&rt, Some(ctx));
    r.summary = summary;
    Ok(r)
}

pub async fn thread_fork(engine: &Engine, p: ThreadForkParams) -> EResult<ThreadResponse> {
    let src = engine.thread(&p.thread_id)?;
    let st = src.thread();
    let turns = src.turns.lock().unwrap().clone();
    let cut = match &p.turn_id {
        Some(tid) => turns.iter().position(|t| &t.id == tid).map(|i| i + 1).ok_or_else(|| bad("turn not found"))?,
        None => turns.len(),
    };
    let keep: Vec<Turn> = turns[..cut].to_vec();
    let keep_ids: Vec<String> = keep.iter().map(|t| t.id.clone()).collect();
    let kind = p.kind.unwrap_or(ThreadKind::Normal);
    let params = ThreadStartParams {
        project_id: st.project_id.clone(),
        cwd: Some(st.worktree.as_ref().map(|w| w.repo_root.clone()).unwrap_or(st.cwd.clone())),
        kind: Some(kind),
        name: Some(format!("{} (fork)", st.name.clone().unwrap_or_else(|| "Thread".into()))),
        model: st.model.clone(),
        effort: st.effort,
        // Odive's desktop-only permission must not grant shell or file access
        // when a conversation is forked into a general-purpose chat.
        permission_mode: if st.kind == ThreadKind::Odive
            && kind != ThreadKind::Odive
            && st.permission_mode == PermissionMode::FullAccess
        {
            None
        } else {
            Some(st.permission_mode)
        },
        run_mode: p.run_mode.or(Some(RunMode::Local)),
        parent_thread_id: Some(st.id.clone()),
        // a fork keeps the source thread's explicit environment (as in effect now: it may be gone)
        environment_id: match st.environment_id.as_deref() {
            Some("") => Some(String::new()),
            Some(_) => crate::worktrees::thread_environment(engine, &st).map(|e| e.id),
            None => None,
        },
        ephemeral: p.ephemeral.or(Some(kind == ThreadKind::Side)),
        ..Default::default()
    };
    let rt = start_thread_inner(engine, params).await?;
    // copy history
    let ctx = {
        let c = src.ctx.lock().await;
        let mut c2 = c.clone();
        c2.entries.retain(|e| keep_ids.contains(&e.turn_id));
        c2.last_exact = None;
        c2
    };
    *rt.ctx.lock().await = ctx.clone();
    rt.log(RolloutLine::Checkpoint { state: ctx });
    for t in &keep {
        let mut t2 = t.clone();
        t2.thread_id = rt.id.clone();
        rt.log(RolloutLine::TurnStarted { turn: Turn { items: vec![], ..t2.clone() } });
        for it in &t.items {
            rt.log(RolloutLine::Item { turn_id: t.id.clone(), item: it.clone() });
        }
        rt.log(RolloutLine::TurnCompleted { turn: Turn { items: vec![], ..t2.clone() } });
        rt.turns.lock().unwrap().push(t2);
    }
    rt.turn_counter.store(keep.len() as u32, std::sync::atomic::Ordering::SeqCst);
    let ot = src.original_task.lock().unwrap().clone();
    *rt.original_task.lock().unwrap() = ot.clone();
    rt.log(RolloutLine::Pinned { original_task: ot });
    *rt.plan.lock().unwrap() = src.plan.lock().unwrap().clone();
    engine.store.copy_recall(&st.id, &rt.id);
    let preview = st.preview.clone();
    engine.update_thread(&rt, |t| t.preview = preview);
    Ok(ThreadResponse { thread: rt.thread() })
}

pub fn thread_list(engine: &Engine, p: ThreadListParams) -> EResult<ThreadListResponse> {
    let mut threads = engine.store.list_threads(&p).map_err(EngineError::from)?;
    // live status for loaded threads
    for t in threads.iter_mut() {
        if let Some(rt) = engine.loaded(&t.id) {
            *t = rt.thread();
        } else {
            crate::followups::restore_goal(t);
        }
    }
    Ok(ThreadListResponse { threads, next_cursor: None })
}

pub fn thread_search(engine: &Engine, p: ThreadSearchParams) -> EResult<ThreadSearchResponse> {
    Ok(ThreadSearchResponse {
        hits: engine.store.search_threads(&p.query, p.limit.unwrap_or(30)).map_err(EngineError::from)?,
    })
}

pub async fn thread_archive(engine: &Engine, p: ThreadArchiveParams) -> EResult<EmptyResponse> {
    let rt = engine.thread(&p.thread_id)?;
    rt.queue.lock().unwrap().clear();
    engine.emitter().queue(&rt.id, vec![]);
    turn::interrupt(&rt);
    engine.sessions.kill_thread(&rt.id).await;
    crate::worktrees::cancel_setup(&rt.id);
    let t = rt.thread();
    if p.remove_worktree {
        if let Some(wt) = t.worktree.as_ref().filter(|w| Path::new(&w.path).is_dir()) {
            let g = Git::new(&wt.repo_root);
            // snapshot before deleting so the work can be restored (unarchive does)
            let snap =
                Git::new(&wt.path).snapshot(&crate::worktrees::archived_ref(&t.id), "odex: archived worktree").await;
            match snap {
                Ok(_) => {
                    let _ = g.worktree_remove(Path::new(&wt.path), true).await;
                }
                Err(e) => tracing::warn!("kept worktree {}: snapshot failed: {e}", wt.path),
            }
        }
    }
    engine.update_thread(&rt, |t| {
        t.archived = true;
        if let Some(g) = t.goal.as_mut().filter(|g| g.status == "active") {
            g.status = "paused".into();
            g.paused_at = Some(now_ms());
        }
        t.status = ThreadStatus::Idle;
    });
    // retention: old worktrees of archived threads beyond `[worktrees] keep`
    crate::worktrees::spawn_prune(engine);
    Ok(EmptyResponse {})
}

pub async fn thread_unarchive(engine: &Engine, p: ThreadIdParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    engine.update_thread(&rt, |t| t.archived = false);
    // bring back a worktree that archiving or retention removed
    if let Some(note) = crate::worktrees::restore_worktree(engine, &rt).await {
        tracing::warn!("unarchive {}: {note}", rt.id);
    }
    Ok(ThreadResponse { thread: rt.thread() })
}

pub async fn thread_delete(engine: &Engine, p: ThreadIdParams) -> EResult<EmptyResponse> {
    if let Some(rt) = engine.loaded(&p.thread_id) {
        *rt.deleted.lock().unwrap() = true;
        rt.queue.lock().unwrap().clear();
        turn::interrupt(&rt);
        engine.subagents.forget(&rt.id);
        crate::worktrees::cancel_setup(&rt.id);
        engine.sessions.kill_thread(&rt.id).await;
        engine.swarms.forget(&rt);
        let _ = std::fs::remove_file(&rt.rollout_path);
        let _ = std::fs::remove_dir_all(rt.outputs.dir());
    } else if let Ok(Some((_, Some(path)))) = engine.store.get_thread(&p.thread_id) {
        let _ = std::fs::remove_file(PathBuf::from(path).with_extension("swarm.json"));
    }
    engine.threads.lock().unwrap().remove(&p.thread_id);
    engine.store.delete_thread(&p.thread_id).map_err(EngineError::from)?;
    engine.emitter().thread_deleted(&p.thread_id);
    Ok(EmptyResponse {})
}

pub async fn thread_rollback(engine: &Engine, p: ThreadRollbackParams) -> EResult<ThreadReadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    if rt.is_running() {
        return Err(EngineError::new(jsonrpc::error_codes::THREAD_BUSY, "stop the running turn before rolling back"));
    }
    let pos = rt.turns.lock().unwrap().iter().position(|t| t.id == p.turn_id).ok_or_else(|| bad("turn not found"))?;
    let dropped: Vec<String> = rt.turns.lock().unwrap()[pos..].iter().map(|t| t.id.clone()).collect();
    if p.restore_files {
        let t = rt.thread();
        let g = Git::new(&t.cwd);
        if g.is_repo().await {
            g.restore_snapshot(&crate::workspace::snapshot_ref(&rt.id, &p.turn_id)).await.map_err(git_err)?;
        }
    }
    rt.turns.lock().unwrap().truncate(pos);
    {
        let mut c = rt.ctx.lock().await;
        c.entries.retain(|e| !dropped.contains(&e.turn_id));
        c.last_exact = None;
    }
    rt.turn_counter.store(pos as u32, std::sync::atomic::Ordering::SeqCst);
    rt.log(RolloutLine::Rollback { turn_id: p.turn_id.clone() });
    rt.followups.lock().unwrap().clear();
    engine.publish(&rt);
    thread_read(engine, ThreadIdParams { thread_id: p.thread_id }).await
}

pub async fn thread_update(engine: &Engine, p: ThreadUpdateParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let model_changed = p.model.is_some();
    // a section belongs to one project: the one the thread is in after this update
    let before = rt.thread();
    if (model_changed
        || p.permission_mode.is_some()
        || p.project_id.is_some()
        || p.cwd.is_some()
        || p.run_mode.is_some())
        && engine.swarms.controls_workspace(&before)
    {
        return Err(bad("Wait for the swarm to finish before changing its model, permissions or workspace."));
    }
    let project_after = match &p.project_id {
        Some(pid) => Some(pid.clone()).filter(|x| !x.is_empty()),
        None => before.project_id.clone(),
    };
    let section: Option<Option<String>> = match p.section_id.as_deref() {
        Some("") => Some(None),
        Some(id) => {
            let known = project_after
                .as_deref()
                .and_then(|pid| engine.project(pid).ok())
                .is_some_and(|pr| pr.sections.iter().any(|s| s.id == id));
            if !known {
                return Err(bad("that section is not in this thread's project"));
            }
            Some(Some(id.to_string()))
        }
        // moved to another project: its old section does not exist there
        None if project_after != before.project_id => Some(None),
        None => None,
    };
    let t = engine.update_thread(&rt, |t| {
        if let Some(n) = &p.name {
            t.name = if n.trim().is_empty() { None } else { Some(n.clone()) };
        }
        if let Some(v) = p.pinned {
            t.pinned = v;
        }
        if let Some(v) = p.unread {
            t.unread = v;
        }
        if let Some(m) = &p.model {
            let model = if m.is_empty() { None } else { Some(m.clone()) };
            if t.model != model {
                t.effort = None;
            }
            t.model = model;
            // a deliberate switch is not a downgrade
            t.last_model = None;
            t.model_warning = None;
        }
        if let Some(e) = p.effort {
            t.effort = Some(e);
        }
        if p.default_effort == Some(true) {
            t.effort = None;
        }
        if let Some(pm) = p.permission_mode {
            t.permission_mode = pm;
        }
        if let Some(m) = p.memories_enabled {
            t.memories_enabled = m;
        }
        if let Some(pid) = &p.project_id {
            t.project_id = if pid.is_empty() { None } else { Some(pid.clone()) };
        }
        if let Some(c) = &p.cwd {
            t.cwd = c.clone();
        }
        if let Some(rm) = p.run_mode {
            t.run_mode = rm;
        }
        if let Some(section) = section {
            t.section_id = section;
        }
        if let Some(on) = p.ide_context {
            t.ide_context = on;
        }
    });
    if p.permission_mode == Some(PermissionMode::FullAccess) {
        for pending in rt.pending_approvals.lock().unwrap().values_mut() {
            if let Some(reply) = pending.reply.take() {
                let _ = reply.send(ApprovalDecision::Approve);
            }
        }
    }
    if model_changed {
        // re-budget for the new model's window (compacts on next turn if needed)
        engine.emit_context(&rt).await;
        crate::model_watch::check(engine, &rt);
        return Ok(ThreadResponse { thread: rt.thread() });
    }
    Ok(ThreadResponse { thread: t })
}

pub async fn thread_compact(engine: &Engine, p: ThreadCompactParams) -> EResult<EmptyResponse> {
    let rt = engine.thread(&p.thread_id)?;
    if rt.is_running() {
        return Err(EngineError::new(
            jsonrpc::error_codes::THREAD_BUSY,
            "a turn is running; compaction happens automatically, or try again when it finishes",
        ));
    }
    let t = rt.thread();
    let handle = engine.main_model(&t)?;
    let s = engine.thread_settings(&t);
    let turn = Turn {
        id: new_id("turn"),
        thread_id: rt.id.clone(),
        status: TurnStatus::InProgress,
        mode: TurnMode::Default,
        started_at: now_ms(),
        completed_at: None,
        error: None,
        usage: TokenUsage::default(),
        items: vec![],
    };
    rt.turns.lock().unwrap().push(turn.clone());
    rt.log(RolloutLine::TurnStarted { turn: turn.clone() });
    engine.emitter().turn_started(&rt.id, &turn);
    let e2 = engine.clone();
    tokio::spawn(async move {
        let system = e2.system_parts(&t, &s, TurnMode::Default);
        let tools =
            crate::toolexec::tool_specs(&e2, &rt, &t, &s, Some(&handle), handle.model.tool_profile, TurnMode::Default);
        let pinned = e2.pinned(&rt, &s);
        let est = e2.registry.estimator(&handle.model.key);
        let inputs = odex_context::PromptInputs {
            system: &system,
            tools: &tools,
            pinned: &pinned,
            estimator: &est,
            reasoning_history: handle.model.reasoning_history,
            current_turn: rt.turn_counter.load(std::sync::atomic::Ordering::SeqCst),
        };
        {
            let mut ctx = rt.ctx.lock().await;
            turn::manage_context(
                &e2,
                &rt,
                &turn.id,
                &handle,
                &inputs,
                &mut ctx,
                Some((CompactionTrigger::Manual, p.focus.clone())),
            )
            .await;
        }
        let mut done = turn.clone();
        done.status = TurnStatus::Completed;
        done.completed_at = Some(now_ms());
        {
            let mut turns = rt.turns.lock().unwrap();
            if let Some(t) = turns.iter_mut().find(|t| t.id == done.id) {
                t.status = done.status;
                t.completed_at = done.completed_at;
            }
        }
        rt.log(RolloutLine::TurnCompleted { turn: done.clone() });
        e2.emitter().turn_completed(&rt.id, &done);
        e2.emit_context(&rt).await;
    });
    Ok(EmptyResponse {})
}

pub async fn thread_context(engine: &Engine, p: ThreadIdParams) -> EResult<ContextGetResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let c = rt.ctx.lock().await;
    Ok(ContextGetResponse { context: engine.context_status(&rt, &c), summary: engine.summary_card(&c) })
}

pub async fn goal_set(engine: &Engine, p: GoalSetParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    if p.objective.trim().is_empty() {
        return Err(bad("objective is empty"));
    }
    if p.time_budget_secs == Some(0) || p.token_budget == Some(0) {
        return Err(bad("goal budgets must be positive"));
    }
    crate::swarm::validate_goal_team(engine, &rt, p.swarm_workers.unwrap_or_default())?;
    let existing = rt.thread().goal.filter(|g| g.status != "cleared");
    if let (Some(mut g), true) = (existing, p.edit.unwrap_or(false)) {
        // edit in place: keep progress; editing a finished goal reopens it
        let changed = g.objective != p.objective.trim();
        g.objective = p.objective.trim().to_string();
        g.time_budget_secs = p.time_budget_secs;
        g.token_budget = p.token_budget;
        if let Some(persistent) = p.persistent {
            g.persistent = persistent;
        }
        if let Some(count) = p.swarm_workers {
            g.swarm_workers = count;
        }
        if changed || !g.persistent {
            g.checkpoints.clear();
        }
        if changed {
            g.last_update = None;
        }
        if matches!(g.status.as_str(), "done" | "blocked" | "budgetExhausted") {
            g.status = "active".into();
            if let Some(at) = g.paused_at.take() {
                g.started_at += (now_ms() - at).max(0);
            }
        }
        if crate::followups::budget_reached(&g, 0) {
            return Err(bad("increase or remove the exhausted budget before continuing"));
        }
        let active = g.status == "active";
        let objective = g.objective.clone();
        let t = engine.update_thread(&rt, |t| t.goal = Some(g));
        if active {
            // a no-op while a turn is running: the goal continues when that turn ends
            let note = if changed { "The goal was updated" } else { "The goal's budget was updated" };
            turn::spawn_turn(
                engine,
                rt.clone(),
                vec![UserInput::text(format!("[goal] {note}: {objective}. Continue working toward it."))],
                TurnOpts { synthetic: true, goal_step: true, ..Default::default() },
            );
        }
        return Ok(ThreadResponse { thread: t });
    }
    let goal = Goal {
        objective: p.objective.trim().to_string(),
        status: "active".into(),
        paused_at: None,
        started_at: now_ms(),
        time_budget_secs: p.time_budget_secs,
        token_budget: p.token_budget,
        tokens_used: 0,
        turns: 0,
        last_update: None,
        persistent: p.persistent.unwrap_or(false),
        checkpoints: Vec::new(),
        swarm_workers: p.swarm_workers.unwrap_or_default(),
    };
    let t = engine.update_thread(&rt, |t| t.goal = Some(goal));
    // a no-op while a turn is running: the goal takes over when that turn ends
    turn::spawn_turn(
        engine,
        rt.clone(),
        vec![UserInput::text(format!("Goal: {}", p.objective.trim()))],
        TurnOpts { goal_step: true, ..Default::default() },
    );
    Ok(ThreadResponse { thread: t })
}

/// Pause an active goal: stop the running turn and stop continuing it.
pub async fn goal_pause(engine: &Engine, p: ThreadIdParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    if rt.thread().goal.as_ref().map(|g| g.status != "active").unwrap_or(true) {
        return Err(bad("there is no active goal to pause"));
    }
    let t = engine.update_thread(&rt, |t| {
        if let Some(g) = &mut t.goal {
            g.status = "paused".into();
            g.paused_at = Some(now_ms());
        }
    });
    turn::interrupt(&rt);
    Ok(ThreadResponse { thread: t })
}

/// Resume a paused (or blocked) goal and continue pursuing it.
pub async fn goal_resume(engine: &Engine, p: ThreadIdParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let Some(g) = rt.thread().goal.filter(|g| g.status == "paused" || g.status == "blocked") else {
        return Err(bad("there is no paused goal to resume"));
    };
    if crate::followups::budget_reached(&g, 0) {
        return Err(bad("increase or remove the exhausted budget before resuming"));
    }
    crate::swarm::validate_goal_team(engine, &rt, g.swarm_workers)?;
    if rt.running.lock().unwrap().as_ref().is_some_and(|r| !r.finishing && r.cancel.is_cancelled()) {
        return Err(bad("the previous turn is still stopping. Resume once it has stopped"));
    }
    let now = now_ms();
    let t = engine.update_thread(&rt, |t| {
        if let Some(g) = &mut t.goal {
            // paused time does not count against the time budget
            if let Some(at) = g.paused_at.take() {
                g.started_at += (now - at).max(0);
            }
            g.status = "active".into();
        }
    });
    // a no-op while a turn is running: the goal resumes when that turn ends
    turn::spawn_turn(
        engine,
        rt.clone(),
        vec![UserInput::text(format!(
            "[goal] Resume working toward the goal: {}. Check progress, then take the next concrete step.",
            g.objective
        ))],
        TurnOpts { synthetic: true, goal_step: true, ..Default::default() },
    );
    Ok(ThreadResponse { thread: t })
}

pub async fn goal_clear(engine: &Engine, p: ThreadIdParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let mut active = false;
    let t = engine.update_thread(&rt, |t| {
        if let Some(g) = &mut t.goal {
            active = g.status == "active";
            g.status = "cleared".into();
            g.checkpoints.clear();
        }
    });
    if active {
        turn::interrupt(&rt);
    }
    Ok(ThreadResponse { thread: t })
}

pub async fn approve_override(engine: &Engine, p: ApproveOverrideParams) -> EResult<EmptyResponse> {
    let rt = engine.thread(&p.thread_id)?;
    if rt.denials.lock().unwrap().is_empty() {
        return Err(bad("there is no recent automatic-review denial to override"));
    }
    rt.override_next_denial.store(true, std::sync::atomic::Ordering::SeqCst);
    if !rt.is_running() {
        let reason = rt.denials.lock().unwrap().last().map(|d| d.reason.clone()).unwrap_or_default();
        turn::spawn_turn(
            engine,
            rt.clone(),
            vec![UserInput::text(format!(
                "/approve — I approve the action that automatic review denied ({reason}). Retry it."
            ))],
            TurnOpts::default(),
        );
    }
    Ok(EmptyResponse {})
}

pub async fn plan_decide(engine: &Engine, p: PlanDecisionParams) -> EResult<TurnStartResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let markdown = {
        let turns = rt.turns.lock().unwrap();
        turns.iter().flat_map(|t| t.items.iter()).find_map(|i| match i {
            ThreadItem::ProposedPlan { id, markdown, .. } if id == &p.item_id => Some(markdown.clone()),
            _ => None,
        })
    }
    .ok_or_else(|| bad("plan item not found"))?;
    match p.decision.as_str() {
        "reject" => Ok(TurnStartResponse { turn: None, queued: false, steered: false }),
        _ => {
            let plan = p.markdown.clone().unwrap_or(markdown);
            // mark approved
            let turn_id = rt
                .turns
                .lock()
                .unwrap()
                .iter()
                .find(|t| t.items.iter().any(|i| i.id() == p.item_id))
                .map(|t| t.id.clone());
            if let Some(tid) = turn_id {
                turn::complete_item(
                    engine,
                    &rt,
                    &tid,
                    ThreadItem::ProposedPlan { id: p.item_id.clone(), markdown: plan.clone(), approved: true },
                );
            }
            let input = vec![UserInput::text(format!(
                "The plan is approved{}. Execute it now:\n\n{plan}",
                if p.decision == "edit" { " with my edits" } else { "" }
            ))];
            turn::start_turn(
                engine,
                TurnStartParams { thread_id: p.thread_id, input, mode: Some(TurnMode::Default), ..Default::default() },
            )
            .await
        }
    }
}

pub async fn init_agents_md(engine: &Engine, p: InitAgentsMdParams) -> EResult<TurnStartResponse> {
    let prompt = "Generate an AGENTS.md file for this repository (create or improve it at the project root). Explore the codebase first \
(list_dir, read key config files like package.json, Cargo.toml, pyproject.toml, Makefile, README). Include: a one-paragraph project overview, \
repository layout, exact commands to build, test, lint and run, code style and conventions, testing guidance, and gotchas. Keep it concise and accurate; \
only include commands you verified exist.";
    turn::start_turn(
        engine,
        TurnStartParams { thread_id: p.thread_id, input: vec![UserInput::text(prompt)], ..Default::default() },
    )
    .await
}

pub async fn queue_set(engine: &Engine, p: QueueSetParams) -> EResult<EmptyResponse> {
    let rt = engine.thread(&p.thread_id)?;
    *rt.queue.lock().unwrap() = p.queued.clone();
    engine.emitter().queue(&rt.id, p.queued);
    Ok(EmptyResponse {})
}

/// `!cmd`: user-initiated command, unsandboxed, recorded in the thread.
pub async fn shell_command(engine: &Engine, p: ShellCommandParams) -> EResult<EmptyResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let t = rt.thread();
    let s = engine.thread_settings(&t);
    let turn = Turn {
        id: new_id("turn"),
        thread_id: rt.id.clone(),
        status: TurnStatus::InProgress,
        mode: TurnMode::Default,
        started_at: now_ms(),
        completed_at: None,
        error: None,
        usage: TokenUsage::default(),
        items: vec![],
    };
    rt.turns.lock().unwrap().push(turn.clone());
    rt.log(RolloutLine::TurnStarted { turn: turn.clone() });
    engine.emitter().turn_started(&rt.id, &turn);
    let e2 = engine.clone();
    tokio::spawn(async move {
        let item_id = new_id("item");
        let mk = |status, code, dur, out: &str| ThreadItem::CommandExecution {
            id: item_id.clone(),
            command: p.command.clone(),
            cwd: t.cwd.clone(),
            status,
            exit_code: code,
            duration_ms: dur,
            output: out.to_string(),
            output_ref: None,
            sandboxed: false,
            session_id: None,
        };
        e2.emitter().item_started(&rt.id, &turn.id, &mk(ItemStatus::InProgress, None, None, ""));
        let mut req = odex_sandbox::ExecRequest::new(
            odex_sandbox::shell_argv(&s.default_shell, &p.command),
            PathBuf::from(&t.cwd),
        );
        req.policy = odex_sandbox::SandboxPolicy::FullAccess;
        req.env.extend(crate::worktrees::thread_env_vars(&e2, &t));
        req.timeout = Some(std::time::Duration::from_millis(p.timeout_ms.unwrap_or(600_000) as u64));
        let em = e2.emitter();
        let (tid, trn, iid) = (rt.id.clone(), turn.id.clone(), item_id.clone());
        let r = odex_sandbox::exec(
            req,
            move |c| {
                em.item_delta(
                    &tid,
                    &trn,
                    &iid,
                    ItemDelta::CommandOutput {
                        chunk: String::from_utf8_lossy(c.bytes()).into(),
                        stream: "stdout".into(),
                    },
                )
            },
            CancellationToken::new(),
        )
        .await;
        let (item, text) = match r {
            Ok(o) => (
                mk(
                    if o.exit_code == Some(0) { ItemStatus::Completed } else { ItemStatus::Failed },
                    o.exit_code,
                    Some(o.duration.as_millis() as u64),
                    &o.aggregated,
                ),
                format!("$ {}\n{}\n(exit {:?})", p.command, o.aggregated, o.exit_code),
            ),
            Err(e) => (mk(ItemStatus::Failed, None, None, &e.to_string()), format!("$ {}\nfailed: {e}", p.command)),
        };
        turn::complete_item(&e2, &rt, &turn.id, item);
        // the model sees user-run commands in the next turn
        {
            let mut c = rt.ctx.lock().await;
            let idx = rt.turn_counter.load(std::sync::atomic::Ordering::SeqCst);
            let entry = odex_context::HistoryEntry::new(
                &turn.id,
                idx,
                odex_context::EntryKind::User,
                odex_llm::types::ChatMessage::user(format!(
                    "[The user ran a command]\n{}",
                    odex_context::summary::clip_middle(&text, 6000)
                )),
            );
            rt.log(RolloutLine::History { entry: entry.clone() });
            c.push(entry, &Default::default(), 2);
        }
        let mut done = turn.clone();
        done.status = TurnStatus::Completed;
        done.completed_at = Some(now_ms());
        rt.log(RolloutLine::TurnCompleted { turn: done.clone() });
        if let Some(t) = rt.turns.lock().unwrap().iter_mut().find(|t| t.id == done.id) {
            t.status = done.status;
            t.completed_at = done.completed_at;
        }
        e2.emitter().turn_completed(&rt.id, &done);
    });
    Ok(EmptyResponse {})
}

pub async fn review_start(engine: &Engine, p: ReviewStartParams) -> EResult<TurnStartResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let t = rt.thread();
    let last_turn = rt.turns.lock().unwrap().iter().rev().find(|t| t.mode == TurnMode::Default).map(|t| t.id.clone());
    let diff =
        crate::workspace::review_diff_text(&t.cwd, &p.target, &rt.id, last_turn.as_deref()).await.map_err(git_err)?;
    if diff.trim().is_empty() {
        return Err(bad("there are no changes to review for that target"));
    }
    let what = match &p.target {
        DiffTarget::Uncommitted => "uncommitted changes".to_string(),
        DiffTarget::Staged => "staged changes".to_string(),
        DiffTarget::Unstaged => "unstaged changes".to_string(),
        DiffTarget::Base { branch } => format!("changes against {branch}"),
        DiffTarget::Commit { sha } => format!("commit {sha}"),
        DiffTarget::LastTurn { .. } => "the last turn's changes".to_string(),
    };
    let reviewer = engine.role_model(ModelRole::Reviewer, Some(&t)).map(|h| h.model.key.clone());
    let diff_clip = odex_context::summary::clip_middle(&diff, 120_000);
    let mut hidden = format!("Diff under review ({what}):\n```diff\n{diff_clip}\n```");
    let mut text = format!("Review {what}.");
    if let Some(i) = &p.instructions {
        text.push_str(&format!(" Focus: {i}"));
    }
    // Settings → Code review: the user's standing review guidelines
    if let Some(r) =
        engine.thread_settings(&t).raw.review_instructions.as_deref().map(str::trim).filter(|r| !r.is_empty())
    {
        hidden.push_str(&format!("\n\nReview guidelines from the user (always apply):\n{r}"));
    }
    // The reviewer model applies to this turn only: the thread keeps its own model, so there is
    // nothing to restore afterwards and a turn that follows the review runs on the right one.
    let turn = turn::spawn_turn(
        engine,
        rt.clone(),
        vec![UserInput::text(text)],
        TurnOpts { mode: TurnMode::Review, model: reviewer, hidden_context: Some(hidden), ..Default::default() },
    )
    .ok_or_else(|| EngineError::new(jsonrpc::error_codes::THREAD_BUSY, "a turn is running"))?;
    Ok(TurnStartResponse { turn: Some(turn), queued: false, steered: false })
}

// ===================================================================== models

pub fn model_list(engine: &Engine) -> ModelListResponse {
    let s = engine.user_settings();
    ModelListResponse {
        models: engine.registry.list(),
        roles: s.roles.iter().map(|(k, v)| (k.as_str().to_string(), v.clone())).collect(),
        hidden: live_hidden(&engine.config.read().unwrap().user),
        // as the key the list gives that model: a role may name it by its served id instead
        default_model: engine
            .registry
            .default_main()
            .and_then(|k| engine.registry.resolve(&k))
            .map(|h| h.model.key.clone()),
    }
}

/// The `hidden_models` entries of endpoints that are configured. An entry whose endpoint is gone
/// (one removed by a version that left these behind) hides nothing now, and would hide a model
/// nobody removed if an endpoint were added under that id again. Whatever writes `hidden_models`
/// writes this, so those entries go.
fn live_hidden(user: &odex_protocol::config_types::ConfigToml) -> Vec<String> {
    let names_endpoint = |h: &String| user.model_providers.keys().any(|p| h.starts_with(&format!("{p}:")));
    user.hidden_models.iter().filter(|h| names_endpoint(h)).cloned().collect()
}

/// Remove a model from the list: drop its `[models]` entry, hide it if an
/// endpoint serves it, and unset roles that pointed at it.
pub fn model_remove(engine: &Engine, p: ModelRemoveParams) -> EResult<ModelListResponse> {
    let m = engine
        .registry
        .list()
        .into_iter()
        .find(|m| m.key == p.key)
        .ok_or_else(|| bad(format!("model {} not found", p.key)))?;
    let user = engine.config.read().unwrap().user.clone();
    let served = format!("{}:{}", m.provider_id, m.model_id);
    let points_here = |v: &str| v == m.key || v == served;
    let configured = user.models.contains_key(&m.key);
    let mut edits = Vec::new();
    if configured {
        edits.push(ConfigEdit { key_path: format!("models.{}", quote_key(&m.key)), value: Value::Null });
    }
    if m.available || !configured {
        let mut hidden = live_hidden(&user);
        if !hidden.contains(&served) {
            hidden.push(served.clone());
        }
        edits.push(ConfigEdit { key_path: "hidden_models".into(), value: json!(hidden) });
    }
    for (role, v) in &user.roles {
        if points_here(v) {
            edits.push(ConfigEdit { key_path: format!("roles.{}", quote_key(role)), value: Value::Null });
        }
    }
    if user.model.as_deref().is_some_and(points_here) {
        edits.push(ConfigEdit { key_path: "model".into(), value: Value::Null });
    }
    config_write(engine, ConfigWriteParams { edits, project_path: None })?;
    Ok(model_list(engine))
}

/// Change how a model's thinking is switched. A discovered model gets a `[models."<key>"]`
/// entry under the key it already has, so roles and threads that name it keep working.
pub fn model_set_thinking(engine: &Engine, p: ModelThinkingParams) -> EResult<ModelListResponse> {
    let m = engine
        .registry
        .list()
        .into_iter()
        .find(|m| m.key == p.key)
        .ok_or_else(|| bad(format!("model {} not found", p.key)))?;
    let user = engine.config.read().unwrap().user.clone();
    let base = format!("models.{}", quote_key(&m.key));
    let mut edits = Vec::new();
    if !user.models.contains_key(&m.key) {
        edits.push(ConfigEdit { key_path: format!("{base}.provider"), value: json!(m.provider_id) });
        edits.push(ConfigEdit { key_path: format!("{base}.model"), value: json!(m.model_id) });
    }
    if let Some(c) = p.control {
        let value = if c == ThinkingControl::Auto { Value::Null } else { json!(c) };
        edits.push(ConfigEdit { key_path: format!("{base}.thinking"), value });
        // a default mode chosen under the old control may not exist under the new one
        if p.default_effort.is_none() && user.models.get(&m.key).is_some_and(|u| u.default_reasoning_effort.is_some()) {
            edits.push(ConfigEdit { key_path: format!("{base}.default_reasoning_effort"), value: Value::Null });
        }
    }
    if let Some(e) = &p.default_effort {
        let value = if e.is_empty() {
            Value::Null
        } else {
            let effort: ReasoningEffort =
                serde_json::from_value(json!(e)).map_err(|_| bad(format!("unknown effort `{e}`")))?;
            json!(effort)
        };
        edits.push(ConfigEdit { key_path: format!("{base}.default_reasoning_effort"), value });
    }
    if let Some(keep) = p.keep_thinking {
        let value = if keep { json!(ReasoningHistory::All) } else { json!(ReasoningHistory::CurrentTurn) };
        edits.push(ConfigEdit { key_path: format!("{base}.reasoning_history"), value });
    }
    if !edits.is_empty() {
        config_write(engine, ConfigWriteParams { edits, project_path: None })?;
    }
    Ok(model_list(engine))
}

/// A config key as one quoted key-path segment.
fn quote_key(k: &str) -> String {
    format!("\"{}\"", k.replace('\\', "\\\\").replace('"', "\\\""))
}

pub async fn provider_list(engine: &Engine, p: ProviderListParams) -> ProviderListResponse {
    if p.refresh {
        engine.registry.refresh().await;
        crate::model_watch::check_all(engine);
    }
    ProviderListResponse { providers: engine.registry.providers() }
}

pub async fn provider_upsert(engine: &Engine, p: ProviderUpsertParams) -> EResult<ProviderListResponse> {
    if p.id.trim().is_empty() || p.id.contains(['.', '"', '\'']) {
        return Err(bad("provider id must be a simple name"));
    }
    let mut prov = p.provider.clone();
    if prov.api_key.as_deref() == Some("") {
        prov.api_key = None;
    }
    let value = serde_json::to_value(&prov).map_err(|e| bad(e.to_string()))?;
    // The key goes in first: writing the config starts a probe of the endpoint, and a probe
    // that leaves without the key comes back "unauthorized".
    let key = odex_llm::registry::secret_key_for_provider(&p.id);
    let previous = engine.secrets.read().unwrap().get(&key).cloned();
    if let Some(k) = &p.api_key {
        remember_secret(engine, &key, Some(k.clone()));
    }
    let mut edits = vec![ConfigEdit { key_path: format!("model_providers.{}", p.id), value }];
    // A new endpoint starts clean: it does not inherit the models someone removed from an earlier
    // endpoint that had this id.
    let user = engine.config.read().unwrap().user.clone();
    if !user.model_providers.contains_key(&p.id) {
        // A working auto-detected local server otherwise disappears as soon as
        // the first explicit provider is written. Preserve it alongside Rogue.
        if p.id == odex_config::ROGUE_PROVIDER_ID && user.model_providers.is_empty() {
            if let Some(local) = engine
                .registry
                .providers()
                .into_iter()
                .find(|v| v.id == odex_config::DEFAULT_PROVIDER_ID && (!v.models.is_empty() || v.has_api_key))
            {
                edits.push(ConfigEdit {
                    key_path: format!("model_providers.{}", local.id),
                    value: json!({"name":local.name, "base_url":local.base_url}),
                });
            }
        }
        let hidden = live_hidden(&user);
        if hidden != user.hidden_models {
            edits.push(ConfigEdit { key_path: "hidden_models".into(), value: json!(hidden) });
        }
    }
    let written = config_write(engine, ConfigWriteParams { edits, project_path: None });
    if let Err(e) = written {
        if p.api_key.is_some() {
            remember_secret(engine, &key, previous);
        }
        return Err(e);
    }
    // The client keeps the key (encrypted) for the next start. One that does not store secrets
    // leaves it to this run; one that does and fails must say so, or the key is silently gone
    // after a restart.
    let mut not_stored = None;
    if let Some(k) = p.api_key {
        let params = SecretsStoreParams { key, value: Some(k) };
        if let Err(e) = engine.emitter().request(server_request::SECRETS_STORE, &params).await {
            if engine.emitter().sink().capabilities().secrets {
                not_stored = Some(e);
            }
        }
    }
    engine.refresh_providers().await;
    if let Some(e) = not_stored {
        return Err(EngineError::new(
            jsonrpc::error_codes::INTERNAL_ERROR,
            format!(
                "The endpoint was saved, but its API key could not be stored and will be gone when Odex restarts: {e:#}"
            ),
        ));
    }
    Ok(ProviderListResponse { providers: engine.registry.providers() })
}

/// Remove an endpoint and everything that names it: its key, its `[models]` entries, its hidden
/// models, and roles or the default model that point at one of its models. Left behind, those
/// would resolve to nothing, or come back to life when another endpoint is added under the id.
pub async fn provider_remove(engine: &Engine, p: ProviderIdParams) -> EResult<ProviderListResponse> {
    let user = engine.config.read().unwrap().user.clone();
    let served = format!("{}:", p.id);
    let own: Vec<&String> =
        user.models.iter().filter(|(_, m)| m.provider.as_deref() == Some(p.id.as_str())).map(|(k, _)| k).collect();
    let points_here = |v: &str| v.starts_with(&served) || own.iter().any(|k| k.as_str() == v);
    let mut edits = vec![ConfigEdit { key_path: format!("model_providers.{}", p.id), value: Value::Null }];
    for k in &own {
        edits.push(ConfigEdit { key_path: format!("models.{}", quote_key(k)), value: Value::Null });
    }
    let hidden: Vec<String> = live_hidden(&user).into_iter().filter(|h| !h.starts_with(&served)).collect();
    if hidden != user.hidden_models {
        edits.push(ConfigEdit { key_path: "hidden_models".into(), value: json!(hidden) });
    }
    for (role, v) in &user.roles {
        if points_here(v) {
            edits.push(ConfigEdit { key_path: format!("roles.{}", quote_key(role)), value: Value::Null });
        }
    }
    if user.model.as_deref().is_some_and(points_here) {
        edits.push(ConfigEdit { key_path: "model".into(), value: Value::Null });
    }
    config_write(engine, ConfigWriteParams { edits, project_path: None })?;
    let key = odex_llm::registry::secret_key_for_provider(&p.id);
    remember_secret(engine, &key, None);
    let _ = engine.emitter().request(server_request::SECRETS_STORE, &SecretsStoreParams { key, value: None }).await;
    engine.refresh_providers().await;
    Ok(ProviderListResponse { providers: engine.registry.providers() })
}

pub async fn provider_test(engine: &Engine, p: ProviderTestParams) -> EResult<ProviderTestResult> {
    let t0 = std::time::Instant::now();
    let client = match (&p.provider, &p.id) {
        (Some(prov), id) => {
            let r = odex_config::ResolvedProvider::from_toml(id.as_deref().unwrap_or("test"), prov);
            Arc::new(odex_llm::LlmClient::new(r, p.api_key.clone()))
        }
        (None, Some(id)) => engine.registry.client(id).ok_or_else(|| bad(format!("unknown provider {id}")))?,
        (None, None) => return Err(bad("give a provider id or definition")),
    };
    let probe = odex_llm::discovery::probe(&client).await;
    Ok(ProviderTestResult {
        ok: probe.reachable && probe.error.is_none(),
        latency_ms: t0.elapsed().as_millis() as u64,
        version: probe.version,
        models: probe.models,
        error: probe.error,
    })
}

pub async fn doctor_run(engine: &Engine, p: DoctorRunParams) -> EResult<DoctorRunResponse> {
    engine.registry.refresh().await;
    crate::model_watch::check_all(engine);
    let mut handles = Vec::new();
    if let Some(m) = &p.model {
        handles.push(engine.registry.resolve(m).ok_or_else(|| bad(format!("model {m} not found")))?);
    } else {
        let providers = engine.registry.providers();
        for prov in providers.iter().filter(|x| p.provider_id.as_deref().map(|id| id == x.id).unwrap_or(true)) {
            if let Some(m) = prov.models.first() {
                if let Some(h) = engine.registry.resolve(&format!("{}:{}", prov.id, m.id)) {
                    handles.push(h);
                }
            } else if let Some(c) = engine.registry.client(&prov.id) {
                // unreachable endpoint: report the connection failure
                let r = odex_config::ResolvedModel::discovered(&prov.id, "unknown", &engine.registry.presets());
                handles.push(odex_llm::ModelHandle { model: r, client: c, context_window: 32768 });
            }
        }
    }
    let mut reports = Vec::new();
    for h in handles {
        let rep = odex_llm::doctor::run(&engine.registry, &h, p.quick).await;
        if rep.checks.iter().any(|c| c.id == "streaming") {
            engine.registry.record_doctor(&rep);
        }
        reports.push(rep);
    }
    Ok(DoctorRunResponse { reports })
}

pub fn preset_preview(engine: &Engine, p: PresetPreviewParams) -> EResult<PresetPreviewResponse> {
    if p.reload == Some(true) {
        engine.reload_config().map_err(EngineError::from)?;
    }
    let presets = engine.registry.presets();
    let name = p.model.trim();
    let model = odex_config::ResolvedModel::discovered("preview", name, &presets);
    Ok(PresetPreviewResponse {
        pattern: presets.match_rule(name).map(|(_, pat)| pat.to_string()),
        levels: model.thinking_levels().into_iter().map(|level| level.label).collect(),
        preset: model.preset,
        warnings: presets.warnings.clone(),
    })
}

pub fn preset_list(engine: &Engine) -> PresetListResponse {
    PresetListResponse { presets: engine.registry.presets().all().to_vec() }
}

// ==================================================================== comfyui

/// Secret-store key of the ComfyUI API key (set by the desktop, encrypted at rest).
pub const COMFY_API_KEY_SECRET: &str = "comfyui:api_key";
/// Secret-store key of the Comfy.org API key for partner nodes.
pub const COMFY_ORG_KEY_SECRET: &str = "comfyui:comfy_org_api_key";

/// The Comfy.org key: the desktop's secret first, then `comfy_org_api_key_env` / `comfy_org_api_key`.
fn comfy_org_key(engine: &Engine, c: &odex_config::ComfyUiSettings) -> Option<String> {
    engine.secrets.read().unwrap().get(COMFY_ORG_KEY_SECRET).cloned().or_else(|| c.comfy_org_api_key.clone())
}

/// The ComfyUI API key: the desktop's secret first, then `api_key_env` / `api_key`.
fn comfy_api_key(engine: &Engine, c: &odex_config::ComfyUiSettings) -> Option<String> {
    engine.secrets.read().unwrap().get(COMFY_API_KEY_SECRET).cloned().or_else(|| c.api_key.clone())
}

/// A client for the configured ComfyUI server, with its API key and headers.
pub(crate) fn comfy_client(
    engine: &Engine,
    c: &odex_config::ComfyUiSettings,
    url: &str,
) -> anyhow::Result<odex_comfyui::ComfyClient> {
    let key = comfy_api_key(engine, c);
    let client = odex_comfyui::ComfyClient::with_auth(url, key.as_deref(), c.api_key_header.as_deref(), &c.headers)?;
    Ok(client.with_comfy_org_key(comfy_org_key(engine, c).as_deref()))
}

/// The ComfyUI server's health plus the workflows on disk and saved on the server.
pub async fn comfy_status(engine: &Engine) -> ComfyStatusResponse {
    let c = engine.user_settings().comfyui;
    let (mut reachable, mut version, mut error) = (false, None, None);
    let (mut server_workflows, mut server_workflows_error) = (Vec::new(), None);
    match c.url.as_deref().map(|url| comfy_client(engine, &c, url)) {
        Some(Ok(client)) => match client.system_stats().await {
            Ok(v) => {
                reachable = true;
                version = odex_comfyui::ComfyClient::version(&v);
                match client.server_workflows().await {
                    Ok(w) => server_workflows = w,
                    Err(e) => server_workflows_error = Some(format!("{e:#}")),
                }
            }
            Err(e) => error = Some(format!("{e:#}")),
        },
        Some(Err(e)) => error = Some(format!("{e:#}")),
        None => {}
    }
    ComfyStatusResponse {
        reachable,
        version,
        error,
        workflows_dir: c.workflows_dir.to_string_lossy().to_string(),
        workflows: odex_comfyui::list_workflows(&c.workflows_dir),
        server_workflows,
        server_workflows_error,
        has_api_key: comfy_api_key(engine, &c).is_some(),
        has_comfy_org_key: comfy_org_key(engine, &c).is_some(),
        api_key_header: c.api_key_header.clone(),
        url: c.url,
        image_workflow: c.image_workflow,
        model3d_workflow: c.model3d_workflow,
    }
}

/// A saved (UI-format) workflow in API format, using the server's node definitions.
async fn comfy_convert(client: &odex_comfyui::ComfyClient, ui: &Value) -> EResult<Value> {
    let info = client.object_info().await.map_err(|e| bad(format!("{e:#}")))?;
    odex_comfyui::ui_format::to_api(ui, &info).map_err(|e| bad(format!("can't convert this workflow: {e}")))
}

/// Import a workflow file into the workflows folder: an API export as it is, a saved (UI-format)
/// workflow converted with the server's node definitions. Missing placeholders are added.
pub async fn comfy_import(engine: &Engine, p: PathParams) -> EResult<ComfyStatusResponse> {
    let c = engine.user_settings().comfyui;
    let path = Path::new(&p.path);
    let text = std::fs::read_to_string(path).map_err(|e| bad(format!("cannot read {}: {e}", path.display())))?;
    let mut graph: Value = serde_json::from_str(&text).map_err(|e| bad(format!("not valid JSON: {e}")))?;
    if odex_comfyui::ui_format::is_ui_format(&graph) {
        let Some(url) = c.url.as_deref() else {
            return Err(bad("this is a saved (UI-format) workflow. Set the ComfyUI server URL first so Odex can convert it, or use Workflow → Export (API) in ComfyUI"));
        };
        let client = comfy_client(engine, &c, url).map_err(|e| bad(format!("{e:#}")))?;
        graph = comfy_convert(&client, &graph).await?;
    }
    let name = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    odex_comfyui::save_workflow(&c.workflows_dir, &name, graph, odex_comfyui::Kind::Unknown).map_err(bad)?;
    Ok(comfy_status(engine).await)
}

/// The config key a generation role's workflow goes in.
fn comfy_role_key(role: Option<&str>) -> EResult<Option<&'static str>> {
    match role {
        None => Ok(None),
        Some("image") => Ok(Some("comfyui.image_workflow")),
        Some("model3d") => Ok(Some("comfyui.model3d_workflow")),
        Some(r) => Err(bad(format!("unknown role `{r}` (use image or model3d)"))),
    }
}

/// Save a workflow and optionally assign it to a role.
fn comfy_save(engine: &Engine, name: &str, graph: Value, role_key: Option<&str>) -> EResult<()> {
    let dir = engine.user_settings().comfyui.workflows_dir;
    let kind = match role_key {
        Some("comfyui.image_workflow") => odex_comfyui::Kind::Image,
        Some(_) => odex_comfyui::Kind::Model3d,
        None => odex_comfyui::Kind::Unknown,
    };
    let name = odex_comfyui::save_workflow(&dir, name, graph, kind).map_err(bad)?;
    if let Some(key) = role_key {
        config_write(
            engine,
            ConfigWriteParams {
                edits: vec![ConfigEdit { key_path: key.into(), value: json!(name) }],
                project_path: None,
            },
        )?;
    }
    Ok(())
}

/// What this server can run for images and 3D: Odex's workflows for installed node packs (Ideogram
/// 4.0, Pixal3D) and ComfyUI's library templates it has every node and model for; and what the
/// other templates lack.
pub async fn comfy_templates(engine: &Engine) -> ComfyTemplatesResponse {
    let mut res = ComfyTemplatesResponse { image: vec![], model3d: vec![], unavailable: vec![], error: None };
    let c = engine.user_settings().comfyui;
    let Some(url) = c.url.as_deref() else { return res };
    let scan = match comfy_client(engine, &c, url) {
        Ok(client) => client.usable_templates().await,
        Err(e) => Err(e),
    };
    match scan {
        Ok((ready, unavailable)) => {
            for t in ready {
                let item = ComfyTemplate { name: t.name, title: t.title, models: t.models, partner: t.partner };
                match t.kind {
                    odex_comfyui::Kind::Model3d => res.model3d.push(item),
                    _ => res.image.push(item),
                }
            }
            res.unavailable = unavailable
                .into_iter()
                .map(|u| ComfyTemplateUnavailable { title: u.title, missing: u.missing })
                .collect();
        }
        Err(e) => res.error = Some(format!("{e:#}")),
    }
    res
}

/// Convert a library template for this server, save it under its title and use it for a role.
pub async fn comfy_use_template(engine: &Engine, p: ComfyUseTemplateParams) -> EResult<ComfyStatusResponse> {
    let role_key = comfy_role_key(Some(&p.role))?;
    let kind = if p.role == "model3d" { odex_comfyui::Kind::Model3d } else { odex_comfyui::Kind::Image };
    let c = engine.user_settings().comfyui;
    let Some(url) = c.url.as_deref() else { return Err(bad("set the ComfyUI server URL first")) };
    let client = comfy_client(engine, &c, url).map_err(|e| bad(format!("{e:#}")))?;
    let (title, graph) = client.template_workflow(&p.name, kind).await.map_err(|e| bad(format!("{e:#}")))?;
    comfy_save(engine, &title, graph, role_key)?;
    Ok(comfy_status(engine).await)
}

/// Import a workflow saved on the ComfyUI server (converted to API format), and optionally use it
/// for image or 3D generation.
pub async fn comfy_import_server(engine: &Engine, p: ComfyImportServerParams) -> EResult<ComfyStatusResponse> {
    let role_key = comfy_role_key(p.role.as_deref())?;
    let c = engine.user_settings().comfyui;
    let Some(url) = c.url.as_deref() else { return Err(bad("set the ComfyUI server URL first")) };
    let client = comfy_client(engine, &c, url).map_err(|e| bad(format!("{e:#}")))?;
    let saved = client.server_workflow(&p.path).await.map_err(|e| bad(format!("{e:#}")))?;
    // a file saved with Export (API) is already in API format
    let graph =
        if odex_comfyui::ui_format::is_ui_format(&saved) { comfy_convert(&client, &saved).await? } else { saved };
    let stem = Path::new(&p.path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    comfy_save(engine, &stem, graph, role_key)?;
    Ok(comfy_status(engine).await)
}

// ===================================================================== config

pub fn config_read(engine: &Engine) -> ConfigReadResponse {
    let c = engine.config.read().unwrap();
    ConfigReadResponse {
        path: engine.home.config_path().to_string_lossy().to_string(),
        odex_home: engine.home.root().to_string_lossy().to_string(),
        user: c.user.clone(),
        effective: c.effective.clone(),
        active_profile: c.active_profile.clone(),
        profiles: c.user.profiles.keys().cloned().collect(),
        warnings: c.warnings.clone(),
        default_system_prompt: crate::prompt::BASE_PROMPT.to_string(),
    }
}

pub fn config_write(engine: &Engine, p: ConfigWriteParams) -> EResult<ConfigReadResponse> {
    let path = match &p.project_path {
        Some(root) => {
            if !engine.is_trusted(Path::new(root)) {
                return Err(EngineError::new(jsonrpc::error_codes::NOT_TRUSTED, "the project is not trusted"));
            }
            odex_config::project_dir(Path::new(root)).join("config.toml")
        }
        None => engine.home.config_path(),
    };
    odex_config::edit::write_edits(&path, &p.edits).map_err(|e| bad(format!("{e:#}")))?;
    engine.reload_config().map_err(EngineError::from)?;
    let touches_mcp = p.edits.iter().any(|e| e.key_path.starts_with("mcp_servers"));
    let touches_providers = p.edits.iter().any(|e| {
        e.key_path.starts_with("model_providers")
            || e.key_path.starts_with("models")
            || e.key_path.starts_with("hidden_models")
    });
    let e2 = engine.clone();
    tokio::spawn(async move {
        if touches_mcp {
            crate::extensions::sync_mcp(&e2).await;
        }
        if touches_providers {
            e2.refresh_providers().await;
        }
    });
    Ok(config_read(engine))
}

// ==================================================================== projects

use crate::worktrees::{load_actions, load_environments, save_actions, save_environments};

fn hydrate(engine: &Engine, mut p: Project) -> Project {
    let root = PathBuf::from(p.primary_folder());
    p.trusted = engine.is_trusted(&root);
    p.is_git = root.join(".git").exists();
    if p.trusted {
        p.actions = load_actions(&root);
        p.environments = load_environments(&root);
    } else {
        p.actions = vec![];
        p.environments = vec![];
    }
    p
}

pub fn project_list(engine: &Engine) -> EResult<ProjectListResponse> {
    let projects =
        engine.store.projects().map_err(EngineError::from)?.into_iter().map(|p| hydrate(engine, p)).collect();
    Ok(ProjectListResponse { projects })
}

fn notify_projects(engine: &Engine) {
    if let Ok(r) = project_list(engine) {
        engine.emitter().raw(notification::PROJECTS_CHANGED, &ProjectsChangedNotification { projects: r.projects });
    }
}

pub async fn project_add(engine: &Engine, p: ProjectAddParams) -> EResult<ProjectResponse> {
    if p.folders.is_empty() {
        return Err(bad("at least one folder is required"));
    }
    let folders: Vec<String> =
        p.folders.iter().map(|f| odex_config::home::dunce_like(Path::new(f)).to_string_lossy().to_string()).collect();
    let primary = p.primary.unwrap_or(0).min(folders.len() as u32 - 1);
    let root = PathBuf::from(&folders[primary as usize]);
    if p.create && !root.exists() {
        std::fs::create_dir_all(&root).map_err(|e| bad(e.to_string()))?;
        let _ = Git::new(&root).init().await;
    }
    if !root.is_dir() {
        return Err(bad(format!("{} is not a folder", root.display())));
    }
    // existing project with the same primary folder?
    let existing = engine
        .store
        .projects()
        .map_err(EngineError::from)?
        .into_iter()
        .find(|x| odex_config::normalize_path(Path::new(x.primary_folder())) == odex_config::normalize_path(&root));
    let mut project = existing.unwrap_or(Project {
        id: new_id("proj"),
        name: p.name.clone().unwrap_or_else(|| {
            root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Project".into())
        }),
        folders: folders.clone(),
        primary,
        trusted: false,
        actions: vec![],
        environments: vec![],
        default_environment: None,
        created_at: now_ms(),
        last_opened_at: now_ms(),
        collapsed: false,
        is_git: false,
        sections: vec![],
        worktree: None,
    });
    project.last_opened_at = now_ms();
    engine.store.upsert_project(&project).map_err(EngineError::from)?;
    let project = hydrate(engine, project);
    notify_projects(engine);
    Ok(ProjectResponse { project })
}

pub fn project_update(engine: &Engine, p: ProjectUpdateParams) -> EResult<ProjectResponse> {
    let mut project = engine.project(&p.id)?;
    if let Some(n) = p.name {
        project.name = n;
    }
    if let Some(f) = p.folders {
        if f.is_empty() {
            return Err(bad("a project needs at least one folder"));
        }
        project.folders = f;
    }
    if let Some(pr) = p.primary {
        project.primary = pr.min(project.folders.len() as u32 - 1);
    }
    if let Some(c) = p.collapsed {
        project.collapsed = c;
    }
    if let Some(d) = p.default_environment {
        project.default_environment = Some(d);
    }
    let mut removed_sections: Vec<String> = Vec::new();
    if let Some(sections) = p.sections {
        let sections = clean_sections(sections)?;
        removed_sections = project
            .sections
            .iter()
            .filter(|old| !sections.iter().any(|s| s.id == old.id))
            .map(|s| s.id.clone())
            .collect();
        project.sections = sections;
    }
    let root = PathBuf::from(project.primary_folder());
    if p.actions.is_some() || p.environments.is_some() {
        if !engine.is_trusted(&root) {
            return Err(EngineError::new(
                jsonrpc::error_codes::NOT_TRUSTED,
                "trust the project before editing its actions or environments",
            ));
        }
        if let Some(a) = &p.actions {
            save_actions(&root, a).map_err(|e| bad(e.to_string()))?;
        }
        if let Some(e) = &p.environments {
            save_environments(&root, e).map_err(|e| bad(e.to_string()))?;
        }
    }
    engine.store.upsert_project(&project).map_err(EngineError::from)?;
    if !removed_sections.is_empty() {
        unfile_threads(engine, &project.id, &removed_sections);
    }
    let project = hydrate(engine, project);
    notify_projects(engine);
    Ok(ProjectResponse { project })
}

/// Longest section name kept (the sidebar is narrow).
const SECTION_NAME_MAX: usize = 60;

/// Validate a project's section list: names trimmed, non-empty and distinct; ids distinct,
/// with a fresh id for each new entry.
fn clean_sections(sections: Vec<ThreadSection>) -> EResult<Vec<ThreadSection>> {
    let mut out: Vec<ThreadSection> = Vec::new();
    for mut s in sections {
        s.name = s.name.trim().chars().take(SECTION_NAME_MAX).collect::<String>().trim_end().to_string();
        if s.name.is_empty() {
            return Err(bad("a section needs a name"));
        }
        if out.iter().any(|o| o.name.to_lowercase() == s.name.to_lowercase()) {
            return Err(bad(format!("there is already a section named \"{}\"", s.name)));
        }
        if s.id.is_empty() {
            s.id = new_id("sec");
        } else if out.iter().any(|o| o.id == s.id) {
            return Err(bad("two sections have the same id"));
        }
        out.push(s);
    }
    Ok(out)
}

/// Take a project's threads out of sections that no longer exist.
fn unfile_threads(engine: &Engine, project_id: &str, removed: &[String]) {
    for archived in [false, true] {
        let params = ThreadListParams {
            project_id: Some(project_id.to_string()),
            archived: Some(archived),
            limit: Some(5000),
            ..Default::default()
        };
        for mut t in engine.store.list_threads(&params).unwrap_or_default() {
            if !t.section_id.as_ref().is_some_and(|s| removed.contains(s)) {
                continue;
            }
            match engine.loaded(&t.id) {
                Some(rt) => {
                    engine.update_thread(&rt, |t| t.section_id = None);
                }
                // not in memory: no need to read its rollout for this
                None => {
                    t.section_id = None;
                    let _ = engine.store.upsert_thread(&t, None);
                    engine.emitter().thread_updated(&t);
                }
            }
        }
    }
}

pub fn project_remove(engine: &Engine, p: ProjectIdParams) -> EResult<EmptyResponse> {
    engine.store.delete_project(&p.id).map_err(EngineError::from)?;
    notify_projects(engine);
    Ok(EmptyResponse {})
}

/// Folder name under the worktrees directory for permanent worktrees. Thread worktrees live
/// in `<worktrees>/<repo slug>/…`, and a slug never starts with `_`.
const PERMANENT_DIR: &str = "_projects";

/// Create a permanent worktree of a project's repository and add it as a project of its own.
pub async fn project_add_worktree(engine: &Engine, p: ProjectAddWorktreeParams) -> EResult<ProjectResponse> {
    let parent = engine.project(&p.project_id)?;
    let root = PathBuf::from(parent.primary_folder());
    let g = Git::new(&root);
    if !g.is_repo().await {
        return Err(bad(format!("{} is not a git repository; a worktree needs git", root.display())));
    }
    let branch = p.branch.trim().to_string();
    if branch.is_empty() {
        return Err(bad("a branch name is required"));
    }
    let repo_root = g.repo_root().await.map_err(git_err)?;
    let repo_slug =
        slug(&repo_root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "project".into()));
    let dir = engine.user_settings().worktrees_dir.join(PERMANENT_DIR).join(if repo_slug.is_empty() {
        "project".to_string()
    } else {
        repo_slug
    });
    let stem = Some(slug(&branch)).filter(|s| !s.is_empty()).unwrap_or_else(|| "worktree".into());
    let mut path = dir.join(&stem);
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("{stem}-{n}"));
        n += 1;
    }
    let base = if g.branch_exists(&branch).await.map_err(git_err)? {
        // an existing branch is checked out as it is (git refuses one that is checked out elsewhere)
        g.worktree_add_existing(&path, &branch).await.map_err(git_err)?;
        None
    } else {
        let base = match p.base.as_deref().map(str::trim).filter(|b| !b.is_empty()) {
            Some(b) => b.to_string(),
            None => g.current_branch().await.ok().flatten().unwrap_or_else(|| "HEAD".into()),
        };
        g.worktree_add(&path, &branch, &base).await.map_err(git_err)?;
        Some(base)
    };
    let _ = g.copy_worktree_include(&repo_root, &path).await;
    let folder = odex_config::home::dunce_like(&path).to_string_lossy().to_string();
    let project = Project {
        id: new_id("proj"),
        name: p
            .name
            .as_deref()
            .map(str::trim)
            .filter(|n| !n.is_empty())
            .map(String::from)
            .unwrap_or_else(|| format!("{} ({branch})", parent.name)),
        folders: vec![folder.clone()],
        primary: 0,
        trusted: false,
        actions: vec![],
        environments: vec![],
        default_environment: parent.default_environment.clone(),
        created_at: now_ms(),
        last_opened_at: now_ms(),
        collapsed: false,
        is_git: true,
        sections: vec![],
        worktree: Some(ProjectWorktree {
            repo_root: repo_root.to_string_lossy().to_string(),
            branch,
            base,
            parent_project_id: Some(parent.id.clone()),
        }),
    };
    engine.store.upsert_project(&project).map_err(EngineError::from)?;
    // the same repository the user already trusted, checked out a second time
    if engine.is_trusted(&root) && !engine.is_trusted(Path::new(&folder)) {
        trust_set(engine, TrustParams { path: folder, trusted: true })?;
    }
    let project = hydrate(engine, project);
    notify_projects(engine);
    Ok(ProjectResponse { project })
}

/// Delete a permanent worktree (the branch stays) and its project entry. The project's
/// threads are archived: their folder is gone.
pub async fn project_remove_worktree(engine: &Engine, p: ProjectRemoveWorktreeParams) -> EResult<EmptyResponse> {
    let project = engine.project(&p.id)?;
    let Some(wt) = project.worktree.clone() else {
        return Err(bad("this project is not a permanent worktree"));
    };
    let list = |archived: bool| {
        let params = ThreadListParams {
            project_id: Some(project.id.clone()),
            archived: Some(archived),
            limit: Some(5000),
            ..Default::default()
        };
        engine.store.list_threads(&params).unwrap_or_default()
    };
    let open = list(false);
    if open.iter().any(|t| engine.loaded(&t.id).is_some_and(|rt| rt.is_running())) {
        return Err(EngineError::new(
            jsonrpc::error_codes::THREAD_BUSY,
            "a thread in this worktree is running; stop it first",
        ));
    }
    let path = PathBuf::from(project.primary_folder());
    if path.is_dir() {
        Git::new(&wt.repo_root).worktree_remove(&path, p.force).await.map_err(|e| {
            let msg = e.to_string();
            if !p.force && (msg.contains("modified or untracked") || msg.contains("--force")) {
                EngineError::new(
                    jsonrpc::error_codes::GIT_ERROR,
                    format!("the worktree has uncommitted changes ({})", msg.trim()),
                )
            } else {
                git_err(msg)
            }
        })?;
    } else {
        // already deleted by hand: let git forget it
        let _ = Git::new(&wt.repo_root).worktree_remove(&path, true).await;
    }
    for t in open {
        let _ = thread_archive(engine, ThreadArchiveParams { thread_id: t.id, remove_worktree: false }).await;
    }
    engine.store.delete_project(&project.id).map_err(EngineError::from)?;
    notify_projects(engine);
    Ok(EmptyResponse {})
}

/// What an editor reports for a thread's (or a folder's) workspace through the IDE bridge.
pub fn ide_context(engine: &Engine, p: IdeContextParams) -> EResult<IdeContextResponse> {
    let context = match (&p.thread_id, &p.cwd) {
        (Some(id), _) => crate::ide_context::for_thread(engine, &engine.thread(id)?.thread()),
        (None, Some(cwd)) => crate::ide_context::for_folder(engine, Path::new(cwd)),
        (None, None) => return Err(bad("threadId or cwd is required")),
    };
    Ok(IdeContextResponse { context, bridge_dir: crate::ide_context::bridge_dir(engine).to_string_lossy().to_string() })
}

/// Context-aware starter prompts for the home composer (utility model; empty on failure).
pub async fn project_suggest_prompts(engine: &Engine, p: ProjectIdParams) -> EResult<SuggestPromptsResponse> {
    let project = engine.project(&p.id)?;
    Ok(SuggestPromptsResponse { prompts: crate::starters::suggest(engine, &project).await })
}

pub fn trust_check(engine: &Engine, p: PathParams) -> TrustCheckResponse {
    let path = PathBuf::from(&p.path);
    let level = engine.config.read().unwrap().trust_level(&path);
    TrustCheckResponse {
        path: p.path.clone(),
        trusted: level.unwrap_or(false),
        unknown: level.is_none(),
        has_odex_dir: odex_config::project_dir(&path).is_dir(),
        has_agents_md: path.join("AGENTS.md").is_file(),
    }
}

pub fn trust_set(engine: &Engine, p: TrustParams) -> EResult<TrustCheckResponse> {
    let norm = odex_config::home::dunce_like(Path::new(&p.path)).to_string_lossy().to_string();
    let key = format!("projects.\"{}\".trust_level", norm.replace('\\', "\\\\").replace('"', "\\\""));
    config_write(
        engine,
        ConfigWriteParams {
            edits: vec![ConfigEdit { key_path: key, value: json!(if p.trusted { "trusted" } else { "untrusted" }) }],
            project_path: None,
        },
    )?;
    notify_projects(engine);
    Ok(trust_check(engine, PathParams { path: p.path }))
}

pub fn fs_search(engine: &Engine, p: FileSearchParams) -> FileSearchResponse {
    let key = p.roots.join("|");
    let roots: Vec<PathBuf> = p.roots.iter().map(PathBuf::from).collect();
    let mut idx = engine.file_indexes.lock().unwrap();
    let entry = idx.entry(key).or_insert_with(|| odex_file_search::FileIndex::build(&roots, 200_000));
    if p.query.is_empty() {
        entry.refresh();
    }
    FileSearchResponse { files: entry.search(&p.query, p.limit.unwrap_or(50) as usize) }
}

// ========================================================================= git

pub async fn git_status(p: CwdParams) -> EResult<GitStatus> {
    Git::new(&p.cwd).status().await.map_err(git_err)
}

pub async fn git_diff(engine: &Engine, p: GitDiffParams) -> EResult<GitDiffResponse> {
    let mut repos = Vec::new();
    for cwd in &p.cwds {
        let g = Git::new(cwd);
        if !g.is_repo().await {
            continue;
        }
        let d = match &p.target {
            DiffTarget::LastTurn { thread_id } => {
                let rt = engine.thread(thread_id)?;
                let last =
                    rt.turns.lock().unwrap().iter().rev().find(|t| t.mode == TurnMode::Default).map(|t| t.id.clone());
                match last {
                    Some(tid) => {
                        let mut d = g
                            .diff_from_ref(&crate::workspace::snapshot_ref(thread_id, &tid), p.ignore_whitespace)
                            .await
                            .map_err(git_err)?;
                        d.target = p.target.clone();
                        d
                    }
                    None => continue,
                }
            }
            t => g.diff(t, p.ignore_whitespace, p.context_lines).await.map_err(git_err)?,
        };
        repos.push(d);
    }
    Ok(GitDiffResponse { repos })
}

async fn hunk_file(g: &Git, h: &HunkRef) -> EResult<DiffFile> {
    let d = g.diff(&h.target, h.ignore_whitespace, None).await.map_err(git_err)?;
    d.files
        .into_iter()
        .find(|f| f.path == h.path)
        .ok_or_else(|| bad(format!("{} has no changes in that view any more; refresh", h.path)))
}

pub async fn git_stage(p: GitPathOpParams) -> EResult<EmptyResponse> {
    let g = Git::new(&p.cwd);
    match &p.hunk {
        Some(h) => {
            let f = hunk_file(&g, h).await?;
            g.stage_hunk(&f, h.hunk_index).await.map_err(git_err)?
        }
        None => g.stage(&p.paths).await.map_err(git_err)?,
    }
    Ok(EmptyResponse {})
}

pub async fn git_unstage(p: GitPathOpParams) -> EResult<EmptyResponse> {
    let g = Git::new(&p.cwd);
    match &p.hunk {
        Some(h) => {
            let f = hunk_file(&g, h).await?;
            g.unstage_hunk(&f, h.hunk_index).await.map_err(git_err)?
        }
        None => g.unstage(&p.paths).await.map_err(git_err)?,
    }
    Ok(EmptyResponse {})
}

pub async fn git_revert(p: GitPathOpParams) -> EResult<EmptyResponse> {
    let g = Git::new(&p.cwd);
    match &p.hunk {
        Some(h) => {
            let f = hunk_file(&g, h).await?;
            g.revert_hunk(&f, h.hunk_index).await.map_err(git_err)?
        }
        None => {
            if p.paths.is_empty() {
                return Err(bad("refusing to revert everything without explicit paths"));
            }
            g.revert(&p.paths).await.map_err(git_err)?
        }
    }
    Ok(EmptyResponse {})
}

pub async fn git_commit(p: GitCommitParams) -> EResult<GitCommitResponse> {
    if p.message.trim().is_empty() {
        return Err(bad("commit message is empty"));
    }
    let (sha, summary) = Git::new(&p.cwd).commit(&p.message, p.all, p.amend).await.map_err(git_err)?;
    Ok(GitCommitResponse { sha, summary })
}

async fn diff_for_message(cwd: &str, staged_only: Option<bool>) -> EResult<String> {
    let g = Git::new(cwd);
    let staged = g.diff(&DiffTarget::Staged, false, Some(2)).await.map_err(git_err)?;
    let use_staged = staged_only.unwrap_or(!staged.files.is_empty());
    let d =
        if use_staged { staged } else { g.diff(&DiffTarget::Uncommitted, false, Some(2)).await.map_err(git_err)? };
    let mut s = String::new();
    for f in &d.files {
        s.push_str(&format!("--- {} ({}, +{} -{})\n", f.path, f.status, f.additions, f.deletions));
        for h in &f.hunks {
            s.push_str(&h.header);
            s.push('\n');
            for l in &h.lines {
                let c = match l.kind {
                    DiffLineKind::Add => '+',
                    DiffLineKind::Del => '-',
                    _ => ' ',
                };
                s.push(c);
                s.push_str(&l.text);
                s.push('\n');
            }
        }
    }
    Ok(s)
}

pub async fn git_commit_message(engine: &Engine, p: CommitMessageParams) -> EResult<CommitMessageResponse> {
    let diff = diff_for_message(&p.cwd, p.staged_only).await?;
    if diff.trim().is_empty() {
        return Err(bad("there are no changes to commit"));
    }
    let t = p.thread_id.as_deref().and_then(|id| engine.thread(id).ok()).map(|rt| rt.thread());
    let task =
        p.thread_id.as_deref().and_then(|id| engine.loaded(id)).and_then(|rt| rt.original_task.lock().unwrap().clone());
    let fallback = || {
        let files: Vec<String> = diff
            .lines()
            .filter_map(|l| l.strip_prefix("--- ").map(|x| x.split(' ').next().unwrap_or("").to_string()))
            .take(4)
            .collect();
        format!("Update {}", files.join(", "))
    };
    let Some(h) = engine.role_model(ModelRole::Utility, t.as_ref()) else {
        return Ok(CommitMessageResponse { message: fallback() });
    };
    let schema = json!({"type": "object", "properties": {"subject": {"type": "string"}, "body": {"type": "string"}}, "required": ["subject", "body"]});
    let user = format!(
        "{}Diff:\n{}",
        task.map(|t| format!("Task context: {}\n\n", t.chars().take(800).collect::<String>())).unwrap_or_default(),
        odex_context::summary::clip_middle(&diff, 24_000)
    );
    let extra = git_toml(engine, &p.cwd, t.as_ref()).commit_prompt;
    let req = ChatRequest {
        messages: vec![
            ChatMessage::system(with_user_prompt("Write a git commit message for this diff. Subject: imperative mood, at most 72 characters, no trailing period. Body: 1-4 short lines explaining what and why (empty for trivial changes). JSON only.", extra.as_deref())),
            ChatMessage::user(user),
        ],
        max_tokens: Some(400),
        structured: Some(StructuredOutput { name: "commit_message".into(), schema }),
        effort: Some(ReasoningEffort::None),
        temperature_override: Some(0.2),
        ..Default::default()
    };
    let msg = match h.client.chat(&h.model, &req, &CancellationToken::new()).await {
        Ok(r) => match odex_llm::repair::parse_lenient(&r.content) {
            Ok((v, _)) => {
                let subject = v.get("subject").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                let body = v.get("body").and_then(|x| x.as_str()).unwrap_or("").trim().to_string();
                if subject.is_empty() {
                    fallback()
                } else if body.is_empty() {
                    subject
                } else {
                    format!("{subject}\n\n{body}")
                }
            }
            Err(_) => r.content.trim().to_string(),
        },
        Err(_) => fallback(),
    };
    Ok(CommitMessageResponse { message: msg })
}

pub async fn git_push(engine: &Engine, p: GitPushParams) -> EResult<CommandOutputResponse> {
    // user-level only: a cloned project's config must not enable force pushes
    let allow_force = engine.user_settings().raw.git.and_then(|g| g.allow_force_push).unwrap_or(false);
    if p.force_with_lease && !allow_force {
        return Err(bad(
            "force push is disabled; turn on \"Allow force push\" in Settings → Git (git.allow_force_push)",
        ));
    }
    match Git::new(&p.cwd).push(p.remote.as_deref(), p.branch.as_deref(), p.set_upstream, p.force_with_lease).await {
        Ok(out) => Ok(CommandOutputResponse { ok: true, output: out }),
        Err(e) => Ok(CommandOutputResponse { ok: false, output: e.to_string() }),
    }
}

pub async fn git_branches(p: CwdParams) -> EResult<GitBranchesResponse> {
    Ok(GitBranchesResponse { branches: Git::new(&p.cwd).branches().await.map_err(git_err)? })
}

pub async fn git_log(p: GitLogParams) -> EResult<GitLogResponse> {
    Ok(GitLogResponse { commits: Git::new(&p.cwd).log(p.limit.unwrap_or(50)).await.map_err(git_err)? })
}

pub async fn worktree_handoff(engine: &Engine, p: HandoffParams) -> EResult<HandoffResult> {
    let rt = engine.thread(&p.thread_id)?;
    let t = rt.thread();
    let wt = t.worktree.clone().ok_or_else(|| bad("this thread does not run in a worktree"))?;
    let g = Git::new(&wt.repo_root);
    let target = p.target_branch.clone().or(wt.base_branch.clone());
    let res = g
        .handoff(Path::new(&wt.path), p.strategy, target.as_deref(), p.commit_message.as_deref())
        .await
        .map_err(git_err)?;
    if res.ok && p.strategy == HandoffStrategy::Checkout {
        // the thread continues in the local checkout
        engine.update_thread(&rt, |t| {
            t.cwd = wt.repo_root.clone();
            t.run_mode = RunMode::Local;
        });
    }
    Ok(res)
}

/// Worktrees on disk, of active and archived threads (newest thread first).
pub async fn worktree_list(engine: &Engine) -> EResult<WorktreeListResponse> {
    let mut threads = Vec::new();
    for archived in [false, true] {
        let params = ThreadListParams { archived: Some(archived), limit: Some(5000), ..Default::default() };
        threads.extend(engine.store.list_threads(&params).map_err(EngineError::from)?);
    }
    let (worktrees, thread_ids) = threads
        .into_iter()
        .map(|t| engine.loaded(&t.id).map(|rt| rt.thread()).unwrap_or(t))
        .filter_map(|t| t.worktree.filter(|w| Path::new(&w.path).is_dir()).map(|w| (w, t.id)))
        .unzip();
    Ok(WorktreeListResponse { worktrees, thread_ids })
}

/// `worktree/fromLocal`: move a local thread (and the checkout's uncommitted changes) into a worktree.
pub async fn worktree_from_local(engine: &Engine, p: WorktreeFromLocalParams) -> EResult<WorktreeFromLocalResponse> {
    crate::worktrees::from_local(engine, p).await
}

/// `worktree/setup`: run the thread's environment setup script again.
pub async fn worktree_setup(engine: &Engine, p: ThreadIdParams) -> EResult<ThreadResponse> {
    let rt = engine.thread(&p.thread_id)?;
    if !crate::worktrees::start_setup(engine, &rt)? {
        return Err(bad("this thread's environment has no setup script for this OS"));
    }
    Ok(ThreadResponse { thread: rt.thread() })
}

/// `worktree/prune`: apply `[worktrees] keep` now (also when `auto_cleanup` is off).
pub async fn worktree_prune(engine: &Engine) -> EResult<WorktreePruneResponse> {
    let (keep, _) = crate::worktrees::retention(engine);
    Ok(WorktreePruneResponse { removed: crate::worktrees::prune(engine, keep).await })
}

pub async fn worktree_remove(engine: &Engine, p: ThreadIdParams) -> EResult<EmptyResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let t = rt.thread();
    let wt = t.worktree.clone().ok_or_else(|| bad("no worktree"))?;
    crate::worktrees::cancel_setup(&t.id);
    let _ = Git::new(&wt.path).snapshot(&crate::worktrees::archived_ref(&t.id), "odex: removed worktree").await;
    Git::new(&wt.repo_root).worktree_remove(Path::new(&wt.path), true).await.map_err(git_err)?;
    engine.update_thread(&rt, |t| {
        t.worktree = None;
        t.run_mode = RunMode::Local;
        t.cwd = wt.repo_root.clone();
    });
    Ok(EmptyResponse {})
}

/// The `[git]` table for a folder (or a thread's project).
fn git_toml(engine: &Engine, cwd: &str, thread: Option<&Thread>) -> odex_protocol::config_types::GitToml {
    let s = match thread {
        Some(t) => engine.thread_settings(t),
        None => engine.settings_for(Some(Path::new(cwd))),
    };
    s.raw.git.unwrap_or_default()
}

/// A utility-model system prompt plus the user's extra instructions from Settings → Git.
fn with_user_prompt(base: &str, extra: Option<&str>) -> String {
    match extra.map(str::trim).filter(|e| !e.is_empty()) {
        Some(e) => format!("{base}\n\nAdditional instructions from the user:\n{e}"),
        None => base.to_string(),
    }
}

/// GitHub access: the desktop's `github:token` secret (pushed live with `secrets/set`), then
/// `GITHUB_TOKEN` / `GH_TOKEN`; `ODEX_GITHUB_API` overrides the REST base.
pub(crate) fn github(engine: &Engine) -> odex_git::pr::GithubConfig {
    let token = engine.secrets.read().unwrap().get("github:token").cloned();
    odex_git::pr::GithubConfig::resolve(token.as_deref())
}

/// Whether two PR summaries show the same badge (when they were checked aside).
pub(crate) fn same_pr(a: &ThreadPr, b: &ThreadPr) -> bool {
    a.number == b.number
        && a.state == b.state
        && a.url == b.url
        && a.title == b.title
        && a.checks == b.checks
        && a.failed_checks == b.failed_checks
}

/// Record a PR summary on a thread (badges). Only a real change is published; returns
/// whether there was one.
pub(crate) fn set_thread_pr(engine: &Engine, thread_id: &str, pr: ThreadPr) -> bool {
    let Ok(rt) = engine.thread(thread_id) else { return false };
    if rt.thread().pr.as_ref().is_some_and(|cur| same_pr(cur, &pr)) {
        return false;
    }
    engine.update_thread(&rt, |t| t.pr = Some(pr));
    true
}

pub(crate) fn thread_pr_of(pr: &PullRequest) -> ThreadPr {
    let (checks, failed_checks) = odex_git::pr::summarize_checks(&pr.checks);
    ThreadPr {
        number: pr.number,
        state: pr.state.clone(),
        url: pr.url.clone(),
        title: Some(pr.title.clone()).filter(|t| !t.is_empty()),
        checks,
        failed_checks,
        updated_at: now_ms(),
    }
}

pub async fn pr_create(engine: &Engine, p: PrCreateParams) -> EResult<PrCreateResponse> {
    let (url, number) =
        odex_git::pr::create(Path::new(&p.cwd), &p.title, &p.body, p.base.as_deref(), p.draft, &github(engine))
            .await
            .map_err(git_err)?;
    if let (Some(tid), Some(n)) = (p.thread_id.as_deref(), number) {
        let state = if p.draft { "draft" } else { "open" };
        let title = Some(p.title.clone()).filter(|t| !t.trim().is_empty());
        let pr = ThreadPr {
            number: n,
            state: state.into(),
            url: url.clone(),
            title,
            checks: None,
            failed_checks: 0,
            updated_at: now_ms(),
        };
        set_thread_pr(engine, tid, pr);
    }
    Ok(PrCreateResponse { url, number })
}

pub async fn pr_view(engine: &Engine, p: PrViewParams) -> EResult<PrViewResponse> {
    match odex_git::pr::view(Path::new(&p.cwd), p.number, &github(engine)).await {
        Ok(pr) => {
            if let (Some(tid), Some(found)) = (p.thread_id.as_deref(), pr.as_ref()) {
                // the thread's own branch, or the PR already linked to it
                let linked =
                    engine.thread(tid).ok().and_then(|rt| rt.thread().pr).is_some_and(|x| x.number == found.number);
                if p.number.is_none() || linked {
                    set_thread_pr(engine, tid, thread_pr_of(found));
                }
            }
            Ok(PrViewResponse { pr, error: None })
        }
        Err(e) => Ok(PrViewResponse { pr: None, error: Some(e.to_string()) }),
    }
}

pub async fn pr_comment(engine: &Engine, p: PrCommentParams) -> EResult<CommandOutputResponse> {
    if !p.confirmed {
        return Err(bad("posting review comments requires explicit confirmation"));
    }
    let event = p.event.as_deref().unwrap_or("comment");
    if odex_git::pr::normalize_event(event).is_none() {
        return Err(bad(format!("unknown review event {event:?} (use comment, approve or requestChanges)")));
    }
    match odex_git::pr::submit_review(
        Path::new(&p.cwd),
        p.number,
        &p.comments,
        p.body.as_deref(),
        event,
        &github(engine),
    )
    .await
    {
        Ok(out) => Ok(CommandOutputResponse { ok: true, output: out }),
        Err(e) => Ok(CommandOutputResponse { ok: false, output: e.to_string() }),
    }
}

pub async fn pr_list(engine: &Engine, p: PrListParams) -> EResult<PrListResponse> {
    match odex_git::pr::list(Path::new(&p.cwd), &github(engine)).await {
        Ok(prs) => Ok(PrListResponse { prs, error: None }),
        Err(e) => Ok(PrListResponse { prs: vec![], error: Some(e.to_string()) }),
    }
}

pub async fn pr_check_log(engine: &Engine, p: PrCheckLogParams) -> EResult<PrCheckLogResponse> {
    let (text, truncated) =
        odex_git::pr::check_log(Path::new(&p.cwd), p.check_id.as_deref(), p.url.as_deref(), &github(engine))
            .await
            .map_err(|e| bad(format!("could not fetch the log of {}: {e}", p.name)))?;
    Ok(PrCheckLogResponse { text, truncated })
}

/// Keep a secret in memory, or forget it (`None` or empty). Returns whether that changed an
/// endpoint's API key.
fn remember_secret(engine: &Engine, key: &str, value: Option<String>) -> bool {
    let value = value.filter(|v| !v.is_empty());
    let changed = engine.registry.set_secret(key, value.clone());
    let mut s = engine.secrets.write().unwrap();
    match value {
        Some(v) => {
            s.insert(key.to_string(), v);
        }
        None => {
            s.remove(key);
        }
    }
    changed
}

/// Update one in-memory secret (the desktop stored it encrypted); applies without a restart.
pub fn secrets_set(engine: &Engine, p: SecretsStoreParams) -> EmptyResponse {
    if remember_secret(engine, &p.key, p.value) {
        // an endpoint's key: what the last probe found with the old one no longer holds
        engine.refresh_providers_soon();
    }
    EmptyResponse {}
}

pub async fn pr_draft(engine: &Engine, p: CommitMessageParams) -> EResult<PrDraftResponse> {
    let g = Git::new(&p.cwd);
    let base = g.default_branch().await.unwrap_or_else(|_| "main".into());
    let d = g.diff(&DiffTarget::Base { branch: base }, false, Some(1)).await.map_err(git_err)?;
    let log = g.log(20).await.unwrap_or_default();
    let mut summary = String::new();
    for c in log.iter().take(20) {
        summary.push_str(&format!("- {}\n", c.subject));
    }
    for f in d.files.iter().take(80) {
        summary.push_str(&format!("{} +{} -{}\n", f.path, f.additions, f.deletions));
    }
    let t = p.thread_id.as_deref().and_then(|id| engine.thread(id).ok()).map(|rt| rt.thread());
    let Some(h) = engine.role_model(ModelRole::Utility, t.as_ref()) else {
        return Ok(PrDraftResponse {
            title: log.first().map(|c| c.subject.clone()).unwrap_or_else(|| "Update".into()),
            body: summary,
        });
    };
    let schema = json!({"type": "object", "properties": {"title": {"type": "string"}, "body": {"type": "string"}}, "required": ["title", "body"]});
    let extra = git_toml(engine, &p.cwd, t.as_ref()).pr_prompt;
    let req = ChatRequest {
        messages: vec![
            ChatMessage::system(with_user_prompt("Write a GitHub pull request title (under 72 chars) and a Markdown body with a Summary section and a Testing section, from the commits and changed files. JSON only.", extra.as_deref())),
            ChatMessage::user(summary.clone()),
        ],
        max_tokens: Some(800),
        structured: Some(StructuredOutput { name: "pr".into(), schema }),
        effort: Some(ReasoningEffort::None),
        ..Default::default()
    };
    let r = h
        .client
        .chat(&h.model, &req, &CancellationToken::new())
        .await
        .map_err(|e| EngineError::from(anyhow::anyhow!(e)))?;
    let (v, _) = odex_llm::repair::parse_lenient(&r.content).map_err(bad)?;
    Ok(PrDraftResponse {
        title: v.get("title").and_then(|x| x.as_str()).unwrap_or("Update").to_string(),
        body: v.get("body").and_then(|x| x.as_str()).unwrap_or("").to_string(),
    })
}

// ========================================================================== mcp

pub fn mcp_list(engine: &Engine) -> McpListResponse {
    McpListResponse { servers: engine.ext.mcp.statuses() }
}

pub async fn mcp_upsert(engine: &Engine, p: McpUpsertParams) -> EResult<McpListResponse> {
    let value = serde_json::to_value(&p.server).map_err(|e| bad(e.to_string()))?;
    config_write(
        engine,
        ConfigWriteParams {
            edits: vec![ConfigEdit { key_path: format!("mcp_servers.\"{}\"", p.name), value }],
            project_path: None,
        },
    )?;
    crate::extensions::sync_mcp(engine).await;
    Ok(mcp_list(engine))
}

pub async fn mcp_remove(engine: &Engine, p: NameParams) -> EResult<McpListResponse> {
    config_write(
        engine,
        ConfigWriteParams {
            edits: vec![ConfigEdit { key_path: format!("mcp_servers.\"{}\"", p.name), value: Value::Null }],
            project_path: None,
        },
    )?;
    crate::extensions::sync_mcp(engine).await;
    Ok(mcp_list(engine))
}

pub async fn mcp_restart(engine: &Engine, p: NameParams) -> EResult<McpListResponse> {
    let _ = engine.ext.mcp.restart(&p.name).await;
    Ok(mcp_list(engine))
}

pub fn mcp_logs(engine: &Engine, p: NameParams) -> McpLogsResponse {
    McpLogsResponse { lines: engine.ext.mcp.logs(&p.name) }
}

pub async fn mcp_login(engine: &Engine, p: NameParams) -> EResult<McpLoginResponse> {
    let url = engine.ext.mcp.login(&p.name).await.map_err(|e| bad(format!("{e:#}")))?;
    engine.emitter().raw(
        notification::OPEN_URL,
        &OpenUrlNotification { url: url.clone(), thread_id: None, target: "external".into(), source: None },
    );
    Ok(McpLoginResponse { authorization_url: Some(url), message: "Complete sign-in in your browser.".into() })
}

pub async fn mcp_logout(engine: &Engine, p: NameParams) -> EResult<EmptyResponse> {
    engine.ext.mcp.logout(&p.name).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(EmptyResponse {})
}

pub async fn mcp_read_resource(engine: &Engine, p: McpReadResourceParams) -> EResult<McpReadResourceResponse> {
    Ok(McpReadResourceResponse {
        contents: engine.ext.mcp.read_resource(&p.server, &p.uri).await.map_err(|e| bad(format!("{e:#}")))?,
    })
}

/// `prompts/get`, with the prompt's messages flattened to text for the composer.
pub async fn mcp_get_prompt(engine: &Engine, p: McpGetPromptParams) -> EResult<McpGetPromptResponse> {
    let args = p.arguments.map(|a| json!(a)).unwrap_or(Value::Null);
    let v = engine.ext.mcp.get_prompt(&p.server, &p.name, args).await.map_err(|e| bad(format!("{e:#}")))?;
    let part_text = |c: &Value| -> Option<String> {
        match c.get("type").and_then(Value::as_str) {
            Some("text") => c.get("text").and_then(Value::as_str).map(str::to_string),
            Some("resource") => {
                c.get("resource").and_then(|r| r.get("text")).and_then(Value::as_str).map(str::to_string)
            }
            _ => None,
        }
    };
    let mut parts: Vec<String> = Vec::new();
    for m in v.get("messages").and_then(Value::as_array).into_iter().flatten() {
        match m.get("content") {
            Some(Value::Array(items)) => parts.extend(items.iter().filter_map(part_text)),
            Some(Value::String(s)) => parts.push(s.clone()),
            Some(c) => parts.extend(part_text(c)),
            None => {}
        }
    }
    Ok(McpGetPromptResponse {
        description: v.get("description").and_then(Value::as_str).map(str::to_string),
        text: parts.join("\n\n"),
    })
}

// ============================================================ skills & plugins

pub fn skills_list(engine: &Engine, p: SkillsListParams) -> SkillsListResponse {
    let root = p.cwd.as_ref().map(PathBuf::from);
    let s = engine.settings_for(root.as_deref());
    SkillsListResponse { skills: crate::skills::list(engine, root.as_deref(), &s) }
}

/// Find a skill by name: user and plugin skills first, then the skills of
/// every known (trusted) project.
fn find_skill_anywhere(engine: &Engine, name: &str) -> Option<(SkillInfo, String)> {
    let s = engine.user_settings();
    if let Some(found) = crate::skills::find(engine, None, &s, name) {
        return Some(found);
    }
    for pr in engine.store.projects().ok()? {
        let root = Path::new(pr.primary_folder());
        let s = engine.settings_for(Some(root));
        if let Some(found) = crate::skills::find(engine, Some(root), &s, name) {
            return Some(found);
        }
    }
    None
}

pub fn skills_read(engine: &Engine, p: NameParams) -> EResult<SkillReadResponse> {
    let (skill, body) = find_skill_anywhere(engine, &p.name).ok_or_else(|| bad("skill not found"))?;
    Ok(SkillReadResponse { skill, body })
}

pub fn skills_write(engine: &Engine, p: SkillWriteParams) -> EResult<SkillReadResponse> {
    let dir = match (p.scope, &p.project_path) {
        (SkillScope::Project, Some(root)) => odex_config::project_dir(Path::new(root)).join("skills"),
        _ => engine.home.skills_dir(),
    };
    let path = crate::skills::write_skill(&dir, &p.name, &p.description, &p.body).map_err(|e| bad(e.to_string()))?;
    Ok(SkillReadResponse {
        skill: SkillInfo {
            name: p.name,
            description: p.description,
            path: path.to_string_lossy().to_string(),
            scope: p.scope,
            enabled: true,
            plugin: None,
        },
        body: p.body,
    })
}

pub fn skills_delete(engine: &Engine, p: NameParams) -> EResult<EmptyResponse> {
    let (skill, _) = find_skill_anywhere(engine, &p.name).ok_or_else(|| bad("skill not found"))?;
    if skill.scope == SkillScope::Plugin {
        return Err(bad("plugin skills are removed with their plugin"));
    }
    if skill.scope == SkillScope::Builtin {
        return Err(bad("built-in skills can't be deleted; disable them instead"));
    }
    if let Some(dir) = Path::new(&skill.path).parent() {
        std::fs::remove_dir_all(dir).map_err(|e| bad(e.to_string()))?;
    }
    Ok(EmptyResponse {})
}

pub async fn skills_import(engine: &Engine, p: SkillImportParams) -> EResult<SkillsListResponse> {
    let dest_root = match (p.scope, &p.project_path) {
        (SkillScope::Project, Some(root)) => odex_config::project_dir(Path::new(root)).join("skills"),
        _ => engine.home.skills_dir(),
    };
    let src = if p.source.starts_with("http") || p.source.ends_with(".git") {
        let tmp = engine.home.tmp_dir().join(format!("skill-{}", uuid::Uuid::new_v4().simple()));
        let out = tokio::process::Command::new("git")
            .args(["clone", "--depth", "1", &p.source])
            .arg(&tmp)
            .output()
            .await
            .map_err(|e| bad(e.to_string()))?;
        if !out.status.success() {
            return Err(bad(format!("git clone failed: {}", String::from_utf8_lossy(&out.stderr))));
        }
        tmp
    } else {
        PathBuf::from(&p.source)
    };
    let src = if src.is_file() { src.parent().map(|x| x.to_path_buf()).unwrap_or(src) } else { src };
    // a folder with SKILL.md, or a folder of skill folders
    let mut candidates = vec![];
    if src.join("SKILL.md").is_file() {
        candidates.push(src.clone());
    } else if let Ok(rd) = std::fs::read_dir(&src) {
        for e in rd.flatten() {
            if e.path().join("SKILL.md").is_file() {
                candidates.push(e.path());
            }
        }
    }
    if candidates.is_empty() {
        return Err(bad("no SKILL.md found at that source"));
    }
    for c in candidates {
        let text = std::fs::read_to_string(c.join("SKILL.md")).unwrap_or_default();
        let (name, _, _) = crate::skills::parse_skill_md(&text);
        let name = name.unwrap_or_else(|| {
            c.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "skill".into())
        });
        let dest = dest_root.join(slug(&name));
        copy_tree(&c, &dest).map_err(|e| bad(e.to_string()))?;
    }
    Ok(skills_list(engine, SkillsListParams { cwd: p.project_path }))
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for e in std::fs::read_dir(from)? {
        let e = e?;
        let p = e.path();
        if p.file_name().map(|n| n == ".git").unwrap_or(false) {
            continue;
        }
        if p.is_dir() {
            copy_tree(&p, &to.join(e.file_name()))?;
        } else {
            std::fs::copy(&p, to.join(e.file_name()))?;
        }
    }
    Ok(())
}

pub fn skills_set_enabled(engine: &Engine, p: SetEnabledParams) -> EResult<SkillsListResponse> {
    let mut disabled = engine.user_settings().disabled_skills;
    disabled.retain(|n| n != &p.name);
    if !p.enabled {
        disabled.push(p.name.clone());
    }
    config_write(
        engine,
        ConfigWriteParams {
            edits: vec![ConfigEdit { key_path: "skills.disabled".into(), value: json!(disabled) }],
            project_path: None,
        },
    )?;
    Ok(skills_list(engine, SkillsListParams::default()))
}

pub fn plugins_list(engine: &Engine) -> PluginsListResponse {
    PluginsListResponse { plugins: crate::plugins::list(engine) }
}

pub async fn plugins_install(engine: &Engine, p: PluginInstallParams) -> EResult<PluginResponse> {
    let plugin = crate::plugins::install(engine, &p.source).await.map_err(|e| bad(format!("{e:#}")))?;
    // replacing an installed plugin stopped its servers; the same trusted files start them again
    crate::extensions::sync_mcp(engine).await;
    Ok(PluginResponse { plugin })
}

pub async fn plugins_trust(engine: &Engine, p: HookTrustParams) -> EResult<PluginResponse> {
    let plugin = crate::plugins::trust(engine, &p.id, &p.hash, p.trusted).map_err(|e| bad(format!("{e:#}")))?;
    crate::extensions::sync_mcp(engine).await;
    Ok(PluginResponse { plugin })
}

pub async fn plugins_remove(engine: &Engine, p: IdParams) -> EResult<EmptyResponse> {
    crate::plugins::remove(engine, &p.id).await.map_err(|e| bad(format!("{e:#}")))?;
    crate::extensions::sync_mcp(engine).await;
    Ok(EmptyResponse {})
}

pub async fn plugins_set_enabled(engine: &Engine, p: SetEnabledParams) -> EResult<PluginsListResponse> {
    crate::plugins::set_enabled(engine, &p.name, p.enabled).map_err(|e| bad(format!("{e:#}")))?;
    crate::extensions::sync_mcp(engine).await;
    Ok(plugins_list(engine))
}

// ------------------------------------------------------------------ personal assistant

fn io_bad(e: std::io::Error) -> EngineError {
    bad(e.to_string())
}

pub fn assistant_state(engine: &Engine) -> AssistantState {
    crate::assistant::state(engine)
}

pub fn assistant_set_profile(engine: &Engine, p: AssistantProfile) -> EResult<AssistantState> {
    crate::assistant::set_profile(engine, p).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_task_upsert(engine: &Engine, p: AssistantTaskUpsertParams) -> EResult<AssistantState> {
    crate::assistant::task_upsert(engine, p, None).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_task_delete(engine: &Engine, p: IdParams) -> EResult<AssistantState> {
    crate::assistant::task_delete(engine, &p.id, None).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_reminder_upsert(engine: &Engine, p: AssistantReminderUpsertParams) -> EResult<AssistantState> {
    crate::assistant::reminder_upsert(engine, p, None).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_reminder_delete(engine: &Engine, p: IdParams) -> EResult<AssistantState> {
    crate::assistant::reminder_delete(engine, &p.id, None).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_memory_add(engine: &Engine, p: AssistantTextParams) -> EResult<AssistantState> {
    crate::assistant::remember(engine, &p.text, None).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_memory_delete(engine: &Engine, p: IdParams) -> EResult<AssistantState> {
    crate::assistant::memory_delete(engine, &p.id).map_err(io_bad)?;
    Ok(assistant_state(engine))
}

pub fn assistant_forget(engine: &Engine, p: AssistantTextParams) -> EResult<AssistantForgetResponse> {
    let removed = crate::assistant::forget(engine, &p.text, None).map_err(io_bad)?;
    Ok(AssistantForgetResponse { removed, state: assistant_state(engine) })
}

pub fn assistant_routine_upsert(engine: &Engine, p: AssistantRoutineUpsertParams) -> EResult<AssistantState> {
    crate::assistant::routine_upsert(engine, p, None).map_err(|e| bad(format!("{e:#}")))?;
    Ok(assistant_state(engine))
}

pub fn assistant_routine_delete(engine: &Engine, p: IdParams) -> EResult<AssistantState> {
    crate::assistant::routine_delete(engine, &p.id, None).map_err(|e| bad(format!("{e:#}")))?;
    Ok(assistant_state(engine))
}

pub fn assistant_activity_clear(engine: &Engine) -> AssistantState {
    crate::assistant::clear_activity(engine);
    assistant_state(engine)
}

pub fn plugins_catalog(engine: &Engine) -> PluginCatalogResponse {
    crate::plugins::catalog(engine)
}

pub async fn plugins_catalog_install(engine: &Engine, p: PluginCatalogInstallParams) -> EResult<PluginResponse> {
    let plugin =
        crate::plugins::install_from_catalog(engine, &p.marketplace, &p.id).await.map_err(|e| bad(format!("{e:#}")))?;
    crate::extensions::sync_mcp(engine).await;
    Ok(PluginResponse { plugin })
}

pub async fn plugins_marketplace_add(engine: &Engine, p: PluginMarketplaceAddParams) -> EResult<PluginCatalogResponse> {
    crate::plugins::marketplace_add(engine, &p.source).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(plugins_catalog(engine))
}

pub fn plugins_marketplace_remove(engine: &Engine, p: IdParams) -> EResult<PluginCatalogResponse> {
    crate::plugins::marketplace_remove(engine, &p.id).map_err(|e| bad(format!("{e:#}")))?;
    Ok(plugins_catalog(engine))
}

pub async fn plugins_marketplace_refresh(engine: &Engine, p: IdParams) -> EResult<PluginCatalogResponse> {
    crate::plugins::marketplace_refresh(engine, &p.id).await.map_err(|e| bad(format!("{e:#}")))?;
    Ok(plugins_catalog(engine))
}

pub fn plugins_commands(engine: &Engine) -> PluginCommandsResponse {
    let commands = crate::plugins::commands(engine)
        .into_iter()
        .map(|(plugin, c)| PluginCommandInfo {
            plugin,
            name: c.name,
            description: c.description,
            argument_hint: c.argument_hint,
        })
        .collect();
    PluginCommandsResponse { commands }
}

pub fn hooks_list(engine: &Engine, p: HooksListParams) -> HooksListResponse {
    let root = p.cwd.as_ref().map(PathBuf::from);
    HooksListResponse { hooks: crate::hooks_rt::registry(engine, root.as_deref()).list() }
}

pub fn hooks_trust(engine: &Engine, p: HookTrustParams) -> EResult<HooksListResponse> {
    let mut reg = crate::hooks_rt::registry(engine, None);
    // project hooks need the project root to be found: search all known projects
    if !reg.list().iter().any(|h| h.id == p.id) {
        if let Ok(projects) = engine.store.projects() {
            for pr in projects {
                let r = crate::hooks_rt::registry(engine, Some(Path::new(pr.primary_folder())));
                if r.list().iter().any(|h| h.id == p.id) {
                    reg = r;
                    break;
                }
            }
        }
    }
    reg.set_trust(&p.id, &p.hash, p.trusted).map_err(|e| bad(e.to_string()))?;
    Ok(HooksListResponse { hooks: reg.list() })
}

// ============================================================ automations

fn astore(engine: &Engine) -> EResult<odex_automations::AutomationStore> {
    crate::background::automations(engine).map_err(EngineError::from)
}

pub fn automation_list(engine: &Engine) -> EResult<AutomationListResponse> {
    Ok(AutomationListResponse { automations: astore(engine)?.list() })
}

pub fn automation_upsert(engine: &Engine, p: AutomationUpsertParams) -> EResult<AutomationResponse> {
    odex_automations::parse_schedule(&p.automation.schedule).map_err(bad)?;
    Ok(AutomationResponse { automation: astore(engine)?.upsert(p.automation).map_err(|e| bad(e.to_string()))? })
}

pub fn automation_delete(engine: &Engine, p: IdParams) -> EResult<EmptyResponse> {
    astore(engine)?.delete(&p.id).map_err(|e| bad(e.to_string()))?;
    Ok(EmptyResponse {})
}

pub fn automation_run_now(engine: &Engine, p: IdParams) -> EResult<EmptyResponse> {
    let store = astore(engine)?;
    let a = store.get(&p.id).ok_or_else(|| bad("automation not found"))?;
    // a manual run counts as the latest run (next_run_at stays the next future slot)
    let _ = store.mark_started(&p.id, &jiff::ZonedDateTime::now());
    let e2 = engine.clone();
    tokio::spawn(async move { crate::background::run_automation(&e2, a).await });
    Ok(EmptyResponse {})
}

pub fn automation_runs(engine: &Engine, p: AutomationRunsParams) -> EResult<AutomationRunsResponse> {
    let s = astore(engine)?;
    Ok(AutomationRunsResponse {
        runs: s.runs(p.automation_id.as_deref(), p.unread_only, p.include_archived, p.limit.unwrap_or(200) as usize),
        unread_count: s.unread_count(),
    })
}

pub fn automation_mark_read(engine: &Engine, p: IdsParams) -> EResult<EmptyResponse> {
    astore(engine)?.mark_read(&p.ids).map_err(|e| bad(e.to_string()))?;
    Ok(EmptyResponse {})
}

pub fn automation_archive(engine: &Engine, p: IdsParams) -> EResult<EmptyResponse> {
    astore(engine)?.archive_runs(&p.ids).map_err(|e| bad(e.to_string()))?;
    Ok(EmptyResponse {})
}

pub fn automation_validate(p: ScheduleValidateParams) -> ScheduleValidateResponse {
    odex_automations::validate(&p.schedule, &jiff::ZonedDateTime::now())
}

// ================================================================= memories

pub fn memory_list(engine: &Engine, p: MemoryListParams) -> MemoryListResponse {
    let store = odex_memories::MemoryStore::new(engine.home.memories_dir());
    let mut memories = match &p.project_path {
        Some(pp) => store.list(Some(Path::new(pp)), p.status.as_deref()),
        None => store.all(),
    };
    if let Some(st) = &p.status {
        memories.retain(|m| &m.status == st);
    }
    MemoryListResponse { memories }
}

pub fn memory_upsert(engine: &Engine, p: MemoryUpsertParams) -> EResult<MemoryResponse> {
    let store = odex_memories::MemoryStore::new(engine.home.memories_dir());
    Ok(MemoryResponse { memory: store.upsert(p.memory).map_err(|e| bad(e.to_string()))? })
}

pub fn memory_delete(engine: &Engine, p: IdParams) -> EResult<EmptyResponse> {
    let store = odex_memories::MemoryStore::new(engine.home.memories_dir());
    store.delete(&p.id).map_err(|e| bad(e.to_string()))?;
    Ok(EmptyResponse {})
}

pub async fn memory_propose(engine: &Engine, p: ThreadIdParams) -> EResult<MemoryListResponse> {
    let rt = engine.thread(&p.thread_id)?;
    Ok(MemoryListResponse {
        memories: crate::background::propose_memories(engine, &rt).await.map_err(EngineError::from)?,
    })
}

pub fn usage_stats(engine: &Engine, p: UsageStatsParams) -> EResult<UsageStats> {
    engine.store.usage(p.since.as_deref()).map_err(EngineError::from)
}

// ============================================================= computer use

pub fn computer_status(engine: &Engine) -> ComputerUseStatus {
    let s = engine.user_settings();
    let mut st = odex_computer_use::status(s.computer_use.enabled, &s.computer_use.allowed_apps);
    st.odive_full_access = s.computer_use.odive_full_access;
    st.killed = engine.kill_switch.load(std::sync::atomic::Ordering::SeqCst);
    st
}

pub async fn computer_windows(engine: &Engine) -> EResult<WindowListResponse> {
    let allowed = engine.user_settings().computer_use.allowed_apps;
    let w = tokio::task::spawn_blocking(move || odex_computer_use::list_windows(&allowed))
        .await
        .map_err(|e| bad(e.to_string()))?;
    Ok(WindowListResponse { windows: w.map_err(|e| bad(e.to_string()))? })
}

pub fn kill_switch(engine: &Engine, p: KillSwitchParams) -> ComputerUseStatus {
    engine.kill_switch.store(p.engaged, std::sync::atomic::Ordering::SeqCst);
    if p.engaged {
        odex_computer_use::kill_switch::engage();
        // stop every running turn that is using computer or browser tools
        for rt in engine.threads.lock().unwrap().values() {
            if rt.is_running() {
                turn::interrupt(rt);
            }
        }
    } else {
        odex_computer_use::kill_switch::release();
    }
    computer_status(engine)
}

pub async fn appshot(p: AppshotParams) -> EResult<AppshotResponse> {
    let handle = p.handle.as_deref().and_then(|h| h.parse::<isize>().ok());
    let shot = tokio::task::spawn_blocking(move || odex_computer_use::appshot(handle, p.include_ui_tree, 1600))
        .await
        .map_err(|e| bad(e.to_string()))?;
    Ok(AppshotResponse { appshot: shot.map_err(|e| bad(e.to_string()))? })
}

pub fn sandbox_status(engine: &Engine) -> SandboxStatus {
    let s = engine.user_settings();
    odex_sandbox::status(
        odex_sandbox::Backend::parse(&s.sandbox.windows_backend).unwrap_or_default(),
        "workspace-write",
    )
}

pub fn exec_sessions(engine: &Engine) -> ExecSessionsResponse {
    ExecSessionsResponse { sessions: engine.sessions.list(None) }
}

pub async fn exec_kill(engine: &Engine, p: IdParams) -> EResult<EmptyResponse> {
    if !engine.sessions.kill(&p.id).await {
        return Err(bad("no such session"));
    }
    Ok(EmptyResponse {})
}
