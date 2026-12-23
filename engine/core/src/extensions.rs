//! Tools beyond the built-ins: MCP (with lazy loading), computer use and
//! browser use.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use serde_json::{json, Value};

use odex_browser_bridge::{BrowserOptions, BrowserSession, CdpEvent, CdpTransport, TabInfo};
use odex_config::Settings;
use odex_context::ToolMeta;
use odex_llm::types::{ToolCall, ToolSpec};
use odex_llm::ModelHandle;
use odex_mcp_client::{McpEvent, McpManager, Scope};
use odex_protocol::*;

use crate::approval;
use crate::engine::Engine;
use crate::thread::ThreadRt;
use crate::toolexec::{ToolOutcome, TurnCtx};
use crate::turn::complete_item;

type DynSession = BrowserSession<Arc<dyn CdpTransport>>;

pub struct Extensions {
    pub mcp: McpManager,
    browsers: Mutex<HashMap<String, Arc<DynSession>>>,
    /// Last screenshot geometry per thread (for coordinate mapping).
    last_shot: Mutex<HashMap<String, odex_computer_use::Screenshot>>,
    headless: tokio::sync::Mutex<Option<(tokio::process::Child, String)>>,
}

impl Extensions {
    pub(crate) fn forget_screenshot(&self, thread_id: &str) {
        self.last_shot.lock().unwrap().remove(thread_id);
    }

    pub fn new(token_store: std::path::PathBuf) -> (Self, tokio::sync::mpsc::UnboundedReceiver<McpEvent>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (
            Self {
                mcp: McpManager::new(token_store, tx),
                browsers: Mutex::new(HashMap::new()),
                last_shot: Mutex::new(HashMap::new()),
                headless: tokio::sync::Mutex::new(None),
            },
            rx,
        )
    }
}

/// Forward MCP events to the client.
pub async fn pump_mcp_events(engine: Engine, mut rx: tokio::sync::mpsc::UnboundedReceiver<McpEvent>) {
    while let Some(ev) = rx.recv().await {
        match ev {
            McpEvent::Status(s) => {
                engine.emitter().raw(notification::MCP_STATUS_UPDATED, &McpStatusNotification { server: s })
            }
            McpEvent::ToolsChanged { .. } => {}
            McpEvent::Log { server, line } => tracing::debug!(target: "mcp", "{server}: {line}"),
            McpEvent::Elicitation { server, message, schema, respond } => {
                let e2 = engine.clone();
                tokio::spawn(async move {
                    let params =
                        ElicitationRequestParams { thread_id: None, server, message, requested_schema: schema };
                    let resp = e2
                        .emitter()
                        .request(server_request::ELICITATION_REQUEST, &params)
                        .await
                        .ok()
                        .and_then(|v| serde_json::from_value::<ElicitationResponse>(v).ok())
                        .unwrap_or(ElicitationResponse { action: "cancel".into(), content: None });
                    let _ = respond.send(resp);
                });
            }
            McpEvent::Progress { .. } => {}
        }
    }
}

/// MCP servers from config plus enabled, trusted plugins.
pub fn mcp_config(engine: &Engine) -> std::collections::BTreeMap<String, config_types::McpServerToml> {
    let mut servers = engine.user_settings().mcp_servers;
    for (name, cfg) in crate::plugins::mcp_servers(engine) {
        // a server the user already runs from their own config is not started a second time
        if servers.values().any(|own| own.enabled != Some(false) && same_target(own, &cfg)) {
            continue;
        }
        servers.entry(name).or_insert(cfg);
    }
    servers
}

/// Two entries that start the same server: the same URL, or the same command line.
fn same_target(a: &config_types::McpServerToml, b: &config_types::McpServerToml) -> bool {
    match (&a.url, &b.url) {
        (Some(x), Some(y)) => x.trim_end_matches('/') == y.trim_end_matches('/'),
        (None, None) => a.command.is_some() && a.command == b.command && a.args == b.args,
        _ => false,
    }
}

pub async fn sync_mcp(engine: &Engine) {
    let servers = mcp_config(engine);
    engine.ext.mcp.set_servers(servers).await;
}

// ------------------------------------------------------------------ specs

fn spec(name: &str, description: &str, parameters: Value) -> ToolSpec {
    ToolSpec { name: name.into(), description: description.into(), parameters }
}

pub(crate) fn computer_specs() -> Vec<ToolSpec> {
    let window = json!({"type": "string", "description": "Window handle from window(op=list), or an app name like \"notepad.exe\"."});
    vec![
        spec(
            "screenshot",
            "Capture a screenshot of a window (works in the background), a monitor or the whole screen. Coordinates in later mouse calls refer to the latest screenshot.",
            json!({"type": "object", "properties": {
                "target": {"type": "string", "enum": ["window", "screen", "monitor"]},
                "window": window.clone(), "monitor": {"type": "integer"}
            }}),
        ),
        spec(
            "ui_tree",
            "Read a window's accessibility (UI Automation) tree: element ids, roles, names, values, states. Prefer this plus ui_action over mouse/keyboard.",
            json!({"type": "object", "properties": {"window": window.clone(), "depth": {"type": "integer"}, "filter": {"type": "string"}}, "required": ["window"]}),
        ),
        spec(
            "ui_action",
            "Act on an element from ui_tree without moving the user's mouse: invoke (click), focus, set_value, toggle, expand, collapse, select, scroll_into_view.",
            json!({"type": "object", "properties": {
                "window": window.clone(), "element": {"type": "string"},
                "action": {"type": "string", "enum": ["invoke", "focus", "set_value", "toggle", "expand", "collapse", "select", "scroll_into_view"]},
                "value": {"type": "string"}
            }, "required": ["window", "element", "action"]}),
        ),
        spec(
            "mouse",
            "Real mouse input (takes over the cursor; use only when ui_action can't). x/y are in the latest screenshot's coordinates; or give `target` to have the vision model locate an element.",
            json!({"type": "object", "properties": {
                "action": {"type": "string", "enum": ["move", "click", "double_click", "right_click", "drag", "scroll"]},
                "x": {"type": "number"}, "y": {"type": "number"}, "to_x": {"type": "number"}, "to_y": {"type": "number"},
                "dx": {"type": "integer"}, "dy": {"type": "integer"}, "target": {"type": "string"}, "window": window.clone()
            }, "required": ["action"]}),
        ),
        spec(
            "keyboard",
            "Real keyboard input to the focused window: `text` to type, or `keys` like \"ctrl+s\", \"enter\". Never type passwords.",
            json!({"type": "object", "properties": {"text": {"type": "string"}, "keys": {"type": "string"}, "window": window.clone()}}),
        ),
        spec(
            "window",
            "Manage windows: list, focus, move, resize, minimize, maximize, restore, close, launch (app name or path).",
            json!({"type": "object", "properties": {
                "op": {"type": "string", "enum": ["list", "focus", "move", "resize", "minimize", "maximize", "restore", "close", "launch"]},
                "window": window, "app": {"type": "string"}, "x": {"type": "integer"}, "y": {"type": "integer"},
                "width": {"type": "integer"}, "height": {"type": "integer"}
            }, "required": ["op"]}),
        ),
        spec(
            "clipboard",
            "Get or set the clipboard text.",
            json!({"type": "object", "properties": {"op": {"type": "string", "enum": ["get", "set"]}, "text": {"type": "string"}}, "required": ["op"]}),
        ),
        spec("wait", "Wait for the UI to settle.", json!({"type": "object", "properties": {"ms": {"type": "integer"}}, "required": ["ms"]})),
    ]
}

fn browser_specs(developer: bool) -> Vec<ToolSpec> {
    let target = |extra: Value| {
        let mut p = json!({"ref": {"type": "string", "description": "Element ref from browser_snapshot, e.g. e12."}, "selector": {"type": "string"}});
        if let (Value::Object(a), Value::Object(b)) = (&mut p, extra) {
            a.extend(b);
        }
        json!({"type": "object", "properties": p})
    };
    let mut v = vec![
        spec(
            "browser_navigate",
            "Open a URL in the in-app browser (local dev servers and public pages).",
            json!({"type": "object", "properties": {"url": {"type": "string"}}, "required": ["url"]}),
        ),
        spec(
            "browser_snapshot",
            "Get the page's accessibility/DOM outline with element refs for clicking and typing.",
            json!({"type": "object", "properties": {}}),
        ),
        spec(
            "browser_click",
            "Click an element (by ref or selector) or a point.",
            target(json!({"x": {"type": "number"}, "y": {"type": "number"}})),
        ),
        spec(
            "browser_type",
            "Type text into an element; submit=true presses Enter. Never enter passwords or payment details.",
            {
                let mut t = target(json!({"text": {"type": "string"}, "submit": {"type": "boolean"}}));
                t["required"] = json!(["text"]);
                t
            },
        ),
        spec(
            "browser_select",
            "Choose an option in a <select> element.",
            target(json!({"value": {"type": "string"}, "label": {"type": "string"}})),
        ),
        spec(
            "browser_scroll",
            "Scroll the page or an element into view.",
            target(json!({"dx": {"type": "integer"}, "dy": {"type": "integer"}})),
        ),
        spec(
            "browser_screenshot",
            "Screenshot the current page.",
            json!({"type": "object", "properties": {"full_page": {"type": "boolean"}}}),
        ),
        spec(
            "browser_console",
            "Recent console messages and exceptions from the page.",
            json!({"type": "object", "properties": {}}),
        ),
        spec(
            "browser_network",
            "Recent network requests (method, URL, status).",
            json!({"type": "object", "properties": {}}),
        ),
    ];
    if developer {
        v.push(spec(
            "browser_eval",
            "Evaluate JavaScript in the page (developer mode).",
            json!({"type": "object", "properties": {"expression": {"type": "string"}}, "required": ["expression"]}),
        ));
    }
    v
}

/// A short form of a server's purpose for tool descriptions (they repeat per tool).
fn short_purpose(p: &str) -> String {
    let head = p.split(" (").next().unwrap_or(p).trim();
    if head.chars().count() > 72 {
        format!("{}…", head.chars().take(72).collect::<String>())
    } else {
        head.to_string()
    }
}

fn mcp_tool_spec(t: &odex_mcp_client::McpTool, scope: Option<&Scope>) -> ToolSpec {
    let mut desc = t.description.clone().unwrap_or_default();
    if desc.len() > 1500 {
        desc = format!("{}…", desc.chars().take(1500).collect::<String>());
    }
    let tag = match scope.and_then(|s| s.purpose.as_deref()) {
        Some(p) => format!("[MCP {} | only for: {}]", t.server, short_purpose(p)),
        None => format!("[MCP {}]", t.server),
    };
    ToolSpec {
        name: t.qualified_name.clone(),
        description: format!("{tag} {desc}"),
        parameters: t.sanitized_schema.clone(),
    }
}

/// The MCP tools a thread may see.
pub struct McpView {
    /// Enabled tools of always-on servers and of on-demand servers loaded into the thread.
    pub tools: Vec<odex_mcp_client::McpTool>,
    pub scopes: std::collections::BTreeMap<String, Scope>,
    /// On-demand servers with tools that are not loaded into the thread (sorted).
    pub dormant: Vec<String>,
    /// On-demand servers loaded into the thread (sorted).
    pub loaded: Vec<String>,
}

/// Split the MCP tools into what this thread sees and what stays out until its task matches a
/// server's scope. Without a thread (`rt` is `None`) only always-on servers are visible.
pub fn mcp_view(engine: &Engine, rt: Option<&ThreadRt>) -> McpView {
    let scopes = engine.ext.mcp.scopes();
    let active = rt.map(|r| r.active_mcp_servers.lock().unwrap().clone()).unwrap_or_default();
    let mut tools = Vec::new();
    let mut dormant: Vec<String> = Vec::new();
    let mut loaded: Vec<String> = Vec::new();
    for t in engine.ext.mcp.tools().into_iter().filter(|t| t.enabled) {
        let on_demand = scopes.get(&t.server).is_some_and(|s| s.on_demand);
        if !on_demand {
            tools.push(t);
        } else if active.contains(&t.server) {
            if !loaded.contains(&t.server) {
                loaded.push(t.server.clone());
            }
            tools.push(t);
        } else if !dormant.contains(&t.server) {
            dormant.push(t.server.clone());
        }
    }
    dormant.sort();
    loaded.sort();
    McpView { tools, scopes, dormant, loaded }
}

/// Should these MCP tools be loaded lazily (one by one, via `search_tools`)?
fn lazy_mcp(tools: &[odex_mcp_client::McpTool], s: &Settings, handle: Option<&ModelHandle>) -> bool {
    match s.mcp_lazy_tools.as_str() {
        "always" => true,
        "never" => false,
        _ => {
            let window = handle.map(|h| h.context_window).unwrap_or(32768);
            let est = odex_llm::tokens::TokenEstimator::default();
            let specs: Vec<ToolSpec> = tools.iter().map(|t| mcp_tool_spec(t, None)).collect();
            est.tools(&specs) as f64 > window as f64 * s.context.mcp_tool_budget_ratio
        }
    }
}

/// Is this thread loading its visible MCP tools lazily (for the context view)?
pub fn mcp_lazy_for_thread(engine: &Engine, rt: &ThreadRt, s: &Settings, handle: Option<&ModelHandle>) -> bool {
    let view = mcp_view(engine, Some(rt));
    !view.tools.is_empty() && lazy_mcp(&view.tools, s, handle)
}

pub fn extra_tools(
    engine: &Engine,
    rt: &ThreadRt,
    t: &Thread,
    s: &Settings,
    handle: Option<&ModelHandle>,
) -> Vec<ToolSpec> {
    let mut v = Vec::new();
    let view = mcp_view(engine, Some(rt));
    if !view.tools.is_empty() || !view.dormant.is_empty() {
        let lazy = !view.tools.is_empty() && lazy_mcp(&view.tools, s, handle);
        // `search_tools` is how the model reaches a tool that is not in the request: one of a
        // server that is not loaded into this thread, or (lazy loading) any tool not used yet
        if lazy || !view.dormant.is_empty() {
            v.push(odex_tools::specs::search_tools());
        }
        let mut shown: Vec<&odex_mcp_client::McpTool> = if lazy {
            let active = rt.active_mcp_tools.lock().unwrap().clone();
            view.tools.iter().filter(|m| active.contains(&m.qualified_name)).collect()
        } else {
            view.tools.iter().collect()
        };
        shown.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name));
        v.extend(shown.into_iter().map(|m| mcp_tool_spec(m, view.scopes.get(&m.server))));
    }
    if s.computer_use.enabled && t.kind != ThreadKind::Subagent {
        v.extend(computer_specs());
    }
    if s.browser.enabled && t.kind != ThreadKind::Subagent {
        v.extend(browser_specs(s.browser.developer_mode));
    }
    v
}

/// Load on-demand MCP servers whose scope this turn's input matches: a keyword or the server's
/// name in the text, one of its resources attached, a telltale file in the working folder. On
/// the first turn after a thread was loaded from disk, servers it used before come back too.
/// Returns what was loaded and why (for a notice in the thread).
pub fn activate_mcp_for_input(
    engine: &Engine,
    rt: &ThreadRt,
    t: &Thread,
    text: &str,
    inputs: &[UserInput],
) -> Vec<(String, String)> {
    if t.kind == ThreadKind::Odive {
        return vec![];
    }
    let view = mcp_view(engine, Some(rt));
    if view.dormant.is_empty() {
        return vec![];
    }
    let used_before: std::collections::HashSet<String> = rt
        .turns
        .lock()
        .unwrap()
        .iter()
        .flat_map(|turn| turn.items.iter())
        .filter_map(|i| match i {
            ThreadItem::McpToolCall { server, .. } => Some(server.clone()),
            _ => None,
        })
        .collect();
    let original = rt.original_task.lock().unwrap().clone().unwrap_or_default();
    let parent_active = t
        .parent_thread_id
        .as_deref()
        .and_then(|id| engine.loaded(id))
        .map(|p| p.active_mcp_servers.lock().unwrap().clone())
        .unwrap_or_default();
    let cwd = std::path::Path::new(&t.cwd);
    // a plugin's slash command or skill, used in this message, brings the plugin's own servers along
    let mut by_plugin: Vec<(String, String)> = Vec::new();
    if let Some((plugin, cmd, _)) = crate::plugins::command_for_text(engine, text) {
        for server in crate::plugins::server_names(engine, &plugin) {
            by_plugin.push((server, format!("/{} belongs to its plugin", cmd.name)));
        }
    }
    let mentioned: Vec<&String> = inputs
        .iter()
        .filter_map(|i| match i {
            UserInput::Skill { name } => Some(name),
            _ => None,
        })
        .collect();
    if !mentioned.is_empty() {
        let skills = crate::skills::list(engine, Some(&engine.thread_root(t)), &engine.thread_settings(t));
        for s in skills.iter().filter(|s| mentioned.iter().any(|m| m.eq_ignore_ascii_case(&s.name))) {
            for server in s.plugin.as_deref().map(|p| crate::plugins::server_names(engine, p)).unwrap_or_default() {
                by_plugin.push((server, format!("the {} skill belongs to its plugin", s.name)));
            }
        }
    }
    let mut out = Vec::new();
    for name in &view.dormant {
        let Some(scope) = view.scopes.get(name) else { continue };
        let attached = inputs.iter().any(|i| matches!(i, UserInput::McpResource { server, .. } if server == name));
        let reason = if attached {
            Some("one of its resources is attached".to_string())
        } else if let Some((_, why)) = by_plugin.iter().find(|(server, _)| server == name) {
            Some(why.clone())
        } else if let Some(k) = odex_mcp_client::scope::text_match(scope, name, text) {
            Some(format!("the message mentions \u{201c}{k}\u{201d}"))
        } else if used_before.contains(name) {
            Some("this thread used it before".to_string())
        } else if parent_active.contains(name) {
            Some("the parent thread uses it".to_string())
        } else if let Some(k) = odex_mcp_client::scope::text_match(scope, name, &original) {
            Some(format!("the thread's task mentions \u{201c}{k}\u{201d}"))
        } else {
            odex_mcp_client::scope::files_match(scope, cwd).map(|f| format!("the project folder has {f}"))
        };
        if let Some(r) = reason {
            out.push((name.clone(), r));
        }
    }
    if !out.is_empty() {
        let mut active = rt.active_mcp_servers.lock().unwrap();
        for (name, _) in &out {
            active.insert(name.clone());
        }
    }
    out
}

/// The system-prompt section about MCP: the rule that a server's tools are for its own job, what
/// each scoped server is for and whether it is loaded, then the instructions of the servers
/// whose tools this thread can see. Sorted by server name so the prefix stays stable.
pub fn mcp_prompt_block(engine: &Engine, rt: Option<&ThreadRt>) -> String {
    let view = mcp_view(engine, rt);
    if view.tools.is_empty() && view.dormant.is_empty() {
        return String::new();
    }
    let mut out = String::from(
        "\n# MCP servers\nTools named mcp__<server>__<tool> come from external servers. Each server does one job. \
         Use a server's tools only when the user's task is about that job. For everything else (reading and editing files, \
         running commands, answering questions) use the built-in tools, and never call an MCP tool just because it is available.\n",
    );
    for (name, scope) in &view.scopes {
        let Some(purpose) = scope.purpose.as_deref() else { continue };
        if view.dormant.contains(name) {
            out.push_str(&format!(
                "- {name}: {purpose}. Not loaded. Only if the task is about this, call search_tools with the query \"{name}\" to load its tools.\n"
            ));
        } else if view.tools.iter().any(|t| &t.server == name) {
            out.push_str(&format!("- {name}: {purpose}. Loaded; use it for that work only.\n"));
        }
    }
    let visible: std::collections::HashSet<&str> = view.tools.iter().map(|t| t.server.as_str()).collect();
    let instructions: Vec<(String, String)> =
        engine.ext.mcp.instructions().into_iter().filter(|(name, _)| visible.contains(name.as_str())).collect();
    out.push_str(&crate::engine::mcp_instructions_block(instructions));
    out
}

pub fn is_read_only_extra(name: &str) -> bool {
    matches!(
        name,
        "search_tools"
            | "screenshot"
            | "ui_tree"
            | "browser_snapshot"
            | "browser_screenshot"
            | "browser_console"
            | "browser_network"
            | "wait"
    )
}

// ------------------------------------------------------------------- run

fn meta(call: &ToolCall, summary: &str, success: bool) -> ToolMeta {
    ToolMeta {
        tool: call.name.clone(),
        call_id: call.id.clone(),
        args_summary: summary.to_string(),
        success,
        ..Default::default()
    }
}

fn outcome(call: &ToolCall, summary: &str, text: String, success: bool) -> ToolOutcome {
    ToolOutcome { text, meta: meta(call, summary, success), ..Default::default() }
}

pub async fn run_extra_tool(
    engine: &Engine,
    rt: &ThreadRt,
    tctx: &TurnCtx,
    call: &ToolCall,
    args: &Value,
    summary: &str,
) -> Option<ToolOutcome> {
    let name = call.name.as_str();
    if name == "search_tools" {
        return Some(search_tools(engine, rt, tctx, call, args, summary));
    }
    if name.starts_with("mcp__") {
        return Some(mcp_call(engine, rt, tctx, call, args, summary).await);
    }
    if name.starts_with("browser_") {
        return Some(browser_call(engine, rt, tctx, call, args, summary).await);
    }
    if matches!(
        name,
        "screenshot" | "ui_tree" | "ui_action" | "mouse" | "keyboard" | "window" | "clipboard" | "wait" | "point"
    ) {
        return Some(computer_call(engine, rt, tctx, call, args, summary).await);
    }
    None
}

fn search_tools(
    engine: &Engine,
    rt: &ThreadRt,
    tctx: &TurnCtx,
    call: &ToolCall,
    args: &Value,
    summary: &str,
) -> ToolOutcome {
    let q = args["query"].as_str().unwrap_or("").trim().to_lowercase();
    let terms: Vec<&str> = q.split_whitespace().collect();
    let view = mcp_view(engine, Some(rt));
    let mut text = String::new();

    // 1. servers that are not loaded into this thread: load the ones the query is about
    let all: Vec<odex_mcp_client::McpTool> = engine.ext.mcp.tools().into_iter().filter(|t| t.enabled).collect();
    let tool_score = |t: &odex_mcp_client::McpTool| -> usize {
        let hay = format!("{} {} {}", t.name, t.server, t.description.clone().unwrap_or_default()).to_lowercase();
        terms.iter().filter(|w| hay.contains(*w)).count() * 10 + if !q.is_empty() && hay.contains(&q) { 5 } else { 0 }
    };
    let mut wake: Vec<(usize, String)> = view
        .dormant
        .iter()
        .filter_map(|name| {
            let scope = view.scopes.get(name)?;
            let by_scope = odex_mcp_client::scope::query_score(scope, name, &q);
            // a query that only matches a tool's text must match it well (every word)
            let by_tool = all
                .iter()
                .filter(|t| &t.server == name)
                .map(&tool_score)
                .max()
                .filter(|s| !terms.is_empty() && *s >= terms.len() * 10)
                .unwrap_or(0);
            let score = by_scope.max(by_tool);
            (score > 0).then(|| (score, name.clone()))
        })
        .collect();
    wake.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let woken: Vec<String> = wake.into_iter().map(|(_, n)| n).collect();
    if !woken.is_empty() {
        let mut active = rt.active_mcp_servers.lock().unwrap();
        for n in &woken {
            active.insert(n.clone());
        }
    }
    let view = if woken.is_empty() { view } else { mcp_view(engine, Some(rt)) };
    let lazy = !view.tools.is_empty() && lazy_mcp(&view.tools, &tctx.settings, Some(&tctx.model));
    for name in &woken {
        let tools: Vec<&odex_mcp_client::McpTool> = view.tools.iter().filter(|t| &t.server == name).collect();
        let purpose = view.scopes.get(name).and_then(|s| s.purpose.clone());
        text.push_str(&format!("Loaded the {name} server ({} tools)", tools.len()));
        if let Some(p) = purpose {
            text.push_str(&format!(". It is for: {p}. Use it for that work only"));
        }
        text.push_str(".\n");
        if !lazy {
            text.push_str("Its tools are callable from your next step:\n");
            for t in tools.iter().take(40) {
                text.push_str(&format!(
                    "- {}: {}\n",
                    t.qualified_name,
                    t.description.clone().unwrap_or_default().chars().take(120).collect::<String>().replace('\n', " ")
                ));
            }
            if tools.len() > 40 {
                text.push_str(&format!("- … and {} more\n", tools.len() - 40));
            }
        }
    }
    if !woken.is_empty() && !lazy {
        return outcome(call, summary, text, true);
    }

    // 2. tools of the servers this thread can see (lazy loading: they become callable one by one)
    let mut scored: Vec<(usize, &odex_mcp_client::McpTool)> =
        view.tools.iter().map(|t| (tool_score(t), t)).filter(|(s, _)| *s > 0).collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.qualified_name.cmp(&b.1.qualified_name)));
    let mut top: Vec<&odex_mcp_client::McpTool> = scored.into_iter().take(8).map(|(_, t)| t).collect();
    if top.is_empty() && !woken.is_empty() {
        // the query named the server, not a tool: start with its first tools
        top = view.tools.iter().filter(|t| woken.contains(&t.server)).take(8).collect();
    }
    if top.is_empty() {
        let mut msg = format!("No MCP tools match `{q}`.");
        if !view.dormant.is_empty() {
            msg.push_str(&format!(
                " Servers that are not loaded: {}. Search for a server's name to load it, and only when the task is about what it is for.",
                view.dormant.join(", ")
            ));
        }
        return outcome(call, summary, msg, true);
    }
    if lazy {
        let mut active = rt.active_mcp_tools.lock().unwrap();
        text.push_str("These tools are now available (call them directly on your next step):\n");
        for t in &top {
            active.insert(t.qualified_name.clone());
        }
    } else {
        text.push_str("These tools match and are already available:\n");
    }
    for t in &top {
        text.push_str(&format!(
            "- {}: {}\n",
            t.qualified_name,
            t.description.clone().unwrap_or_default().chars().take(200).collect::<String>()
        ));
    }
    outcome(call, summary, text, true)
}

async fn mcp_call(
    engine: &Engine,
    rt: &ThreadRt,
    tctx: &TurnCtx,
    call: &ToolCall,
    args: &Value,
    summary: &str,
) -> ToolOutcome {
    let Some(tool) = engine.ext.mcp.find_tool(&call.name) else {
        return outcome(
            call,
            summary,
            format!("Error: MCP tool `{}` is not available (server not ready?).", call.name),
            false,
        );
    };
    let t = rt.thread();
    let item_id = format!("item_{}", call.id);
    let started = ThreadItem::McpToolCall {
        id: item_id.clone(),
        server: tool.server.clone(),
        tool: tool.name.clone(),
        arguments: args.clone(),
        status: ItemStatus::InProgress,
        result: None,
        error: None,
        duration_ms: None,
    };
    engine.emitter().item_started(&rt.id, &tctx.turn_id, &started);
    let session_ok = rt.session_allow.lock().unwrap().mcp_tools.contains(&call.name);
    let needs = match t.permission_mode {
        PermissionMode::FullAccess => false,
        // Hints can filter the list, but only a user's decision grants permission.
        PermissionMode::Auto | PermissionMode::ReadOnly => !(tool.auto_approve || session_ok),
    } || (tctx.mode != TurnMode::Default && !tool.read_only_hint);
    if needs {
        let kind = ApprovalKind::Mcp {
            server: tool.server.clone(),
            tool: tool.name.clone(),
            arguments: args.clone(),
            description: tool.description.clone(),
            read_only: tool.read_only_hint,
        };
        match approval::request(engine, rt, &tctx.turn_id, Some(item_id.clone()), kind, &tctx.cancel).await {
            ApprovalDecision::Approve | ApprovalDecision::Custom { .. } => {}
            ApprovalDecision::ApproveForSession => {
                rt.session_allow.lock().unwrap().mcp_tools.insert(call.name.clone());
            }
            ApprovalDecision::Deny { feedback } => {
                let msg = format!(
                    "The user declined this MCP call.{}",
                    feedback.map(|f| format!(" Feedback: {f}")).unwrap_or_default()
                );
                let mut it = started.clone();
                if let ThreadItem::McpToolCall { status, error, .. } = &mut it {
                    *status = ItemStatus::Declined;
                    *error = Some(msg.clone());
                }
                complete_item(engine, rt, &tctx.turn_id, it);
                return outcome(call, summary, msg, false);
            }
            ApprovalDecision::Abort => {
                return ToolOutcome {
                    text: "The user stopped the turn.".into(),
                    abort_turn: true,
                    meta: meta(call, summary, false),
                    ..Default::default()
                }
            }
        }
    }
    let t0 = std::time::Instant::now();
    let res = tokio::select! {
        r = engine.ext.mcp.call_tool(&call.name, args.clone()) => r,
        _ = tctx.cancel.cancelled() => Err(anyhow::anyhow!("interrupted")),
    };
    let duration = Some(t0.elapsed().as_millis() as u64);
    match res {
        Ok(r) => {
            let text = r.to_text();
            let images: Vec<String> =
                r.images().into_iter().map(|(mime, b64)| format!("data:{mime};base64,{b64}")).collect();
            let item = ThreadItem::McpToolCall {
                id: item_id,
                server: tool.server.clone(),
                tool: tool.name.clone(),
                arguments: args.clone(),
                status: if r.is_error { ItemStatus::Failed } else { ItemStatus::Completed },
                result: Some(json!({"content": r.content, "structuredContent": r.structured_content})),
                error: None,
                duration_ms: duration,
            };
            complete_item(engine, rt, &tctx.turn_id, item);
            let mut m = meta(call, summary, !r.is_error);
            let window = tctx.model.context_window;
            let cap = odex_tools::output::cap_tokens_for_window(window, tctx.settings.context.tool_output_max_tokens)
                as usize
                * 3;
            let r_ref = if text.len() > 1024 { rt.outputs.save(&text).ok() } else { None };
            m.output_ref = r_ref.clone();
            m.full_chars = text.len();
            let inline = odex_tools::output::cap(&text, cap, r_ref.as_deref()).text;
            let vision = tctx.model.model.capabilities.vision;
            ToolOutcome {
                text: if r.is_error { format!("MCP tool error: {inline}") } else { inline },
                images: if vision { images } else { vec![] },
                meta: m,
                ..Default::default()
            }
        }
        Err(e) => {
            let msg = format!("{e:#}");
            let item = ThreadItem::McpToolCall {
                id: item_id,
                server: tool.server.clone(),
                tool: tool.name.clone(),
                arguments: args.clone(),
                status: ItemStatus::Failed,
                result: None,
                error: Some(msg.clone()),
                duration_ms: duration,
            };
            complete_item(engine, rt, &tctx.turn_id, item);
            outcome(call, summary, format!("Error calling MCP tool: {msg}"), false)
        }
    }
}

pub async fn mcp_resource_text(engine: &Engine, server: &str, uri: &str) -> String {
    match engine.ext.mcp.read_resource(server, uri).await {
        Ok(v) => {
            let mut s = format!("<resource server=\"{server}\" uri=\"{uri}\">\n");
            if let Some(items) = v.get("contents").and_then(|c| c.as_array()) {
                for it in items {
                    if let Some(t) = it.get("text").and_then(|t| t.as_str()) {
                        s.push_str(t);
                        s.push('\n');
                    } else if it.get("blob").is_some() {
                        s.push_str("[binary content omitted]\n");
                    }
                }
            } else {
                s.push_str(&v.to_string());
            }
            s.push_str("</resource>");
            s
        }
        Err(e) => format!("[could not read MCP resource {uri} from {server}: {e}]"),
    }
}

// --------------------------------------------------------------- browser

/// CDP over the desktop client (the in-app browser's webContents.debugger).
struct ClientCdp {
    engine: Engine,
    thread_id: String,
}

impl ClientCdp {
    async fn call(&self, action: &str, args: Value) -> anyhow::Result<Value> {
        let params = BrowserExecuteParams { thread_id: self.thread_id.clone(), action: action.into(), args };
        let v = self.engine.emitter().request(server_request::BROWSER_EXECUTE, &params).await?;
        let r: BrowserExecuteResponse = serde_json::from_value(v)?;
        if !r.ok {
            anyhow::bail!(r.error.unwrap_or_else(|| "browser command failed".into()));
        }
        let text = r.text.unwrap_or_default();
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

#[async_trait]
impl CdpTransport for ClientCdp {
    async fn send(&self, method: &str, params: Value) -> anyhow::Result<Value> {
        self.call("cdp", json!({"method": method, "params": params})).await
    }
    async fn drain_events(&self) -> Vec<CdpEvent> {
        self.call("events", json!({})).await.ok().and_then(|v| serde_json::from_value(v).ok()).unwrap_or_default()
    }
    async fn tabs(&self) -> anyhow::Result<Vec<TabInfo>> {
        Ok(serde_json::from_value(self.call("tabs", json!({})).await?)?)
    }
    async fn new_tab(&self, url: &str) -> anyhow::Result<TabInfo> {
        Ok(serde_json::from_value(self.call("new_tab", json!({"url": url})).await?)?)
    }
    async fn select_tab(&self, id: &str) -> anyhow::Result<()> {
        self.call("select_tab", json!({"id": id})).await.map(|_| ())
    }
    async fn close_tab(&self, id: &str) -> anyhow::Result<()> {
        self.call("close_tab", json!({"id": id})).await.map(|_| ())
    }
}

async fn browser_session(engine: &Engine, rt: &ThreadRt, s: &Settings) -> anyhow::Result<Arc<DynSession>> {
    if let Some(b) = engine.ext.browsers.lock().unwrap().get(&rt.id).cloned() {
        return Ok(b);
    }
    let transport: Arc<dyn CdpTransport> = if engine.emitter().sink().capabilities().browser {
        Arc::new(ClientCdp { engine: engine.clone(), thread_id: rt.id.clone() })
    } else {
        let endpoint = match &s.browser.cdp_url {
            Some(u) => u.clone(),
            None => {
                let mut g = engine.ext.headless.lock().await;
                if g.is_none() {
                    let dir = engine.home.tmp_dir().join("browser-profile");
                    let _ = std::fs::create_dir_all(&dir);
                    *g = Some(odex_browser_bridge::launch_headless_browser(&dir).await?);
                }
                g.as_ref().unwrap().1.clone()
            }
        };
        Arc::new(odex_browser_bridge::WsTransport::connect_isolated(&endpoint).await?)
    };
    let opts = BrowserOptions {
        developer_mode: s.browser.developer_mode,
        allowed_sites: s.browser.allowed_sites.clone(),
        blocked_sites: s.browser.blocked_sites.clone(),
        ..Default::default()
    };
    let session = Arc::new(BrowserSession::new(transport, opts));
    engine.ext.browsers.lock().unwrap().insert(rt.id.clone(), session.clone());
    Ok(session)
}

fn host_of(url: &str) -> String {
    url::Url::parse(url).ok().and_then(|u| u.host_str().map(String::from)).unwrap_or_else(|| url.to_string())
}

async fn browser_call(
    engine: &Engine,
    rt: &ThreadRt,
    tctx: &TurnCtx,
    call: &ToolCall,
    args: &Value,
    summary: &str,
) -> ToolOutcome {
    if engine.kill_switch.load(std::sync::atomic::Ordering::SeqCst) {
        return outcome(
            call,
            summary,
            "Error: the kill switch is engaged; browser actions are stopped. Ask the user to release it.".into(),
            false,
        );
    }
    let s = &tctx.settings;
    let action = call.name.trim_start_matches("browser_").to_string();
    let session = match browser_session(engine, rt, s).await {
        Ok(b) => b,
        Err(e) => return outcome(call, summary, format!("Error: browser unavailable: {e:#}"), false),
    };
    let item_id = format!("item_{}", call.id);
    let mut item = ThreadItem::Browser {
        id: item_id.clone(),
        action: action.clone(),
        arguments: args.clone(),
        status: ItemStatus::InProgress,
        url: None,
        output: None,
        image: None,
    };
    engine.emitter().item_started(&rt.id, &tctx.turn_id, &item);
    // site permission for navigation
    if matches!(action.as_str(), "navigate" | "new_tab") && rt.thread().permission_mode != PermissionMode::FullAccess {
        let url = args["url"].as_str().unwrap_or("");
        if session.site_decision_for(url) == odex_browser_bridge::SiteDecision::Ask
            && !rt.session_allow.lock().unwrap().sites.contains(&host_of(url))
        {
            let kind = ApprovalKind::Browser { site: host_of(url), action: action.clone(), arguments: args.clone() };
            match approval::request(engine, rt, &tctx.turn_id, Some(item_id.clone()), kind, &tctx.cancel).await {
                ApprovalDecision::Approve | ApprovalDecision::Custom { .. } => {
                    if rt.thread().permission_mode != PermissionMode::FullAccess {
                        session.allow_site(&host_of(url));
                    }
                }
                ApprovalDecision::ApproveForSession => {
                    session.allow_site(&host_of(url));
                    rt.session_allow.lock().unwrap().sites.insert(host_of(url));
                }
                ApprovalDecision::Deny { .. } => {
                    if let ThreadItem::Browser { status, output, .. } = &mut item {
                        *status = ItemStatus::Declined;
                        *output = Some("site not approved".into());
                    }
                    complete_item(engine, rt, &tctx.turn_id, item);
                    return outcome(call, summary, format!("The user did not allow visiting {}.", host_of(url)), false);
                }
                ApprovalDecision::Abort => {
                    return ToolOutcome {
                        text: "The user stopped the turn.".into(),
                        abort_turn: true,
                        meta: meta(call, summary, false),
                        ..Default::default()
                    }
                }
            }
        }
    }
    let full_access = rt.thread().permission_mode == PermissionMode::FullAccess;
    let r = session.execute_with_access(&action, args, full_access).await;
    let ok = r.ok;
    let mut text = String::new();
    if let Some(u) = &r.url {
        text.push_str(&format!("URL: {u}\n"));
    }
    if let Some(t) = &r.title {
        text.push_str(&format!("Title: {t}\n"));
    }
    if let Some(t) = &r.text {
        text.push_str(t);
    }
    if let Some(e) = &r.error {
        text.push_str(&format!("Error: {e}"));
    }
    let mut images = vec![];
    if let Some(img) = &r.image {
        if tctx.model.model.capabilities.vision {
            images.push(img.clone());
            text.push_str("\n[screenshot attached]");
        } else {
            let t = rt.thread();
            let desc = crate::turn::describe_image(
                engine,
                &t,
                img,
                "Describe this web page screenshot for a coding agent: layout, visible text, errors.",
                &tctx.cancel,
            )
            .await;
            text.push_str(&format!("\nScreenshot (described by the vision model):\n{desc}"));
        }
    }
    if let ThreadItem::Browser { status, url, output, image, .. } = &mut item {
        *status = if ok { ItemStatus::Completed } else { ItemStatus::Failed };
        *url = r.url.clone();
        *output = Some(text.chars().take(4000).collect());
        *image = r.image.clone();
    }
    complete_item(engine, rt, &tctx.turn_id, item);
    let mut m = meta(call, summary, ok);
    let cap = odex_tools::output::cap_tokens_for_window(tctx.model.context_window, s.context.tool_output_max_tokens)
        as usize
        * 3;
    let r_ref = if text.len() > 1024 { rt.outputs.save(&text).ok() } else { None };
    m.output_ref = r_ref.clone();
    ToolOutcome {
        text: odex_tools::output::cap(&text, cap, r_ref.as_deref()).text,
        images,
        meta: m,
        ..Default::default()
    }
}

// --------------------------------------------------------- computer use

fn resolve_window(spec: &str, allowed: &[String]) -> Result<WindowInfo, String> {
    let spec = spec.trim();
    let windows = odex_computer_use::list_windows(allowed).map_err(|e| e.to_string())?;
    if let Ok(h) = spec.parse::<isize>() {
        if let Some(w) = windows.iter().find(|w| w.handle == h.to_string()) {
            return Ok(w.clone());
        }
    }
    let l = spec.to_lowercase();
    windows
        .iter()
        .find(|w| {
            w.app.to_lowercase() == l || w.app.to_lowercase().trim_end_matches(".exe") == l.trim_end_matches(".exe")
        })
        .or_else(|| windows.iter().find(|w| w.title.to_lowercase().contains(&l)))
        .cloned()
        .ok_or_else(|| format!("no window matches `{spec}`; call window(op=list) to see windows"))
}

fn thumb(png: &[u8]) -> Option<String> {
    use base64::Engine as _;
    let small = odex_tools::downscale_png(png, 480).ok()?;
    Some(format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(small)))
}

#[allow(clippy::too_many_arguments)]
async fn computer_call(
    engine: &Engine,
    rt: &ThreadRt,
    tctx: &TurnCtx,
    call: &ToolCall,
    args: &Value,
    summary: &str,
) -> ToolOutcome {
    let s = tctx.settings.clone();
    let cu = &s.computer_use;
    if !cu.enabled {
        return outcome(call, summary, "Error: computer use is disabled (Settings → Computer Use).".into(), false);
    }
    if engine.kill_switch.load(std::sync::atomic::Ordering::SeqCst) || odex_computer_use::kill_switch::is_engaged() {
        return outcome(
            call,
            summary,
            "Error: the kill switch is engaged; computer actions are stopped. Ask the user to release it.".into(),
            false,
        );
    }
    let action = call.name.clone();
    let allowed = cu.allowed_apps.clone();
    let thread = rt.thread();
    let odive = thread.kind == ThreadKind::Odive;
    let odive_full = odive && thread.permission_mode == PermissionMode::FullAccess;
    let all_apps = odive_full && allowed.is_empty();
    if odive {
        if let Err(e) = crate::odive::validate(&action, args, &thread, tctx.mode) {
            return outcome(call, summary, format!("Error: {e}"), false);
        }
        if action == "wait" {
            let ms = args["ms"].as_u64().unwrap_or(500).min(30_000);
            return tokio::select! {
                _ = tctx.cancel.cancelled() => outcome(call, summary, "Wait interrupted.".into(), false),
                _ = tokio::time::sleep(std::time::Duration::from_millis(ms)) => outcome(call, summary, "Waited.".into(), true),
            };
        }
        if action == "point" {
            let Some(shot) = engine.ext.last_shot.lock().unwrap().get(&rt.id).cloned() else {
                return outcome(call, summary, "Take a window screenshot first.".into(), false);
            };
            let arguments = match crate::odive::point(&shot, args, tctx.model.model.coordinate_space) {
                Ok(marker) => marker,
                Err(e) => return outcome(call, summary, format!("Error: {e}"), false),
            };
            let text = format!("Highlighted {} in the window preview.", arguments["label"]);
            let item = ThreadItem::ComputerUse {
                id: format!("item_{}", call.id),
                action,
                arguments,
                status: ItemStatus::Completed,
                app: shot.window.map(|w| w.app),
                output: Some(text.clone()),
                before_image: None,
                after_image: thumb(&shot.png),
            };
            engine.emitter().item_started(&rt.id, &tctx.turn_id, &item);
            complete_item(engine, rt, &tctx.turn_id, item);
            return outcome(call, summary, text, true);
        }
    }
    // resolve the target window
    let win = match args.get("window").and_then(|w| w.as_str()) {
        Some(w) => match tokio::task::spawn_blocking({
            let w = w.to_string();
            let a = allowed.clone();
            move || resolve_window(&w, &a)
        })
        .await
        {
            Ok(Ok(w)) if odive && (w.handle != args["window"] || w.pid == std::process::id()) => {
                return outcome(
                    call,
                    summary,
                    "That window is unavailable to Odive. List windows again.".into(),
                    false,
                );
            }
            Ok(Ok(w)) if odive_full && !all_apps && !w.allowed => {
                return outcome(
                    call,
                    summary,
                    format!("Error: {} is outside the configured Allowed apps list.", w.app),
                    false,
                );
            }
            Ok(Ok(w)) => Some(w),
            Ok(Err(e)) => return outcome(call, summary, format!("Error: {e}"), false),
            Err(e) => return outcome(call, summary, format!("Error: {e}"), false),
        },
        None => None,
    };
    let is_input = matches!(action.as_str(), "ui_action" | "mouse" | "keyboard" | "clipboard")
        || (action == "window" && args["op"].as_str() != Some("list"));
    let app = win
        .as_ref()
        .map(|w| w.app.clone())
        .or_else(|| args.get("app").and_then(|a| a.as_str()).map(String::from))
        .unwrap_or_else(|| "desktop".into());
    let item_id = format!("item_{}", call.id);
    // per-app access + per-action approval
    let capture = move |h, size| {
        if odive {
            odex_computer_use::window_screenshot(h, size)
        } else {
            odex_computer_use::screenshot(odex_computer_use::CaptureTarget::Window(h), size)
        }
    };
    let app_allowed = win.as_ref().map(|w| w.allowed).unwrap_or(
        action == "wait" || (action == "window" && args["op"].as_str() == Some("list")) || action == "clipboard",
    );
    // Agreeing to inspection in Guide must never silently grant input in Act.
    let session_key =
        if odive && !is_input { format!("odive-view:{}", app.to_lowercase()) } else { app.to_lowercase() };
    let session_ok = rt.session_allow.lock().unwrap().apps.contains(&session_key);
    // Skip constructing the approval (including its screenshot) in Odive Full
    // access. This does not grant the app to any other mode or session.
    let needs = !odive_full
        && !session_ok
        && (!app_allowed || (cu.require_approval && is_input && thread.permission_mode != PermissionMode::FullAccess));
    if needs && action != "wait" {
        let shot = win
            .as_ref()
            .and_then(|w| w.handle.parse::<isize>().ok())
            .and_then(|h| capture(h, 800).ok())
            .map(|s| s.data_url());
        let kind = ApprovalKind::ComputerUse {
            app: app.clone(),
            action: action.clone(),
            arguments: args.clone(),
            screenshot: shot,
        };
        match approval::request(engine, rt, &tctx.turn_id, Some(item_id.clone()), kind, &tctx.cancel).await {
            ApprovalDecision::Approve | ApprovalDecision::Custom { .. } => {}
            ApprovalDecision::ApproveForSession => {
                rt.session_allow.lock().unwrap().apps.insert(session_key);
            }
            ApprovalDecision::Deny { feedback } => {
                return outcome(
                    call,
                    summary,
                    format!("The user declined this action.{}", feedback.map(|f| format!(" {f}")).unwrap_or_default()),
                    false,
                )
            }
            ApprovalDecision::Abort => {
                return ToolOutcome {
                    text: "The user stopped the turn.".into(),
                    abort_turn: true,
                    meta: meta(call, summary, false),
                    ..Default::default()
                }
            }
        }
    }
    if tctx.cancel.is_cancelled() || (odive && !engine.user_settings().computer_use.enabled) {
        return outcome(call, summary, "The user stopped the turn.".into(), false);
    }
    let hwnd = win.as_ref().and_then(|w| w.handle.parse::<isize>().ok());
    let before = if is_input { hwnd.and_then(|h| capture(h, 960).ok()).and_then(|s| thumb(&s.png)) } else { None };
    let takeover = matches!(action.as_str(), "mouse" | "keyboard");
    if is_input {
        engine.emitter().raw(
            notification::COMPUTER_USE_ACTIVE,
            &ComputerUseActiveNotification {
                active: true,
                thread_id: Some(rt.id.clone()),
                app: Some(app.clone()),
                takeover,
            },
        );
    }
    let max_px = tctx.model.model.max_image_px;
    let space = tctx.model.model.coordinate_space;
    let vision = tctx.model.model.capabilities.vision;
    let last = engine.ext.last_shot.lock().unwrap().get(&rt.id).cloned();
    let a = args.clone();
    let t_for_vision = rt.thread();
    // locate a described target with the vision model when no coordinates were given
    let mut located: Option<(f64, f64)> = None;
    if action == "mouse" && a.get("x").is_none() {
        if let (Some(target), Some(shot)) = (a.get("target").and_then(|t| t.as_str()), last.as_ref()) {
            located = locate(engine, &t_for_vision, shot, target, &tctx.cancel).await;
        }
    }
    let cancel = tctx.cancel.clone();
    let res: Result<(String, Option<odex_computer_use::Screenshot>), String> =
        tokio::task::spawn_blocking(move || -> Result<(String, Option<odex_computer_use::Screenshot>), String> {
            use odex_computer_use as cu;
            if cancel.is_cancelled() || cu::kill_switch::is_engaged() {
                return Err("Computer action stopped.".into());
            }
            cu::init_dpi_awareness();
            let e = |x: cu::Error| x.to_string();
            if odive {
                if let (Some(h), Some(target)) = (hwnd, &win) {
                    let now = cu::window_info(h, &allowed).map_err(e)?;
                    if now.pid != target.pid || now.app != target.app {
                        return Err("The target app changed. List windows again.".into());
                    }
                }
            }
            match action.as_str() {
                "screenshot" => {
                    let target = match (a["target"].as_str(), hwnd) {
                        (Some("screen"), _) => cu::CaptureTarget::Screen,
                        (Some("monitor"), _) => cu::CaptureTarget::Monitor(a["monitor"].as_u64().unwrap_or(0) as usize),
                        (_, Some(h)) => cu::CaptureTarget::Window(h),
                        (_, None) => cu::CaptureTarget::Screen,
                    };
                    let shot = match target {
                        cu::CaptureTarget::Window(h) => capture(h, max_px),
                        _ => cu::screenshot(target, max_px),
                    }
                    .map_err(e)?;
                    Ok((
                        format!(
                            "Screenshot {}x{}{}",
                            shot.width,
                            shot.height,
                            shot.note.as_ref().map(|n| format!(" ({n})")).unwrap_or_default()
                        ),
                        Some(shot),
                    ))
                }
                "ui_tree" => {
                    let h = hwnd.ok_or("window is required")?;
                    let tree = cu::ui_tree(h, a["depth"].as_u64().unwrap_or(12) as u32, a["filter"].as_str(), 12_000)
                        .map_err(e)?;
                    Ok((tree.text, None))
                }
                "ui_action" => {
                    cu::security_check().map_err(e)?;
                    let h = hwnd.ok_or("window is required")?;
                    let el = a["element"].as_str().unwrap_or("");
                    let kind = match a["action"].as_str().unwrap_or("") {
                        "invoke" => cu::UiActionKind::Invoke,
                        "focus" => cu::UiActionKind::Focus,
                        "set_value" => cu::UiActionKind::SetValue(a["value"].as_str().unwrap_or("").to_string()),
                        "toggle" => cu::UiActionKind::Toggle,
                        "expand" => cu::UiActionKind::Expand,
                        "collapse" => cu::UiActionKind::Collapse,
                        "select" => cu::UiActionKind::Select,
                        "scroll_into_view" => cu::UiActionKind::ScrollIntoView,
                        other => return Err(format!("unknown ui action {other}")),
                    };
                    Ok((cu::ui_action(h, el, kind).map_err(e)?, None))
                }
                "mouse" => {
                    cu::security_check().map_err(e)?;
                    let shot = last.as_ref().ok_or("take a screenshot first so coordinates can be mapped")?;
                    let (x, y) = match (a["x"].as_f64(), a["y"].as_f64(), located) {
                        (Some(x), Some(y), _) => (x, y),
                        (_, _, Some(p)) => p,
                        _ => return Err("give x/y (from the latest screenshot) or a target description".into()),
                    };
                    let (px, py) = cu::map_point(shot, x, y, space);
                    let check_point = |x, y| -> Result<(), String> {
                        let under = cu::window_at(x, y, &allowed).map_err(e)?;
                        if odive {
                            let target = win.as_ref().ok_or("A window is required.")?;
                            let matches = |w: &WindowInfo| {
                                w.handle == target.handle && w.pid == target.pid && w.bounds == target.bounds
                            };
                            if !shot.window.as_ref().is_some_and(matches) || !under.as_ref().is_some_and(matches) {
                                return Err("The target window moved or is covered. Take a new screenshot.".into());
                            }
                        }
                        if let Some(target_win) = under {
                            if !target_win.allowed && !allowed.is_empty() {
                                return Err(format!(
                                    "the point is over `{}`, which is not an allowed app",
                                    target_win.app
                                ));
                            }
                        }
                        Ok(())
                    };
                    check_point(px, py)?;
                    let act = match a["action"].as_str().unwrap_or("click") {
                        "move" => cu::MouseAction::Move,
                        "double_click" => cu::MouseAction::Click { button: cu::MouseButton::Left, double: true },
                        "right_click" => cu::MouseAction::Click { button: cu::MouseButton::Right, double: false },
                        "drag" => {
                            let (tx, ty) = cu::map_point(
                                shot,
                                a["to_x"].as_f64().unwrap_or(x),
                                a["to_y"].as_f64().unwrap_or(y),
                                space,
                            );
                            if odive {
                                check_point(tx, ty)?;
                            }
                            cu::MouseAction::Drag { to_x: tx, to_y: ty }
                        }
                        "scroll" => cu::MouseAction::Scroll {
                            dx: a["dx"].as_i64().unwrap_or(0) as i32,
                            dy: a["dy"].as_i64().unwrap_or(-3) as i32,
                        },
                        _ => cu::MouseAction::Click { button: cu::MouseButton::Left, double: false },
                    };
                    cu::mouse(act, px, py).map_err(e)?;
                    Ok((format!("Mouse {} at ({px}, {py}) physical", a["action"].as_str().unwrap_or("click")), None))
                }
                "keyboard" => {
                    cu::security_check().map_err(e)?;
                    if let Some(h) = hwnd {
                        cu::window_op(h, cu::WindowOp::Focus).map_err(e)?;
                        cu::expect_foreground(h).map_err(e)?;
                    }
                    let check = || {
                        if cancel.is_cancelled() {
                            return Err(cu::Error::Other("Typing stopped.".into()));
                        }
                        if odive {
                            if let Some(h) = hwnd {
                                cu::expect_foreground(h)?;
                            }
                        }
                        Ok(())
                    };
                    if let Some(t) = a["text"].as_str() {
                        cu::keyboard_type_checked(t, check).map_err(e)?;
                    }
                    if let Some(k) = a["keys"].as_str() {
                        cu::keyboard_keys_checked(k, check).map_err(e)?;
                    }
                    Ok(("Keyboard input sent.".into(), None))
                }
                "window" => {
                    let op = a["op"].as_str().unwrap_or("list");
                    match op {
                        "list" => {
                            let ws = cu::list_windows(&allowed).map_err(e)?;
                            let lines: Vec<String> = ws
                                .iter()
                                .filter(|w| !odive || w.pid != std::process::id())
                                .map(|w| {
                                    format!(
                                        "{} | {} | \"{}\"{}",
                                        w.handle,
                                        w.app,
                                        w.title,
                                        if all_apps || w.allowed { "" } else { " (not allowed)" }
                                    )
                                })
                                .collect();
                            Ok((format!("handle | app | title\n{}", lines.join("\n")), None))
                        }
                        "launch" => {
                            let app = a["app"].as_str().ok_or("app is required")?;
                            let w = cu::launch_and_wait(app, &[], std::time::Duration::from_secs(15)).map_err(e)?;
                            Ok((format!("Launched {} (window {} \"{}\")", w.app, w.handle, w.title), None))
                        }
                        other => {
                            let h = hwnd.ok_or("window is required")?;
                            let wop = match other {
                                "focus" => cu::WindowOp::Focus,
                                "move" => cu::WindowOp::Move {
                                    x: a["x"].as_i64().unwrap_or(0) as i32,
                                    y: a["y"].as_i64().unwrap_or(0) as i32,
                                },
                                "resize" => cu::WindowOp::Resize {
                                    width: a["width"].as_i64().unwrap_or(800) as i32,
                                    height: a["height"].as_i64().unwrap_or(600) as i32,
                                },
                                "minimize" => cu::WindowOp::Minimize,
                                "maximize" => cu::WindowOp::Maximize,
                                "restore" => cu::WindowOp::Restore,
                                "close" => cu::WindowOp::Close,
                                x => return Err(format!("unknown window op {x}")),
                            };
                            cu::window_op(h, wop).map_err(e)?;
                            Ok((format!("Window {other} done."), None))
                        }
                    }
                }
                "clipboard" => match a["op"].as_str().unwrap_or("get") {
                    "set" => {
                        cu::clipboard_set(a["text"].as_str().unwrap_or("")).map_err(e)?;
                        Ok(("Clipboard set.".into(), None))
                    }
                    _ => Ok((cu::clipboard_get().map_err(e)?, None)),
                },
                "wait" => {
                    std::thread::sleep(std::time::Duration::from_millis(a["ms"].as_u64().unwrap_or(500).min(30_000)));
                    Ok(("Waited.".into(), None))
                }
                other => Err(format!("unknown computer action {other}")),
            }
        })
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    if is_input {
        engine.emitter().raw(
            notification::COMPUTER_USE_ACTIVE,
            &ComputerUseActiveNotification {
                active: false,
                thread_id: Some(rt.id.clone()),
                app: Some(app.clone()),
                takeover: false,
            },
        );
    }
    let after = if is_input && !tctx.cancel.is_cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        hwnd.filter(|_| !tctx.cancel.is_cancelled()).and_then(|h| capture(h, 960).ok()).and_then(|s| thumb(&s.png))
    } else {
        None
    };
    let (ok, mut text, shot) = match res {
        Ok((t, s)) => (true, t, s),
        Err(e) => (false, format!("Error: {e}"), None),
    };
    let mut images = vec![];
    let mut after_img = after;
    if let Some(shot) = shot {
        let url = shot.data_url();
        after_img = thumb(&shot.png);
        engine.ext.last_shot.lock().unwrap().insert(rt.id.clone(), shot.clone());
        let coord_hint = match space {
            CoordinateSpace::Pixels => format!("Coordinates: pixels of this {}x{} image.", shot.width, shot.height),
            CoordinateSpace::Normalized1000 => "Coordinates: normalized 0-1000 on each axis.".into(),
            CoordinateSpace::Normalized1 => "Coordinates: normalized 0-1 on each axis.".into(),
        };
        if vision {
            images.push(url);
            text.push_str(&format!("\n{coord_hint} The screenshot is attached."));
        } else {
            let t = rt.thread();
            let desc = crate::turn::describe_image(
                engine,
                &t,
                &url,
                "Describe this screenshot for an agent that cannot see it: list visible UI elements with their approximate positions, all visible text, dialogs and errors.",
                &tctx.cancel,
            )
            .await;
            text.push_str(&format!("\n{coord_hint}\nDescribed by the vision model:\n{desc}"));
            if !odive {
                text.push_str("\n(Prefer ui_tree + ui_action to act; or mouse with `target` to have the vision model locate an element.)");
            }
        }
    }
    let item = ThreadItem::ComputerUse {
        id: item_id,
        action: call.name.clone(),
        arguments: args.clone(),
        status: if ok { ItemStatus::Completed } else { ItemStatus::Failed },
        app: Some(app),
        output: Some(text.chars().take(4000).collect()),
        before_image: before,
        after_image: after_img,
    };
    engine.emitter().item_started(&rt.id, &tctx.turn_id, &item);
    complete_item(engine, rt, &tctx.turn_id, item);
    ToolOutcome { text, images, meta: meta(call, summary, ok), ..Default::default() }
}

/// Ask the vision model where `target` is in the screenshot.
async fn locate(
    engine: &Engine,
    t: &Thread,
    shot: &odex_computer_use::Screenshot,
    target: &str,
    cancel: &tokio_util::sync::CancellationToken,
) -> Option<(f64, f64)> {
    let h = engine.role_model(ModelRole::Vision, Some(t)).filter(|h| h.model.capabilities.vision)?;
    let space = match h.model.coordinate_space {
        CoordinateSpace::Pixels => format!("pixel coordinates of this {}x{} image", shot.width, shot.height),
        CoordinateSpace::Normalized1000 => "coordinates normalized to 0-1000".into(),
        CoordinateSpace::Normalized1 => "coordinates normalized to 0-1".into(),
    };
    let prompt = format!("Find: {target}. Reply with JSON {{\"x\": number, \"y\": number}} giving the center of that element in {space}. If it is not visible, reply {{\"x\": null, \"y\": null}}.");
    let text = crate::turn::describe_image(engine, t, &shot.data_url(), &prompt, cancel).await;
    let (v, _) = odex_llm::repair::parse_lenient(&text).ok()?;
    let (mut x, mut y) = (v.get("x")?.as_f64()?, v.get("y")?.as_f64()?);
    // convert the vision model's space into the main model's space (pixels assumed)
    match h.model.coordinate_space {
        CoordinateSpace::Normalized1000 => {
            x = x / 1000.0 * shot.width as f64;
            y = y / 1000.0 * shot.height as f64;
        }
        CoordinateSpace::Normalized1 => {
            x *= shot.width as f64;
            y *= shot.height as f64;
        }
        CoordinateSpace::Pixels => {}
    }
    // `mouse` maps from the main model's space; express the point in that space
    Some(
        match t
            .model
            .as_ref()
            .and_then(|k| engine.registry.resolve(k))
            .map(|m| m.model.coordinate_space)
            .unwrap_or_default()
        {
            CoordinateSpace::Normalized1000 => (x / shot.width as f64 * 1000.0, y / shot.height as f64 * 1000.0),
            CoordinateSpace::Normalized1 => (x / shot.width as f64, y / shot.height as f64),
            CoordinateSpace::Pixels => (x, y),
        },
    )
}
