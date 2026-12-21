//! End-to-end engine tests against the mock vLLM server.

mod common;

use common::*;
use odex_mock_vllm::{MockCall, MockReply, RecordedRequest};
use odex_protocol::*;
use serde_json::json;

#[tokio::test]
async fn text_turn_streams_and_persists() {
    let h = harness(32768, "").await;
    h.server.push(MockReply::text("Hello! I can help with that."));
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "hi there").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    assert!(h.sink.count(notification::ITEM_DELTA) > 1, "streamed deltas");
    let items = h.sink.items();
    assert!(items.iter().any(|i| matches!(i, ThreadItem::UserMessage { .. })));
    assert!(items
        .iter()
        .any(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text.contains("help with that"))));
    // persisted: reload the thread from its rollout in a fresh engine
    let read = odex_core::api::thread_read(&h.engine, ThreadIdParams { thread_id: tid.clone() }).await.unwrap();
    assert_eq!(read.turns.len(), 1);
    assert!(read.turns[0].items.len() >= 2);
    let e2 = odex_core::Engine::new(odex_core::EngineOptions {
        home: odex_config::OdexHome::at(h.home.path()),
        profile: None,
    })
    .unwrap();
    let read2 = odex_core::api::thread_read(&e2, ThreadIdParams { thread_id: tid }).await.unwrap();
    assert_eq!(read2.turns.len(), 1);
    assert_eq!(read2.turns[0].items.len(), read.turns[0].items.len());
    let usage = h.engine.store.usage(None).unwrap();
    assert!(usage.totals.input_tokens > 0);
}

fn set_config(h: &Harness, key: &str, value: serde_json::Value) -> ConfigReadResponse {
    odex_core::api::config_write(
        &h.engine,
        ConfigWriteParams { edits: vec![ConfigEdit { key_path: key.into(), value }], project_path: None },
    )
    .unwrap()
}

#[tokio::test]
async fn system_prompt_setting_replaces_the_base_prompt() {
    use odex_core::prompt::{BASE_PROMPT, BASE_PROMPT_COMPACT};
    let h = harness(32768, "").await;
    h.server.push_all([MockReply::text("one"), MockReply::text("two"), MockReply::text("three")]);
    let tid = h.thread(PermissionMode::Auto).await;
    h.run(&tid, "hi").await;
    let sys = h.server.last_request().unwrap().system_text();
    assert!(sys.starts_with(BASE_PROMPT), "the built-in prompt is the default: {sys}");

    // the override applies to the next turn of a running thread, and only replaces the base
    let custom = "You are Marvin, a terse pair programmer.\n\n# Rules\n- Answer in one line.";
    set_config(&h, "custom_instructions", json!("Use tabs."));
    let cfg = set_config(&h, "system_prompt", json!(format!("\n{custom}\n\n")));
    assert_eq!(cfg.default_system_prompt, BASE_PROMPT, "the UI can show what is being replaced");
    assert_eq!(cfg.effective.system_prompt.as_deref().map(str::trim), Some(custom));
    let on_disk = std::fs::read_to_string(h.home.path().join("config.toml")).unwrap();
    assert!(on_disk.contains("# Rules\n- Answer in one line."), "written as a multi-line string: {on_disk}");
    h.run(&tid, "again").await;
    let sys = h.server.last_request().unwrap().system_text();
    assert!(sys.starts_with(&format!("{custom}\n\n")), "{sys}");
    assert!(!sys.contains("You are Odex"), "{sys}");
    assert!(sys.contains("# Environment") && sys.contains("# User instructions\nUse tabs."), "{sys}");

    // the assistant keeps its own instructions
    let assistant = odex_core::api::thread_start(
        &h.engine,
        ThreadStartParams { kind: Some(ThreadKind::Assistant), ..Default::default() },
    )
    .await
    .unwrap()
    .thread;
    let parts = h.engine.system_parts(&assistant, &h.engine.thread_settings(&assistant), TurnMode::Default);
    assert!(parts.base.contains("a personal assistant") && !parts.base.contains("Marvin"), "{}", parts.base);

    // removing the key brings the built-in prompt back
    let cfg = set_config(&h, "system_prompt", serde_json::Value::Null);
    assert_eq!(cfg.user.system_prompt, None);
    h.run(&tid, "third").await;
    assert!(h.server.last_request().unwrap().system_text().starts_with(BASE_PROMPT));

    // small windows: the compact prompt by default, the override when one is set
    let small = harness(8192, "").await;
    let tid = small.thread(PermissionMode::Auto).await;
    let t = small.engine.thread(&tid).unwrap().thread();
    let base = |h: &Harness| h.engine.system_parts(&t, &h.engine.thread_settings(&t), TurnMode::Default).base;
    assert_eq!(base(&small), BASE_PROMPT_COMPACT);
    set_config(&small, "system_prompt", json!(custom));
    assert_eq!(base(&small), custom);
}

#[tokio::test]
async fn tool_loop_writes_file_and_reads_it_back() {
    let h = harness(32768, "").await;
    h.server.push_all([
        MockReply::tool("write_file", json!({"path": "hello.txt", "content": "hi from odex\n"})),
        MockReply::tool("read_file", json!({"path": "hello.txt"})),
        MockReply::text("Created hello.txt."),
    ]);
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "create hello.txt").await;
    assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
    assert_eq!(std::fs::read_to_string(h.work.path().join("hello.txt")).unwrap(), "hi from odex\n");
    let items = h.sink.items();
    assert!(items.iter().any(|i| matches!(i, ThreadItem::FileChange { status: ItemStatus::Completed, .. })));
    // the read result reached the model
    let reqs = h.server.requests();
    let last = reqs.last().unwrap();
    assert!(last.all_text().contains("hi from odex"));
    // tool results carry the call ids
    let msgs = last.messages();
    assert!(msgs.iter().any(|m| m["role"] == "tool" && m["tool_call_id"].is_string()));
}

#[tokio::test]
async fn shell_runs_in_sandbox_and_streams_output() {
    let h = harness(32768, "").await;
    let cmd = if cfg!(windows) { "Write-Output 'sandboxed hello'" } else { "echo sandboxed hello" };
    h.server.push_all([MockReply::tool("shell", json!({"command": cmd})), MockReply::text("done")]);
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "say hello").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    let item = h.sink.items().into_iter().find_map(|i| match i {
        ThreadItem::CommandExecution { output, exit_code, sandboxed, .. } => Some((output, exit_code, sandboxed)),
        _ => None,
    });
    let (output, code, sandboxed) = item.expect("command item");
    assert!(output.contains("sandboxed hello"), "{output}");
    assert_eq!(code, Some(0));
    assert!(sandboxed);
    assert!(h.sink.approvals.lock().unwrap().is_empty(), "no approval needed for a sandboxed command");
}

#[tokio::test]
async fn project_tasks_show_actual_command_and_respect_denial() {
    let h = harness(32768, "").await;
    std::fs::write(h.work.path().join("package.json"), r#"{"packageManager":"pnpm@10.1.0"}"#).unwrap();
    *h.sink.decide.lock().unwrap() = Box::new(|_| ApprovalDecision::Deny { feedback: Some("skip this".into()) });
    h.server.push_all([
        MockReply::tool("run_task", json!({"task":"test","args":["a b"],"escalated":true,"justification":"test"})),
        MockReply::text("ok"),
    ]);
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "test").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    let approvals = h.sink.approvals.lock().unwrap();
    assert_eq!(approvals.len(), 1);
    assert!(matches!(&approvals[0].approval, ApprovalKind::Exec { command, .. } if command == "pnpm run test 'a b'"));
    let req = h.server.last_request().unwrap();
    assert!(req.all_text().contains("skip this"));
    assert!(req.all_text().contains("pnpm@10.1.0"));
    assert!(h
        .sink
        .items()
        .iter()
        .any(|item| matches!(item, ThreadItem::CommandExecution { status: ItemStatus::Declined, .. })));
}

#[tokio::test]
async fn project_tools_checks_sandbox_without_running_scripts() {
    let h = harness(32768, "").await;
    std::fs::write(h.work.path().join("uv.lock"), "").unwrap();
    std::fs::write(h.work.path().join(".python-version"), "3.13").unwrap();
    h.server.push_all([MockReply::tool("project_tools", json!({})), MockReply::text("ok")]);
    let tid = h.thread(PermissionMode::Auto).await;
    h.run(&tid, "inspect").await;
    let last = h.server.last_request().unwrap();
    let result = last.messages().iter().find(|m| m["role"] == "tool").unwrap()["content"].to_string();
    assert!(result.contains("Sandbox PATH") && result.contains("python@3.13") && result.contains("uv"), "{result}");
    assert!(h.sink.approvals.lock().unwrap().is_empty());
}

#[tokio::test]
async fn escalation_asks_and_deny_reaches_model() {
    let h = harness(32768, "").await;
    *h.sink.decide.lock().unwrap() = Box::new(|_| ApprovalDecision::Deny { feedback: Some("not now".into()) });
    h.server.push_all([
        MockReply::tool("shell", json!({"command": "echo hi", "escalated": true, "justification": "needs network"})),
        MockReply::text("ok, skipped"),
    ]);
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "do it").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    let approvals = h.sink.approvals.lock().unwrap();
    assert_eq!(approvals.len(), 1);
    assert!(matches!(&approvals[0].approval, ApprovalKind::Exec { reason, .. } if reason == "escalation"));
    let last = h.server.last_request().unwrap();
    assert!(last.all_text().contains("denied") && last.all_text().contains("not now"));
}

#[tokio::test]
async fn read_only_mode_asks_before_writes() {
    let h = harness(32768, "").await;
    *h.sink.decide.lock().unwrap() = Box::new(|_| ApprovalDecision::Approve);
    h.server
        .push_all([MockReply::tool("write_file", json!({"path": "a.txt", "content": "x"})), MockReply::text("done")]);
    let tid = h.thread(PermissionMode::ReadOnly).await;
    h.run(&tid, "write a").await;
    assert_eq!(h.sink.approvals.lock().unwrap().len(), 1);
    assert!(h.work.path().join("a.txt").exists());
}

#[tokio::test]
async fn forbidden_command_is_refused() {
    let h = harness(32768, "").await;
    let cmd = if cfg!(windows) { "Remove-Item -Recurse -Force C:\\" } else { "rm -rf /" };
    h.server.push_all([MockReply::tool("shell", json!({"command": cmd})), MockReply::text("ok")]);
    let tid = h.thread(PermissionMode::FullAccess).await;
    h.run(&tid, "clean up").await;
    let last = h.server.last_request().unwrap();
    assert!(last.all_text().contains("forbidden"), "{}", last.all_text());
}

#[tokio::test]
async fn invalid_args_get_precise_error_then_retry() {
    let h = harness(32768, "").await;
    h.server.push_all([
        MockReply::ToolCalls {
            calls: vec![MockCall {
                name: "read_file".into(),
                arguments: json!({}),
                raw_arguments: Some("{\"limit\": 5}".into()),
            }],
            text: None,
        },
        MockReply::text("sorry"),
    ]);
    let tid = h.thread(PermissionMode::Auto).await;
    h.run(&tid, "read").await;
    let last = h.server.last_request().unwrap();
    assert!(last.all_text().contains("`path` is required"));
}

#[tokio::test]
async fn fallback_parsed_tool_calls_execute() {
    let h = harness(32768, "").await;
    h.server.push_all([
        MockReply::ContentToolCall {
            content: "<tool_call>\n{\"name\": \"list_dir\", \"arguments\": {\"path\": \".\"}}\n</tool_call>".into(),
        },
        MockReply::text("listed"),
    ]);
    std::fs::write(h.work.path().join("marker.txt"), "x").unwrap();
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "list").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    assert!(h.server.last_request().unwrap().all_text().contains("marker.txt"));
}

/// Newer models' raw tool-call markup, arriving as text (a server without the matching
/// `--tool-call-parser`): the call runs, and none of the markup reaches the thread.
#[tokio::test]
async fn newer_models_raw_tool_calls_execute() {
    let cases = [
        ("inkling", "Listing it.<|message_model|><|content_invoke_tool_json|>{\"name\":\"list_dir\",\"args\":{\"path\":\".\"}}<|end_message|>", "<|"),
        ("gemma4", "Listing it.<|tool_call>call:list_dir{path:<|\"|>.<|\"|>}<tool_call|>", "<|"),
        ("deepseek_v4", "Listing it.<｜DSML｜tool_calls>\n<｜DSML｜invoke name=\"list_dir\">\n<｜DSML｜parameter name=\"path\" string=\"true\">.</｜DSML｜parameter>\n</｜DSML｜invoke>\n</｜DSML｜tool_calls>", "DSML"),
        ("minimax_m3", "Listing it.]<]minimax[>[<tool_call>]<]minimax[>[<invoke name=\"list_dir\">]<]minimax[>[<path>.]<]minimax[>[</path>]<]minimax[>[</invoke>]<]minimax[>[</tool_call>", "minimax"),
    ];
    for (format, content, markup) in cases {
        let h = harness(32768, "").await;
        h.server.push_all([MockReply::ContentToolCall { content: content.into() }, MockReply::text("listed")]);
        std::fs::write(h.work.path().join("marker.txt"), "x").unwrap();
        let tid = h.thread(PermissionMode::Auto).await;
        let turn = h.run(&tid, "list").await;
        assert_eq!(turn.status, TurnStatus::Completed, "{format}");
        assert!(h.server.last_request().unwrap().all_text().contains("marker.txt"), "{format}: the tool ran");
        let messages: Vec<String> = h
            .sink
            .items()
            .into_iter()
            .filter_map(|i| match i {
                ThreadItem::AgentMessage { text, .. } => Some(text),
                _ => None,
            })
            .collect();
        assert_eq!(messages, vec!["Listing it.", "listed"], "{format}: prose kept, markup gone");
        // nothing of the markup was streamed either
        let streamed: String = h
            .sink
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|(m, _)| m == notification::ITEM_DELTA)
            .filter_map(|(_, v)| v["delta"]["text"].as_str().map(String::from))
            .collect();
        assert!(!streamed.contains(markup), "{format}: streamed {streamed:?}");
    }
}

async fn thread_with_many_messages(h: &Harness) -> String {
    use odex_context::{EntryKind, HistoryEntry};
    use odex_llm::ChatMessage;
    let tid = h.thread(PermissionMode::Auto).await;
    let rt = h.engine.thread(&tid).unwrap();
    let mut ctx = rt.ctx.lock().await;
    for i in 0..267 {
        for (kind, msg) in [
            (EntryKind::User, ChatMessage::user(format!("request {i}"))),
            (EntryKind::Assistant, ChatMessage::assistant(format!("reply {i}"))),
        ] {
            ctx.push(HistoryEntry::new("old", i, kind, msg), &Default::default(), 2);
        }
    }
    *rt.original_task.lock().unwrap() = Some("request 0".into());
    tid
}

#[tokio::test]
async fn advertised_and_legacy_message_limits_recover_in_the_same_turn() {
    for advertised in [Some(128), None] {
        let h =
            harness_with(odex_mock_vllm::MockConfig { max_chat_messages: advertised, ..Default::default() }, "").await;
        let tid = thread_with_many_messages(&h).await;
        if advertised.is_none() {
            h.server.push(MockReply::Error {
                status: 400,
                body: "Provide between 1 and 512 chat messages.".into(),
                retry_after: None,
            });
        }
        h.server.push(MockReply::text("completed once"));
        let turn = h.run(&tid, "finish the task").await;
        assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
        let requests = h.server.requests();
        assert_eq!(requests.len(), if advertised.is_some() { 1 } else { 2 });
        if advertised.is_none() {
            assert_eq!(requests[0].messages().len(), 536);
        }
        let last = requests.last().unwrap();
        assert!(last.messages().len() <= advertised.unwrap_or(512) as usize);
        assert!(last.all_text().contains("request 0"));
        assert!(last.all_text().contains("reply 266"));
        assert_eq!(last.all_text().matches("finish the task").count(), 1);
        assert_eq!(last.messages().last().unwrap()["content"], "finish the task");
        assert!(!last.all_text().contains("Continue."));
        assert_eq!(h.sink.items().iter().filter(|i| matches!(i, ThreadItem::UserMessage { .. })).count(), 1);
        let rt = h.engine.thread(&tid).unwrap();
        assert_eq!(rt.ctx.lock().await.compactions.len(), 1);
        let follow = h.run(&tid, "what changed?").await;
        assert_eq!(follow.status, TurnStatus::Completed);
        assert!(h.server.last_request().unwrap().messages().len() <= advertised.unwrap_or(512) as usize);
    }
}

#[tokio::test]
async fn repeated_message_limit_error_preserves_the_original_history() {
    let h = harness(32768, "").await;
    let tid = thread_with_many_messages(&h).await;
    for limit in [512, 128] {
        h.server.push(MockReply::Error {
            status: 400,
            body: format!("Provide between 1 and {limit} chat messages."),
            retry_after: None,
        });
    }
    let turn = h.run(&tid, "try once").await;
    assert_eq!(turn.status, TurnStatus::Failed);
    assert_eq!(h.server.request_count(), 2);
    let rt = h.engine.thread(&tid).unwrap();
    let ctx = rt.ctx.lock().await;
    assert!(ctx.compactions.is_empty());
    assert_eq!(ctx.entries.len(), 535);
}

#[tokio::test]
async fn overflow_400_recovers_transparently() {
    // The server counts ~2x the tokens we estimate and the very first prompt is
    // too large: the first request gets an overflow 400, the engine calibrates,
    // runs the emergency path and retries without user involvement.
    let h = harness_cpt(6000, 1.2, "").await;
    h.server.set_policy(|_| MockReply::text("summary of the log"));
    let tid = h.thread(PermissionMode::Auto).await;
    let big = format!(
        "Here is a build log, summarize it:
{}",
        "error[E0432]: unresolved import in module foo::bar
"
        .repeat(120)
    );
    let turn = h.run(&tid, &big).await;
    assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
    let over = h.server.requests().iter().filter(|r| r.prompt_tokens + r.max_tokens().unwrap_or(0) > 6000).count();
    assert!(over >= 1, "expected the first estimate to be wrong");
    let ok_req = h.server.requests().iter().filter(|r| r.prompt_tokens + r.max_tokens().unwrap_or(0) <= 6000).count();
    assert!(ok_req >= 1);
    assert!(h
        .sink
        .items()
        .iter()
        .any(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text.contains("summary of the log"))));
    assert!(h
        .sink
        .items()
        .iter()
        .any(|i| matches!(i, ThreadItem::Notice { code: Some(c), .. } if c == "contextOverflow")));
}

#[tokio::test]
async fn steer_and_queue() {
    let h = harness(32768, "").await;
    h.server.set_policy(|r| {
        if r.last_text().contains("second") {
            MockReply::text("handled second")
        } else if r.tool_results_since_user() < 2 {
            MockReply::tool("list_dir", json!({}))
        } else {
            MockReply::text("first done")
        }
    });
    let tid = h.thread(PermissionMode::Auto).await;
    let r = odex_core::turn::start_turn(
        &h.engine,
        TurnStartParams { thread_id: tid.clone(), input: vec![UserInput::text("first")], ..Default::default() },
    )
    .await
    .unwrap();
    let q = odex_core::turn::start_turn(
        &h.engine,
        TurnStartParams { thread_id: tid.clone(), input: vec![UserInput::text("second")], ..Default::default() },
    )
    .await
    .unwrap();
    assert!(q.queued || q.turn.is_some());
    h.wait(&tid, &r.turn.unwrap().id, std::time::Duration::from_secs(30)).await;
    // the queued message runs next
    for _ in 0..200 {
        if h.sink.items().iter().any(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text == "handled second"))
        {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    panic!("queued message never ran");
}

#[tokio::test]
async fn interrupt_stops_turn() {
    let h = harness(32768, "").await;
    h.server.push(MockReply::Stall { ms: 10_000 });
    let tid = h.thread(PermissionMode::Auto).await;
    let r = odex_core::turn::start_turn(
        &h.engine,
        TurnStartParams { thread_id: tid.clone(), input: vec![UserInput::text("x")], ..Default::default() },
    )
    .await
    .unwrap();
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let rt = h.engine.thread(&tid).unwrap();
    odex_core::turn::interrupt(&rt);
    let t = h.wait(&tid, &r.turn.unwrap().id, std::time::Duration::from_secs(10)).await;
    assert_eq!(t.status, TurnStatus::Interrupted);
}

#[tokio::test]
async fn plan_mode_is_read_only_and_proposes_plan() {
    let h = harness(32768, "").await;
    h.server.push_all([
        MockReply::tool("write_file", json!({"path": "nope.txt", "content": "x"})),
        MockReply::text("## Plan\n1. Do the thing\n2. Test it"),
    ]);
    let tid = h.thread(PermissionMode::FullAccess).await;
    let r = odex_core::turn::start_turn(
        &h.engine,
        TurnStartParams {
            thread_id: tid.clone(),
            input: vec![UserInput::text("plan it")],
            mode: Some(TurnMode::Plan),
            ..Default::default()
        },
    )
    .await
    .unwrap();
    h.wait(&tid, &r.turn.unwrap().id, std::time::Duration::from_secs(30)).await;
    assert!(!h.work.path().join("nope.txt").exists());
    // write tools are not even offered in plan mode
    let first = &h.server.requests()[0];
    assert!(!first.tool_names().contains(&"write_file".to_string()));
    assert!(!first.tool_names().contains(&"run_task".to_string()));
    assert!(first.tool_names().contains(&"project_tools".to_string()));
    assert!(h
        .sink
        .items()
        .iter()
        .any(|i| matches!(i, ThreadItem::ProposedPlan { markdown, .. } if markdown.contains("## Plan"))));
}

#[tokio::test]
async fn fork_and_rollback() {
    let h = harness(32768, "").await;
    h.server.push_all([MockReply::text("one"), MockReply::text("two")]);
    let tid = h.thread(PermissionMode::Auto).await;
    let t1 = h.run(&tid, "first").await;
    h.run(&tid, "second").await;
    let fork = odex_core::api::thread_fork(
        &h.engine,
        ThreadForkParams { thread_id: tid.clone(), turn_id: Some(t1.id.clone()), ..Default::default() },
    )
    .await
    .unwrap();
    let fr =
        odex_core::api::thread_read(&h.engine, ThreadIdParams { thread_id: fork.thread.id.clone() }).await.unwrap();
    assert_eq!(fr.turns.len(), 1);
    let rb = odex_core::api::thread_rollback(
        &h.engine,
        ThreadRollbackParams { thread_id: tid.clone(), turn_id: t1.id.clone(), restore_files: false },
    )
    .await
    .unwrap();
    assert_eq!(rb.turns.len(), 0);
}

#[tokio::test]
async fn recall_finds_earlier_history() {
    let h = harness(32768, "").await;
    h.server.push_all([
        MockReply::text("Noted: the deploy key id is ZEBRA-4412."),
        MockReply::tool("recall", json!({"query": "deploy key"})),
        MockReply::text("found it"),
    ]);
    let tid = h.thread(PermissionMode::Auto).await;
    h.run(&tid, "remember the deploy key id ZEBRA-4412").await;
    h.run(&tid, "what was the key?").await;
    let last = h.server.last_request().unwrap();
    let tool_msgs: Vec<String> = last
        .messages()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(odex_mock_vllm::RecordedRequest::message_text)
        .collect();
    assert!(tool_msgs.iter().any(|t| t.contains("ZEBRA-4412")), "{tool_msgs:?}");
}

#[tokio::test]
async fn project_rules_from_dot_odex_apply() {
    let h = harness(32768, "").await;
    let rules = h.work.path().join(".odex").join("rules");
    std::fs::create_dir_all(&rules).unwrap();
    std::fs::write(
        rules.join("project.toml"),
        "[[rule]]\nprefix = [\"echo\", \"forbidden-marker\"]\ndecision = \"forbid\"\njustification = \"project says no\"\n",
    )
    .unwrap();
    h.server.push_all([
        MockReply::ToolCalls {
            calls: vec![MockCall {
                name: "shell".into(),
                arguments: json!({"command": "echo forbidden-marker"}),
                raw_arguments: None,
            }],
            text: None,
        },
        MockReply::text("understood"),
    ]);
    let tid = h.thread(PermissionMode::FullAccess).await;
    let turn = h.run(&tid, "run it").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    let reqs = h.server.requests();
    let tool_msg = reqs
        .last()
        .unwrap()
        .messages()
        .iter()
        .filter(|m| m["role"] == "tool")
        .map(RecordedRequest::message_text)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(tool_msg.contains("forbidden by policy"), "tool result: {tool_msg}");
    assert!(tool_msg.contains("project says no"), "tool result: {tool_msg}");
}

/// An endpoint configured with `wire_api = "responses"`: a whole tool loop runs through
/// `/v1/responses`, with tool calls and their results sent back as Responses items.
#[tokio::test]
async fn tool_loop_over_the_responses_api() {
    let h = harness(32768, "wire_api = \"responses\"\n").await;
    h.server.push_all([
        MockReply::tool("write_file", json!({"path": "hello.txt", "content": "hi from odex\n"})),
        MockReply::tool("read_file", json!({"path": "hello.txt"})),
        MockReply::text("Created hello.txt."),
    ]);
    let tid = h.thread(PermissionMode::Auto).await;
    let turn = h.run(&tid, "create hello.txt").await;
    assert_eq!(turn.status, TurnStatus::Completed, "{:?}", turn.error);
    assert_eq!(std::fs::read_to_string(h.work.path().join("hello.txt")).unwrap(), "hi from odex\n");
    assert!(h
        .sink
        .items()
        .iter()
        .any(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text == "Created hello.txt.")));
    assert!(turn.usage.input_tokens > 0, "usage arrives with the final event");

    let reqs = h.server.requests();
    assert_eq!(reqs.len(), 3);
    assert!(reqs.iter().all(|r| r.body["wire_api"] == "responses"), "every request used /v1/responses");
    // the conversation so far, as Responses items: each call followed by its result
    let input = reqs[2].body["responses"]["input"].as_array().unwrap().clone();
    let items: Vec<&serde_json::Value> = input.iter().filter(|i| i["type"].is_string()).collect();
    let kinds: Vec<&str> = items.iter().filter_map(|i| i["type"].as_str()).collect();
    assert_eq!(kinds, ["function_call", "function_call_output", "function_call", "function_call_output"]);
    assert!(items[3]["output"].as_str().unwrap().contains("hi from odex"), "the read result reached the model");
    assert_eq!(items[0]["call_id"], items[1]["call_id"]);
    assert_eq!((&items[0]["name"], &items[2]["name"]), (&json!("write_file"), &json!("read_file")));
}

// ------------------------------------------------------------ one turn at a time

fn start(h: &Harness, tid: &str, text: &str) -> impl std::future::Future<Output = TurnStartResponse> {
    let (engine, tid, text) = (h.engine.clone(), tid.to_string(), text.to_string());
    async move {
        odex_core::turn::start_turn(
            &engine,
            TurnStartParams { thread_id: tid, input: vec![UserInput::text(text)], ..Default::default() },
        )
        .await
        .unwrap()
    }
}

fn turns_in_progress(h: &Harness, tid: &str) -> usize {
    let rt = h.engine.thread(tid).unwrap();
    let n = rt.turns.lock().unwrap().iter().filter(|t| t.status == TurnStatus::InProgress).count();
    n
}

/// The `reply to [<message>` prefix of every agent message, in order.
fn replies(h: &Harness) -> Vec<String> {
    h.sink
        .items()
        .into_iter()
        .filter_map(|i| match i {
            ThreadItem::AgentMessage { text, .. } => text.split(']').next().map(|s| s.to_string()),
            _ => None,
        })
        .collect()
}

/// A finished turn still has work to do (diff stats, hooks) before the queued message starts.
/// A message that arrived in that gap used to find the thread free and start at once, and the
/// queued message then started beside it: two turns writing into one context.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_sent_as_a_turn_ends_waits_its_turn() {
    let h = harness_slow(25).await;
    // about 40 chunks at 25 ms: every reply takes around a second (varied text, so the loop
    // guard doesn't take it for a model repeating itself)
    let long = (0..45).map(|i| format!("part{i:02}")).collect::<Vec<_>>().join(" ");
    h.server.set_policy(move |r| MockReply::text(format!("reply to [{}] {long}", r.last_user_text())));
    let tid = h.thread(PermissionMode::Auto).await;
    assert!(start(&h, &tid, "first").await.turn.is_some());
    assert!(start(&h, &tid, "second").await.queued);

    // the moment the first turn is reported complete, the user sends a third message
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.sink.count(notification::TURN_COMPLETED) == 0 {
        assert!(std::time::Instant::now() < deadline, "the first turn never completed");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    let third = start(&h, &tid, "third").await;
    assert!(third.queued && third.turn.is_none(), "queued behind the message that was already waiting");

    let mut most = 0;
    while h.sink.count(notification::TURN_COMPLETED) < 3 {
        assert!(std::time::Instant::now() < deadline, "the queued turns never finished");
        most = most.max(turns_in_progress(&h, &tid));
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(most, 1, "never more than one turn in progress on a thread");
    assert_eq!(h.sink.count(notification::TURN_STARTED), 3);
    assert_eq!(replies(&h), vec!["reply to [first", "reply to [second", "reply to [third"], "in the order sent");
    let rt = h.engine.thread(&tid).unwrap();
    for _ in 0..200 {
        if !rt.is_running() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("the thread was never released after its last turn");
}

/// Two `turn/start` requests for an idle thread at the same moment (each request runs as its
/// own task): exactly one starts a turn and the other is queued behind it.
#[tokio::test(flavor = "multi_thread", worker_threads = 8)]
async fn simultaneous_turn_starts_run_one_turn_and_queue_the_other() {
    let h = std::sync::Arc::new(harness_slow(5).await);
    h.server.set_policy(|r| MockReply::text(format!("reply to [{}] {}", r.last_user_text(), "ok ".repeat(40))));
    for round in 0..40 {
        let tid = h.thread(PermissionMode::Auto).await;
        let a = tokio::spawn(start(&h, &tid, "a"));
        let b = tokio::spawn(start(&h, &tid, "b"));
        let (a, b) = (a.await.unwrap(), b.await.unwrap());
        assert!(
            a.turn.is_some() != b.turn.is_some() && a.queued != b.queued,
            "round {round}: one starts and one is queued (a: started={} queued={}, b: started={} queued={})",
            a.turn.is_some(),
            a.queued,
            b.turn.is_some(),
            b.queued
        );
    }
}

/// With an active goal every finished turn is followed by a continuation turn. A message sent
/// while the finished turn is still wrapping up either takes over (the continuation waits) or
/// is queued behind a continuation that already started: never both turns at once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_sent_as_a_goal_turn_ends_never_runs_beside_the_continuation() {
    let h = harness_slow(20).await;
    let filler = (0..30).map(|i| format!("step{i:02}")).collect::<Vec<_>>().join(" ");
    h.server.set_policy(move |r| {
        if r.last_user_text().contains("stop now") {
            MockReply::text(format!("Stopping. {filler} GOAL: DONE"))
        } else {
            MockReply::text(format!("Working on it. {filler}"))
        }
    });
    let tid = h.thread(PermissionMode::Auto).await;
    odex_core::api::goal_set(
        &h.engine,
        GoalSetParams {
            thread_id: tid.clone(),
            objective: "tidy the repo".into(),
            persistent: None,
            swarm_workers: None,
            time_budget_secs: None,
            token_budget: None,
            edit: None,
        },
    )
    .await
    .unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    while h.sink.count(notification::TURN_COMPLETED) == 0 {
        assert!(std::time::Instant::now() < deadline, "the goal's first turn never completed");
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    // sent the moment the goal's first turn is reported complete
    let sent = start(&h, &tid, "stop now").await;
    assert!(sent.turn.is_some() || sent.queued);

    let rt = h.engine.thread(&tid).unwrap();
    let mut most = 0;
    loop {
        assert!(std::time::Instant::now() < deadline, "the goal never finished");
        most = most.max(turns_in_progress(&h, &tid));
        let goal_done = rt.thread().goal.is_some_and(|g| g.status == "done");
        if goal_done && !rt.is_running() && turns_in_progress(&h, &tid) == 0 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert_eq!(most, 1, "never more than one turn in progress on a thread");
    // the message was answered exactly once, and nothing ran after the goal was done
    let stops = h
        .sink
        .items()
        .iter()
        .filter(|i| matches!(i, ThreadItem::AgentMessage { text, .. } if text.starts_with("Stopping.")))
        .count();
    assert_eq!(stops, 1);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    assert_eq!(turns_in_progress(&h, &tid), 0);
    assert_eq!(h.sink.count(notification::TURN_STARTED), h.sink.count(notification::TURN_COMPLETED));
}

// ------------------------------------------------------------------- reviews

fn git(dir: &std::path::Path, args: &[&str]) {
    let out = std::process::Command::new("git")
        .args(["-c", "user.email=e2e@odex.test", "-c", "user.name=e2e"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

fn repo_with_a_change(work: &std::path::Path) {
    std::fs::write(work.join("a.txt"), "one\n").unwrap();
    git(work, &["init", "-q", "-b", "main"]);
    git(work, &["add", "."]);
    git(work, &["commit", "-q", "-m", "init"]);
    std::fs::write(work.join("a.txt"), "one\ntwo\n").unwrap();
}

const NO_FINDINGS: &str = "{\"summary\": \"ok\", \"overall_correctness\": \"correct\", \"findings\": []}";

/// `/review` is a read-only turn: like plan mode, its shell runs only known-safe commands.
/// It used to run anything the thread's permission mode allowed, in a writable sandbox.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn review_turn_cannot_change_files() {
    for mode in [PermissionMode::Auto, PermissionMode::FullAccess] {
        let h = harness(32768, "").await;
        let work = h.work.path();
        repo_with_a_change(work);
        h.server.push_all([
            MockReply::tool("shell", json!({"command": "echo changed > written_by_review.txt"})),
            MockReply::tool("write_file", json!({"path": "written_by_tool.txt", "content": "x"})),
            MockReply::tool("shell", json!({"command": "git status"})),
            MockReply::text(NO_FINDINGS),
        ]);
        let tid = h.thread(mode).await;
        let r = odex_core::api::review_start(
            &h.engine,
            ReviewStartParams { thread_id: tid.clone(), target: DiffTarget::Uncommitted, instructions: None },
        )
        .await
        .unwrap();
        let turn = h.wait(&tid, &r.turn.unwrap().id, std::time::Duration::from_secs(60)).await;
        assert_eq!(turn.status, TurnStatus::Completed, "{mode:?}: {:?}", turn.error);
        assert!(!work.join("written_by_review.txt").exists(), "{mode:?}: the review wrote a file through the shell");
        assert!(!work.join("written_by_tool.txt").exists(), "{mode:?}: the review wrote a file");
        assert!(h.sink.approvals.lock().unwrap().is_empty(), "{mode:?}: a read-only turn has nothing to approve");
        // the model was told why, and a read-only command still ran
        let all = h.server.requests().last().unwrap().all_text();
        assert!(all.contains("This review is read-only"), "{mode:?}: {all}");
        let ran_status = h.sink.items().iter().any(|i| {
            matches!(i, ThreadItem::CommandExecution { command, exit_code: Some(0), .. } if command == "git status")
        });
        assert!(ran_status, "{mode:?}: read-only commands still run in a review");
    }
}

/// A review runs on the reviewer model for that turn only. The thread's own model used to be
/// swapped out and put back by a poller, so the UI showed the reviewer and a turn that started
/// right after the review could run on it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn review_uses_the_reviewer_model_without_changing_the_threads() {
    let h = harness_with(
        odex_mock_vllm::MockConfig {
            models: ["mock-coder", "mock-reviewer"]
                .iter()
                .map(|id| odex_mock_vllm::MockModel { id: id.to_string(), max_model_len: 32768 })
                .collect(),
            ..Default::default()
        },
        "[roles]\nreviewer = \"mock:mock-reviewer\"\n",
    )
    .await;
    repo_with_a_change(h.work.path());
    h.server.push_all([MockReply::text(NO_FINDINGS), MockReply::text("back on the main model")]);
    let tid = h.thread(PermissionMode::Auto).await;
    let before = h.engine.thread(&tid).unwrap().thread().model;
    let r = odex_core::api::review_start(
        &h.engine,
        ReviewStartParams { thread_id: tid.clone(), target: DiffTarget::Uncommitted, instructions: None },
    )
    .await
    .unwrap();
    assert_eq!(h.engine.thread(&tid).unwrap().thread().model, before, "unchanged while the review runs");
    h.wait(&tid, &r.turn.unwrap().id, std::time::Duration::from_secs(60)).await;
    // the very next turn, with no pause for a poller to restore anything
    let turn = h.run(&tid, "thanks").await;
    assert_eq!(turn.status, TurnStatus::Completed);
    let models: Vec<String> =
        h.server.requests().iter().map(|r| r.body["model"].as_str().unwrap_or("").to_string()).collect();
    assert_eq!(models, vec!["mock-reviewer", "mock-coder"]);
    assert_eq!(h.engine.thread(&tid).unwrap().thread().model, before);
    let ever_showed_reviewer = h.sink.events.lock().unwrap().iter().any(|(m, v)| {
        m == notification::THREAD_UPDATED && v["thread"]["model"].as_str().is_some_and(|m| m.contains("reviewer"))
    });
    assert!(!ever_showed_reviewer, "the thread was never switched to the reviewer model");
}
