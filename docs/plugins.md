# Plugins

A plugin is a folder that adds several things to Odex in one install:

| Part | Where in the folder | What it does |
|---|---|---|
| Skills | `skills/<name>/SKILL.md` | Instructions the agent reads when a task matches the skill's description, or when you mention `$name`. |
| Slash commands | `commands/<name>.md` | `/name arguments` in the composer sends a prepared prompt. |
| MCP servers | `[mcp_servers.<name>]` in the manifest | External tools, started with the plugin and offered only for the job they are for. |
| Hooks | `[[hooks.<event>]]` in the manifest | Commands that run on agent events (before a tool call, when a turn stops, ...). |
| Project actions | `[[actions]]` in the manifest | Buttons in the project's action bar that run a command. |

Everything is optional except the manifest. A plugin with one skill and nothing else is a valid plugin.

Contents: [Use plugins](#use-plugins) · [Write a plugin](#write-a-plugin) · [Manifest reference](#manifest-reference) · [Skills](#skills) · [Commands](#commands) · [MCP servers](#mcp-servers) · [Hooks](#hooks) · [Project actions](#project-actions) · [Test it](#test-it) · [Share it](#share-it) · [Codex and Claude Code plugins](#codex-and-claude-code-plugins) · [Plugins that ship with Odex](#plugins-that-ship-with-odex)

## Use plugins

**Settings → Plugins** (or `/plugins` in the composer) has four parts:

- **Directory**: the plugins that ship with Odex plus those of the marketplaces you added. **Install** puts one in `~/.odex/plugins/<id>/`. **Details** shows its skills, commands, MCP servers and starter prompts before you install it.
- **Marketplaces**: add a git repository or a folder that holds several plugins. Its plugins then appear in the directory.
- **Install one plugin**: a folder or a git URL of a single plugin.
- **Installed**: turn a plugin on or off, review it, open its folder, remove it.

### Trust

A plugin can start programs on your computer (MCP servers, hooks), so nothing it brings is used until it is trusted:

- A plugin **that ships with Odex** is trusted when you install it. Its files come from the Odex binary itself.
- A plugin **from a marketplace, a folder or a git URL** is installed disabled. The review dialog lists every MCP server command, hook command, project action and command prompt it adds. **Trust and enable** records a hash of all the plugin's files.
- If any file of the plugin changes afterwards, the hash no longer matches and the plugin is off until you review it again. Installing the exact same files again keeps the trust.

Hooks of a plugin also appear in **Settings → Hooks**. Trusting the plugin in the review dialog trusts them.

## Write a plugin

The smallest useful plugin is a manifest and one skill.

```
release-helper/
├── odex-plugin.toml
├── skills/
│   └── release-notes/
│       └── SKILL.md
└── commands/
    └── release.md
```

`odex-plugin.toml`:

```toml
name = "release-helper"
display_name = "Release helper"
version = "0.1.0"
description = "Drafts release notes and walks through the release checklist."
author = "Your name"
category = "Coding"
prompts = ["Draft the release notes for the next version"]
```

`skills/release-notes/SKILL.md`:

```markdown
---
name: release-notes
description: Draft release notes from the commits since the last tag. Use when asked for a changelog or release notes.
---

# Release notes

1. Find the last tag with `git describe --tags --abbrev=0`.
2. List the commits since it with `git log <tag>..HEAD --oneline --no-merges`.
3. Group them under Added, Changed and Fixed. Leave out chores.
4. Write the result above the previous entry in `CHANGELOG.md`.
```

`commands/release.md`:

```markdown
---
description: Walk through the release checklist for a version
argument-hint: <version>
---
Prepare release $ARGUMENTS.

1. Check that the working tree is clean and the tests pass.
2. Use the release-notes skill to update CHANGELOG.md.
3. Show me the diff and wait for my go-ahead before tagging.
```

Install it from **Settings → Plugins → Install one plugin** (give the folder), review it, and type `/release 1.4.0` in a thread.

If you would rather have the agent write it: the built-in `$plugin-creator` skill knows this format. Ask "make a plugin that ..." and review what it writes.

## Manifest reference

`odex-plugin.toml` sits in the plugin's top folder. Top-level keys come before any `[table]`.

| Key | Type | Required | Description |
|---|---|---|---|
| `name` | string | yes | Identifies the plugin. Lowercase letters, digits and hyphens; other characters become hyphens. It is also the folder name under `~/.odex/plugins/`, so installing a plugin with the same name replaces the old one. |
| `display_name` | string | no | Name shown in the directory. Defaults to `name`. |
| `version` | string | no | Shown next to the name. Odex does not compare versions: an update is offered when the files in the directory differ from the installed ones. |
| `description` | string | no | One or two sentences for the directory card. |
| `author` | string | no | Shown in the directory and the review dialog. |
| `category` | string | no | Groups plugins in the directory (`Coding`, `Game development`, `Reverse engineering`, `Web`, `Writing`, or your own). |
| `keywords` | array of strings | no | Extra words the directory search matches. |
| `homepage`, `license` | string | no | Informational. |
| `prompts` | array of strings | no | Starter prompts shown under **Try it**. Clicking one opens a new thread with the prompt in the composer. |
| `skills` | array of strings | no | Folders, relative to the plugin, that hold skill folders. Default `["skills"]`. |
| `[mcp_servers.<name>]` | table | no | See [MCP servers](#mcp-servers). |
| `[[hooks.<event>]]` | array of tables | no | See [Hooks](#hooks). |
| `[[actions]]` | array of tables | no | See [Project actions](#project-actions). |

Paths in a manifest are relative to the plugin folder. Absolute paths and paths with `..` are ignored.

## Skills

A skill is a folder with a `SKILL.md` file and any helper files it needs (scripts, templates, reference notes).

```markdown
---
name: db-migration
description: Write and check a database migration for this project. Use when a change needs a schema migration.
---

# Database migration

...steps...
```

- `name` must equal the folder name. Lowercase letters, digits and hyphens.
- `description` is one line. Odex puts the name, the description and the file path of every enabled skill in the system prompt; the body is read only when the agent decides the skill applies. So the description has to say **what the skill covers and when to use it**. "Use when ..." at the end works well.
- Keep the body short and concrete: steps, decision rules, exact commands, small examples. Local models follow a checklist better than an essay. Put long reference material in a second file next to `SKILL.md` and tell the agent when to read it.
- A project or user skill with the same name wins over a plugin's skill.

Users can turn single skills off in **Settings → Skills**.

## Commands

Every `commands/<name>.md` becomes the slash command `/<name>`. The file name (lowercased) is the command name.

```markdown
---
description: Review the staged changes for bugs
argument-hint: [focus]
---
Review the staged diff. Focus: $ARGUMENTS

List findings by severity with file and line. Do not change any file.
```

| Front matter key | Description |
|---|---|
| `description` | One line shown in the composer's `/` menu. |
| `argument-hint` | Shown after the command name in the menu, for example `<file>` or `[base branch]`. |

How a command runs:

1. The user picks it from the `/` menu or types `/name arguments` as the whole message.
2. The message stays in the thread as typed. For the model, Odex adds the command's prompt after it, with `$ARGUMENTS` replaced by what followed the name. A prompt without `$ARGUMENTS` gets the arguments appended.
3. The MCP servers of the command's plugin are loaded for that thread (see [on-demand servers](#scope-keep-a-server-to-its-job)).

Rules:

- Built-in commands (`/plan`, `/model`, `/review`, ...) keep their names. A plugin command with the same name is not offered.
- When two plugins define the same command, the plugin whose id sorts first keeps it. Prefix your commands if the name is generic (`/acme-deploy`).
- A command file can be at most 32 KB.
- Write the prompt as instructions to the agent: what to do, in which order, what to check, what to report, and what **not** to do ("do not edit files", "ask before committing").

## MCP servers

A `[mcp_servers.<name>]` table takes the same keys as one in `config.toml` ([reference](config.md#mcp_serversname)): `command`, `args`, `env`, `cwd`, `url`, `headers`, `bearer_token_env_var`, `oauth`, `startup_timeout_ms`, `tool_timeout_ms`, `enabled_tools`, `disabled_tools`, `auto_approve_tools`, and the scope keys below.

```toml
[mcp_servers.tickets]
command = "node"
args = ["${ODEX_PLUGIN_ROOT}/server/index.js"]
env = { TICKETS_URL = "https://tickets.example.com" }
purpose = "Reading and updating tickets in the team's tracker"
keywords = ["ticket", "tickets", "backlog", "sprint"]
```

- The server's name among all servers is `<plugin>-<name>` (`release-helper-tickets`). A server named exactly like its plugin keeps the one name.
- `${ODEX_PLUGIN_ROOT}` in `command`, `args`, `env` values and `cwd` is replaced by the plugin's installed folder. Without `cwd`, the server starts in the plugin folder.
- Secrets do not belong in a manifest. Use `bearer_token_env_var`, or tell users which environment variable to set.
- If the user already has an enabled server with the same command line (or the same URL) in their own config, the plugin's copy is not started.

### Scope: keep a server to its job

A server's tools should be used for the server's job and nothing else. Say what the job is:

| Key | Description |
|---|---|
| `purpose` | What the server is for, in a few words. The model is told to use the tools for that only. With a purpose, the server loads **on demand**: its tools are not in the request until the thread is about that job. |
| `keywords` | Words that mark a message as being about the job. One of them (or the server's name) in a message loads the server for the thread. |
| `project_files` | File patterns (`*.rbxl`, `default.project.json`). A match in the thread's project folder loads the server. |
| `activation` | `auto` (default: on demand when there is a purpose), `on_demand`, or `always`. |

Using a plugin's slash command or mentioning one of its skills also loads the plugin's servers. The model can load a server itself through `search_tools` when a task turns out to need it. [More on on-demand servers](config.md#servers-that-load-on-demand).

### Different command lines per system

```toml
[mcp_servers.studio]
purpose = "Roblox game development in Roblox Studio"
platforms = ["windows", "macos"]          # not offered on Linux

[mcp_servers.studio.windows]
command = "cmd.exe"
args = ["/c", "%LOCALAPPDATA%\\Roblox\\mcp.bat"]

[mcp_servers.studio.macos]
command = "/Applications/RobloxStudio.app/Contents/MacOS/StudioMCP"
```

| Key | Description |
|---|---|
| `platforms` | Systems the server runs on: `windows`, `macos`, `linux`. Empty means all. |
| `[mcp_servers.<name>.windows]`, `.macos`, `.linux` | Overrides for one system: `command` (its `args` come with it), `args`, `url`, `cwd`, and extra `env` entries. |

## Hooks

Hooks run a command when something happens in a thread. The events are `session_start`, `user_prompt_submit`, `pre_tool_use`, `post_tool_use`, `stop` and `notification`.

```toml
[[hooks.pre_tool_use]]
name = "no force push"
matcher = "^(shell|exec_command)$"
command = "node hooks/deny-force-push.js"
timeout_ms = 5000
```

The command starts in the plugin folder and gets the event as JSON on stdin. Exit code 2 blocks the action; JSON on stdout can block, rewrite the tool input or add context. The keys and the result protocol are the same as for hooks in `config.toml` ([reference](config.md#hooks)).

A hook runs for **every** thread while the plugin is enabled, so keep it fast and make it do nothing when it does not apply. Write it so it works on every system you support (a Node or Python script is easier than shell syntax).

## Project actions

An action is a button in the project's action bar.

```toml
[[actions]]
id = "release-dry-run"
name = "Release dry run"
command = "npm run release -- --dry-run"
icon = "play"            # play, test, lint, build or server

[actions.commands]       # optional: a different command line per system
windows = "npm.cmd run release -- --dry-run"
```

`cwd` (relative to the project folder) and `openUrl` (a page to open in the in-app browser once the command runs, for dev servers) are optional.

## Test it

1. **Settings → Plugins → Install one plugin**, choose the folder, review, trust.
2. Check the parts:
   - Skills: type `$` in the composer; the skill is listed. Ask for something the description covers and see whether the agent reads the skill.
   - Commands: type `/`; the command is under **Plugin commands**.
   - MCP servers: **Settings → MCP** shows the server, its state and its tools. A scoped server has an **on demand** badge. Start a thread that mentions one of the keywords and look for the "Loaded the ... MCP tools" notice.
   - Hooks: **Settings → Hooks**.
3. After you change a file, install the folder again. The installed copy is separate from your working folder, and changed files need a new review.

`~/.odex/plugins/plugins.json` lists installed plugins and marketplaces. `~/.odex/plugins/<id>/` is the installed copy.

Things that commonly go wrong:

| Symptom | Cause |
|---|---|
| "has no odex-plugin.toml" | The manifest is not in the folder you gave (or is misnamed). |
| The skill is not listed | `SKILL.md` is not at `skills/<name>/SKILL.md`, or the front matter does not start on the first line with `---`. |
| The skill is listed but never used | The description does not say when to use it. |
| The command does not show | The file is not `commands/<name>.md`, the body is empty, or a built-in command has the name. |
| The MCP server is missing | It is not offered on this system (`platforms`), or you already have the same server in your config. |
| The plugin turned itself off | A file changed after the review. Review it again. |

## Share it

**One plugin:** push the folder to a git repository with `odex-plugin.toml` at the top. Others install it with the repository's URL.

**Several plugins (a marketplace):** one repository or shared folder with a folder per plugin. Users add it under **Marketplaces** and install from the directory.

```
team-plugins/
├── marketplace.json          # optional
├── release-helper/
│   └── odex-plugin.toml
└── plugins/
    └── tickets/
        └── odex-plugin.toml
```

Without an index, every direct child folder (and every child of `plugins/`) that has a plugin manifest is offered. To choose and name them, add `marketplace.json`:

```json
{
  "name": "Team plugins",
  "plugins": [
    { "name": "release-helper", "source": "./release-helper" },
    { "name": "tickets", "source": "./plugins/tickets" }
  ]
}
```

`source` is a path inside the marketplace. Entries that point outside it or at another repository are skipped. A git marketplace is cloned under `~/.odex/plugins/.catalog/`; **Fetch again** pulls it. A folder marketplace is read in place.

Before you publish:

- [ ] `name` is lowercase with hyphens and matches the folder.
- [ ] Every skill description says when to use the skill.
- [ ] Commands say what the agent must not do.
- [ ] Every MCP server has a `purpose`, and `keywords` if it should load on its own.
- [ ] No secrets, no absolute paths from your machine.
- [ ] Servers and hooks work on each system in `platforms`.

## Codex and Claude Code plugins

A folder with `.codex-plugin/plugin.json` or `.claude-plugin/plugin.json` installs as a plugin too, and marketplaces in those formats (`.agents/plugins/marketplace.json`, `.claude-plugin/marketplace.json`) can be added. What is read:

| Part | Read | Notes |
|---|---|---|
| `name`, `version`, `description`, `author`, `homepage`, `license`, `keywords` | yes | From `plugin.json`; `interface.displayName`, `category` and `defaultPrompt` too. |
| Skills | yes | `skills/` or the folders `skills` names. Same `SKILL.md` format. |
| Commands | yes | `commands/*.md` with `description` and `argument-hint`; `$ARGUMENTS` is filled in. Other placeholders (`$1`, `` !`cmd` ``, `@file`) are left as text. |
| MCP servers | yes | From `.mcp.json` or `mcpServers` in the manifest. `${CLAUDE_PLUGIN_ROOT}` is replaced by the plugin folder. They have no purpose set, so give them one in **Settings → MCP** if the model uses them for the wrong things. |
| Hooks | no | They are written for another agent's events and payloads. |
| Subagents, app connectors | no | |

Such a plugin goes through the same review as any other.

## Plugins that ship with Odex

| Plugin | Category | Adds |
|---|---|---|
| `roblox-studio` | Game development | Luau and Studio workflow skills, `/roblox-playtest`, `/roblox-exploit-check`, and Roblox Studio's MCP server (Windows, macOS), loaded only for Roblox work. |
| `reverse-engineering` | Reverse engineering | IDA analysis, static triage and report skills, `/re-triage`, `/re-function`, `/re-report`, and the Hex-Rays IDA MCP server, loaded only for reversing work. |
| `git-workflow` | Coding | Commit, pull request and recovery skills, `/commit`, `/pr-description`, `/changelog`, `/git-bisect`, and a "Fetch and prune" action. |
| `code-review` | Coding | Review and security review skills, `/review-diff`, `/security-audit`. |
| `test-writer` | Coding | Test writing and flaky test skills, `/write-tests`, `/fix-tests`, `/coverage-gaps`. |
| `docs-writer` | Writing | README, API docs and changelog skills, `/document`, `/readme`, `/explain-code`. |
| `web-frontend` | Web | React/TypeScript, accessibility and CSS layout skills, `/a11y-audit`, `/component`, `/responsive-check`. |

Their sources are in the repository's [`plugins/`](../plugins) folder and are good starting points for your own.
