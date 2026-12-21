//! The personal assistant: a kind of thread that works toward everyday goals instead of on a
//! code base. It has a name, its own workspace folder, things it remembers about the user, a
//! task list, reminders, routines (automations that run as the assistant), and a log of what it
//! did. Everything lives in `~/.odex/assistant/`:
//!
//! * `profile.json`: the assistant's name and what it knows about the user from the start
//! * `memory.json`: what it was told to remember
//! * `tasks.json`, `reminders.json`
//! * `activity.jsonl`: one line per thing it did, asked or was told
//! * `workspace/`: its folder for notes and files (the working directory of its threads)
//!
//! Risky steps go through the same approvals as in any thread: an assistant thread starts in the
//! `auto` permission mode, where reading is free and commands that change things outside the
//! workspace, connector calls that write, and browser or desktop actions ask first.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

use jiff::civil::{Date, DateTime, Time, Weekday};
use jiff::tz::{AmbiguousOffset, TimeZone};
use jiff::{SignedDuration, Timestamp, ToSpan, ZonedDateTime};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::{json, Value};

use odex_context::ToolMeta;
use odex_llm::types::{ToolCall, ToolSpec};
use odex_protocol::*;

use crate::engine::Engine;
use crate::thread::{new_id, now_ms, ThreadRt};
use crate::toolexec::ToolOutcome;

/// One writer at a time for the assistant's files.
static IO: Mutex<()> = Mutex::new(());

const ACTIVITY_FILE: &str = "activity.jsonl";
const ACTIVITY_SHOWN: usize = 300;
const ACTIVITY_KEPT: usize = 2000;
const MAX_MEMORIES: usize = 200;

pub const PROMPT: &str = "\
You are {name}, a personal assistant running on the user's own computer. You are not a coding agent in this conversation: \
you help with everyday work and life admin. You find things out, keep track of tasks, remind, draft and write, organize files, \
fill in forms, and run recurring routines.

# How you work
- Work toward the goal, not the literal sentence. For anything with more than two steps, make a short plan with update_plan, then carry it out and report the result. Do the work instead of describing how the user could do it.
- Ask only when the goal is unclear or a choice is the user's to make. One question at a time, with your recommendation.
- Be brief and plain. Lead with the answer or the result. No filler, no lectures.
- Say what you did and what you could not do. Never claim an action you did not take.

# What needs a yes first
Low-risk steps need no permission: looking things up, reading, writing notes and drafts in your workspace, managing tasks, reminders and what you remember.
Ask the user and wait for a clear yes before anything that reaches other people or cannot be undone: sending a message or email, posting, submitting a form, buying or paying, deleting or overwriting files, changing account or system settings. State exactly what will happen (recipient, content, amount, file) when you ask. The app also asks the user to approve such tool calls; do not try another way around a declined step.
Never enter passwords, card numbers or other secrets yourself; ask the user to type them.

# Memory
You keep what matters about the user between conversations with the memory tool. When the user states a preference, a fact about themselves, a person, a place, a standing instruction or a detail you will need again, save it right away with memory(action=\"remember\") as one short sentence, without being asked and without making a point of it. Do not save one-off details of the current task or secrets. When the user asks you to forget something, call memory(action=\"forget\"). Use what you remember without reciting it.

# Tasks, reminders, routines
- tasks: the user's to-do list. Add things the user commits to or asks you to track; complete them when done.
- reminders: a notification at a time, once or repeating. Use it whenever the user says \"remind me\".
- routines: something you do yourself on a schedule (a morning briefing, a weekly review, checking something every hour). Create one when the user asks for something to happen regularly.
- notify: tell the user something when they are not looking at this conversation, for example when a long job is finished.
Times are local. Pass a time as \"YYYY-MM-DD HH:MM\", or \"tomorrow 09:00\", \"friday 14:00\", \"in 20 minutes\".

# Files and apps
Your workspace folder is the working directory: keep notes, drafts and downloads there. You may also work in the folders the user allowed (listed below). Elsewhere, ask first. Connected apps appear as MCP tools; use each only for its own job. If a task needs an app that is not connected, say which one and that it can be connected under Assistant, Connectors.
";

// ------------------------------------------------------------------ files

pub fn dir(engine: &Engine) -> PathBuf {
    engine.home.root().join("assistant")
}

/// The assistant's own folder for notes and files; created on first use.
pub fn workspace(engine: &Engine) -> PathBuf {
    let p = dir(engine).join("workspace");
    let _ = std::fs::create_dir_all(&p);
    p
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let p = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        let s = p.to_string_lossy().replace('\\', "/");
        let s = s.trim_start_matches("//?/").trim_end_matches('/').to_string();
        if cfg!(windows) {
            s.to_lowercase()
        } else {
            s
        }
    };
    norm(a) == norm(b)
}

/// Is this folder the assistant's workspace? (An automation that runs there is a routine.)
pub fn is_workspace(engine: &Engine, cwd: Option<&str>) -> bool {
    cwd.is_some_and(|c| !c.is_empty() && same_path(Path::new(c), &dir(engine).join("workspace")))
}

pub fn is_assistant(t: &Thread) -> bool {
    t.kind == ThreadKind::Assistant
}

fn load<T: DeserializeOwned + Default>(engine: &Engine, file: &str) -> T {
    std::fs::read_to_string(dir(engine).join(file)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
}

fn save<T: Serialize>(engine: &Engine, file: &str, v: &T) -> std::io::Result<()> {
    let d = dir(engine);
    std::fs::create_dir_all(&d)?;
    let tmp = d.join(format!("{file}.tmp"));
    std::fs::write(&tmp, serde_json::to_string_pretty(v)?)?;
    std::fs::rename(&tmp, d.join(file))
}

fn changed(engine: &Engine) {
    engine.emitter().raw(notification::ASSISTANT_UPDATED, &EmptyParams {});
}

fn one_line(s: &str, max: usize) -> String {
    let flat = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > max {
        format!("{}\u{2026}", flat.chars().take(max).collect::<String>())
    } else {
        flat
    }
}

// ------------------------------------------------------------------ profile

pub fn profile(engine: &Engine) -> AssistantProfile {
    load(engine, "profile.json")
}

pub fn set_profile(engine: &Engine, mut p: AssistantProfile) -> std::io::Result<AssistantProfile> {
    p.name = one_line(&p.name, 40);
    if p.name.is_empty() {
        p.name = AssistantProfile::default().name;
    }
    p.user_name = one_line(&p.user_name, 60);
    p.about = p.about.trim().chars().take(2000).collect();
    let mut folders: Vec<String> = Vec::new();
    for f in p.folders.iter().map(|f| f.trim().to_string()).filter(|f| !f.is_empty()) {
        if !folders.contains(&f) {
            folders.push(f);
        }
    }
    p.folders = folders;
    let _io = IO.lock().unwrap();
    save(engine, "profile.json", &p)?;
    drop(_io);
    changed(engine);
    Ok(p)
}

// ------------------------------------------------------------------ activity log

/// Add a line to the activity log.
pub fn log(
    engine: &Engine,
    kind: &str,
    title: impl Into<String>,
    detail: Option<String>,
    status: &str,
    thread: Option<&str>,
) {
    let entry = AssistantActivity {
        id: new_id("act"),
        at: now_ms(),
        kind: kind.to_string(),
        title: one_line(&title.into(), 200),
        detail: detail.map(|d| one_line(&d, 400)).filter(|d| !d.is_empty()),
        status: status.to_string(),
        thread_id: thread.map(String::from),
    };
    let Ok(line) = serde_json::to_string(&entry) else { return };
    let _io = IO.lock().unwrap();
    let path = dir(engine).join(ACTIVITY_FILE);
    let _ = std::fs::create_dir_all(dir(engine));
    let mut text = std::fs::read_to_string(&path).unwrap_or_default();
    text.push_str(&line);
    text.push('\n');
    // keep the file bounded: drop the oldest lines once it has grown well past the limit
    if text.lines().count() > ACTIVITY_KEPT + 200 {
        let lines: Vec<&str> = text.lines().collect();
        text = lines[lines.len() - ACTIVITY_KEPT..].join("\n");
        text.push('\n');
    }
    let _ = std::fs::write(&path, text);
    drop(_io);
    changed(engine);
}

/// The newest entries first.
pub fn activity(engine: &Engine, limit: usize) -> Vec<AssistantActivity> {
    let text = std::fs::read_to_string(dir(engine).join(ACTIVITY_FILE)).unwrap_or_default();
    text.lines().rev().filter_map(|l| serde_json::from_str(l).ok()).take(limit).collect()
}

pub fn clear_activity(engine: &Engine) {
    let _io = IO.lock().unwrap();
    let _ = std::fs::remove_file(dir(engine).join(ACTIVITY_FILE));
    drop(_io);
    changed(engine);
}

/// Record a tool call of an assistant thread that did something (reads and the assistant's own
/// bookkeeping tools are left out: the first are noise, the second log themselves).
pub fn log_tool(engine: &Engine, rt: &ThreadRt, call: &ToolCall, out: &ToolOutcome) {
    let name = call.name.as_str();
    let title = match name {
        "shell" | "exec_command" | "run_task" => "Ran a command".to_string(),
        "apply_patch" | "edit_file" | "write_file" => "Changed a file".to_string(),
        "generate_image" | "generate_3d" => "Generated media".to_string(),
        "spawn_agent" => "Started a helper agent".to_string(),
        "ui_action" | "mouse" | "keyboard" | "window" | "clipboard" => "Used the desktop".to_string(),
        n if n.starts_with("mcp__") => {
            let mut parts = n.splitn(3, "__").skip(1);
            let (server, tool) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            format!("Used {server}: {tool}")
        }
        n if n.starts_with("browser_") && !crate::extensions::is_read_only_extra(n) => {
            format!("Browser: {}", n.trim_start_matches("browser_").replace('_', " "))
        }
        _ => return,
    };
    let declined = out.text.starts_with("The user declined");
    let status = if declined {
        "declined"
    } else if out.meta.success {
        "done"
    } else {
        "failed"
    };
    log(engine, "action", title, Some(out.meta.args_summary.clone()), status, Some(&rt.id));
}

/// Record that the user was asked to approve a step, and what they said.
pub fn log_approval(engine: &Engine, rt: &ThreadRt, kind: &ApprovalKind, decision: &ApprovalDecision) {
    let what = match kind {
        ApprovalKind::Exec { command, .. } => format!("Run: {command}"),
        ApprovalKind::Patch { changes, .. } => format!("Change {} file(s)", changes.len()),
        ApprovalKind::Mcp { server, tool, .. } => format!("Use {server}: {tool}"),
        ApprovalKind::ComputerUse { app, action, .. } => format!("{action} in {app}"),
        ApprovalKind::Browser { site, action, .. } => format!("{action} on {site}"),
        ApprovalKind::Download { filename, .. } => format!("Download {filename}"),
        ApprovalKind::Hook { .. } => return,
    };
    let status = match decision {
        ApprovalDecision::Approve | ApprovalDecision::ApproveForSession | ApprovalDecision::Custom { .. } => "approved",
        _ => "declined",
    };
    log(engine, "approval", format!("Asked: {what}"), None, status, Some(&rt.id));
}

// ------------------------------------------------------------------ memory

pub fn memories(engine: &Engine) -> Vec<AssistantMemory> {
    load(engine, "memory.json")
}

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(String::from).collect()
}

/// Remember a fact. Returns the entry and whether it is new (the same sentence is kept once).
pub fn remember(engine: &Engine, text: &str, thread: Option<&str>) -> std::io::Result<(AssistantMemory, bool)> {
    let text = one_line(text, 400);
    if text.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "nothing to remember"));
    }
    let _io = IO.lock().unwrap();
    let mut all = memories(engine);
    if let Some(m) = all.iter().find(|m| words(&m.text) == words(&text)) {
        return Ok((m.clone(), false));
    }
    let m = AssistantMemory { id: new_id("mem"), text, created_at: now_ms(), thread_id: thread.map(String::from) };
    all.push(m.clone());
    if all.len() > MAX_MEMORIES {
        let drop_n = all.len() - MAX_MEMORIES;
        all.drain(..drop_n);
    }
    save(engine, "memory.json", &all)?;
    drop(_io);
    log(engine, "memory", format!("Remembered: {}", m.text), None, "done", thread);
    Ok((m, true))
}

const FORGET_FILLER: &[&str] = &[
    "the", "a", "an", "my", "me", "i", "that", "this", "about", "of", "to", "is", "are", "was", "it", "what", "you",
    "know", "please", "forget", "remember",
];

/// Forget what matches `query`: entries that contain every meaningful word of it. `everything`
/// forgets all. Returns the removed sentences.
pub fn forget(engine: &Engine, query: &str, thread: Option<&str>) -> std::io::Result<Vec<String>> {
    let q = query.trim().to_lowercase();
    let wanted: Vec<String> = words(&q).into_iter().filter(|w| !FORGET_FILLER.contains(&w.as_str())).collect();
    let everything = matches!(q.as_str(), "everything" | "all" | "everything you know about me");
    if wanted.is_empty() && !everything {
        return Ok(vec![]);
    }
    let _io = IO.lock().unwrap();
    let all = memories(engine);
    let (gone, kept): (Vec<AssistantMemory>, Vec<AssistantMemory>) = all.into_iter().partition(|m| {
        let have = words(&m.text);
        everything
            || m.id == query.trim()
            || wanted.iter().all(|w| have.iter().any(|h| h == w || h.starts_with(w.as_str())))
    });
    if gone.is_empty() {
        return Ok(vec![]);
    }
    save(engine, "memory.json", &kept)?;
    drop(_io);
    let removed: Vec<String> = gone.into_iter().map(|m| m.text).collect();
    log(engine, "memory", format!("Forgot {} thing(s)", removed.len()), Some(removed.join("; ")), "done", thread);
    Ok(removed)
}

pub fn memory_delete(engine: &Engine, id: &str) -> std::io::Result<bool> {
    let _io = IO.lock().unwrap();
    let mut all = memories(engine);
    let before = all.len();
    all.retain(|m| m.id != id);
    let removed = all.len() != before;
    if removed {
        save(engine, "memory.json", &all)?;
    }
    drop(_io);
    if removed {
        changed(engine);
    }
    Ok(removed)
}

// ------------------------------------------------------------------ time

/// Skip nonexistent wall times and use the first occurrence of a repeated time.
fn resolve_local(zone: &TimeZone, wall: DateTime) -> Option<ZonedDateTime> {
    let local = zone.to_ambiguous_zoned_datetime(wall);
    match local.offset() {
        AmbiguousOffset::Gap { .. } => None,
        _ => local.earlier().ok(),
    }
}

fn parse_clock(s: &str) -> Option<Time> {
    let s = s.trim().to_lowercase().replace(' ', "");
    let (body, pm, am) = match (s.strip_suffix("pm"), s.strip_suffix("am")) {
        (Some(b), _) => (b.to_string(), true, false),
        (_, Some(b)) => (b.to_string(), false, true),
        _ => (s.clone(), false, false),
    };
    let (h, m) = match body.split_once(':') {
        Some((h, m)) => (h.parse::<i8>().ok()?, m.parse::<i8>().ok()?),
        None if pm || am => (body.parse::<i8>().ok()?, 0),
        None => return None,
    };
    let h = match (pm, am, h) {
        (true, _, 1..=11) => h + 12,
        (_, true, 12) => 0,
        _ => h,
    };
    Time::new(h, m, 0, 0).ok()
}

fn weekday(s: &str) -> Option<Weekday> {
    Some(match s {
        "monday" | "mon" => Weekday::Monday,
        "tuesday" | "tue" | "tues" => Weekday::Tuesday,
        "wednesday" | "wed" => Weekday::Wednesday,
        "thursday" | "thu" | "thurs" => Weekday::Thursday,
        "friday" | "fri" => Weekday::Friday,
        "saturday" | "sat" => Weekday::Saturday,
        "sunday" | "sun" => Weekday::Sunday,
        _ => return None,
    })
}

/// A point in time as a person or a model writes it: `2026-12-09 15:00`, `2026-12-09T15:00:00`,
/// an RFC 3339 time, `2026-12-09` (09:00), `today 17:00`, `tomorrow`, `friday 14:00`,
/// `in 20 minutes`, `in 2 hours`, `15:30` or `9pm` (today, or tomorrow once passed), or
/// milliseconds since the epoch. Local time unless it carries an offset.
pub fn parse_when(text: &str, now: &ZonedDateTime) -> Option<ZonedDateTime> {
    let local = |dt| resolve_local(now.time_zone(), dt);
    let s = text.trim().to_lowercase();
    let s = s.trim_start_matches("at ").trim_start_matches("on ").trim();
    if s.is_empty() {
        return None;
    }
    if s.len() >= 12 && s.chars().all(|c| c.is_ascii_digit()) {
        return Some(Timestamp::from_millisecond(s.parse().ok()?).ok()?.to_zoned_datetime(now.time_zone().clone()));
    }
    if let Ok(t) = s.parse::<Timestamp>() {
        return Some(t.to_zoned_datetime(now.time_zone().clone()));
    }
    for f in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dt%H:%M:%S", "%Y-%m-%d %H:%M", "%Y-%m-%dt%H:%M"] {
        if let Ok(t) = DateTime::strptime(f, s) {
            return local(t);
        }
    }
    let morning = jiff::civil::time(9, 0, 0, 0);
    if let Ok(d) = Date::strptime("%Y-%m-%d", s) {
        return local(d.to_datetime(morning));
    }
    // "in 20 minutes", "in 2h", "+3d"
    if let Some(rest) = s.strip_prefix("in ").or_else(|| s.strip_prefix('+')) {
        let rest = rest.trim();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let n: i64 = if digits.is_empty() && (rest.starts_with("an ") || rest.starts_with("a ")) {
            1
        } else {
            digits.parse().ok()?
        };
        let unit = rest
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim()
            .trim_start_matches("an ")
            .trim_start_matches("a ");
        let d = match unit {
            "m" | "min" | "mins" | "minute" | "minutes" => SignedDuration::try_from_mins(n)?,
            "h" | "hr" | "hrs" | "hour" | "hours" => SignedDuration::try_from_hours(n)?,
            "d" | "day" | "days" => SignedDuration::try_from_hours(n.checked_mul(24)?)?,
            "w" | "week" | "weeks" => SignedDuration::try_from_hours(n.checked_mul(7 * 24)?)?,
            _ => return None,
        };
        return now.checked_add(d).ok();
    }
    let (head, tail) = s.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((s, ""));
    let tail = tail.trim_start_matches("at ").trim();
    let clock = if tail.is_empty() { Some(morning) } else { parse_clock(tail) };
    let today = now.date();
    match head {
        "today" | "tonight" => {
            let default = if head == "tonight" { jiff::civil::time(20, 0, 0, 0) } else { morning };
            return local(today.to_datetime(if tail.is_empty() { default } else { clock? }));
        }
        "tomorrow" => return local(today.tomorrow().ok()?.to_datetime(clock?)),
        _ => {}
    }
    let (head, rest) = if head == "next" {
        tail.split_once(' ').map(|(a, b)| (a, b.trim())).unwrap_or((tail, ""))
    } else {
        (head, tail)
    };
    if let Some(wd) = weekday(head) {
        let clock = if rest.is_empty() { morning } else { parse_clock(rest.trim_start_matches("at ").trim())? };
        let mut ahead = (7 + wd.to_monday_zero_offset() - today.weekday().to_monday_zero_offset()) % 7;
        if ahead == 0 && local(today.to_datetime(clock)).is_some_and(|t| &t <= now) {
            ahead = 7;
        }
        return local(today.checked_add(ahead.days()).ok()?.to_datetime(clock));
    }
    // a bare clock time: today, or tomorrow when it has passed
    let t = local(today.to_datetime(parse_clock(s)?))?;
    Some(if &t > now { t } else { local(today.tomorrow().ok()?.to_datetime(t.time()))? })
}

pub fn format_when(ms: i64) -> String {
    Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned_datetime(TimeZone::system()).strftime("%a %-d %b %Y %H:%M").to_string())
        .unwrap_or_default()
}

/// The next time a repeating reminder fires after `now`.
fn next_repeat(at: DateTime, repeat: &str, now: &ZonedDateTime) -> Option<ZonedDateTime> {
    let mut next = at;
    for _ in 0..5000 {
        next = match repeat {
            "daily" => next.tomorrow().ok()?,
            "weekdays" => {
                let mut n = next.tomorrow().ok()?;
                while matches!(n.weekday(), Weekday::Saturday | Weekday::Sunday) {
                    n = n.tomorrow().ok()?;
                }
                n
            }
            "weekly" => next.checked_add(1.week()).ok()?,
            "monthly" => next.checked_add(1.month()).ok()?,
            _ => return None,
        };
        if let Some(t) = resolve_local(now.time_zone(), next).filter(|t| t > now) {
            return Some(t);
        }
    }
    None
}

fn clean_repeat(r: Option<&str>) -> Option<String> {
    r.map(|r| r.trim().to_lowercase()).filter(|r| matches!(r.as_str(), "daily" | "weekdays" | "weekly" | "monthly"))
}

// ------------------------------------------------------------------ tasks

pub fn tasks(engine: &Engine) -> Vec<AssistantTask> {
    load(engine, "tasks.json")
}

pub fn task_upsert(
    engine: &Engine,
    p: AssistantTaskUpsertParams,
    thread: Option<&str>,
) -> std::io::Result<AssistantTask> {
    let title = one_line(&p.title, 300);
    if title.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a task needs a title"));
    }
    let notes = p.notes.map(|n| n.trim().chars().take(2000).collect::<String>()).filter(|n| !n.is_empty());
    let _io = IO.lock().unwrap();
    let mut all = tasks(engine);
    let now = now_ms();
    let (task, what) = match p.id.as_deref().and_then(|id| all.iter_mut().find(|t| t.id == id)) {
        Some(t) => {
            let finished = p.done && !t.done;
            t.title = title;
            t.notes = notes;
            t.due = p.due;
            t.completed_at = match (p.done, t.done) {
                (true, true) => t.completed_at,
                (true, false) => Some(now),
                _ => None,
            };
            t.done = p.done;
            (t.clone(), if finished { "Completed task" } else { "Updated task" })
        }
        None => {
            let t = AssistantTask {
                id: new_id("task"),
                title,
                notes,
                due: p.due,
                done: p.done,
                created_at: now,
                completed_at: p.done.then_some(now),
                thread_id: thread.map(String::from),
            };
            all.push(t.clone());
            (t, "Added task")
        }
    };
    save(engine, "tasks.json", &all)?;
    drop(_io);
    log(
        engine,
        "task",
        format!("{what}: {}", task.title),
        task.due.map(|d| format!("due {}", format_when(d))),
        "done",
        thread,
    );
    Ok(task)
}

pub fn task_delete(engine: &Engine, id: &str, thread: Option<&str>) -> std::io::Result<Option<AssistantTask>> {
    let _io = IO.lock().unwrap();
    let mut all = tasks(engine);
    let Some(pos) = all.iter().position(|t| t.id == id) else { return Ok(None) };
    let gone = all.remove(pos);
    save(engine, "tasks.json", &all)?;
    drop(_io);
    log(engine, "task", format!("Removed task: {}", gone.title), None, "done", thread);
    Ok(Some(gone))
}

/// The task a model means by `id`: its id, its number in the open list (1-based), or its title.
fn find_task<'a>(all: &'a [AssistantTask], key: &str) -> Option<&'a AssistantTask> {
    let key = key.trim();
    if let Some(t) = all.iter().find(|t| t.id == key) {
        return Some(t);
    }
    if let Ok(n) = key.trim_start_matches('#').parse::<usize>() {
        return all.iter().filter(|t| !t.done).nth(n.checked_sub(1)?);
    }
    let lower = key.to_lowercase();
    all.iter().find(|t| t.title.to_lowercase() == lower).or_else(|| {
        let mut hits = all.iter().filter(|t| !t.done && t.title.to_lowercase().contains(&lower));
        let first = hits.next()?;
        hits.next().is_none().then_some(first)
    })
}

// ------------------------------------------------------------------ reminders

pub fn reminders(engine: &Engine) -> Vec<AssistantReminder> {
    load(engine, "reminders.json")
}

pub fn reminder_upsert(
    engine: &Engine,
    p: AssistantReminderUpsertParams,
    thread: Option<&str>,
) -> std::io::Result<AssistantReminder> {
    let text = one_line(&p.text, 300);
    if text.is_empty() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a reminder needs a text"));
    }
    let repeat = clean_repeat(p.repeat.as_deref());
    let _io = IO.lock().unwrap();
    let mut all = reminders(engine);
    let (r, what) = match p.id.as_deref().and_then(|id| all.iter_mut().find(|r| r.id == id)) {
        Some(r) => {
            r.text = text;
            r.at = p.at;
            r.repeat = repeat;
            r.done = p.done;
            (r.clone(), if p.done { "Dismissed reminder" } else { "Changed reminder" })
        }
        None => {
            let r = AssistantReminder {
                id: new_id("rem"),
                text,
                at: p.at,
                repeat,
                fired_at: None,
                done: p.done,
                created_at: now_ms(),
                thread_id: thread.map(String::from),
            };
            all.push(r.clone());
            (r, "Set reminder")
        }
    };
    save(engine, "reminders.json", &all)?;
    drop(_io);
    let mut when = format_when(r.at);
    if let Some(rep) = &r.repeat {
        when.push_str(&format!(", {rep}"));
    }
    log(engine, "reminder", format!("{what}: {}", r.text), Some(when), "done", thread);
    Ok(r)
}

pub fn reminder_delete(engine: &Engine, id: &str, thread: Option<&str>) -> std::io::Result<Option<AssistantReminder>> {
    let _io = IO.lock().unwrap();
    let mut all = reminders(engine);
    let Some(pos) = all.iter().position(|r| r.id == id) else { return Ok(None) };
    let gone = all.remove(pos);
    save(engine, "reminders.json", &all)?;
    drop(_io);
    log(engine, "reminder", format!("Cancelled reminder: {}", gone.text), None, "done", thread);
    Ok(Some(gone))
}

/// Fire the reminders that fell due: a notification for each, then the next occurrence for a
/// repeating one. Called by the background scheduler.
pub fn fire_due(engine: &Engine) {
    fire_due_at(engine, &ZonedDateTime::now());
}

pub fn fire_due_at(engine: &Engine, now: &ZonedDateTime) -> Vec<AssistantReminder> {
    let now_ms = now.timestamp().as_millisecond();
    let _io = IO.lock().unwrap();
    let mut all = reminders(engine);
    let mut fired = Vec::new();
    for r in all.iter_mut().filter(|r| !r.done && r.at <= now_ms) {
        fired.push(r.clone());
        r.fired_at = Some(now_ms);
        let next = r.repeat.as_deref().and_then(|rep| {
            let at = now.time_zone().to_datetime(Timestamp::from_millisecond(r.at).ok()?);
            next_repeat(at, rep, now)
        });
        match next {
            Some(t) => r.at = t.timestamp().as_millisecond(),
            None => r.done = true,
        }
    }
    if fired.is_empty() {
        return fired;
    }
    let _ = save(engine, "reminders.json", &all);
    drop(_io);
    let name = profile(engine).name;
    for r in &fired {
        engine.emitter().raw(
            notification::ASSISTANT_NOTIFY,
            &AssistantNotifyNotification {
                kind: "reminder".into(),
                title: format!("{name}: reminder"),
                message: r.text.clone(),
                thread_id: r.thread_id.clone(),
            },
        );
        log(engine, "reminder", format!("Reminded: {}", r.text), None, "done", r.thread_id.as_deref());
    }
    fired
}

// ------------------------------------------------------------------ routines

const MORNING_PROMPT: &str = "Give me my morning briefing. Look at my tasks (overdue first, then due today), today's reminders, and what is planned for today. If a calendar or mail app is connected, check today's events and anything urgent there; otherwise skip that without comment. Keep it short: the three things that matter most today, then the rest as a list. End with one thing you could take off my plate.";
const EVENING_PROMPT: &str = "Give me my end-of-day summary. What got done today (completed tasks and what you did for me), what is still open, and what is due tomorrow. Suggest a short plan for tomorrow and offer to move or re-plan anything that slipped. Keep it short.";
const WEEKLY_PROMPT: &str = "Do my weekly review. Summarize what was completed this week and what you did for me, list what is still open or overdue, and what is coming next week. Point out tasks that have been open for a long time and ask whether to drop them. Suggest three priorities for next week.";

/// A preset schedule (`morning`, `evening`, `weekly`, optionally `@HH:MM`) as (name, cron, prompt).
fn preset(schedule: &str) -> Option<(&'static str, String, &'static str)> {
    let (kind, time) =
        schedule.trim().split_once('@').map(|(k, t)| (k.trim(), Some(t.trim()))).unwrap_or((schedule.trim(), None));
    let (name, default, prompt, dow) = match kind {
        "morning" => ("Morning briefing", "08:00", MORNING_PROMPT, "*"),
        "evening" => ("End-of-day summary", "18:00", EVENING_PROMPT, "*"),
        "weekly" => ("Weekly review", "16:00", WEEKLY_PROMPT, "5"),
        _ => return None,
    };
    let t = parse_clock(time.unwrap_or(default)).or_else(|| parse_clock(default))?;
    Some((name, format!("{} {} * * {dow}", t.minute(), t.hour()), prompt))
}

fn automations(engine: &Engine) -> anyhow::Result<odex_automations::AutomationStore> {
    crate::background::automations(engine)
}

/// Automations that run as the assistant (they run in its workspace).
pub fn routines(engine: &Engine) -> Vec<Automation> {
    automations(engine)
        .map(|s| s.list().into_iter().filter(|a| is_workspace(engine, a.cwd.as_deref())).collect())
        .unwrap_or_default()
}

pub fn routine_upsert(
    engine: &Engine,
    p: AssistantRoutineUpsertParams,
    thread: Option<&str>,
) -> anyhow::Result<Automation> {
    let store = automations(engine)?;
    let (name, schedule, prompt) = match preset(&p.schedule) {
        Some((name, cron, prompt)) => (
            if p.name.trim().is_empty() { name.to_string() } else { p.name.trim().to_string() },
            cron,
            if p.prompt.trim().is_empty() { prompt.to_string() } else { p.prompt.trim().to_string() },
        ),
        None => (p.name.trim().to_string(), p.schedule.trim().to_string(), p.prompt.trim().to_string()),
    };
    if prompt.is_empty() {
        anyhow::bail!("a routine needs a prompt: what to do on each run");
    }
    odex_automations::parse_schedule(&schedule).map_err(|e| anyhow::anyhow!("{e}"))?;
    let existing = p.id.as_deref().filter(|id| !id.is_empty()).and_then(|id| store.get(id));
    if existing.as_ref().is_some_and(|a| !is_workspace(engine, a.cwd.as_deref())) {
        anyhow::bail!("that automation is not an assistant routine");
    }
    let a = Automation {
        id: existing.as_ref().map(|a| a.id.clone()).unwrap_or_default(),
        name: if name.is_empty() { "Routine".into() } else { name },
        schedule,
        target: "project".into(),
        project_id: None,
        thread_id: None,
        cwd: Some(workspace(engine).to_string_lossy().to_string()),
        prompt,
        model: existing.as_ref().and_then(|a| a.model.clone()),
        effort: existing.as_ref().and_then(|a| a.effort),
        permission_mode: PermissionMode::Auto,
        run_mode: RunMode::Local,
        enabled: p.enabled,
        created_at: 0,
        last_run_at: None,
        next_run_at: None,
    };
    let saved = store.upsert(a).map_err(|e| anyhow::anyhow!("{e}"))?;
    let what = if existing.is_some() { "Changed routine" } else { "Created routine" };
    log(engine, "routine", format!("{what}: {}", saved.name), Some(saved.schedule.clone()), "done", thread);
    Ok(saved)
}

pub fn routine_delete(engine: &Engine, id: &str, thread: Option<&str>) -> anyhow::Result<Option<Automation>> {
    let store = automations(engine)?;
    let Some(a) = store.get(id).filter(|a| is_workspace(engine, a.cwd.as_deref())) else { return Ok(None) };
    store.delete(id).map_err(|e| anyhow::anyhow!("{e}"))?;
    log(engine, "routine", format!("Deleted routine: {}", a.name), None, "done", thread);
    Ok(Some(a))
}

// ------------------------------------------------------------------ state for the page

fn planned(tasks: &[AssistantTask], reminders: &[AssistantReminder], routines: &[Automation]) -> Vec<AssistantPlanned> {
    let mut out: Vec<AssistantPlanned> = Vec::new();
    for r in reminders.iter().filter(|r| !r.done) {
        out.push(AssistantPlanned {
            id: r.id.clone(),
            kind: "reminder".into(),
            title: r.text.clone(),
            detail: r.repeat.clone().map(|rep| format!("repeats {rep}")),
            at: Some(r.at),
        });
    }
    for a in routines.iter().filter(|a| a.enabled) {
        out.push(AssistantPlanned {
            id: a.id.clone(),
            kind: "routine".into(),
            title: a.name.clone(),
            detail: odex_automations::parse_schedule(&a.schedule).ok().map(|s| s.describe()),
            at: a.next_run_at,
        });
    }
    for t in tasks.iter().filter(|t| !t.done && t.due.is_some()) {
        out.push(AssistantPlanned {
            id: t.id.clone(),
            kind: "task".into(),
            title: t.title.clone(),
            detail: None,
            at: t.due,
        });
    }
    out.sort_by_key(|p| p.at.unwrap_or(i64::MAX));
    out
}

fn suggestions(
    engine: &Engine,
    p: &AssistantProfile,
    tasks: &[AssistantTask],
    memories: &[AssistantMemory],
    routines: &[Automation],
    now: ZonedDateTime,
) -> Vec<AssistantSuggestion> {
    let mut out = Vec::new();
    let mut add = |id: &str, title: String, prompt: Option<&str>, action: Option<&str>| {
        out.push(AssistantSuggestion {
            id: id.into(),
            title,
            prompt: prompt.map(String::from),
            action: action.map(String::from),
        })
    };
    if !p.onboarded {
        add("setup", "Set up your assistant: give it a name and tell it about you".into(), None, Some("setup"));
    }
    if !p.proactive {
        return out;
    }
    let now_ms = now.timestamp().as_millisecond();
    let end_of_day = resolve_local(now.time_zone(), now.date().at(23, 59, 59, 0))
        .map(|t| t.timestamp().as_millisecond())
        .unwrap_or(now_ms);
    let open: Vec<&AssistantTask> = tasks.iter().filter(|t| !t.done).collect();
    let overdue = open.iter().filter(|t| t.due.is_some_and(|d| d < now_ms)).count();
    let today = open.iter().filter(|t| t.due.is_some_and(|d| d >= now_ms && d <= end_of_day)).count();
    if overdue > 0 {
        add(
            "overdue",
            format!("{overdue} task{} overdue: re-plan them", if overdue == 1 { " is" } else { "s are" }),
            Some("Some of my tasks are overdue. Go through them with me: for each, suggest whether to do it today, move it, or drop it."),
            None,
        );
    }
    if today > 0 {
        add(
            "today",
            format!("{today} task{} due today: plan the day", if today == 1 { " is" } else { "s are" }),
            Some("Plan my day around the tasks that are due today. Suggest an order and what you can do for me."),
            None,
        );
    }
    if !routines.iter().any(|a| a.enabled && a.name.to_lowercase().contains("briefing")) {
        add("briefing", "Get a morning briefing every day".into(), None, Some("routines"));
    }
    if memories.is_empty() && p.about.trim().is_empty() {
        add(
            "about",
            "Tell me how you like to work, so I can remember it".into(),
            Some("Ask me a few short questions about how I work and what I care about, one at a time, and remember the answers."),
            None,
        );
    }
    let connectors = crate::extensions::mcp_config(engine).values().filter(|c| c.enabled != Some(false)).count();
    if connectors == 0 {
        add("connect", "Connect an app (mail, calendar, notes) so I can act there".into(), None, Some("connectors"));
    }
    if open.is_empty() {
        add(
            "braindump",
            "Empty your head: tell me everything on your mind and I will sort it into tasks".into(),
            Some("I am going to list everything on my mind. Turn it into tasks with sensible due dates, and ask about anything unclear."),
            None,
        );
    }
    out
}

pub fn state(engine: &Engine) -> AssistantState {
    let profile = profile(engine);
    let mut tasks = tasks(engine);
    // open tasks first (soonest due first), then finished ones, newest first
    tasks.sort_by_key(|t| (t.done, if t.done { -t.completed_at.unwrap_or(0) } else { t.due.unwrap_or(i64::MAX) }));
    let mut reminders = reminders(engine);
    reminders.sort_by_key(|r| (r.done, r.at));
    let memories = memories(engine);
    let routines = routines(engine);
    AssistantState {
        planned: planned(&tasks, &reminders, &routines),
        suggestions: suggestions(engine, &profile, &tasks, &memories, &routines, ZonedDateTime::now()),
        workspace: workspace(engine).to_string_lossy().to_string(),
        activity: activity(engine, ACTIVITY_SHOWN),
        profile,
        tasks,
        reminders,
        memories,
        routines,
    }
}

// ------------------------------------------------------------------ prompt

/// What the assistant knows right now: who the user is, what it remembers, the clock, open
/// tasks, reminders and routines, and where it may work.
pub fn prompt_context(engine: &Engine) -> String {
    let p = profile(engine);
    let now = ZonedDateTime::now();
    let mut out = String::from("\n# Now\n");
    out.push_str(&format!("{} (local time, UTC{})\n", now.strftime("%A %Y-%m-%d %H:%M"), now.strftime("%:z")));
    if !p.user_name.is_empty() || !p.about.trim().is_empty() {
        out.push_str("\n# The user\n");
        if !p.user_name.is_empty() {
            out.push_str(&format!("Name: {}\n", p.user_name));
        }
        if !p.about.trim().is_empty() {
            out.push_str(p.about.trim());
            out.push('\n');
        }
    }
    let memories = memories(engine);
    if !memories.is_empty() {
        out.push_str("\n# What you remember about the user\n");
        for m in &memories {
            out.push_str(&format!("- {}\n", m.text));
        }
    }
    let now_ms = now.timestamp().as_millisecond();
    let tasks = tasks(engine);
    let mut open: Vec<&AssistantTask> = tasks.iter().filter(|t| !t.done).collect();
    open.sort_by_key(|t| t.due.unwrap_or(i64::MAX));
    if !open.is_empty() {
        out.push_str(&format!("\n# Open tasks ({})\n", open.len()));
        for (i, t) in open.iter().take(25).enumerate() {
            let due = match t.due {
                Some(d) if d < now_ms => format!(" (overdue since {})", format_when(d)),
                Some(d) => format!(" (due {})", format_when(d)),
                None => String::new(),
            };
            out.push_str(&format!("{}. {}{due}\n", i + 1, t.title));
        }
        if open.len() > 25 {
            out.push_str("(more: tasks(action=\"list\"))\n");
        }
    }
    let mut pending: Vec<AssistantReminder> = reminders(engine).into_iter().filter(|r| !r.done).collect();
    pending.sort_by_key(|r| r.at);
    if !pending.is_empty() {
        out.push_str("\n# Reminders set\n");
        for r in pending.iter().take(10) {
            let rep = r.repeat.as_deref().map(|x| format!(", {x}")).unwrap_or_default();
            out.push_str(&format!("- {}: {}{rep}\n", format_when(r.at), r.text));
        }
    }
    let routines = routines(engine);
    if !routines.is_empty() {
        out.push_str("\n# Your routines\n");
        for a in &routines {
            out.push_str(&format!("- {} ({}{})\n", a.name, a.schedule, if a.enabled { "" } else { ", paused" }));
        }
    }
    out.push_str(&format!("\n# Where you work\nWorkspace: {}\n", workspace(engine).display()));
    for f in &p.folders {
        out.push_str(&format!("Allowed folder: {f}\n"));
    }
    if p.proactive {
        out.push_str("\nWhen there is an obvious useful next step you could take for the user, offer it in one line at the end of your answer.\n");
    }
    out
}

pub fn base_prompt(engine: &Engine) -> String {
    PROMPT.replace("{name}", &profile(engine).name)
}

// ------------------------------------------------------------------ tools

fn spec(name: &str, description: &str, parameters: Value) -> ToolSpec {
    ToolSpec { name: name.into(), description: description.into(), parameters }
}

pub const TOOL_NAMES: [&str; 5] = ["memory", "tasks", "reminders", "routines", "notify"];

/// The assistant's own tools, offered in assistant threads.
pub fn tool_specs() -> Vec<ToolSpec> {
    let when = "Local time: \"2026-12-09 15:00\", \"tomorrow 09:00\", \"friday 14:00\" or \"in 20 minutes\".";
    vec![
        spec(
            "memory",
            "What you keep about the user between conversations. remember: save one fact, preference or standing instruction as a short sentence. forget: remove what matches the text (\"everything\" removes all). list: show what is saved.",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["remember", "forget", "list"]},
                "text": {"type": "string", "description": "The sentence to remember, or what to forget."}
            }, "required": ["action"]}),
        ),
        spec(
            "tasks",
            "The user's to-do list. add a task, list them, update one (title, notes, due), complete one, or remove one. Refer to a task by its id, its number in the open list, or its title.",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["add", "list", "update", "complete", "remove"]},
                "title": {"type": "string"},
                "notes": {"type": "string"},
                "due": {"type": "string", "description": format!("When it is due. {when} \"none\" clears it.")},
                "id": {"type": "string", "description": "Which task (update, complete, remove)."}
            }, "required": ["action"]}),
        ),
        spec(
            "reminders",
            "Notify the user at a time. set one (once, or repeating), list them, or cancel one by id or text.",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["set", "list", "cancel"]},
                "text": {"type": "string", "description": "What to remind the user of."},
                "at": {"type": "string", "description": format!("When. {when}")},
                "repeat": {"type": "string", "enum": ["none", "daily", "weekdays", "weekly", "monthly"]},
                "id": {"type": "string", "description": "Which reminder (cancel)."}
            }, "required": ["action"]}),
        ),
        spec(
            "routines",
            "Things you do yourself on a schedule, in a new conversation each time. create one, list them, or delete one by id or name. schedule is a cron expression in local time (minute hour day month weekday): \"0 8 * * *\" every day 08:00, \"0 9 * * 1\" Mondays 09:00, \"*/30 * * * *\" every 30 minutes; or a preset: \"morning\", \"evening\", \"weekly\" (add \"@07:30\" for another time).",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["create", "list", "delete"]},
                "name": {"type": "string"},
                "schedule": {"type": "string"},
                "prompt": {"type": "string", "description": "What to do on each run, written as a request to yourself."},
                "id": {"type": "string", "description": "Which routine (delete)."}
            }, "required": ["action"]}),
        ),
        spec(
            "notify",
            "Show the user a desktop notification, for news they should see while away from this conversation.",
            json!({"type": "object", "properties": {
                "title": {"type": "string"},
                "message": {"type": "string"}
            }, "required": ["message"]}),
        ),
    ]
}

fn outcome(call: &ToolCall, summary: &str, text: String, success: bool) -> ToolOutcome {
    ToolOutcome {
        text,
        meta: ToolMeta {
            tool: call.name.clone(),
            call_id: call.id.clone(),
            args_summary: summary.to_string(),
            success,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).map(str::trim).unwrap_or("")
}

fn memory_tool(engine: &Engine, thread: &str, args: &Value) -> Result<String, String> {
    let text = arg(args, "text");
    match arg(args, "action") {
        "remember" => {
            let (m, new) = remember(engine, text, Some(thread)).map_err(|e| e.to_string())?;
            Ok(if new { format!("Remembered: {}", m.text) } else { format!("Already remembered: {}", m.text) })
        }
        "forget" => {
            let removed = forget(engine, text, Some(thread)).map_err(|e| e.to_string())?;
            Ok(if removed.is_empty() {
                "Nothing saved matches that.".to_string()
            } else {
                format!(
                    "Forgot {}:\n{}",
                    removed.len(),
                    removed.iter().map(|r| format!("- {r}")).collect::<Vec<_>>().join("\n")
                )
            })
        }
        "list" => {
            let all = memories(engine);
            Ok(if all.is_empty() {
                "Nothing saved yet.".to_string()
            } else {
                all.iter().map(|m| format!("- {}", m.text)).collect::<Vec<_>>().join("\n")
            })
        }
        other => Err(format!("unknown action `{other}` (remember, forget, list)")),
    }
}

fn task_line(i: usize, t: &AssistantTask, now: i64) -> String {
    let due = match t.due {
        Some(d) if d < now && !t.done => format!(" (overdue since {})", format_when(d)),
        Some(d) => format!(" (due {})", format_when(d)),
        None => String::new(),
    };
    format!("{}. {}{due} [id {}]", i + 1, t.title, t.id)
}

fn tasks_tool(engine: &Engine, thread: &str, args: &Value) -> Result<String, String> {
    let now = ZonedDateTime::now();
    let due_arg = arg(args, "due");
    let due = match due_arg {
        "" => None,
        "none" | "clear" => Some(None),
        d => Some(Some(
            parse_when(d, &now).ok_or_else(|| format!("could not read the time `{d}`"))?.timestamp().as_millisecond(),
        )),
    };
    let all = tasks(engine);
    let io = |e: std::io::Error| e.to_string();
    match arg(args, "action") {
        "add" => {
            let p = AssistantTaskUpsertParams {
                id: None,
                title: arg(args, "title").to_string(),
                notes: Some(arg(args, "notes").to_string()),
                due: due.flatten(),
                done: false,
            };
            let t = task_upsert(engine, p, Some(thread)).map_err(io)?;
            Ok(format!(
                "Added task: {}{}",
                t.title,
                t.due.map(|d| format!(" (due {})", format_when(d))).unwrap_or_default()
            ))
        }
        "list" => {
            let open: Vec<&AssistantTask> = all.iter().filter(|t| !t.done).collect();
            if open.is_empty() {
                return Ok("No open tasks.".to_string());
            }
            let now_ms = now.timestamp().as_millisecond();
            Ok(open.iter().enumerate().map(|(i, t)| task_line(i, t, now_ms)).collect::<Vec<_>>().join("\n"))
        }
        action @ ("update" | "complete" | "remove") => {
            let key = if arg(args, "id").is_empty() { arg(args, "title") } else { arg(args, "id") };
            let t = find_task(&all, key).ok_or_else(|| format!("no task matches `{key}`; list them first"))?.clone();
            if action == "remove" {
                task_delete(engine, &t.id, Some(thread)).map_err(io)?;
                return Ok(format!("Removed task: {}", t.title));
            }
            let renamed = action == "update" && !arg(args, "title").is_empty() && !arg(args, "id").is_empty();
            let p = AssistantTaskUpsertParams {
                id: Some(t.id.clone()),
                title: if renamed { arg(args, "title").to_string() } else { t.title.clone() },
                notes: if arg(args, "notes").is_empty() {
                    t.notes.clone()
                } else {
                    Some(arg(args, "notes").to_string())
                },
                due: due.unwrap_or(t.due),
                done: action == "complete" || t.done,
            };
            let t = task_upsert(engine, p, Some(thread)).map_err(io)?;
            Ok(if action == "complete" { format!("Completed: {}", t.title) } else { format!("Updated: {}", t.title) })
        }
        other => Err(format!("unknown action `{other}` (add, list, update, complete, remove)")),
    }
}

fn reminders_tool(engine: &Engine, thread: &str, args: &Value) -> Result<String, String> {
    let now = ZonedDateTime::now();
    let io = |e: std::io::Error| e.to_string();
    match arg(args, "action") {
        "set" => {
            let at = arg(args, "at");
            let when = parse_when(at, &now)
                .ok_or_else(|| format!("could not read the time `{at}`; use \"YYYY-MM-DD HH:MM\""))?;
            let repeat = clean_repeat(Some(arg(args, "repeat")));
            if when <= now && repeat.is_none() {
                return Err(format!("{} is in the past", format_when(when.timestamp().as_millisecond())));
            }
            let p = AssistantReminderUpsertParams {
                id: None,
                text: arg(args, "text").to_string(),
                at: when.timestamp().as_millisecond(),
                repeat,
                done: false,
            };
            let r = reminder_upsert(engine, p, Some(thread)).map_err(io)?;
            Ok(format!(
                "Reminder set for {}{}: {}",
                format_when(r.at),
                r.repeat.as_deref().map(|x| format!(" ({x})")).unwrap_or_default(),
                r.text
            ))
        }
        "list" => {
            let mut pending: Vec<AssistantReminder> = reminders(engine).into_iter().filter(|r| !r.done).collect();
            pending.sort_by_key(|r| r.at);
            if pending.is_empty() {
                return Ok("No reminders set.".to_string());
            }
            Ok(pending
                .iter()
                .map(|r| {
                    let rep = r.repeat.as_deref().map(|x| format!(", {x}")).unwrap_or_default();
                    format!("- {}{rep}: {} [id {}]", format_when(r.at), r.text, r.id)
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "cancel" => {
            let key = if arg(args, "id").is_empty() { arg(args, "text") } else { arg(args, "id") };
            let lower = key.to_lowercase();
            let all = reminders(engine);
            let hit = all
                .iter()
                .find(|r| r.id == key)
                .or_else(|| all.iter().find(|r| !r.done && !lower.is_empty() && r.text.to_lowercase().contains(&lower)))
                .ok_or_else(|| format!("no reminder matches `{key}`; list them first"))?;
            reminder_delete(engine, &hit.id, Some(thread)).map_err(io)?;
            Ok(format!("Cancelled reminder: {}", hit.text))
        }
        other => Err(format!("unknown action `{other}` (set, list, cancel)")),
    }
}

fn routines_tool(engine: &Engine, thread: &str, args: &Value) -> Result<String, String> {
    match arg(args, "action") {
        "create" => {
            let p = AssistantRoutineUpsertParams {
                id: None,
                name: arg(args, "name").to_string(),
                schedule: arg(args, "schedule").to_string(),
                prompt: arg(args, "prompt").to_string(),
                enabled: true,
            };
            let a = routine_upsert(engine, p, Some(thread)).map_err(|e| format!("{e:#}"))?;
            let next = a.next_run_at.map(|t| format!("; next run {}", format_when(t))).unwrap_or_default();
            Ok(format!("Routine created: {} ({}){next}", a.name, a.schedule))
        }
        "list" => {
            let all = routines(engine);
            if all.is_empty() {
                return Ok("No routines.".to_string());
            }
            Ok(all
                .iter()
                .map(|a| {
                    let state = if a.enabled { "" } else { ", paused" };
                    let next = a.next_run_at.map(|t| format!(", next {}", format_when(t))).unwrap_or_default();
                    format!("- {} ({}{state}{next}) [id {}]", a.name, a.schedule, a.id)
                })
                .collect::<Vec<_>>()
                .join("\n"))
        }
        "delete" => {
            let key = if arg(args, "id").is_empty() { arg(args, "name") } else { arg(args, "id") };
            let lower = key.to_lowercase();
            let all = routines(engine);
            let hit = all
                .iter()
                .find(|a| a.id == key)
                .or_else(|| all.iter().find(|a| !lower.is_empty() && a.name.to_lowercase() == lower))
                .ok_or_else(|| format!("no routine matches `{key}`; list them first"))?;
            routine_delete(engine, &hit.id, Some(thread)).map_err(|e| format!("{e:#}"))?;
            Ok(format!("Deleted routine: {}", hit.name))
        }
        other => Err(format!("unknown action `{other}` (create, list, delete)")),
    }
}

/// Run one of the assistant's own tools; `None` for any other tool.
pub fn run_tool(engine: &Engine, rt: &ThreadRt, call: &ToolCall, args: &Value, summary: &str) -> Option<ToolOutcome> {
    let res = match call.name.as_str() {
        "memory" => memory_tool(engine, &rt.id, args),
        "tasks" => tasks_tool(engine, &rt.id, args),
        "reminders" => reminders_tool(engine, &rt.id, args),
        "routines" => routines_tool(engine, &rt.id, args),
        "notify" => {
            let message = arg(args, "message");
            if message.is_empty() {
                Err("a notification needs a message".to_string())
            } else {
                let title =
                    if arg(args, "title").is_empty() { profile(engine).name } else { arg(args, "title").to_string() };
                engine.emitter().raw(
                    notification::ASSISTANT_NOTIFY,
                    &AssistantNotifyNotification {
                        kind: "message".into(),
                        title: one_line(&title, 80),
                        message: one_line(message, 300),
                        thread_id: Some(rt.id.clone()),
                    },
                );
                Ok("Notification shown.".to_string())
            }
        }
        _ => return None,
    };
    Some(match res {
        Ok(text) => outcome(call, summary, text, true),
        Err(e) => outcome(call, summary, format!("Error: {e}"), false),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> ZonedDateTime {
        DateTime::strptime("%Y-%m-%d %H:%M", s).unwrap().to_zoned_datetime(TimeZone::system()).unwrap()
    }

    #[test]
    fn times_as_people_write_them() {
        // a Tuesday
        let now = at("2026-12-08 10:30");
        let p = |s: &str| parse_when(s, &now).map(|t| t.strftime("%Y-%m-%d %H:%M").to_string());
        assert_eq!(p("2026-12-09 15:00").as_deref(), Some("2026-12-09 15:00"));
        assert_eq!(p("2026-12-09T15:00:00").as_deref(), Some("2026-12-09 15:00"));
        assert_eq!(p("2026-12-24").as_deref(), Some("2026-12-24 09:00"));
        assert_eq!(p("in 20 minutes").as_deref(), Some("2026-12-08 10:50"));
        assert_eq!(p("in 2h").as_deref(), Some("2026-12-08 12:30"));
        assert_eq!(p("in an hour").as_deref(), Some("2026-12-08 11:30"));
        assert_eq!(p("+3d").as_deref(), Some("2026-12-11 10:30"));
        assert_eq!(p("today 17:00").as_deref(), Some("2026-12-08 17:00"));
        assert_eq!(p("tonight").as_deref(), Some("2026-12-08 20:00"));
        assert_eq!(p("tomorrow").as_deref(), Some("2026-12-09 09:00"));
        assert_eq!(p("Tomorrow at 9:15").as_deref(), Some("2026-12-09 09:15"));
        assert_eq!(p("friday 14:00").as_deref(), Some("2026-12-11 14:00"));
        assert_eq!(p("next monday").as_deref(), Some("2026-12-14 09:00"));
        // the same weekday: later today, or next week once the time has passed
        assert_eq!(p("tuesday 18:00").as_deref(), Some("2026-12-08 18:00"));
        assert_eq!(p("tuesday 09:00").as_deref(), Some("2026-12-15 09:00"));
        // a bare clock time rolls over to tomorrow once passed
        assert_eq!(p("15:30").as_deref(), Some("2026-12-08 15:30"));
        assert_eq!(p("9am").as_deref(), Some("2026-12-09 09:00"));
        assert_eq!(p("9:30 pm").as_deref(), Some("2026-12-08 21:30"));
        assert_eq!(p("soon"), None);
        assert_eq!(p(""), None);
    }

    #[test]
    fn reminders_preserve_instants_and_resolve_dst_in_the_supplied_zone() {
        let spring: ZonedDateTime = "2026-03-07T12:00-05:00[America/New_York]".parse().unwrap();
        let instant = parse_when("2026-03-08T12:30:00.012+02:00", &spring).unwrap();
        assert_eq!(instant.strftime("%F %T").to_string(), "2026-03-08 06:30:00");
        let millis = instant.timestamp().as_millisecond().to_string();
        assert_eq!(parse_when(&millis, &spring), Some(instant));
        assert_eq!(parse_when("tomorrow 02:30", &spring), None);
        let before_gap = spring.date().at(2, 30, 0, 0);
        let next = next_repeat(before_gap, "daily", &spring).unwrap();
        assert_eq!(next.datetime(), jiff::civil::datetime(2026, 3, 9, 2, 30, 0, 0));

        let fall: ZonedDateTime = "2026-10-31T12:00-04:00[America/New_York]".parse().unwrap();
        let repeated = parse_when("tomorrow 01:30", &fall).unwrap();
        assert_eq!(repeated.timestamp(), "2026-11-01T05:30:00Z".parse::<Timestamp>().unwrap());
        assert!(parse_when("in 9223372036854775807 weeks", &fall).is_none());
    }

    #[test]
    fn repeats_skip_to_the_next_future_slot() {
        let fmt = |t: Option<ZonedDateTime>| t.map(|t| t.strftime("%Y-%m-%d %H:%M").to_string());
        // Friday 9:00, checked on the following Monday
        let now = at("2026-12-14 12:00");
        assert_eq!(
            fmt(next_repeat(at("2026-12-11 09:00").datetime(), "daily", &now)).as_deref(),
            Some("2026-12-15 09:00")
        );
        assert_eq!(
            fmt(next_repeat(at("2026-12-11 09:00").datetime(), "weekly", &now)).as_deref(),
            Some("2026-12-18 09:00")
        );
        assert_eq!(
            fmt(next_repeat(at("2026-12-11 09:00").datetime(), "monthly", &now)).as_deref(),
            Some("2027-01-11 09:00")
        );
        // weekdays: Friday's next slot is Monday, which has passed at noon, so Tuesday
        assert_eq!(
            fmt(next_repeat(at("2026-12-11 09:00").datetime(), "weekdays", &now)).as_deref(),
            Some("2026-12-15 09:00")
        );
        assert_eq!(
            fmt(next_repeat(at("2026-12-11 09:00").datetime(), "weekdays", &at("2026-12-11 10:00"))).as_deref(),
            Some("2026-12-14 09:00")
        );
        assert!(next_repeat(at("2026-12-11 09:00").datetime(), "none", &now).is_none());
    }

    #[test]
    fn presets_become_cron() {
        let (name, cron, prompt) = preset("morning").unwrap();
        assert_eq!((name, cron.as_str()), ("Morning briefing", "0 8 * * *"));
        assert!(prompt.contains("briefing"));
        assert_eq!(preset("evening@17:45").unwrap().1, "45 17 * * *");
        assert_eq!(preset("weekly").unwrap().1, "0 16 * * 5");
        assert!(preset("0 8 * * *").is_none());
        for (_, cron, _) in [preset("morning").unwrap(), preset("weekly@9am").unwrap()] {
            odex_automations::parse_schedule(&cron).expect("a preset is a valid schedule");
        }
    }
}
