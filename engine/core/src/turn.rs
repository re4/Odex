//! The agent turn loop.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

use odex_context::{Budget, ContextState, EntryKind, HistoryEntry, PromptInputs};
use odex_llm::loopguard::LoopVerdict;
use odex_llm::types::{ChatEvent, ChatMessage, ChatRequest, ContentPart, FinishReason, Role, ToolSpec};
use odex_llm::{LlmError, ModelHandle};
use odex_protocol::*;

use crate::engine::{EResult, Engine, EngineError};
use crate::rollout::RolloutLine;
use crate::summarizer::ModelSummarizer;
use crate::thread::{new_id, now_ms, RunningTurn, ThreadRt};
use crate::toolexec::{self, TurnCtx};

/// Per-turn overrides from `turn/start`.
#[derive(Debug, Clone, Default)]
pub struct TurnOpts {
    pub swarm: Option<crate::swarm::Participant>,
    // Explicit goal starts, resumes and continuations only. A queued user
    // message or a review never launches workers as a side effect.
    pub goal_step: bool,
    pub mode: TurnMode,
    /// Model for this turn only (the thread's own model is left alone).
    pub model: Option<String>,
    pub effort: Option<ReasoningEffort>,
    pub permission_mode: Option<PermissionMode>,
    /// Synthetic input (goal continuation, automation) — not shown as typed by the user.
    pub synthetic: bool,
    /// Extra text for the model only (review diff, plan approval).
    pub hidden_context: Option<String>,
}

pub async fn start_turn(engine: &Engine, p: TurnStartParams) -> EResult<TurnStartResponse> {
    let rt = engine.thread(&p.thread_id)?;
    let odive = rt.thread().kind == ThreadKind::Odive;
    if odive
        && (!engine.user_settings().computer_use.enabled
            || engine.kill_switch.load(std::sync::atomic::Ordering::SeqCst))
    {
        return Err(EngineError::new(jsonrpc::error_codes::INVALID_PARAMS, "Computer use is off or stopped."));
    }
    if p.input.is_empty() {
        return Err(EngineError::new(jsonrpc::error_codes::INVALID_PARAMS, "input is empty"));
    }
    let opts = TurnOpts { mode: p.mode.unwrap_or_default(), ..Default::default() };
    // Claim the thread, or join the turn that holds it, under one lock: two requests can never
    // both start a turn.
    let claim = {
        let mut running = rt.running.lock().unwrap();
        let mut queue = rt.queue.lock().unwrap();
        // A turn that is finishing up still holds the thread (see `after_turn`). With nothing
        // queued this message simply takes over, and that turn starts nothing more. With
        // messages already waiting it goes behind them: the finishing turn starts the first.
        let joins = match running.as_ref() {
            Some(r) => !r.finishing || !queue.is_empty(),
            None => false,
        };
        if joins {
            let mut input = p.input;
            if p.if_busy.as_deref() == Some("steer") {
                match running.as_ref().map(|r| r.steer.send(input)) {
                    Some(Ok(())) => return Ok(TurnStartResponse { turn: None, queued: false, steered: true }),
                    // A desktop correction must never run as a separate queued task after Stop.
                    Some(Err(_)) if odive => {
                        return Err(EngineError::new(
                            jsonrpc::error_codes::THREAD_BUSY,
                            "Odive is finishing. Send again when it is ready.",
                        ))
                    }
                    // the turn is past taking steering messages: queue instead
                    Some(Err(unsent)) => input = unsent.0,
                    None => unreachable!("joining means a turn holds the thread"),
                }
            }
            queue.push(input);
            let queued = queue.clone();
            drop(queue);
            drop(running);
            engine.emitter().queue(&rt.id, queued);
            return Ok(TurnStartResponse { turn: None, queued: true, steered: false });
        }
        drop(queue);
        Claim::take(&rt, &mut running, opts.mode)
    };
    // per-turn overrides persist on the thread (like upstream)
    if p.model.is_some() || p.effort.is_some() || p.permission_mode.is_some() {
        engine.update_thread(&rt, |t| {
            if let Some(m) = &p.model {
                t.model = Some(m.clone());
            }
            if let Some(e) = p.effort {
                t.effort = Some(e);
            }
            if let Some(pm) = p.permission_mode {
                t.permission_mode = pm;
            }
        });
    }
    let turn = launch(engine, rt, claim, p.input, opts);
    Ok(TurnStartResponse { turn: Some(turn), queued: false, steered: false })
}

pub fn steer(engine: &Engine, rt: &ThreadRt, input: Vec<UserInput>) -> EResult<()> {
    let running = rt.running.lock().unwrap();
    match running.as_ref() {
        Some(r) => {
            r.steer
                .send(input)
                .map_err(|_| EngineError::new(jsonrpc::error_codes::THREAD_BUSY, "turn is finishing"))?;
            Ok(())
        }
        None => {
            drop(running);
            let _ = engine;
            Err(EngineError::new(jsonrpc::error_codes::INVALID_PARAMS, "no turn is running"))
        }
    }
}

pub fn interrupt(rt: &ThreadRt) {
    if let Some(r) = rt.running.lock().unwrap().as_ref() {
        r.cancel.cancel();
    }
    // unblock pending approvals
    let mut pa = rt.pending_approvals.lock().unwrap();
    for p in pa.values_mut() {
        if let Some(tx) = p.reply.take() {
            let _ = tx.send(ApprovalDecision::Abort);
        }
    }
}

/// A thread claimed for a new turn: the turn's record plus what its task needs.
struct Claim {
    turn: Turn,
    cancel: CancellationToken,
    steer_rx: mpsc::UnboundedReceiver<Vec<UserInput>>,
}

impl Claim {
    /// Make a new turn the thread's running turn. The caller holds the `running` lock, so the
    /// check that the thread is free (or is being handed over) and the claim are one step.
    fn take(rt: &ThreadRt, slot: &mut Option<RunningTurn>, mode: TurnMode) -> Claim {
        let turn = Turn {
            id: new_id("turn"),
            thread_id: rt.id.clone(),
            status: TurnStatus::InProgress,
            mode,
            started_at: now_ms(),
            completed_at: None,
            error: None,
            usage: TokenUsage::default(),
            items: vec![],
        };
        let cancel = CancellationToken::new();
        let (tx, steer_rx) = mpsc::unbounded_channel();
        *slot =
            Some(RunningTurn { turn_id: turn.id.clone(), cancel: cancel.clone(), steer: tx, mode, finishing: false });
        Claim { turn, cancel, steer_rx }
    }
}

/// Start a turn in the background and return its initial record, or `None` when a turn is
/// running. A turn that is only finishing up is taken over from: it then starts nothing more
/// (anything queued runs after the new turn).
pub fn spawn_turn(engine: &Engine, rt: Arc<ThreadRt>, input: Vec<UserInput>, opts: TurnOpts) -> Option<Turn> {
    let claim = {
        let mut running = rt.running.lock().unwrap();
        if running.as_ref().is_some_and(|r| !r.finishing) {
            return None;
        }
        Claim::take(&rt, &mut running, opts.mode)
    };
    Some(launch(engine, rt, claim, input, opts))
}

/// Announce a claimed turn and run it in the background.
fn launch(engine: &Engine, rt: Arc<ThreadRt>, claim: Claim, input: Vec<UserInput>, opts: TurnOpts) -> Turn {
    let Claim { turn, cancel, steer_rx } = claim;
    rt.turns.lock().unwrap().push(turn.clone());
    rt.log(RolloutLine::TurnStarted { turn: turn.clone() });
    engine.update_thread(&rt, |t| {
        t.status = ThreadStatus::Running;
        t.last_error = None;
    });
    engine.emitter().turn_started(&rt.id, &turn);
    let goal = rt.thread().goal;
    let e = engine.clone();
    let t2 = turn.clone();
    tokio::spawn(async move {
        // a new worktree's environment setup script finishes before the agent starts
        crate::worktrees::wait_for_setup(&e, &rt, &cancel).await;
        let swarm = opts.swarm.clone();
        let finished = run_turn(&e, rt.clone(), t2, input, opts, cancel, steer_rx).await;
        after_turn(&e, rt, finished, swarm, goal).await;
    });
    turn
}

/// Decide what a thread does once the turn `finished` is over, in one step with respect to
/// `start_turn`: a queued message first, else `fallback` (a goal or stop-hook continuation),
/// else nothing. With nothing to start the thread is released when `release` is set; otherwise
/// the finished turn keeps it (more work, such as a Stop hook, comes before the final decision).
///
/// Returns whether the thread has its next turn: one started here, or one that someone else
/// started while this turn was finishing up (then nothing is started beside it, and whatever
/// is queued runs when that turn ends).
fn hand_over(
    engine: &Engine,
    rt: &Arc<ThreadRt>,
    finished: &str,
    fallback: Option<(Vec<UserInput>, TurnOpts)>,
    release: bool,
) -> bool {
    let (claim, input, opts, dequeued) = {
        let mut running = rt.running.lock().unwrap();
        if running.as_ref().is_some_and(|r| r.turn_id != finished) {
            return true;
        }
        let mut queue = rt.queue.lock().unwrap();
        let (input, opts, dequeued) = if !queue.is_empty() {
            (queue.remove(0), TurnOpts::default(), Some(queue.clone()))
        } else if let Some((input, opts)) =
            fallback.filter(|_| !running.as_ref().is_some_and(|r| r.cancel.is_cancelled()))
        {
            (input, opts, None)
        } else {
            if release {
                *running = None;
            }
            return false;
        };
        drop(queue);
        (Claim::take(rt, &mut running, opts.mode), input, opts, dequeued)
    };
    if let Some(left) = dequeued {
        engine.emitter().queue(&rt.id, left);
    }
    launch(engine, rt.clone(), claim, input, opts);
    true
}

/// Lets a thread go when the turn that held it is done finishing up, however that ends.
struct ReleaseThread {
    rt: Arc<ThreadRt>,
    turn_id: String,
}

impl Drop for ReleaseThread {
    fn drop(&mut self) {
        let mut running = self.rt.running.lock().unwrap_or_else(|e| e.into_inner());
        // only if it still holds the thread: a turn that took over is left alone
        if running.as_ref().is_some_and(|r| r.turn_id == self.turn_id) {
            *running = None;
        }
    }
}

/// Everything the UI and follow-up logic need about a finished turn.
pub struct Finished {
    pub turn: Turn,
    pub final_text: String,
    pub mode: TurnMode,
}

struct StreamUi {
    engine: Engine,
    thread_id: String,
    turn_id: String,
    agent: Option<(String, String)>,
    reasoning: Option<(String, String)>,
}

impl StreamUi {
    fn on(&mut self, ev: &ChatEvent) {
        let em = self.engine.emitter();
        match ev {
            ChatEvent::ContentDelta(s) if !s.is_empty() => {
                if self.agent.is_none() {
                    let id = new_id("item");
                    em.item_started(
                        &self.thread_id,
                        &self.turn_id,
                        &ThreadItem::AgentMessage { id: id.clone(), text: String::new() },
                    );
                    self.agent = Some((id, String::new()));
                }
                let (id, text) = self.agent.as_mut().unwrap();
                text.push_str(s);
                em.item_delta(&self.thread_id, &self.turn_id, id, ItemDelta::AgentMessage { text: s.clone() });
            }
            ChatEvent::ReasoningDelta(s) if !s.is_empty() => {
                if self.reasoning.is_none() {
                    let id = new_id("item");
                    em.item_started(
                        &self.thread_id,
                        &self.turn_id,
                        &ThreadItem::Reasoning { id: id.clone(), text: String::new() },
                    );
                    self.reasoning = Some((id, String::new()));
                }
                let (id, text) = self.reasoning.as_mut().unwrap();
                text.push_str(s);
                em.item_delta(&self.thread_id, &self.turn_id, id, ItemDelta::Reasoning { text: s.clone() });
            }
            ChatEvent::Retrying { attempt, reason, delay_ms } => {
                // discard partial output: complete partial items empty (the UI hides them)
                self.discard();
                let id = new_id("item");
                let item = ThreadItem::Notice {
                    id,
                    level: NoticeLevel::Warning,
                    message: format!(
                        "Reconnecting… (attempt {attempt}, retrying in {:.1}s): {reason}",
                        *delay_ms as f64 / 1000.0
                    ),
                    code: Some("reconnecting".into()),
                };
                em.item_started(&self.thread_id, &self.turn_id, &item);
                em.item_completed(&self.thread_id, &self.turn_id, &item);
                if let Some(rt) = self.engine.loaded(&self.thread_id) {
                    self.engine.set_status(&rt, ThreadStatus::Reconnecting);
                }
            }
            _ => {}
        }
    }

    fn discard(&mut self) {
        let em = self.engine.emitter();
        if let Some((id, _)) = self.agent.take() {
            em.item_completed(&self.thread_id, &self.turn_id, &ThreadItem::AgentMessage { id, text: String::new() });
        }
        if let Some((id, _)) = self.reasoning.take() {
            em.item_completed(&self.thread_id, &self.turn_id, &ThreadItem::Reasoning { id, text: String::new() });
        }
    }
}

fn emit_item(engine: &Engine, rt: &ThreadRt, turn_id: &str, item: ThreadItem) {
    let em = engine.emitter();
    em.item_started(&rt.id, turn_id, &item);
    complete_item(engine, rt, turn_id, item);
}

pub fn complete_item(engine: &Engine, rt: &ThreadRt, turn_id: &str, item: ThreadItem) {
    engine.emitter().item_completed(&rt.id, turn_id, &item);
    rt.upsert_item(turn_id, &item);
    rt.log(RolloutLine::Item { turn_id: turn_id.to_string(), item: item.clone() });
    match &item {
        ThreadItem::AgentMessage { text, .. } => engine.store.index_content(&rt.id, text),
        ThreadItem::UserMessage { content, .. } => engine.store.index_content(&rt.id, &inputs_text(content)),
        _ => {}
    }
}

pub fn notice(
    engine: &Engine,
    rt: &ThreadRt,
    turn_id: &str,
    level: NoticeLevel,
    message: impl Into<String>,
    code: Option<&str>,
) {
    emit_item(
        engine,
        rt,
        turn_id,
        ThreadItem::Notice { id: new_id("item"), level, message: message.into(), code: code.map(String::from) },
    );
}

/// Say in the thread which on-demand MCP servers a message brought in, and why.
fn announce_mcp(engine: &Engine, rt: &ThreadRt, turn_id: &str, loaded: Vec<(String, String)>) {
    for (server, reason) in loaded {
        notice(
            engine,
            rt,
            turn_id,
            NoticeLevel::Info,
            format!("Loaded the {server} MCP tools: {reason}."),
            Some("mcpLoaded"),
        );
    }
}

pub fn inputs_text(inputs: &[UserInput]) -> String {
    let mut s = String::new();
    for i in inputs {
        match i {
            UserInput::Text { text } => s.push_str(text),
            UserInput::File { path, .. } | UserInput::Mention { path } | UserInput::LocalImage { path } => {
                s.push_str(&format!(" @{path}"))
            }
            UserInput::Skill { name } => s.push_str(&format!(" ${name}")),
            UserInput::ReviewComments { comments } => s.push_str(&format!(" [{} review comments]", comments.len())),
            UserInput::BrowserComment { comment, .. } => s.push_str(comment),
            _ => {}
        }
    }
    s.trim().to_string()
}

/// Build the model-facing user message from inputs.
pub async fn build_user_message(
    engine: &Engine,
    t: &Thread,
    inputs: &[UserInput],
    vision: bool,
    cancel: &CancellationToken,
) -> ChatMessage {
    let cwd = PathBuf::from(&t.cwd);
    let mut parts: Vec<ContentPart> = Vec::new();
    let mut text = String::new();
    let push_text = |text: &mut String, s: &str| {
        if !text.is_empty() && !text.ends_with('\n') {
            text.push('\n');
        }
        text.push_str(s);
    };
    let mut images: Vec<(String, String)> = Vec::new(); // (label, data url)
    for inp in inputs {
        match inp {
            UserInput::Text { text: t2 } => {
                push_text(&mut text, t2);
                // `/name arguments` of a plugin: the user's line stays as typed, the command's prompt follows
                if let Some((plugin, cmd, args)) = crate::plugins::command_for_text(engine, t2) {
                    let prompt = crate::plugins::expand_command(&cmd, &args);
                    push_text(
                        &mut text,
                        &format!("<command name=\"{}\" plugin=\"{plugin}\">\n{prompt}\n</command>", cmd.name),
                    );
                }
            }
            UserInput::Image { url, name } => {
                images.push((name.clone().unwrap_or_else(|| "pasted image".into()), url.clone()))
            }
            UserInput::LocalImage { path } => {
                let p = odex_tools::edit::resolve(&cwd, path);
                match odex_tools::load_image_data_url(&p, 1568) {
                    Ok((url, _, _)) => images.push((path.clone(), url)),
                    Err(e) => push_text(&mut text, &format!("[could not attach image {path}: {e}]")),
                }
            }
            UserInput::File { path, .. } | UserInput::Mention { path } if !path.is_empty() => {
                let p = odex_tools::edit::resolve(&cwd, path);
                if p.is_dir() {
                    let listing = odex_file_search::list_dir(&p, 2, 200).unwrap_or_default();
                    push_text(&mut text, &format!("<directory path=\"{path}\">\n{listing}\n</directory>"));
                } else if is_image(&p) {
                    if let Ok((url, _, _)) = odex_tools::load_image_data_url(&p, 1568) {
                        images.push((path.clone(), url));
                    }
                } else {
                    match std::fs::metadata(&p) {
                        Ok(m) if m.len() <= 48 * 1024 => match odex_file_search::read_file_paged(&p, 1, 2000, 2000) {
                            Ok(page) if !page.is_binary => {
                                push_text(&mut text, &format!("<file path=\"{path}\">\n{}\n</file>", page.text));
                            }
                            _ => push_text(
                                &mut text,
                                &format!("[Attached file: {path} (binary); inspect it with tools if needed]"),
                            ),
                        },
                        Ok(m) => push_text(
                            &mut text,
                            &format!("[Attached file: {path} ({} KB); read it with read_file]", m.len() / 1024),
                        ),
                        Err(_) => push_text(&mut text, &format!("[Mentioned path not found: {path}]")),
                    }
                }
            }
            UserInput::File { .. } | UserInput::Mention { .. } => {}
            UserInput::Skill { name } => {
                let root = engine.thread_root(t);
                let s = engine.thread_settings(t);
                match crate::skills::find(engine, Some(&root), &s, name) {
                    Some((info, body)) => push_text(
                        &mut text,
                        &format!("<skill name=\"{}\" path=\"{}\">\n{}\n</skill>", info.name, info.path, body.trim()),
                    ),
                    None => push_text(&mut text, &format!("[skill `{name}` not found]")),
                }
            }
            UserInput::McpResource { server, uri } => {
                push_text(&mut text, &crate::extensions::mcp_resource_text(engine, server, uri).await);
            }
            UserInput::Appshot { title, app, image_url, ui_tree } => {
                push_text(
                    &mut text,
                    &format!(
                        "[Appshot of window \"{title}\"{}]",
                        app.as_ref().map(|a| format!(" ({a})")).unwrap_or_default()
                    ),
                );
                if let Some(tree) = ui_tree {
                    push_text(&mut text, &format!("<ui_tree>\n{tree}\n</ui_tree>"));
                }
                images.push((format!("appshot {title}"), image_url.clone()));
            }
            UserInput::BrowserComment { url, selector, bounds, comment, screenshot_url } => {
                let mut c = format!("[Comment on page {url}");
                if let Some(s) = selector {
                    c.push_str(&format!(", element `{s}`"));
                }
                if let Some(b) = bounds {
                    c.push_str(&format!(", region x={:.0} y={:.0} w={:.0} h={:.0}", b.x, b.y, b.width, b.height));
                }
                c.push_str(&format!("]\n{comment}"));
                push_text(&mut text, &c);
                if let Some(s) = screenshot_url {
                    images.push(("page comment".into(), s.clone()));
                }
            }
            UserInput::ReviewComments { comments } => {
                let mut c = String::from("Review comments on the current changes (address each one):\n");
                for rc in comments {
                    let loc = match (rc.line, rc.end_line) {
                        (Some(a), Some(b)) if b != a => format!("{}:{a}-{b}", rc.path),
                        (Some(a), _) => format!("{}:{a}", rc.path),
                        _ => rc.path.clone(),
                    };
                    c.push_str(&format!("- {loc}: {}\n", rc.body));
                    if let Some(sn) = &rc.snippet {
                        c.push_str(&format!("  ```\n{}\n  ```\n", sn.trim_end()));
                    }
                }
                push_text(&mut text, &c);
            }
        }
    }
    if !images.is_empty() && !vision {
        // main model can't see images: describe them with the vision role
        for (label, url) in images.drain(..) {
            let desc = describe_image(engine, t, &url, "Describe this image in detail for an agent that cannot see it. Transcribe any visible text, UI labels, errors and layout.", cancel).await;
            push_text(&mut text, &format!("[Image: {label}]\n{desc}"));
        }
    }
    parts.push(ContentPart::Text { text });
    for (_, url) in images {
        parts.push(ContentPart::ImageUrl { url });
    }
    ChatMessage {
        role: Role::User,
        content: parts,
        tool_calls: vec![],
        tool_call_id: None,
        name: None,
        reasoning: None,
    }
}

fn is_image(p: &Path) -> bool {
    matches!(
        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
        Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
    )
}

/// Ask the vision role to describe an image (used when `main` can't see).
pub async fn describe_image(
    engine: &Engine,
    t: &Thread,
    url: &str,
    prompt: &str,
    cancel: &CancellationToken,
) -> String {
    let Some(h) = engine.role_model(ModelRole::Vision, Some(t)).filter(|h| h.model.capabilities.vision) else {
        return "(no vision-capable model is configured, so the image could not be described; assign one to the `vision` role)".into();
    };
    let req = ChatRequest {
        messages: vec![ChatMessage {
            role: Role::User,
            content: vec![ContentPart::ImageUrl { url: url.into() }, ContentPart::Text { text: prompt.into() }],
            tool_calls: vec![],
            tool_call_id: None,
            name: None,
            reasoning: None,
        }],
        max_tokens: Some(1024),
        effort: Some(ReasoningEffort::None),
        ..Default::default()
    };
    match h.client.chat(&h.model, &req, cancel).await {
        Ok(r) => r.content,
        Err(e) => format!("(image description failed: {e})"),
    }
}

/// Context management before a model call. Returns false if the context
/// could not be brought under budget (caller fails the turn).
pub async fn manage_context(
    engine: &Engine,
    rt: &ThreadRt,
    turn_id: &str,
    handle: &ModelHandle,
    inputs: &PromptInputs<'_>,
    ctx: &mut ContextState,
    forced: Option<(CompactionTrigger, Option<String>)>,
) -> bool {
    let t = rt.thread();
    let s = engine.thread_settings(&t).context;
    let budget = Budget::new(handle.context_window, handle.model.max_output_tokens, &s);
    let b = budget.budget() as f64;
    let mut changed = false;

    let est = ctx.estimate(inputs) as f64;
    if forced.is_none() && est >= s.prune_at * b {
        let target = ((s.prune_at - 0.25).max(0.3) * b) as u32;
        let rep = ctx.prune(inputs, &s, target, false);
        changed |= rep.stubbed > 0 || rep.reasoning_dropped > 0;
        tracing::debug!(thread = %rt.id, "pruned {} → {}", rep.before, rep.after);
    }
    let est = ctx.estimate(inputs) as f64;
    let trigger = match &forced {
        Some((tr, _)) => Some(*tr),
        None if est >= s.compact_at * b => Some(CompactionTrigger::Auto),
        None => None,
    };
    if let Some(trigger) = trigger {
        let focus = forced.as_ref().and_then(|f| f.1.clone());
        changed |=
            run_compaction(engine, rt, turn_id, ctx, inputs, handle.context_window, trigger, focus.as_deref()).await;
    }
    if (ctx.estimate(inputs) as f64) > b {
        // Tier 3 locally (estimate says we'd overflow)
        emergency(engine, rt, turn_id, ctx, inputs, handle, budget).await;
        changed = true;
    }
    if changed {
        rt.log(RolloutLine::Checkpoint { state: ctx.clone() });
    }
    ctx.estimate(inputs) <= budget.budget()
}

#[allow(clippy::too_many_arguments)]
async fn run_compaction(
    engine: &Engine,
    rt: &ThreadRt,
    turn_id: &str,
    ctx: &mut ContextState,
    inputs: &PromptInputs<'_>,
    window: u32,
    trigger: CompactionTrigger,
    focus: Option<&str>,
) -> bool {
    let t = rt.thread();
    let s = engine.thread_settings(&t).context;
    if ctx.plan_compaction(odex_context::keep_recent_for(window, &s, trigger)).is_none() {
        if trigger == CompactionTrigger::Manual {
            notice(
                engine,
                rt,
                turn_id,
                NoticeLevel::Info,
                "Nothing to compact yet: the conversation is already short.",
                None,
            );
        }
        return false; // nothing old enough to summarize
    }
    let item_id = new_id("item");
    let n = ctx.summary.as_ref().map(|x| x.number + 1).unwrap_or(1);
    let before = ctx.estimate(inputs);
    let em = engine.emitter();
    let started = ThreadItem::ContextCompaction {
        id: item_id.clone(),
        summary_number: n,
        tokens_before: before,
        tokens_after: before,
        trigger,
        llm: true,
        status: ItemStatus::InProgress,
    };
    em.item_started(&rt.id, turn_id, &started);
    let prev_status = t.status;
    engine.set_status(rt, ThreadStatus::Compacting);
    // working-set snapshot for the pinned block
    let mut pinned = inputs.pinned.clone();
    pinned.working_set = crate::workspace::working_set(&t.cwd, &rt.files_touched()).await;
    let inputs2 = PromptInputs { pinned: &pinned, ..*inputs };
    let summarizer = engine.role_model(ModelRole::Compactor, Some(&t)).map(|h| ModelSummarizer::new(engine.clone(), h));
    let out = odex_context::compact(
        ctx,
        summarizer.as_ref().map(|s| s as &dyn odex_context::Summarizer),
        &inputs2,
        &s,
        window,
        trigger,
        focus,
        Some(turn_id.to_string()),
    )
    .await;
    engine.set_status(rt, if prev_status == ThreadStatus::Compacting { ThreadStatus::Running } else { prev_status });
    let (after, llm, ok) = match &out {
        Some(o) => (o.record.tokens_after, o.llm, true),
        None => (before, false, false),
    };
    let item = ThreadItem::ContextCompaction {
        id: item_id,
        summary_number: n,
        tokens_before: before,
        tokens_after: after,
        trigger,
        llm,
        status: if ok { ItemStatus::Completed } else { ItemStatus::Failed },
    };
    complete_item(engine, rt, turn_id, item);
    ok
}

async fn emergency(
    engine: &Engine,
    rt: &ThreadRt,
    turn_id: &str,
    ctx: &mut ContextState,
    inputs: &PromptInputs<'_>,
    handle: &ModelHandle,
    budget: Budget,
) {
    let t = rt.thread();
    let s = engine.thread_settings(&t).context;
    let target = (budget.budget() as f64 * 0.6) as u32;
    // 1. prune aggressively
    ctx.prune(inputs, &s, target, true);
    // 2. compact
    if ctx.estimate(inputs) > target {
        run_compaction(engine, rt, turn_id, ctx, inputs, handle.context_window, CompactionTrigger::Emergency, None)
            .await;
    }
    // 3. hard-trim oldest non-pinned items
    if ctx.estimate(inputs) > target {
        ctx.emergency_trim(inputs, target);
    }
    rt.log(RolloutLine::Checkpoint { state: ctx.clone() });
}

/// The thread as a turn sees it: with the turn's own model when it has one. A review runs on
/// the reviewer model this way, without changing the model the thread itself is set to.
fn turn_thread(rt: &ThreadRt, opts: &TurnOpts) -> Thread {
    let mut t = rt.thread();
    if let Some(model) = &opts.model {
        t.model = Some(model.clone());
    }
    t
}

async fn run_turn(
    engine: &Engine,
    rt: Arc<ThreadRt>,
    mut turn: Turn,
    input: Vec<UserInput>,
    opts: TurnOpts,
    cancel: CancellationToken,
    mut steer_rx: mpsc::UnboundedReceiver<Vec<UserInput>>,
) -> Finished {
    let mode = opts.mode;
    let turn_index = rt.next_turn_index();
    let mut final_text = String::new();
    let t0 = turn_thread(&rt, &opts);
    let odive = t0.kind == ThreadKind::Odive;

    // Undo snapshot before anything changes.
    let settings = engine.thread_settings(&t0);
    if settings.undo_snapshots && !odive {
        crate::workspace::snapshot_turn(&t0.cwd, &rt.id, &turn.id).await;
    }

    // User message
    let mut main = engine.main_model(&t0);
    if main.is_err() {
        // Nothing to run on, as far as the last probe knows. That may be old: a server that was
        // down when Odex started lists no models until it is asked again. So ask once more.
        engine.refresh_providers().await;
        main = engine.main_model(&t0);
    }
    let vision = main.as_ref().map(|h| h.model.capabilities.vision).unwrap_or(false);
    let mut user_msg = build_user_message(engine, &t0, &input, vision, &cancel).await;
    // what the editor shows, for a message the user typed (`/ide-context`)
    if t0.ide_context && !opts.synthetic && mode != TurnMode::Review {
        if let Some(ctx) = crate::ide_context::for_thread(engine, &t0) {
            let text = crate::ide_context::render(&ctx, Path::new(&t0.cwd));
            user_msg.content.insert(0, ContentPart::Text { text: format!("{text}\n\n") });
        }
    }
    if let Some(h) = &opts.hidden_context {
        user_msg.content.insert(0, ContentPart::Text { text: format!("{h}\n\n") });
    }
    // UserPromptSubmit hooks may block or add context
    let hook = crate::hooks_rt::run(
        engine,
        &rt,
        HookEvent::UserPromptSubmit,
        serde_json::json!({"prompt": inputs_text(&input)}),
        None,
    )
    .await;
    if hook.blocked {
        let user_item = ThreadItem::UserMessage { id: new_id("item"), content: input.clone(), steer: false };
        emit_item(engine, &rt, &turn.id, user_item);
        notice(
            engine,
            &rt,
            &turn.id,
            NoticeLevel::Warning,
            format!("A hook blocked this prompt: {}", hook.reason.clone().unwrap_or_default()),
            Some("hookBlocked"),
        );
        turn.status = TurnStatus::Completed;
        turn.completed_at = Some(now_ms());
        return Finished { turn, final_text: String::new(), mode };
    }
    for c in &hook.additional_context {
        user_msg.content.push(ContentPart::Text { text: format!("\n\n[hook context]\n{c}") });
    }
    let user_item = ThreadItem::UserMessage { id: new_id("item"), content: input.clone(), steer: false };
    if !opts.synthetic || mode == TurnMode::Review {
        emit_item(engine, &rt, &turn.id, user_item);
    } else {
        notice(engine, &rt, &turn.id, NoticeLevel::Info, inputs_text(&input), Some("synthetic"));
    }
    crate::model_watch::on_turn_start(engine, &rt, &turn.id, main.as_ref().ok());
    let text = inputs_text(&input);
    {
        let mut ot = rt.original_task.lock().unwrap();
        if ot.is_none() && !opts.synthetic {
            *ot = Some(text.clone());
            rt.log(RolloutLine::Pinned { original_task: ot.clone() });
        }
    }
    if t0.preview.is_empty() && !text.is_empty() {
        let preview: String = text.chars().take(160).collect();
        engine.update_thread(&rt, |t| t.preview = preview);
    }
    if t0.name.is_none() && settings.auto_title && !opts.synthetic && t0.kind != ThreadKind::Subagent {
        crate::followups::spawn_title(engine.clone(), rt.clone(), text.clone());
    }
    {
        let mut ctx = rt.ctx.lock().await;
        let entry = HistoryEntry::new(&turn.id, turn_index, EntryKind::User, user_msg);
        index_entry(engine, &rt, &entry);
        rt.log(RolloutLine::History { entry: entry.clone() });
        let est = main.as_ref().map(|h| engine.registry.estimator(&h.model.key)).unwrap_or_default();
        ctx.push(entry, &est, settings.context.max_images);
    }
    rt.arg_failures.lock().unwrap().clear();
    *rt.missing_command.lock().unwrap() = None;
    rt.loop_guard.lock().unwrap().reset();
    announce_mcp(engine, &rt, &turn.id, crate::extensions::activate_mcp_for_input(engine, &rt, &t0, &text, &input));

    let mut inbox_cursor = 0;
    if opts.goal_step && !cancel.is_cancelled() {
        if let (Some(goal), Ok(model)) = (
            t0.goal
                .as_ref()
                .filter(|g| g.status == "active" && g.swarm_workers > 0 && !crate::followups::budget_reached(g, 0)),
            &main,
        ) {
            match crate::swarm::assist_goal(engine, &rt, &turn, goal, model.key(), &cancel).await {
                Ok((reports, usage)) => {
                    // Each worker records its own usage in the global ledger.
                    // Include that spend in this goal's budget exactly once.
                    turn.usage.add(&usage);
                    let total = engine.update_thread(&rt, |t| t.usage.add(&usage)).usage;
                    engine.emitter().token_usage(&rt.id, &turn.id, usage, total);
                    if !cancel.is_cancelled() {
                        push_nudge(engine, &rt, &turn.id, turn_index, &reports).await;
                    }
                }
                Err(e) => {
                    notice(engine, &rt, &turn.id, NoticeLevel::Warning, &e.message, Some("goalSwarm"));
                    turn.status = TurnStatus::Completed;
                    turn.completed_at = Some(now_ms());
                    return Finished { turn, final_text: format!("GOAL: BLOCKED: {}", e.message), mode };
                }
            }
        }
    }
    if let Some(lead) = opts.swarm.as_ref().filter(|m| m.is_lead()) {
        if main.is_ok() && !cancel.is_cancelled() {
            let result = lead.coordinate(engine, &rt, &turn.id, &cancel).await;
            if !cancel.is_cancelled() {
                push_nudge(engine, &rt, &turn.id, turn_index, &result).await;
            }
        }
    }
    let mut overflow_retries = 0u32;
    let mut rejected_message_limit = None;
    let mut max_tokens_cap: Option<u32> = None;
    let mut empty_responses = 0u32;
    let mut status = TurnStatus::Completed;
    let mut error: Option<TurnError> = None;
    let mut steps = 0u32;
    // Keep the prompt prefix stable while commands update the project cache.
    let mut tool_summary = None;
    let mut redirected = None;

    'outer: loop {
        if cancel.is_cancelled() {
            status = TurnStatus::Interrupted;
            break;
        }
        // steering messages
        while let Some(inp) = redirected.take().or_else(|| steer_rx.try_recv().ok()) {
            let t = turn_thread(&rt, &opts);
            let vision = engine.main_model(&t).map(|h| h.model.capabilities.vision).unwrap_or(false);
            let msg = build_user_message(engine, &t, &inp, vision, &cancel).await;
            let loaded = crate::extensions::activate_mcp_for_input(engine, &rt, &t, &inputs_text(&inp), &inp);
            emit_item(engine, &rt, &turn.id, ThreadItem::UserMessage { id: new_id("item"), content: inp, steer: true });
            announce_mcp(engine, &rt, &turn.id, loaded);
            let mut ctx = rt.ctx.lock().await;
            let entry = HistoryEntry::new(&turn.id, turn_index, EntryKind::Steer, msg);
            index_entry(engine, &rt, &entry);
            rt.log(RolloutLine::History { entry: entry.clone() });
            ctx.push(entry, &Default::default(), settings.context.max_images);
        }
        let t = turn_thread(&rt, &opts);
        // Check between model requests as well as between turns. A long tool
        // chain must not keep spending after the user-specified budget runs out.
        if t.goal
            .as_ref()
            .is_some_and(|g| g.status == "active" && crate::followups::budget_reached(g, turn.usage.total_tokens))
            || opts.swarm.as_ref().is_some_and(|member| member.goal_budget_reached())
        {
            notice(
                engine,
                &rt,
                &turn.id,
                NoticeLevel::Warning,
                "Goal budget reached. Edit the goal to continue.",
                Some("goalBudget"),
            );
            break;
        }
        let s = engine.thread_settings(&t);
        let handle = match engine.main_model(&t) {
            Ok(h) => h,
            Err(e) => {
                status = TurnStatus::Failed;
                error = Some(TurnError { message: e.message.clone(), code: Some("modelUnavailable".into()) });
                emit_item(engine, &rt, &turn.id, ThreadItem::Error { id: new_id("item"), message: e.message });
                break;
            }
        };
        let mut tools: Vec<ToolSpec> =
            toolexec::tool_specs(engine, &rt, &t, &s, Some(&handle), handle.model.tool_profile, mode);
        if let Some(member) = &opts.swarm {
            member.tools(&mut tools);
            if let Some(messages) = member.inbox(&mut inbox_cursor, false) {
                push_nudge(engine, &rt, &turn.id, turn_index, &messages).await;
            }
        }
        let mut system = engine.system_parts(&t, &s, mode);
        if tools.iter().any(|spec| spec.name == "project_tools") {
            system.extra.push_str(tool_summary.get_or_insert_with(|| crate::toolchain::prompt(engine, &t, &s)));
        }
        let pinned = engine.pinned(&rt, &s);
        let est = engine.registry.estimator(&handle.model.key);
        let inputs = PromptInputs {
            system: &system,
            tools: &tools,
            pinned: &pinned,
            estimator: &est,
            reasoning_history: handle.model.reasoning_history,
            current_turn: turn_index,
        };
        // context management before every model call
        let message_limit = if handle.client.provider.wire_api == WireApi::Chat {
            rejected_message_limit.or_else(|| engine.registry.chat_message_limit(&handle.model))
        } else {
            None
        };
        let mut reduced = None;
        let (messages, context, raw_est) = {
            let mut ctx = rt.ctx.lock().await;
            if !manage_context(engine, &rt, &turn.id, &handle, &inputs, &mut ctx, None).await {
                tracing::warn!(thread = %rt.id, "context still over budget after all tiers");
            }
            let mut msgs = ctx.build_messages(&inputs);
            if let Some(limit) = message_limit.filter(|&limit| msgs.len() > limit) {
                let Some((candidate, shorter)) = ctx.compact_for_message_limit(&inputs, limit, &turn.id) else {
                    let message = format!(
                        "This endpoint accepts {limit} messages. The latest task and its tool results cannot fit together. Try a model with a higher message limit."
                    );
                    status = TurnStatus::Failed;
                    error = Some(TurnError { message: message.clone(), code: Some("contextOverflow".into()) });
                    emit_item(engine, &rt, &turn.id, ThreadItem::Error { id: new_id("item"), message });
                    break;
                };
                tracing::info!(
                    limit,
                    before = msgs.len(),
                    after = shorter.len(),
                    "fitting chat to provider message limit"
                );
                reduced = Some(candidate);
                msgs = shorter;
            }
            let active = reduced.as_ref().unwrap_or(&ctx);
            let (context, raw) = engine.context_for_prompt(&rt, active, &s, Some(&handle), &inputs);
            (msgs, context, raw)
        };
        let prompt_est = context.used;
        engine.emitter().context_updated(&rt.id, context);
        let budget = Budget::new(handle.context_window, handle.model.max_output_tokens, &s.context);
        let mut max_tokens = budget.max_tokens_for(prompt_est, handle.model.max_output_tokens);
        if let Some(cap) = max_tokens_cap {
            max_tokens = max_tokens.min(cap);
        }
        let max_tokens = max_tokens.max(64);
        let effort = t.effort;
        let req = ChatRequest {
            messages,
            tools: tools.clone(),
            max_tokens: Some(max_tokens),
            effort,
            include_reasoning: handle.model.reasoning_history != ReasoningHistory::Drop,
            ..Default::default()
        };
        let chars = odex_llm::tokens::char_count(&req.messages, &req.tools);
        let mut ui = StreamUi {
            engine: engine.clone(),
            thread_id: rt.id.clone(),
            turn_id: turn.id.clone(),
            agent: None,
            reasoning: None,
        };
        let step_cancel = if odive { cancel.child_token() } else { cancel.clone() };
        let res = {
            let mut sink = |ev: ChatEvent| ui.on(&ev);
            let stream = handle.client.stream_chat(&handle.model, &req, &step_cancel, &mut sink);
            if odive {
                crate::odive::interruptible(stream, &step_cancel, &mut steer_rx, &mut redirected).await
            } else {
                stream.await
            }
        };
        if rt.thread().status == ThreadStatus::Reconnecting {
            engine.set_status(&rt, ThreadStatus::Running);
        }
        if redirected.is_some() {
            ui.discard();
            continue;
        }
        let resp = match res {
            Ok(r) => r,
            Err(LlmError::Cancelled) => {
                // keep what was streamed
                if let Some((id, text)) = ui.agent.take() {
                    complete_item(engine, &rt, &turn.id, ThreadItem::AgentMessage { id, text });
                }
                if let Some((id, text)) = ui.reasoning.take() {
                    complete_item(engine, &rt, &turn.id, ThreadItem::Reasoning { id, text });
                }
                status = TurnStatus::Interrupted;
                break;
            }
            Err(LlmError::ContextOverflow(o)) => {
                ui.discard();
                overflow_retries += 1;
                if overflow_retries > 4 {
                    status = TurnStatus::Failed;
                    error = Some(TurnError {
                        message: format!("Context overflow persisted after recovery: {}", o.message),
                        code: Some("contextOverflow".into()),
                    });
                    emit_item(
                        engine,
                        &rt,
                        &turn.id,
                        ThreadItem::Error { id: new_id("item"), message: o.message.clone() },
                    );
                    break;
                }
                if o.max_tokens_only {
                    // the prompt fits; just ask for fewer output tokens
                    let room = match (o.max_context, o.prompt_tokens) {
                        (Some(m), Some(p)) => m.saturating_sub(p + budget.margin).max(64),
                        _ => max_tokens / 2,
                    };
                    max_tokens_cap = Some(room);
                } else {
                    // estimation was wrong: calibrate and run the emergency path
                    let mut ctx = rt.ctx.lock().await;
                    if let Some(p) = o.prompt_tokens {
                        ctx.observe_usage(p, raw_est);
                        ctx.last_exact = None;
                        engine.registry.calibrate(&handle.model.key, chars, p);
                    } else {
                        ctx.correction = (ctx.correction * 1.25).min(3.0);
                    }
                    notice(
                        engine,
                        &rt,
                        &turn.id,
                        NoticeLevel::Warning,
                        "The request exceeded the model's context window; recovering automatically.",
                        Some("contextOverflow"),
                    );
                    emergency(engine, &rt, &turn.id, &mut ctx, &inputs, &handle, budget).await;
                }
                continue;
            }
            Err(e) => {
                ui.discard();
                // Legacy gateways may only reveal the limit in a 400. Retry
                // the same model step once, without appending new user input.
                if let Some(limit) = e.chat_message_limit().filter(|&limit| {
                    rejected_message_limit.is_none()
                        && handle.client.provider.wire_api == WireApi::Chat
                        && req.messages.len() > limit
                }) {
                    rejected_message_limit = Some(limit);
                    continue;
                }
                status = TurnStatus::Failed;
                let msg = e.to_string();
                error = Some(TurnError { message: msg.clone(), code: Some(e.code().into()) });
                emit_item(engine, &rt, &turn.id, ThreadItem::Error { id: new_id("item"), message: msg });
                break;
            }
        };
        // Only commit a shorter context after the gateway accepted it.
        if let Some(candidate) = reduced {
            let record = candidate.compactions.last().expect("message compaction recorded");
            let item = ThreadItem::ContextCompaction {
                id: new_id("item"),
                summary_number: record.summary_number,
                tokens_before: record.tokens_before,
                tokens_after: record.tokens_after,
                trigger: record.trigger,
                llm: record.llm,
                status: ItemStatus::Completed,
            };
            rt.log(RolloutLine::Checkpoint { state: candidate.clone() });
            *rt.ctx.lock().await = candidate;
            emit_item(engine, &rt, &turn.id, item);
        }
        overflow_retries = 0;
        steps += 1;

        // usage accounting + calibration
        if let Some(u) = resp.usage {
            turn.usage.add(&u);
            if let Some(member) = &opts.swarm {
                member.record_usage(u);
            }
            let total = engine.update_thread(&rt, |t| t.usage.add(&u)).usage;
            engine.store.record_usage(&handle.model.key, &u);
            engine.emitter().token_usage(&rt.id, &turn.id, u, total);
            if u.input_tokens > 0 {
                engine.registry.calibrate(&handle.model.key, chars, u.input_tokens as u32);
                let mut ctx = rt.ctx.lock().await;
                ctx.observe_usage(u.input_tokens as u32, raw_est);
            }
        }

        // finalize streamed items with the authoritative text
        let reasoning_text = resp.reasoning.clone();
        if let Some((id, _)) = ui.reasoning.take() {
            complete_item(engine, &rt, &turn.id, ThreadItem::Reasoning { id, text: reasoning_text.clone() });
        } else if !reasoning_text.is_empty() {
            emit_item(
                engine,
                &rt,
                &turn.id,
                ThreadItem::Reasoning { id: new_id("item"), text: reasoning_text.clone() },
            );
        }
        let content = resp.content.trim().to_string();
        if let Some((id, _)) = ui.agent.take() {
            complete_item(engine, &rt, &turn.id, ThreadItem::AgentMessage { id, text: content.clone() });
        } else if !content.is_empty() {
            emit_item(engine, &rt, &turn.id, ThreadItem::AgentMessage { id: new_id("item"), text: content.clone() });
        }
        if resp.fallback_parsed && steps == 1 {
            tracing::info!("tool calls recovered by the fallback parser for {}", handle.model.key);
        }

        // record assistant step
        let mut amsg = ChatMessage::assistant_tool_calls(Some(content.clone()), resp.tool_calls.clone());
        if !reasoning_text.is_empty() {
            amsg.reasoning = Some(reasoning_text);
        }
        {
            let mut ctx = rt.ctx.lock().await;
            let entry = HistoryEntry::new(&turn.id, turn_index, EntryKind::Assistant, amsg);
            index_entry(engine, &rt, &entry);
            rt.log(RolloutLine::History { entry: entry.clone() });
            ctx.push(entry, &est, s.context.max_images);
        }

        if resp.tool_calls.is_empty() {
            if content.is_empty() && resp.reasoning.is_empty() {
                empty_responses += 1;
                if empty_responses <= 2 {
                    push_nudge(
                        engine,
                        &rt,
                        &turn.id,
                        turn_index,
                        "Your last response was empty. Continue the task, or summarize the result if you are done.",
                    )
                    .await;
                    continue;
                }
            }
            if resp.finish_reason == Some(FinishReason::Length) && content.len() < 20 {
                push_nudge(engine, &rt, &turn.id, turn_index, "Your output hit the token limit. Continue concisely.")
                    .await;
                continue;
            }
            let verdict = rt.loop_guard.lock().unwrap().observe_text(&content);
            match verdict {
                LoopVerdict::Nudge(n) => {
                    push_nudge(engine, &rt, &turn.id, turn_index, &n).await;
                    continue;
                }
                LoopVerdict::Stop(m) => {
                    notice(engine, &rt, &turn.id, NoticeLevel::Warning, m, Some("loopBreaker"));
                }
                LoopVerdict::Ok => {}
            }
            if let Some(messages) = opts.swarm.as_ref().and_then(|m| m.inbox(&mut inbox_cursor, true)) {
                push_nudge(engine, &rt, &turn.id, turn_index, &messages).await;
                continue;
            }
            if odive {
                // Close the receiver while holding the same lock as senders, so an
                // acknowledged correction cannot disappear behind a final text reply.
                let _running = rt.running.lock().unwrap();
                if !steer_rx.is_empty() {
                    continue;
                }
                steer_rx.close();
            }
            final_text = content;
            break;
        }

        // tool calls
        let call_verdict = rt.loop_guard.lock().unwrap().observe_calls(&resp.tool_calls);
        match call_verdict {
            LoopVerdict::Ok => {}
            LoopVerdict::Nudge(n) => {
                notice(
                    engine,
                    &rt,
                    &turn.id,
                    NoticeLevel::Warning,
                    "Repeated identical tool calls detected; nudging the model.",
                    Some("loopBreaker"),
                );
                // still answer the calls (results must exist), then nudge
                for c in &resp.tool_calls {
                    record_tool_result(engine, &rt, &turn.id, turn_index, c, &format!("Not executed: {n}"), None, &s)
                        .await;
                }
                push_nudge(engine, &rt, &turn.id, turn_index, &n).await;
                continue;
            }
            LoopVerdict::Stop(m) => {
                for c in &resp.tool_calls {
                    record_tool_result(
                        engine,
                        &rt,
                        &turn.id,
                        turn_index,
                        c,
                        "Not executed: loop breaker stopped the turn.",
                        None,
                        &s,
                    )
                    .await;
                }
                notice(engine, &rt, &turn.id, NoticeLevel::Error, m.clone(), Some("loopBreaker"));
                status = TurnStatus::Failed;
                error = Some(TurnError { message: m, code: Some("loop".into()) });
                break;
            }
        }
        let tctx = TurnCtx {
            swarm: opts.swarm.clone(),
            turn_id: turn.id.clone(),
            turn_index,
            cancel: step_cancel,
            model: handle.clone(),
            mode,
            settings: Arc::new(s.clone()),
            tools: tools.clone(),
        };
        for call in &resp.tool_calls {
            let changed = odive && (redirected.is_some() || !steer_rx.is_empty());
            if cancel.is_cancelled() || changed {
                record_tool_result(
                    engine,
                    &rt,
                    &turn.id,
                    turn_index,
                    call,
                    if changed {
                        "Skipped because the user changed instructions."
                    } else {
                        "Not executed: the user interrupted the turn."
                    },
                    None,
                    &s,
                )
                .await;
                continue;
            }
            let tool = toolexec::run_tool(engine, &rt, &tctx, call);
            let outcome = if odive {
                crate::odive::interruptible(tool, &tctx.cancel, &mut steer_rx, &mut redirected).await
            } else {
                tool.await
            };
            let abort = outcome.abort_turn && redirected.is_none();
            let nudge = outcome.nudge.clone();
            {
                let mut ctx = rt.ctx.lock().await;
                let tool_msg = ChatMessage::tool_result(call.id.clone(), call.name.clone(), outcome.text.clone());
                let entry = HistoryEntry::new(&turn.id, turn_index, EntryKind::ToolResult, tool_msg)
                    .with_tool(outcome.meta.clone());
                index_entry(engine, &rt, &entry);
                rt.log(RolloutLine::History { entry: entry.clone() });
                ctx.push(entry, &est, s.context.max_images);
                if !outcome.images.is_empty() {
                    let mut m =
                        ChatMessage::user(format!("[image result of {}({})]", call.name, outcome.meta.args_summary));
                    for url in &outcome.images {
                        m.content.push(ContentPart::ImageUrl { url: url.clone() });
                    }
                    let img_entry = HistoryEntry::new(&turn.id, turn_index, EntryKind::Image, m);
                    rt.log(RolloutLine::History { entry: img_entry.clone() });
                    ctx.push(img_entry, &est, s.context.max_images);
                }
            }
            if let Some(n) = nudge {
                push_nudge(engine, &rt, &turn.id, turn_index, &n).await;
            }
            if abort {
                status = TurnStatus::Interrupted;
                // answer remaining calls so history stays well-formed
                let idx = resp.tool_calls.iter().position(|c| c.id == call.id).unwrap_or(0);
                for c in &resp.tool_calls[idx + 1..] {
                    record_tool_result(
                        engine,
                        &rt,
                        &turn.id,
                        turn_index,
                        c,
                        "Not executed: the user stopped the turn.",
                        None,
                        &s,
                    )
                    .await;
                }
                break 'outer;
            }
        }
        if cancel.is_cancelled() {
            status = TurnStatus::Interrupted;
            break;
        }
    }

    // plan / review results
    if status == TurnStatus::Completed {
        match mode {
            TurnMode::Plan if !final_text.is_empty() => {
                emit_item(
                    engine,
                    &rt,
                    &turn.id,
                    ThreadItem::ProposedPlan { id: new_id("item"), markdown: final_text.clone(), approved: false },
                );
            }
            TurnMode::Review => {
                crate::workspace::emit_review(engine, &rt, &turn.id, &final_text).await;
            }
            _ => {}
        }
    }

    turn.status = status;
    turn.error = error;
    turn.completed_at = Some(now_ms());
    Finished { turn, final_text, mode }
}

pub async fn push_nudge(engine: &Engine, rt: &ThreadRt, turn_id: &str, turn_index: u32, text: &str) {
    let _ = engine;
    let mut ctx = rt.ctx.lock().await;
    let entry =
        HistoryEntry::new(turn_id, turn_index, EntryKind::Nudge, ChatMessage::user(format!("[system note] {text}")));
    rt.log(RolloutLine::History { entry: entry.clone() });
    ctx.push(entry, &Default::default(), 2);
}

#[allow(clippy::too_many_arguments)]
async fn record_tool_result(
    engine: &Engine,
    rt: &ThreadRt,
    turn_id: &str,
    turn_index: u32,
    call: &odex_llm::types::ToolCall,
    text: &str,
    meta: Option<odex_context::ToolMeta>,
    s: &odex_config::Settings,
) {
    let _ = engine;
    let meta = meta.unwrap_or_else(|| odex_context::ToolMeta {
        tool: call.name.clone(),
        call_id: call.id.clone(),
        args_summary: String::new(),
        success: false,
        ..Default::default()
    });
    let mut ctx = rt.ctx.lock().await;
    let entry = HistoryEntry::new(
        turn_id,
        turn_index,
        EntryKind::ToolResult,
        ChatMessage::tool_result(call.id.clone(), call.name.clone(), text),
    )
    .with_tool(meta);
    rt.log(RolloutLine::History { entry: entry.clone() });
    ctx.push(entry, &Default::default(), s.context.max_images);
}

/// Index an entry for `recall` (full text, including tool outputs).
fn index_entry(engine: &Engine, rt: &ThreadRt, e: &HistoryEntry) {
    let label = match e.kind {
        EntryKind::User | EntryKind::Steer => "user".to_string(),
        EntryKind::Assistant => "assistant".to_string(),
        EntryKind::ToolResult => {
            format!("tool {}", e.tool.as_ref().map(|t| format!("{} {}", t.tool, t.args_summary)).unwrap_or_default())
        }
        EntryKind::Nudge => "note".to_string(),
        EntryKind::Image => "image".to_string(),
    };
    let mut text = e.text();
    for c in &e.msg.tool_calls {
        text.push_str(&format!("\n{}({})", c.name, c.arguments));
    }
    engine.store.index_recall(&rt.id, &e.id, e.turn_index, &label, &text);
}

async fn after_turn(
    engine: &Engine,
    rt: Arc<ThreadRt>,
    f: Finished,
    swarm: Option<crate::swarm::Participant>,
    goal: Option<Goal>,
) {
    let turn = f.turn.clone();
    if rt.thread().kind == ThreadKind::Odive {
        engine.ext.forget_screenshot(&rt.id);
    }
    // The turn is over but keeps the thread, marked as finishing, until `hand_over` below has
    // decided what follows. Letting go first would let a message that arrives during the work
    // here start a turn of its own, which the queued message or continuation would then run
    // beside. Whatever happens on the way (a panicking hook included), the thread is let go.
    let _release = ReleaseThread { rt: rt.clone(), turn_id: turn.id.clone() };
    if *rt.deleted.lock().unwrap() {
        return;
    }
    // reject approvals still pending
    rt.pending_approvals.lock().unwrap().clear();
    {
        let mut turns = rt.turns.lock().unwrap();
        if let Some(t) = turns.iter_mut().find(|t| t.id == turn.id) {
            let items = std::mem::take(&mut t.items);
            *t = turn.clone();
            t.items = items;
        }
    }
    rt.log(RolloutLine::TurnCompleted { turn: turn.clone() });
    let last_error = turn.error.as_ref().map(|e| e.message.clone());
    let failed = turn.status == TurnStatus::Failed;
    let thread = engine.update_thread(&rt, |t| {
        t.status = if failed { ThreadStatus::Error } else { ThreadStatus::Idle };
        t.unread = true;
        t.last_error = last_error.clone();
        if let Some(g) = &mut t.goal {
            crate::followups::goal_after_turn(g, goal.as_ref(), &f);
        }
    });
    // Only allow another turn to take over once this one's approvals, status
    // and goal checkpoint have been finalized.
    if let Some(r) = rt.running.lock().unwrap().as_mut().filter(|r| r.turn_id == turn.id) {
        r.finishing = true;
    }
    engine.emitter().turn_completed(&rt.id, &turn);
    // Persist fresh usage calibration once per turn, off the streaming path.
    let registry = engine.registry.clone();
    tokio::task::spawn_blocking(move || registry.save_cache());
    engine.emit_context(&rt).await;

    // diff stats for the review pane
    if thread.kind != ThreadKind::Odive {
        if let Some(stats) = crate::workspace::diff_stats(&thread.cwd).await {
            engine.update_thread(&rt, |t| t.diff_stats = Some(stats));
            engine.emitter().diff_updated(&rt.id, Some(&turn.id), stats);
        }
    }
    engine.subagents.finished(&rt.id, &f.final_text, turn.status);
    if let Some(member) = swarm {
        member.finish(engine, &rt, &turn, &f.final_text);
    }

    let completed = turn.status == TurnStatus::Completed;
    let synthetic = || TurnOpts { synthetic: true, ..Default::default() };
    // Queued follow-ups go first, then an active goal's next step.
    let goal_next = thread.goal.as_ref().filter(|g| completed && g.status == "active").map(|g| {
        vec![UserInput::text(format!(
            "[goal] Continue working toward the goal: {}. Check progress, then take the next concrete step.",
            g.objective
        ))]
    });
    // Stop hooks can ask the agent to keep going; the thread stays claimed while they run.
    let stop_hooks = completed && thread.kind != ThreadKind::Subagent;
    if hand_over(
        engine,
        &rt,
        &turn.id,
        goal_next.map(|input| (input, TurnOpts { goal_step: true, ..synthetic() })),
        !stop_hooks,
    ) {
        return;
    }
    if stop_hooks {
        let hook = crate::hooks_rt::run(
            engine,
            &rt,
            HookEvent::Stop,
            serde_json::json!({"final_message": f.final_text}),
            None,
        )
        .await;
        let streak = rt.stop_hook_streak.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let again = if hook.blocked && streak < 3 {
            let reason = hook.reason.unwrap_or_else(|| "A stop hook asked you to continue.".into());
            Some((vec![UserInput::text(format!("[stop hook] {reason}"))], synthetic()))
        } else {
            rt.stop_hook_streak.store(0, std::sync::atomic::Ordering::SeqCst);
            None
        };
        // a message queued while the hook ran goes before the hook's continuation
        if hand_over(engine, &rt, &turn.id, again, true) {
            return;
        }
    }
    if completed && f.mode == TurnMode::Default && !matches!(thread.kind, ThreadKind::Subagent | ThreadKind::Odive) {
        let s = engine.thread_settings(&thread);
        if s.follow_up_suggestions {
            crate::followups::spawn_followups(engine.clone(), rt.clone(), f.final_text.clone());
        }
        crate::background::schedule_memory_proposal(engine.clone(), rt.clone());
    }
}
