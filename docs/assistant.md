# Assistant

The Assistant is Odex's personal assistant mode. A coding thread works on a project; the assistant works for you: it keeps your tasks, reminds you, remembers what you tell it, runs routines on a schedule and acts in the apps you connect. It runs on your own model and your own computer, and everything it stores stays in `~/.odex/assistant/`.

Open it with **Assistant** in the sidebar or `/assistant`.

- [The page](#the-page)
- [Conversations](#conversations)
- [Tasks, reminders and routines](#tasks-reminders-and-routines)
- [Memory](#memory)
- [What it may do without asking](#what-it-may-do-without-asking)
- [Connectors](#connectors)
- [The activity log](#the-activity-log)
- [Slash commands](#slash-commands)
- [Files](#files)
- [How it compares with Muse](#how-it-compares-with-muse)

## The page

| Part | What it is for |
|---|---|
| Ask box | Starts a new conversation with the assistant. Enter sends, Shift+Enter adds a line. |
| Suggestions | Next steps the page works out from your data: overdue tasks to re-plan, tasks due today, a morning briefing you have not set up, an app to connect. **Suggest next steps** in the setup turns them off, along with the one-line offers at the end of the assistant's answers. |
| Today | What is waiting for you (a conversation that needs an approval or has a new reply), what is due today, what comes next, recent conversations, and the last things the assistant did. |
| Tasks | Your to-do list. Add a task with an optional due date, complete, reopen, edit or delete it. |
| Reminders | A notification at a time, once or repeating (every day, weekdays, every week, every month). |
| Routines | Things the assistant does by itself on a schedule. |
| Activity | **Done**: everything the assistant did, asked or was told, by day. **Planned**: reminders, routine runs and tasks with a due date, soonest first. |
| Memory | What it knows about you. Add, delete, or forget by topic. |
| Connectors | The apps it can reach, with the access level of each. |

**Set up** (top right) names the assistant, tells it what to call you and what it should always know about you, and picks the folders it may change. The first time, the page suggests the setup itself.

## Conversations

An assistant conversation is a thread like any other: the same composer, models, thinking modes, attachments, approvals, plan and undo. Three things differ.

- **Instructions.** The assistant gets its own system prompt (who it is, how it works, what needs a yes first) in place of the coding-agent prompt. `AGENTS.md` and coding memories are not loaded.
- **What it knows at the start of each turn.** The time and date, your profile, what it remembers, open tasks, upcoming reminders, its routines, and the folders it may use.
- **Tools.** Everything a normal thread has (files, shell, web, browser, MCP tools, subagents) plus five of its own: `memory`, `tasks`, `reminders`, `routines` and `notify`.

Assistant conversations are listed on the assistant page, not among the project threads in the sidebar. A pinned one also shows under **Pinned**. The badge on **Assistant** in the sidebar counts conversations that wait for you.

The assistant works in its own folder (`~/.odex/assistant/workspace`) unless a conversation is started somewhere else. Notes, drafts and downloads go there.

## Tasks, reminders and routines

You can manage all three on the page, or just say it in a conversation: "add renewing my passport to my tasks, due the 20th", "remind me tomorrow at 9 to call the dentist", "every Monday morning, list what is due this week".

**Tasks** have a title, optional notes and an optional due date. Overdue tasks are marked and the page offers to re-plan them.

**Reminders** fire a system notification and a note in the app, and are written to the activity log. A one-time reminder is then done; a repeating one moves to its next time. If Odex was not running when a reminder fell due, it fires at the next start.

**Routines** are automations that run as the assistant. Each run starts a new assistant conversation with the routine's prompt, and the result lands in **Activity** like any other automation run. Three are ready to add:

| Preset | Default time | What it does |
|---|---|---|
| Morning briefing | every day 08:00 | Overdue tasks, what is due today, today's reminders and plans, and anything urgent from connected apps. |
| End-of-day summary | every day 18:00 | What got done, what is still open, a short plan for tomorrow. |
| Weekly review | Fridays 16:00 | The week in review, what slipped, three priorities for next week. |

Write your own with **New routine**: a name, what to do each time, and a schedule (the same picker as [automations](config.md): hourly, daily, weekdays, weekly or a cron expression). Routines also show in **Automations**, labeled *Assistant routine*; editing one there takes you back to the assistant page.

Reminders and routines run while Odex is open or in the tray. Enable **Settings → General → Continue schedules after quitting** to leave a local worker running until you reopen Odex or sign out. The worker declines requests that require an interactive approval. It does not start automatically at login.

A routine runs unattended. A step that needs your approval waits: the conversation shows under **Waiting for you** and in **Activity**.

## Memory

The assistant keeps short sentences about you between conversations: preferences, facts, people, standing instructions ("I am vegetarian", "meetings never before noon", "my sister Ana lives in Lisbon"). It saves them while you talk, without being asked, and uses them later without reciting them.

- **See and edit:** the Memory tab lists every entry with a delete button, and you can add entries by hand.
- **Forget:** say "forget what I told you about Ana", use `/forget Ana`, or type a topic into **Forget everything about…**. Entries that mention the topic are removed. **Forget everything** clears the list.
- **About you** (in the setup) is the part you write yourself. It is always included.

At most 200 entries are kept; the oldest go first. This memory is separate from the coding memories in Settings → Memories and is used in assistant conversations only. The assistant is told not to save secrets or one-off details.

## What it may do without asking

Assistant conversations start in the **Auto** permission mode, whatever your default for coding threads is.

| Without asking | Asks first |
|---|---|
| Reading files, searching the web, looking things up | Changing or deleting files outside its workspace and the folders you allowed |
| Writing in its workspace and the folders you allowed | Shell commands the sandbox or your exec-policy rules do not allow |
| Tasks, reminders, routines, memory, notifications | Connector (MCP) calls, unless you approved the tool for this session or configured automatic approval |
| | Opening a site that is not on your allowed list in the browser |
| | Controlling an app with computer use |

On top of the approval cards, the assistant's instructions tell it to state what will happen and wait for a clear yes before anything that reaches other people or cannot be undone: sending a message, posting, submitting a form, paying, deleting. It is told never to type passwords or card numbers; it asks you to type them.

You can change the mode per conversation with the permission picker. **Full access** removes the approval cards; the instruction to ask before irreversible steps stays, but nothing enforces it then.

## Connectors

A connector is an MCP server: mail, a calendar, notes, a task tracker, anything with an MCP server. The Connectors tab lists the servers you have, their state and how many of their tools are offered. Add one with **Add a connector** (Settings → MCP servers) or install a [plugin](plugins.md) that brings one.

Each connector has an access level:

| Access | What the model gets |
|---|---|
| **Read and change** (default) | Every enabled tool. A call that changes something asks you first unless you auto-approve that tool. |
| **Read only** | Only tools that read: the ones the server marks with `readOnlyHint`, or whose name starts with a reading verb (`get`, `list`, `search`, `read`, `find`, `fetch`, `query`, …) and contains no changing verb (`send`, `create`, `delete`, `update`, …). The other tools are not offered and cannot be called. A reading tool the server does not mark itself still asks before it runs, like any unmarked tool. |

In `config.toml` this is `access = "read_only"` on the server (see [`[mcp_servers]`](config.md)). The level applies to every thread, not only to the assistant.

The assistant can also use the in-app browser, and computer use for apps without a connector (off by default, Windows first). Both are set up in Settings.

## The activity log

Everything the assistant does is written to the log: tool calls that act (commands run, files changed, browser actions, desktop actions, every connector call, helper agents it started), each approval it asked for and what you answered, what it remembered or forgot, tasks, reminders and routines it changed, and reminders that fired. Reading files and searching the web are not logged, to keep the list readable.

The page shows the latest 300 entries; the file keeps 2,000. **Clear log** empties it without touching tasks, reminders, memory or conversations.

## Slash commands

| Command | What it does |
|---|---|
| `/assistant` | Opens the assistant page. With text, asks the assistant. |
| `/remember <fact>` | Saves a memory directly, without a model call. |
| `/forget <what>` | Removes the memories that mention it. |
| `/remind <when and what>` | Asks the assistant to set a reminder ("/remind friday 14:00 submit the timesheet"). |
| `/tasks` | Opens the task list. With text, adds a task. |
| `/briefing` | Asks for a briefing on today. |

In an assistant conversation, `/assistant`, `/remind` and `/briefing` continue that conversation. Elsewhere they start a new one.

## Files

Everything is plain JSON in `~/.odex/assistant/` (under `ODEX_HOME` when that is set):

| File | Contents |
|---|---|
| `profile.json` | Name, what it calls you, about you, allowed folders, suggestions on or off |
| `memory.json` | What it remembers |
| `tasks.json` | Tasks |
| `reminders.json` | Reminders |
| `activity.jsonl` | The activity log, one entry per line |
| `workspace/` | Its working folder |

Routines are stored with the other automations. Conversations are stored with the other threads. Deleting the folder resets the assistant.

## How it compares with Muse

The assistant follows the feature set of Meta's Muse where that makes sense for a local app. What differs:

| Muse | Odex |
|---|---|
| States a goal, Muse plans and carries it out | Same: a plan for anything longer than two steps, then the work, then a report |
| Asks before sending, buying, deleting; low-risk steps run without sign-off | Same, enforced by approval cards and the permission mode (see above) |
| Log of what was done and what is planned | Activity tab, Done and Planned |
| Remembers preferences, forgets on request | Memory tool, Memory tab, `/forget` |
| Setup that names the assistant and suggests apps | Setup dialog and suggestions |
| Suggestions without being asked | Suggestions on the page, from rules over your tasks and setup, not from a model |
| Connector access: read-only or full, changeable at any time | `access` per connector |
| Reminders and repeatable automations | Reminders and routines |
| Keeps working in a cloud VM after you close the app | An optional local worker runs schedules after you quit, until you sign out. |
| Web tasks in the VM's browser | The in-app browser on your computer |
| 40+ built-in connectors | None built in for mail or calendar. Any MCP server works; you add it. |
| Mac: Files, Messages, Calendar, Notes, Mail | Files through the allowed folders. Other apps through an MCP server, or [computer use](development.md#computer-use). |
| Payments with one-time cards (Link), 1Password | Not available. The assistant does not handle card numbers or passwords. |
| Phone apps, WhatsApp, glasses | Desktop only |
