//! Parity tests: goal pause / resume / edit and model downgrade warnings.

mod common;

use std::time::Duration;

use common::*;
use odex_core::api;
use odex_mock_vllm::MockReply;
use odex_protocol::*;

async fn idle(h: &Harness, thread_id: &str) {
    let rt = h.engine.thread(thread_id).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while rt.is_running() {
        assert!(std::time::Instant::now() < deadline, "turn did not stop");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn running(h: &Harness, thread_id: &str) {
    let rt = h.engine.thread(thread_id).unwrap();
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    while !rt.is_running() {
        assert!(std::time::Instant::now() < deadline, "turn did not start");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}

fn goal(h: &Harness, thread_id: &str) -> Goal {
    h.engine.thread(thread_id).unwrap().thread().goal.unwrap()
}

/// The goal once its status is `status` (goal bookkeeping runs just after the turn ends).
async fn goal_settles(h: &Harness, thread_id: &str, status: &str) -> Goal {
    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    loop {
        let g = goal(h, thread_id);
        if g.status == status && !h.engine.thread(thread_id).unwrap().is_running() {
            return g;
        }
        assert!(std::time::Instant::now() < deadline, "goal stayed {}", g.status);
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test]
async fn goal_pause_edit_resume() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::Stall { ms: 20_000 });
    api::goal_set(
        &h.engine,
        GoalSetParams {
            thread_id: id.clone(),
            objective: "Ship the parser".into(),
            persistent: None,
            swarm_workers: None,
            time_budget_secs: Some(1800),
            token_budget: Some(200_000),
            edit: None,
        },
    )
    .await
    .unwrap();
    running(&h, &id).await;
    assert_eq!(goal(&h, &id).status, "active");

    // pause stops the turn and keeps the goal
    let t = api::goal_pause(&h.engine, ThreadIdParams { thread_id: id.clone() }).await.unwrap().thread;
    let g = t.goal.unwrap();
    assert_eq!(g.status, "paused");
    assert!(g.paused_at.is_some());
    idle(&h, &id).await;
    assert_eq!(goal(&h, &id).status, "paused", "an interrupted turn must not continue a paused goal");
    assert!(api::goal_pause(&h.engine, ThreadIdParams { thread_id: id.clone() }).await.is_err());

    // edit in place: progress and status kept, nothing starts while paused
    let started = goal(&h, &id).started_at;
    api::goal_set(
        &h.engine,
        GoalSetParams {
            thread_id: id.clone(),
            objective: "Ship the parser v2".into(),
            time_budget_secs: Some(3600),
            persistent: None,
            swarm_workers: None,
            token_budget: None,
            edit: Some(true),
        },
    )
    .await
    .unwrap();
    let g = goal(&h, &id);
    assert_eq!((g.objective.as_str(), g.status.as_str()), ("Ship the parser v2", "paused"));
    assert_eq!((g.time_budget_secs, g.token_budget, g.started_at), (Some(3600), None, started));
    assert!(!h.engine.thread(&id).unwrap().is_running());

    // resume continues pursuing it (paused time does not count)
    tokio::time::sleep(Duration::from_millis(30)).await;
    h.server.push(MockReply::text("Shipped.\n\nGOAL: DONE"));
    api::goal_resume(&h.engine, ThreadIdParams { thread_id: id.clone() }).await.unwrap();
    let g = goal_settles(&h, &id, "done").await;
    assert!(g.paused_at.is_none());
    assert!(g.started_at > started, "paused time is excluded from the time budget");
    let last = h.server.last_request().unwrap();
    assert!(last.body.to_string().contains("Resume working toward the goal: Ship the parser v2"));

    // editing a finished goal reopens it and continues
    h.server.push(MockReply::text("Still done.\n\nGOAL: DONE"));
    api::goal_set(
        &h.engine,
        GoalSetParams {
            thread_id: id.clone(),
            objective: "Ship the parser v2".into(),
            time_budget_secs: None,
            persistent: None,
            swarm_workers: None,
            token_budget: Some(500_000),
            edit: Some(true),
        },
    )
    .await
    .unwrap();
    assert_eq!(goal(&h, &id).status, "active");
    let g = goal_settles(&h, &id, "done").await;
    assert_eq!(g.token_budget, Some(500_000));
    assert!(api::goal_resume(&h.engine, ThreadIdParams { thread_id: id.clone() }).await.is_err());
}

#[tokio::test]
async fn persistent_goals_checkpoint_and_resume_only_in_their_own_thread() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::Auto).await;
    let sibling = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text(
        "A literal GOAL: DONE in an example is not a status.\nCHECKPOINT: Jump verified, add landing.\nGOAL: CONTINUE",
    ));
    h.server.push(MockReply::text("GOAL: BLOCKED: Choose the next level."));
    api::goal_set(
        &h.engine,
        GoalSetParams {
            thread_id: id.clone(),
            objective: "Build the platformer".into(),
            persistent: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let g = goal_settles(&h, &id, "blocked").await;
    assert_eq!(g.turns, 2);
    assert_eq!(g.checkpoints, ["Jump verified, add landing."]);
    assert!(h.server.last_request().unwrap().body.to_string().contains("Recent progress, oldest first"));
    assert!(h.engine.thread(&sibling).unwrap().thread().goal.is_none());

    // Simulate an interrupted app session. Cold loading must leave the saved
    // goal available to resume without scheduling a model request.
    let rt = h.engine.thread(&id).unwrap();
    h.engine.update_thread(&rt, |t| {
        let goal = t.goal.as_mut().unwrap();
        goal.status = "active".into();
        goal.paused_at = None;
    });
    h.engine.threads.lock().unwrap().remove(&id);
    let rt = h.engine.thread(&id).unwrap();
    let restored = rt.thread().goal.unwrap();
    assert_eq!(restored.status, "paused");
    assert!(restored.paused_at.is_some());
    assert_eq!(restored.checkpoints, g.checkpoints);
    assert!(!rt.is_running());
    h.server.push(MockReply::text("CHECKPOINT: Landing verified.\nGOAL: DONE"));
    api::goal_resume(&h.engine, ThreadIdParams { thread_id: id.clone() }).await.unwrap();
    let done = goal_settles(&h, &id, "done").await;
    assert_eq!(done.checkpoints, ["Jump verified, add landing.", "Landing verified."]);
    assert_eq!(done.turns, 3);
}

#[tokio::test]
async fn persistent_swarm_restarts_each_milestone_with_a_shared_budget() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::FullAccess).await;
    let params = GoalSetParams {
        thread_id: id.clone(),
        objective: "Build the game".into(),
        persistent: Some(true),
        swarm_workers: Some(2),
        ..Default::default()
    };
    for n in [1, 9] {
        assert!(api::goal_set(&h.engine, GoalSetParams { swarm_workers: Some(n), ..params.clone() }).await.is_err());
    }
    for step in ["CHECKPOINT: Built the level.\nGOAL: CONTINUE", "CHECKPOINT: Played it.\nGOAL: DONE"] {
        h.server.push(MockReply::text("Checked the map."));
        h.server.push(MockReply::text("Checked the controls."));
        h.server.push(MockReply::text(step));
    }
    api::goal_set(&h.engine, params).await.unwrap();
    let done = goal_settles(&h, &id, "done").await;
    assert_eq!(done.turns, 2);
    assert_eq!(done.checkpoints, ["Built the level.", "Played it."]);
    let board = odex_core::swarm::read(&h.engine, ThreadIdParams { thread_id: id.clone() }).unwrap().board.unwrap();
    assert!(board.objective.contains("Built the level."));
    assert_eq!(board.jobs.len(), 2);
    let mut cost = 0;
    for job in board.jobs {
        let child = h.engine.thread(&job.thread_id.unwrap()).unwrap().thread();
        assert_eq!(child.parent_thread_id.as_deref(), Some(id.as_str()));
        assert_eq!(child.permission_mode, PermissionMode::ReadOnly);
        assert!(child.goal.is_none());
        cost += child.usage.total_tokens;
    }
    assert!(cost > 0 && done.tokens_used > cost);
    assert_eq!(done.tokens_used, h.engine.thread(&id).unwrap().thread().usage.total_tokens);
}

#[tokio::test]
async fn persistent_goal_stops_on_duplicate_progress_and_budget_exhaustion() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::Auto).await;
    for _ in 0..2 {
        h.server.push(MockReply::text("CHECKPOINT: Only planned the map.\nGOAL: CONTINUE"));
    }
    let params = GoalSetParams {
        thread_id: id.clone(),
        objective: "Build the map".into(),
        persistent: Some(true),
        ..Default::default()
    };
    api::goal_set(&h.engine, params.clone()).await.unwrap();
    let stopped = goal_settles(&h, &id, "blocked").await;
    assert_eq!(stopped.turns, 2);
    assert_eq!(stopped.checkpoints.len(), 1);
    h.server.push(MockReply::text("CHECKPOINT: Created the first area.\nGOAL: CONTINUE"));
    api::goal_set(&h.engine, GoalSetParams { token_budget: Some(1), ..params }).await.unwrap();
    let limited = goal_settles(&h, &id, "budgetExhausted").await;
    assert_eq!(limited.turns, 1);
    assert!(limited.tokens_used >= 1);
}

#[tokio::test]
async fn deleting_a_running_chat_does_not_recreate_it_on_late_completion() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::Auto).await;
    let other = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::Stall { ms: 20_000 });
    api::goal_set(
        &h.engine,
        GoalSetParams {
            thread_id: id.clone(),
            objective: "Long task".into(),
            persistent: Some(true),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    let rt = h.engine.thread(&id).unwrap();
    api::thread_delete(&h.engine, ThreadIdParams { thread_id: id.clone() }).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), async {
        while rt.is_running() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    h.engine.update_thread(&rt, |t| t.name = Some("Late title".into()));
    assert!(h.engine.store.get_thread(&id).unwrap().is_none());
    assert!(h.engine.store.get_thread(&other).unwrap().is_some());
}

#[tokio::test]
async fn concurrent_cold_resumes_share_one_runtime() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::Auto).await;
    h.engine.threads.lock().unwrap().remove(&id);
    let barrier = std::sync::Barrier::new(8);
    std::thread::scope(|s| {
        let readers: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    barrier.wait();
                    h.engine.thread(&id).unwrap()
                })
            })
            .collect();
        for reader in readers {
            let rt = reader.join().unwrap();
            assert!(std::sync::Arc::ptr_eq(&rt, &h.engine.thread(&id).unwrap()));
        }
    });
}

#[tokio::test]
async fn model_warnings_window_shrink_and_unserved_model() {
    let h = harness(32768, "").await;
    let id = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("Hi."));
    h.run(&id, "hello").await;
    let t = h.engine.thread(&id).unwrap().thread();
    let used = t.last_model.expect("the turn records its model");
    assert_eq!((used.model_id.as_str(), used.context_window), ("mock-coder", 32768));
    assert!(t.model_warning.is_none());

    // the endpoint restarts with a smaller max_model_len
    h.server.set_max_model_len(16384);
    h.engine.registry.refresh().await;
    odex_core::model_watch::check_all(&h.engine);
    let w = h.engine.thread(&id).unwrap().thread().model_warning.expect("window shrink is detected");
    assert_eq!(w.code, "windowShrank");
    assert_eq!((w.previous_window, w.window), (Some(32768), Some(16384)));

    // the next turn notes it in the transcript and moves on
    h.server.push(MockReply::text("Ok."));
    h.run(&id, "go on").await;
    assert!(h.sink.items().iter().any(
        |i| matches!(i, ThreadItem::Notice { code: Some(c), message, .. } if c == "modelWarning" && message.contains("16K"))
    ));
    let t = h.engine.thread(&id).unwrap().thread();
    assert!(t.model_warning.is_none());
    assert_eq!(t.last_model.unwrap().context_window, 16384);

    // a model the endpoint does not serve: the same-family alternative is named
    let t = api::thread_update(
        &h.engine,
        ThreadUpdateParams { thread_id: id.clone(), model: Some("mock:mock-coder-xl".into()), ..Default::default() },
    )
    .await
    .unwrap()
    .thread;
    let w = t.model_warning.expect("unserved model is detected");
    assert_eq!(w.code, "notServed");
    assert_eq!(w.served_model.as_deref(), Some("mock-coder"));
    assert!(w.message.contains("same family"));

    // switching back clears it
    let t = api::thread_update(
        &h.engine,
        ThreadUpdateParams { thread_id: id.clone(), model: Some("mock:mock-coder".into()), ..Default::default() },
    )
    .await
    .unwrap()
    .thread;
    assert!(t.model_warning.is_none());
}
