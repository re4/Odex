//! Desktop assistance never needs a real screen for these tests.
mod common;

use common::*;
use odex_core::{api, turn};
use odex_mock_vllm::MockReply;
use odex_protocol::*;
use serde_json::json;
use std::time::Duration;

async fn odive(h: &Harness) -> Thread {
    api::thread_start(&h.engine, ThreadStartParams { kind: Some(ThreadKind::Odive), ..Default::default() })
        .await
        .unwrap()
        .thread
}

#[tokio::test]
async fn full_access_defaults_to_desktop_tools_and_never_flows_to_a_coding_fork() {
    let h = harness(32768, "[computer_use]\nenabled = true").await;
    assert!(api::computer_status(&h.engine).odive_full_access);
    assert!(h.engine.user_settings().computer_use.require_approval);
    let t = odive(&h).await;
    assert_eq!(t.permission_mode, PermissionMode::FullAccess);
    h.server.push_all([MockReply::text("Ready.")]);
    h.run(&t.id, "Help me in this app").await;
    let requests = h.server.requests();
    assert_eq!(
        requests[0].tool_names(),
        ["screenshot", "ui_tree", "ui_action", "mouse", "keyboard", "window", "wait", "point"]
    );
    let fork =
        api::thread_fork(&h.engine, ThreadForkParams { thread_id: t.id, ..Default::default() }).await.unwrap().thread;
    let chat = api::thread_start(&h.engine, ThreadStartParams::default()).await.unwrap().thread;
    assert_eq!(chat.permission_mode, PermissionMode::Auto);
    assert_eq!(fork.kind, ThreadKind::Normal);
    assert_eq!(fork.permission_mode, chat.permission_mode);
}

#[tokio::test]
async fn odive_keeps_an_explicit_model_separate_from_the_main_default() {
    let h = harness(32768, "[computer_use]\nenabled = true").await;
    let mut t = odive(&h).await;
    let default = h.engine.main_model(&t).unwrap().model.key;
    t.model = Some("removed-provider:missing-model".into());
    assert!(h.engine.main_model(&t).is_err());
    t.kind = ThreadKind::Normal;
    assert_eq!(h.engine.main_model(&t).unwrap().model.key, default);
    t.kind = ThreadKind::Odive;
    t.model = None;
    assert_eq!(h.engine.main_model(&t).unwrap().model.key, default);
}

#[tokio::test]
async fn odive_can_start_with_approvals_instead() {
    let h = harness(32768, "[computer_use]\nenabled = true\nodive_full_access = false").await;
    assert!(!api::computer_status(&h.engine).odive_full_access);
    assert_eq!(odive(&h).await.permission_mode, PermissionMode::ReadOnly);
}

#[tokio::test]
async fn disabled_and_stopped_sessions_cannot_send() {
    let h = harness(32768, "").await;
    let t = odive(&h).await;
    let params = TurnStartParams { thread_id: t.id, input: vec![UserInput::text("Help")], ..Default::default() };
    assert!(turn::start_turn(&h.engine, params.clone()).await.is_err());
    assert!(h.server.requests().is_empty());
    let h = harness(32768, "[computer_use]\nenabled = true").await;
    let t = odive(&h).await;
    h.engine.kill_switch.store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(turn::start_turn(&h.engine, TurnStartParams { thread_id: t.id, ..params }).await.is_err());
    assert!(h.server.requests().is_empty());
}

#[tokio::test]
async fn guide_restricts_the_tools_and_act_stays_on_the_desktop() {
    let h = harness(32768, "[computer_use]\nenabled = true\n[browser]\nenabled = true").await;
    let t = api::thread_start(
        &h.engine,
        ThreadStartParams {
            kind: Some(ThreadKind::Odive),
            permission_mode: Some(PermissionMode::ReadOnly),
            ..Default::default()
        },
    )
    .await
    .unwrap()
    .thread;
    assert_eq!(t.permission_mode, PermissionMode::ReadOnly);
    h.server.push_all([
        MockReply::tool("window", json!({"op":"launch", "app":"invalid"})),
        MockReply::tool("screenshot", json!({"target":"screen", "window":"1"})),
        MockReply::tool("point", json!({"x":30,"y":50,"label":"Help"})),
        MockReply::text("Choose Help."),
    ]);
    assert_eq!(h.run(&t.id, "Where is Help?").await.status, TurnStatus::Completed);
    let requests = h.server.requests();
    let first = &requests[0];
    assert_eq!(first.tool_names(), ["screenshot", "ui_tree", "window", "wait", "point"]);
    assert!(first
        .messages()
        .iter()
        .any(|m| m["role"] == "system" && odex_mock_vllm::RecordedRequest::message_text(m).contains("Guide mode")));
    let last = requests.last().unwrap().messages();
    let results: Vec<_> =
        last.iter().filter(|m| m["role"] == "tool").map(odex_mock_vllm::RecordedRequest::message_text).collect();
    assert_eq!(results.len(), 3);
    assert!(
        results[0].contains("Error") && results[1].contains("Error") && results[2].contains("screenshot first"),
        "{results:?}"
    );
    api::thread_update(
        &h.engine,
        ThreadUpdateParams {
            thread_id: t.id.clone(),
            permission_mode: Some(PermissionMode::Auto),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    h.server.push_all([MockReply::text("What should I click?")]);
    h.run(&t.id, "Can you do it?").await;
    assert_eq!(
        h.server.requests().last().unwrap().tool_names(),
        ["screenshot", "ui_tree", "ui_action", "mouse", "keyboard", "window", "wait", "point"]
    );
}

#[tokio::test]
async fn steering_replaces_the_in_flight_prediction() {
    let h = harness_with(
        odex_mock_vllm::MockConfig { chunk_delay: Duration::from_millis(45), ..Default::default() },
        "[computer_use]\nenabled = true",
    )
    .await;
    let t = odive(&h).await;
    h.server.push_all([MockReply::text("obsolete ".repeat(100)), MockReply::text("Updated guidance")]);
    let send = |msg: &str| {
        turn::start_turn(
            &h.engine,
            TurnStartParams {
                thread_id: t.id.clone(),
                input: vec![UserInput::text(msg)],
                if_busy: Some("steer".into()),
                ..Default::default()
            },
        )
    };
    let id = send("First request").await.unwrap().turn.unwrap().id;
    tokio::time::timeout(Duration::from_secs(5), async {
        while h.sink.count("item/delta") == 0 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(send("Actually, just explain").await.unwrap().steered);
    let finished = h.wait(&t.id, &id, Duration::from_secs(8)).await;
    assert_eq!(finished.status, TurnStatus::Completed);
    assert!(finished.items.iter().any(|i| matches!(i, ThreadItem::UserMessage { steer: true, .. })));
    assert!(finished
        .items
        .iter()
        .any(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text == "Updated guidance")));
    assert!(!finished
        .items
        .iter()
        .any(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text.contains("obsolete"))));
    assert_eq!(h.engine.main_model(&t).unwrap().client.stats.in_flight.load(std::sync::atomic::Ordering::Relaxed), 0);
}

#[tokio::test]
async fn steering_interrupts_a_pending_tool_without_stopping_the_turn() {
    let h = harness(32768, "[computer_use]\nenabled = true").await;
    let t = odive(&h).await;
    h.server.push_all([MockReply::tool("wait", json!({"ms":30000})), MockReply::text("New instructions")]);
    let params = TurnStartParams {
        thread_id: t.id.clone(),
        input: vec![UserInput::text("Wait for thirty seconds")],
        if_busy: Some("steer".into()),
        ..Default::default()
    };
    let id = turn::start_turn(&h.engine, params.clone()).await.unwrap().turn.unwrap().id;
    let rt = h.engine.thread(&t.id).unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while !rt.ctx.lock().await.entries.iter().any(|entry| !entry.msg.tool_calls.is_empty()) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    let updated = TurnStartParams { input: vec![UserInput::text("Skip the wait")], ..params };
    assert!(turn::start_turn(&h.engine, updated).await.unwrap().steered);
    assert_eq!(h.wait(&t.id, &id, Duration::from_secs(5)).await.status, TurnStatus::Completed);
    assert!(h.server.requests().last().unwrap().messages().iter().any(|m| {
        m["role"] == "tool" && odex_mock_vllm::RecordedRequest::message_text(m).contains("Wait interrupted")
    }));
}
