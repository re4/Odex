---
name: plugin-creator
description: Create or update an Odex plugin, a folder with an odex-plugin.toml manifest that bundles skills, slash commands, MCP servers, hooks and project actions. Use when the user asks to make, package or share a plugin.
---

# Creating an Odex plugin

A plugin is a folder. Only the manifest is required; add the parts the user needs and nothing else.

```
my-plugin/
  odex-plugin.toml                 manifest
  skills/<skill-name>/SKILL.md     instructions the agent reads when a task matches
  commands/<command-name>.md       slash command: /command-name arguments
```

## Steps

1. Agree on what the plugin is for and which parts it needs. Ask where to create it when that is
   not obvious; a new folder in the current project or the user's home is fine. Never write into
   `~/.odex/plugins/` directly: that folder holds installed copies.
2. Pick the name: lowercase letters, digits and hyphens. The folder has the same name.
3. Write `odex-plugin.toml`. Top-level keys come before any `[table]`.

   ```toml
   name = "my-plugin"
   display_name = "My plugin"
   version = "0.1.0"
   description = "One or two sentences: what it adds and when it helps."
   author = "Name"
   category = "Coding"
   prompts = ["A starter prompt a user could send"]
   ```

4. Write each skill as `skills/<name>/SKILL.md`:

   ```markdown
   ---
   name: <same as the folder>
   description: <one line: what it covers. Use when ...>
   ---

   # Title

   Steps, decision rules, exact commands, short examples.
   ```

   The description is all the agent sees before deciding to read the skill, so it must say when
   to use it. Keep `name` and `description` on one line each, without quotes.
5. Write each command as `commands/<name>.md`:

   ```markdown
   ---
   description: <one line for the / menu>
   argument-hint: <optional, e.g. [file]>
   ---
   Instructions to the agent. $ARGUMENTS is replaced by what the user typed after the name.
   Say what to do, in which order, what to check, what to report and what not to do.
   ```

   Do not reuse a built-in command name (plan, model, review, thinking, mcp, plugins, ...).
6. Add MCP servers only when the plugin needs external tools. Always say what the server is for,
   so it loads only for that job:

   ```toml
   [mcp_servers.tracker]
   command = "node"
   args = ["${ODEX_PLUGIN_ROOT}/server/index.js"]
   purpose = "Reading and updating tickets in the team's tracker"
   keywords = ["ticket", "backlog", "sprint"]
   ```

   `${ODEX_PLUGIN_ROOT}` is the installed plugin folder. For a server that differs per system,
   set `platforms = ["windows", "macos"]` and add `[mcp_servers.<name>.windows]` (and `.macos`,
   `.linux`) tables with that system's `command` and `args`. Never put secrets in the manifest.
7. Hooks (`[[hooks.pre_tool_use]]` with `command`, optional `matcher`, `name`, `timeout_ms`) and
   project actions (`[[actions]]` with `id`, `name`, `command`, optional `icon`) are optional.
   Add them only on request: a hook runs in every thread while the plugin is enabled.
8. Check your work: the manifest parses as TOML, every skill folder name equals its `name`, every
   command has a body, no absolute paths from this machine, no secrets.
9. Tell the user how to try it: Settings, Plugins, "Install one plugin", choose the folder, review
   and trust it. After editing files they install the folder again.

## Sharing

- One plugin: a git repository with `odex-plugin.toml` at the top; others install it by URL.
- Several plugins: a repository or folder with one folder per plugin (optionally listed in a
  `marketplace.json` with `{"name": "...", "plugins": [{"name": "x", "source": "./x"}]}`); users
  add it under Marketplaces.

The full reference is `docs/plugins.md` in the Odex repository.
