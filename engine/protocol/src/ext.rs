//! MCP, skills, plugins, hooks, automations, memories, computer use.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::common::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum McpServerState {
    Disabled,
    Starting,
    Ready,
    Failed,
    NeedsAuth,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpToolInfo {
    /// Model-facing name `mcp__<server>__<tool>`.
    pub qualified_name: String,
    pub name: String,
    pub description: Option<String>,
    pub input_schema: Value,
    pub enabled: bool,
    pub read_only_hint: bool,
    pub auto_approve: bool,
    pub schema_tokens: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpServerStatus {
    pub name: String,
    /// `stdio` or `http`.
    pub transport: String,
    pub enabled: bool,
    pub state: McpServerState,
    pub error: Option<String>,
    pub server_name: Option<String>,
    pub server_version: Option<String>,
    pub tools: Vec<McpToolInfo>,
    pub resources: Vec<McpResourceInfo>,
    pub prompts: Vec<McpPromptInfo>,
    pub authenticated: bool,
    /// Set on the last status of a server that was removed: forget it. A client that already
    /// reloaded its list must not add the server back because this arrived afterwards.
    #[serde(default)]
    pub removed: bool,
    /// What the server is for (from its config, or recognized from its name or command).
    #[serde(default)]
    pub purpose: Option<String>,
    /// Words that bring the server's tools into a thread.
    #[serde(default)]
    pub keywords: Vec<String>,
    /// The tools are offered only in threads whose task matches the purpose or keywords.
    #[serde(default)]
    pub on_demand: bool,
    /// Where the purpose came from: `config`, `builtin` (a recognized server) or `none`.
    #[serde(default)]
    pub scope_source: String,
    /// Only tools that read are offered (`access = "read_only"`).
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpResourceInfo {
    pub uri: String,
    pub name: String,
    pub description: Option<String>,
    pub mime_type: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpPromptInfo {
    pub name: String,
    pub description: Option<String>,
    /// Declared prompt arguments (MCP `prompts/list`).
    #[serde(default)]
    pub arguments: Option<Vec<McpPromptArgument>>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct McpPromptArgument {
    pub name: String,
    pub description: Option<String>,
    #[serde(default)]
    pub required: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum SkillScope {
    User,
    Project,
    Plugin,
    /// Shipped with the engine (read-only).
    Builtin,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SkillInfo {
    pub name: String,
    pub description: String,
    pub path: String,
    pub scope: SkillScope,
    pub enabled: bool,
    pub plugin: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginManifest {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub author: Option<String>,
    /// Relative paths of skill folders.
    pub skills: Vec<String>,
    pub mcp_servers: BTreeMap<String, crate::config_types::McpServerToml>,
    pub hooks: Option<crate::config_types::HooksToml>,
    pub actions: Vec<crate::workspace::ProjectAction>,
    /// Name shown in the plugin directory (defaults to `name`).
    #[serde(default)]
    pub display_name: Option<String>,
    /// Directory category ("Coding", "Game development", ...).
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub keywords: Vec<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
    /// Starter prompts shown on the plugin's card.
    #[serde(default)]
    pub prompts: Vec<String>,
    /// Slash commands (`commands/<name>.md`).
    #[serde(default)]
    pub commands: Vec<PluginCommand>,
    /// Manifest format: `odex`, `codex` (`.codex-plugin/plugin.json`) or `claude` (`.claude-plugin/plugin.json`).
    #[serde(default)]
    pub format: String,
}

/// A slash command a plugin adds: `/name arguments` sends the prompt, with `$ARGUMENTS` filled in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginCommand {
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
    pub prompt: String,
}

/// A plugin command as the composer lists it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginCommandInfo {
    pub plugin: String,
    pub name: String,
    pub description: String,
    pub argument_hint: Option<String>,
}

/// A plugin offered by the directory: one that ships with Odex or one from a marketplace.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginCatalogEntry {
    pub id: String,
    /// `builtin`, or the id of a marketplace the user added.
    pub marketplace: String,
    pub manifest: PluginManifest,
    /// Names of the skills it holds.
    pub skill_names: Vec<String>,
    pub hash: String,
    /// A plugin with this id is installed.
    pub installed: bool,
    /// The installed copy came from this entry and its files differ from the entry's.
    pub update_available: bool,
}

/// A source of plugins: `builtin` (shipped with Odex) or a git repository or folder the user added.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginMarketplace {
    pub id: String,
    pub name: String,
    pub source: String,
    pub builtin: bool,
    pub plugins: u32,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct PluginInfo {
    pub id: String,
    pub manifest: PluginManifest,
    pub path: String,
    /// Folder path or git URL it was installed from.
    pub source: String,
    pub enabled: bool,
    pub trusted: bool,
    /// Content hash reviewed at trust time.
    pub hash: String,
    /// Names of the skills it holds.
    #[serde(default)]
    pub skill_names: Vec<String>,
    /// Installed from the plugins that ship with Odex.
    #[serde(default)]
    pub builtin: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub enum HookEvent {
    SessionStart,
    UserPromptSubmit,
    PreToolUse,
    PostToolUse,
    Stop,
    Notification,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct HookInfo {
    /// Stable id: hash of event + source + command.
    pub id: String,
    pub event: HookEvent,
    pub name: Option<String>,
    pub command: String,
    pub matcher: Option<String>,
    /// `user`, `project:<path>`, `plugin:<id>`.
    pub source: String,
    pub hash: String,
    /// `trusted`, `untrusted` (new) or `changed` (trusted hash differs).
    pub trust: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Automation {
    pub id: String,
    pub name: String,
    /// Cron expression (5 or 6 fields) or friendly shorthand like `@hourly`.
    pub schedule: String,
    /// `project` (new thread per run) or `thread` (wake an existing thread).
    pub target: String,
    pub project_id: Option<String>,
    pub thread_id: Option<String>,
    pub cwd: Option<String>,
    pub prompt: String,
    pub model: Option<String>,
    pub effort: Option<ReasoningEffort>,
    pub permission_mode: PermissionMode,
    pub run_mode: RunMode,
    pub enabled: bool,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub last_run_at: Option<i64>,
    #[ts(type = "number | null")]
    pub next_run_at: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AutomationRun {
    pub id: String,
    pub automation_id: String,
    pub automation_name: String,
    pub thread_id: Option<String>,
    /// `running`, `completed`, `failed`, `skipped`.
    pub status: String,
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
    pub summary: Option<String>,
    pub error: Option<String>,
    pub unread: bool,
    pub archived: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Memory {
    pub id: String,
    pub text: String,
    /// `global` or `project`.
    pub scope: String,
    pub project_path: Option<String>,
    /// `proposed` or `approved`.
    pub status: String,
    /// `preference`, `convention`, `stack`, `other`.
    pub category: String,
    pub source_thread_id: Option<String>,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct WindowInfo {
    /// Native handle as a decimal string.
    pub handle: String,
    pub title: String,
    pub app: String,
    pub pid: u32,
    pub bounds: crate::items::Rect,
    pub minimized: bool,
    pub focused: bool,
    pub allowed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct Appshot {
    pub title: String,
    pub app: String,
    /// PNG data URL.
    pub image_url: String,
    pub width: u32,
    pub height: u32,
    /// Compact text rendering of the UI Automation tree.
    pub ui_tree: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct ComputerUseStatus {
    pub supported: bool,
    pub enabled: bool,
    #[serde(default)]
    pub odive_full_access: bool,
    pub platform: String,
    pub allowed_apps: Vec<String>,
    pub active_thread_id: Option<String>,
    pub killed: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SandboxStatus {
    pub backend: String,
    pub available: bool,
    pub network_isolated: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub thread_id: String,
    pub title: String,
    /// `title`, `content` or `branch`.
    pub field: String,
    pub snippet: String,
    #[ts(type = "number")]
    pub updated_at: i64,
}

// ------------------------------------------------------------------ personal assistant

/// Who the assistant is and what it knows about the user from the start.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
pub struct AssistantProfile {
    /// What the assistant is called.
    pub name: String,
    /// What it calls the user.
    pub user_name: String,
    /// What it should always know about the user (work, city, how they like answers).
    pub about: String,
    /// Folders, besides its own workspace, that it may read and change.
    pub folders: Vec<String>,
    /// Suggest next steps on the assistant page and at the end of answers.
    pub proactive: bool,
    /// The setup dialog was completed.
    pub onboarded: bool,
}

impl Default for AssistantProfile {
    fn default() -> Self {
        Self {
            name: "Assistant".into(),
            user_name: String::new(),
            about: String::new(),
            folders: vec![],
            proactive: true,
            onboarded: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantTask {
    pub id: String,
    pub title: String,
    pub notes: Option<String>,
    /// When it is due (ms since the epoch).
    #[ts(type = "number | null")]
    pub due: Option<i64>,
    pub done: bool,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub completed_at: Option<i64>,
    pub thread_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantReminder {
    pub id: String,
    pub text: String,
    /// When it fires next (ms since the epoch).
    #[ts(type = "number")]
    pub at: i64,
    /// `daily`, `weekdays`, `weekly` or `monthly`; none fires once.
    pub repeat: Option<String>,
    /// When it last fired.
    #[ts(type = "number | null")]
    pub fired_at: Option<i64>,
    /// A one-time reminder that fired, or one the user dismissed.
    pub done: bool,
    #[ts(type = "number")]
    pub created_at: i64,
    pub thread_id: Option<String>,
}

/// Something the assistant keeps about the user between conversations.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMemory {
    pub id: String,
    pub text: String,
    #[ts(type = "number")]
    pub created_at: i64,
    pub thread_id: Option<String>,
}

/// One line of the assistant's activity log: something it did, asked, or was told.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantActivity {
    pub id: String,
    #[ts(type = "number")]
    pub at: i64,
    /// `action`, `approval`, `memory`, `task`, `reminder`, `routine`.
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
    /// `done`, `failed`, `approved`, `declined`.
    pub status: String,
    pub thread_id: Option<String>,
}

/// Something that will happen: a reminder, a routine's next run, a task that falls due.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantPlanned {
    pub id: String,
    /// `reminder`, `routine` or `task`.
    pub kind: String,
    pub title: String,
    pub detail: Option<String>,
    #[ts(type = "number | null")]
    pub at: Option<i64>,
}

/// A next step the assistant page offers. `prompt` starts a conversation; `action` opens a part
/// of the page (`setup`, `connectors`, `routines`, `tasks`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantSuggestion {
    pub id: String,
    pub title: String,
    pub prompt: Option<String>,
    pub action: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
pub struct AssistantState {
    pub profile: AssistantProfile,
    /// The assistant's own folder for notes and files.
    pub workspace: String,
    pub tasks: Vec<AssistantTask>,
    pub reminders: Vec<AssistantReminder>,
    pub memories: Vec<AssistantMemory>,
    /// Automations that run as the assistant.
    pub routines: Vec<Automation>,
    /// Newest first.
    pub activity: Vec<AssistantActivity>,
    /// Soonest first.
    pub planned: Vec<AssistantPlanned>,
    pub suggestions: Vec<AssistantSuggestion>,
}
