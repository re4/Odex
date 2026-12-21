//! The personal assistant: a thread kind with its own prompt, workspace and tools (memory, tasks,
//! reminders, routines, notify), an activity log, and reminders and routines that run without a
//! conversation open.

mod common;

use std::time::{Duration, Instant};

use common::*;
use odex_core::assistant;
use odex_mock_vllm::{MockReply, RecordedRequest};
use odex_protocol::*;
use serde_json::json;

fn system_text(req: &RecordedRequest) -> String {
    req.messages()
        .iter()
        .filter(|m| m["role"] == "system")
        .map(RecordedRequest::message_text)
        .collect::<Vec<_>>()
        .join("\n")
}

async fn assistant_thread(h: &Harness) -> Thread {
    odex_core::api::thread_start(
        &h.engine,
        ThreadStartParams { kind: Some(ThreadKind::Assistant), ..Default::default() },
    )
    .await
    .unwrap()
    .thread
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_assistant_thread_plans_remembers_and_logs() {
    let h = harness(32768, "").await;
    odex_core::api::assistant_set_profile(
        &h.engine,
        AssistantProfile {
            name: "  Nova ".into(),
            user_name: "Ada".into(),
            about: "Works as a nurse on night shifts.".into(),
            onboarded: true,
            ..Default::default()
        },
    )
    .unwrap();

    let t = assistant_thread(&h).await;
    assert_eq!(t.kind, ThreadKind::Assistant);
    assert_eq!(t.permission_mode, PermissionMode::Auto, "risky steps ask first");
    assert!(assistant::is_workspace(&h.engine, Some(&t.cwd)), "it works in its own folder: {}", t.cwd);

    h.server.push_all([
        MockReply::tool("memory", json!({"action": "remember", "text": "Prefers meetings after 14:00"})),
        MockReply::tool("tasks", json!({"action": "add", "title": "Renew passport", "due": "tomorrow 09:00"})),
        MockReply::tool(
            "reminders",
            json!({"action": "set", "text": "Call the dentist", "at": "in 20 minutes", "repeat": "none"}),
        ),
        MockReply::tool("routines", json!({"action": "create", "schedule": "morning@07:30"})),
        MockReply::tool("notify", json!({"message": "All set"})),
        MockReply::text("Done: one task, one reminder, and a morning briefing at 07:30."),
    ]);
    let turn = h.run(&t.id, "I like meetings after 14:00. Track my passport renewal, remind me to call the dentist, and brief me every morning.").await;
    assert_eq!(turn.status, TurnStatus::Completed);

    // its own instructions and tools, not the coding agent's
    let first = &h.server.requests()[0];
    let sys = system_text(first);
    assert!(sys.contains("You are Nova, a personal assistant"), "{sys}");
    assert!(sys.contains("Name: Ada") && sys.contains("night shifts"), "{sys}");
    assert!(sys.contains("# Now"), "the clock is in the prompt");
    let tools = first.tool_names();
    for name in assistant::TOOL_NAMES {
        assert!(tools.iter().any(|n| n == name), "{name} is offered: {tools:?}");
    }
    assert!(tools.iter().any(|n| n == "update_plan"), "it can plan");

    let state = odex_core::api::assistant_state(&h.engine);
    assert_eq!(state.profile.name, "Nova");
    assert_eq!(state.memories.len(), 1);
    assert_eq!(state.memories[0].text, "Prefers meetings after 14:00");
    let task = &state.tasks[0];
    assert_eq!(task.title, "Renew passport");
    assert!(task.due.is_some_and(|d| d > jiff::Timestamp::now().as_millisecond()), "due tomorrow");
    let reminder = &state.reminders[0];
    assert!(!reminder.done && reminder.repeat.is_none());
    let in_minutes = (reminder.at - jiff::Timestamp::now().as_millisecond()) / 60_000;
    assert!((18..=20).contains(&in_minutes), "in about 20 minutes: {in_minutes}");
    let routine = &state.routines[0];
    assert_eq!((routine.name.as_str(), routine.schedule.as_str()), ("Morning briefing", "30 7 * * *"));
    assert!(routine.enabled && routine.next_run_at.is_some());
    assert_eq!(routine.permission_mode, PermissionMode::Auto);

    // the log has what it did, newest first; what is coming is listed soonest first
    let kinds: Vec<&str> = state.activity.iter().map(|a| a.kind.as_str()).collect();
    assert_eq!(kinds, vec!["routine", "reminder", "task", "memory"], "{:?}", state.activity);
    assert!(state.activity.iter().all(|a| a.thread_id.as_deref() == Some(t.id.as_str())));
    let planned: Vec<&str> = state.planned.iter().map(|p| p.kind.as_str()).collect();
    assert_eq!(planned[0], "reminder");
    assert!(planned.contains(&"routine") && planned.contains(&"task"), "{planned:?}");
    // the notification reached the client
    let events = h.sink.events.lock().unwrap().clone();
    let notes: Vec<_> = events.iter().filter(|(m, _)| m == notification::ASSISTANT_NOTIFY).collect();
    assert_eq!(notes.len(), 1);
    assert_eq!(notes[0].1["message"], "All set");
    assert_eq!(notes[0].1["title"], "Nova");
    assert!(h.sink.count(notification::ASSISTANT_UPDATED) >= 4);

    // the next request already knows what was saved
    let sys = system_text(&h.server.last_request().unwrap());
    assert!(sys.contains("# What you remember about the user\n- Prefers meetings after 14:00"), "{sys}");
    assert!(sys.contains("# Open tasks (1)\n1. Renew passport (due "), "{sys}");
    assert!(sys.contains("Call the dentist") && sys.contains("Morning briefing (30 7 * * *)"), "{sys}");

    // tasks by number, forgetting by words
    h.server.push_all([
        MockReply::tool("tasks", json!({"action": "complete", "id": "1"})),
        MockReply::tool("memory", json!({"action": "forget", "text": "forget about my meetings"})),
        MockReply::tool("reminders", json!({"action": "cancel", "text": "dentist"})),
        MockReply::text("Done."),
    ]);
    h.run(&t.id, "Passport is done. Forget the meeting thing and drop the dentist reminder.").await;
    let state = odex_core::api::assistant_state(&h.engine);
    assert!(state.tasks[0].done && state.tasks[0].completed_at.is_some());
    assert!(state.memories.is_empty() && state.reminders.is_empty());
    assert_eq!(state.activity[0].title, "Cancelled reminder: Call the dentist");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn other_threads_do_not_get_the_assistant() {
    let h = harness(32768, "").await;
    let tid = h.thread(PermissionMode::Auto).await;
    h.server.push(MockReply::text("ok"));
    h.run(&tid, "Fix the failing test.").await;
    let req = h.server.last_request().unwrap();
    let tools = req.tool_names();
    for name in assistant::TOOL_NAMES {
        assert!(!tools.iter().any(|n| n == name), "{name} is for assistant threads only");
    }
    assert!(!system_text(&req).contains("personal assistant"));
    // a coding thread's work is not in the assistant's log
    assert!(odex_core::api::assistant_state(&h.engine).activity.is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn risky_steps_ask_and_the_log_says_so() {
    let h = harness(32768, "").await;
    let t = assistant_thread(&h).await;
    *h.sink.decide.lock().unwrap() = Box::new(|_| ApprovalDecision::Deny { feedback: None });
    // deleting outside the workspace is not something the sandbox lets through unasked
    let target = h.work.path().join("keep.txt");
    std::fs::write(&target, "x").unwrap();
    h.server.push_all([
        MockReply::tool("write_file", json!({"path": target.to_string_lossy(), "content": "overwritten"})),
        MockReply::text("I did not change the file."),
    ]);
    h.run(&t.id, "Overwrite that file.").await;
    assert_eq!(std::fs::read_to_string(&target).unwrap(), "x", "the declined change did not happen");
    assert_eq!(h.sink.approvals.lock().unwrap().len(), 1, "the user was asked");
    let state = odex_core::api::assistant_state(&h.engine);
    let asked = state.activity.iter().find(|a| a.kind == "approval").expect("the question is logged");
    assert_eq!(asked.status, "declined");
    assert!(asked.title.starts_with("Asked: Change 1 file"), "{}", asked.title);
    // a note in its own workspace needs no question
    h.sink.approvals.lock().unwrap().clear();
    h.server.push_all([
        MockReply::tool("write_file", json!({"path": "notes.md", "content": "# Notes\n"})),
        MockReply::text("Saved."),
    ]);
    h.run(&t.id, "Start a notes file.").await;
    assert!(h.sink.approvals.lock().unwrap().is_empty());
    assert!(assistant::workspace(&h.engine).join("notes.md").is_file());
    let state = odex_core::api::assistant_state(&h.engine);
    assert_eq!((state.activity[0].title.as_str(), state.activity[0].status.as_str()), ("Changed a file", "done"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reminders_fire_once_or_repeat() {
    let h = harness(32768, "").await;
    let now = jiff::ZonedDateTime::now();
    let past = (now.timestamp() - jiff::SignedDuration::from_mins(5)).as_millisecond();
    let add = |text: &str, at: i64, repeat: Option<&str>| {
        assistant::reminder_upsert(
            &h.engine,
            AssistantReminderUpsertParams {
                id: None,
                text: text.into(),
                at,
                repeat: repeat.map(String::from),
                done: false,
            },
            None,
        )
        .unwrap()
    };
    add("Take a break", past, None);
    add("Stand-up", past, Some("daily"));
    add("Later", (now.timestamp() + jiff::SignedDuration::from_hours(3)).as_millisecond(), None);

    let fired = assistant::fire_due_at(&h.engine, &now);
    assert_eq!(fired.len(), 2);
    let events = h.sink.events.lock().unwrap().clone();
    let shown: Vec<String> = events
        .iter()
        .filter(|(m, _)| m == notification::ASSISTANT_NOTIFY)
        .map(|(_, v)| format!("{}|{}", v["kind"].as_str().unwrap(), v["message"].as_str().unwrap()))
        .collect();
    assert_eq!(shown, vec!["reminder|Take a break", "reminder|Stand-up"]);

    let all = assistant::reminders(&h.engine);
    let by = |text: &str| all.iter().find(|r| r.text == text).unwrap();
    assert!(by("Take a break").done, "a one-time reminder is finished");
    let standup = by("Stand-up");
    assert!(!standup.done && standup.at > now.timestamp().as_millisecond(), "a repeating one moves to its next slot");
    assert_eq!(standup.at - past, 24 * 3600 * 1000);
    assert!(!by("Later").done && by("Later").fired_at.is_none());
    // nothing fires twice
    assert!(assistant::fire_due_at(&h.engine, &now).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forgetting_and_suggestions() {
    let h = harness(32768, "").await;
    for fact in ["Allergic to peanuts", "Sister Maya lives in Lisbon", "Prefers trains over flights"] {
        odex_core::api::assistant_memory_add(&h.engine, AssistantTextParams { text: fact.into() }).unwrap();
    }
    // the same sentence is kept once
    odex_core::api::assistant_memory_add(&h.engine, AssistantTextParams { text: "allergic to PEANUTS".into() })
        .unwrap();
    assert_eq!(assistant::memories(&h.engine).len(), 3);

    let r = odex_core::api::assistant_forget(&h.engine, AssistantTextParams { text: "forget about my sister".into() })
        .unwrap();
    assert_eq!(r.removed, vec!["Sister Maya lives in Lisbon"]);
    let r = odex_core::api::assistant_forget(&h.engine, AssistantTextParams { text: "the moon".into() }).unwrap();
    assert!(r.removed.is_empty() && r.state.memories.len() == 2);
    let r = odex_core::api::assistant_forget(&h.engine, AssistantTextParams { text: "everything".into() }).unwrap();
    assert_eq!(r.removed.len(), 2);
    assert!(r.state.memories.is_empty());

    // a fresh assistant offers setup first; an overdue task becomes a suggestion with a prompt
    let ids = |s: &AssistantState| s.suggestions.iter().map(|x| x.id.clone()).collect::<Vec<_>>();
    let state = odex_core::api::assistant_state(&h.engine);
    assert_eq!(ids(&state)[0], "setup");
    assert!(ids(&state).contains(&"briefing".to_string()));
    let state = odex_core::api::assistant_task_upsert(
        &h.engine,
        AssistantTaskUpsertParams {
            id: None,
            title: "File taxes".into(),
            notes: None,
            due: Some(jiff::Timestamp::now().as_millisecond() - 86_400_000),
            done: false,
        },
    )
    .unwrap();
    let overdue = state.suggestions.iter().find(|s| s.id == "overdue").expect("overdue tasks are pointed out");
    assert!(overdue.title.starts_with("1 task is overdue") && overdue.prompt.is_some());
    // turned off: only the setup hint stays
    let state =
        odex_core::api::assistant_set_profile(&h.engine, AssistantProfile { proactive: false, ..Default::default() })
            .unwrap();
    assert_eq!(ids(&state), vec!["setup"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_routine_runs_as_the_assistant() {
    let h = harness(32768, "").await;
    let state = odex_core::api::assistant_routine_upsert(
        &h.engine,
        AssistantRoutineUpsertParams {
            id: None,
            name: String::new(),
            schedule: "evening".into(),
            prompt: String::new(),
            enabled: true,
        },
    )
    .unwrap();
    let routine = state.routines[0].clone();
    assert_eq!((routine.name.as_str(), routine.schedule.as_str()), ("End-of-day summary", "0 18 * * *"));
    assert!(routine.prompt.contains("end-of-day summary"));
    // an ordinary automation is not a routine, and cannot be changed as one
    let other = odex_core::api::automation_upsert(
        &h.engine,
        AutomationUpsertParams {
            automation: Automation {
                id: String::new(),
                cwd: Some(h.work.path().to_string_lossy().to_string()),
                name: "Nightly build".into(),
                ..routine.clone()
            },
        },
    )
    .unwrap()
    .automation;
    assert_eq!(odex_core::api::assistant_state(&h.engine).routines.len(), 1);
    assert!(
        odex_core::api::assistant_routine_delete(&h.engine, IdParams { id: other.id.clone() }).unwrap().routines.len()
            == 1
    );
    assert!(odex_core::background::automations(&h.engine).unwrap().get(&other.id).is_some());

    h.server.push(MockReply::text("Today you finished nothing and nothing is open."));
    odex_core::background::run_automation(&h.engine, routine.clone()).await;
    let deadline = Instant::now() + Duration::from_secs(30);
    while h.server.requests().is_empty() {
        assert!(Instant::now() < deadline, "the routine did not start a turn");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let req = &h.server.requests()[0];
    assert!(system_text(req).contains("a personal assistant"), "the run uses the assistant's instructions");
    assert!(req.tool_names().iter().any(|n| n == "tasks"));

    let state = odex_core::api::assistant_routine_delete(&h.engine, IdParams { id: routine.id }).unwrap();
    assert!(state.routines.is_empty());
}
