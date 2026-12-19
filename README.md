# Odex

**A desktop coding agent for self-hosted models served by vLLM.**

Odex is a desktop app for agentic coding, MCP tools and PC control. It runs entirely on models you host, such as Qwen3-Coder, GLM, gpt-oss, DeepSeek, Devstral or Kimi-K2, behind [vLLM](https://docs.vllm.ai) or any server that speaks the Chat Completions API. Its context engine keeps long threads working after the model's context window fills up. Nothing leaves your machines: no accounts, no cloud service and no telemetry.

Odex is a native Rust app. The engine runs the agent: threads, tools, sandboxing, context management and storage. The desktop app is a small Rust shell (Tauri) that links the engine in-process and shows the React UI in the operating system's own webview (WebView2 on Windows), so there is no bundled browser and no Node.js at runtime. The same engine also runs headless as `odex-engine exec` for scripts and CI.

> **Status:** pre-release. Windows 11 comes first, then macOS and Linux. See [`docs/PROGRESS.md`](docs/PROGRESS.md) for what's done and what's next.

## Features

**Coding agent**
- Projects with one or more folders, plus chats without a project. Many threads run in parallel.
- Threads grouped into your own sections inside a project. Permanent worktrees as projects of their own.
- Remote windows: work on another machine over SSH, with the engine running there ([docs/remote.md](docs/remote.md)).
- IDE context: include your editor's active file, selection and open files with each message ([docs/ide-context.md](docs/ide-context.md)).
- **Local** and **Worktree** run modes. Worktree mode gives each thread its own git worktree, with setup scripts and hand-off back to your branch.
- Composer with model, thinking-mode and permission pickers, `@` mentions, a `/` command menu, attachments, and queueing or steering while a turn runs.
- Slash commands include `/plan`, `/swarm`, `/goal`, `/compact`, `/review`, `/init`, `/status`, `/mcp`, `/plugins`, `/model`, `/thinking`, `/memories`, `/approve`, `/skills`, `/fork`, `/side`, `/ide-context`, and more.
- Subagents with live activity, identicons and diff stats.
- [Swarm Mode](docs/swarm.md) lets a lead divide a task among workers, coordinate on a shared board and summarize their findings. Give each worker its own model and optionally an isolated Git worktree.
- A review pane with stage, unstage and revert per file or hunk, plus inline comments sent back to the agent. Commit with an AI-written message, push, open PRs, and use the PR panel and PR Chat.
- Per-turn undo snapshots, an integrated terminal, project run actions, a command palette, file search and `odex://` deep links.

**Built for self-hosted models**
- Several endpoints at once. Model discovery through `/v1/models`, with the context window read from `max_model_len`.
- Chat Completions or vLLM's Responses API per endpoint (`wire_api`), and exact token counts from a model's `tokenizer.json` (`tokenizer_path`).
- Model roles: `main`, `compactor`, `reviewer`, `vision`, `utility`, each falling back to `main`. Discovered models you don't want can be removed from the list (and restored).
- Image and 3D generation through ComfyUI: pick API-format workflows for the Image generation and 3D generation roles, and the agent gets `generate_image` / `generate_3d`, saving results into the workspace. See [`[comfyui]`](docs/config.md#comfyui).
- [Presets](presets/models.toml) for popular coding models, each with the exact `vllm serve` flags it needs.
- Thinking modes per model: Off / On for models with a switch, Off / Low / … / Extra high for models with levels, chosen in the composer (`/thinking`) and set per model in Settings ([docs/config.md](docs/config.md#thinking-modes)).
- Your own system prompt: replace the built-in base prompt in Settings → Personalization or with `system_prompt`, per profile or project if you like ([docs/config.md](docs/config.md#system-prompt)).
- **Doctor:** checks an endpoint for streaming, native and parallel tool calls, reasoning parsing, vision, `/tokenize`, prefix caching and structured output, then suggests the missing server flags.
- A client-side fallback parser for tool calls that arrive as text (Hermes, Qwen3-Coder XML, GLM, Mistral, DeepSeek and DSML, Kimi, Inkling, Gemma, MiniMax, Olmo, Llama JSON, pythonic), JSON argument repair, retries with backoff, and transparent recovery from context-overflow errors.

**Smart context engine**
- Tiered context management: output caps, pruning without an LLM call, structured LLM compaction with the user's requirements quoted verbatim, and an emergency path. A thread never stops because its context is full.
- `recall` and `read_output` let the agent get back details from before a compaction.
- A context meter and a context view with a token breakdown and the compaction history.

**Safety**
- Permission modes: read-only, auto (workspace-write sandbox) and full access.
- Approval cards, including "don't ask again" and custom approve.
- Windows uses AppContainer by default with an optional restricted-token mode. Other sandboxes include bubblewrap (or Landlock + seccomp where bubblewrap cannot run) on Linux, Seatbelt on macOS.
- Exec-policy rules, hooks with a trust review, project trust, and optional automatic review by a reviewer model.

**MCP, skills and automation**
- MCP client for stdio and HTTP servers with OAuth. Tools load lazily when their schemas would crowd the context.
- MCP servers with a purpose load **on demand**: a Roblox Studio or IDA Pro server stays out of a thread until the task is about game development or reverse engineering. Read-only access per server.
- Skills, and plugins that bundle skills, slash commands, MCP servers, hooks and actions: a built-in directory, marketplaces from a git repo or folder, and a trust review before anything runs. Codex and Claude Code plugins install as they are ([docs/plugins.md](docs/plugins.md)).
- Scheduled and thread automations with a review queue.
- Opt-in local memories.
- Notifications and a tray icon.
- In-app updates from GitHub Releases: new versions download in the background and Odex asks before restarting to install them (Settings → About; can be turned off).

**Personal assistant**
- An Assistant page next to your projects: ask it for something and it plans, does the work and reports, on your own model.
- Tasks, reminders (once or repeating, as system notifications) and routines such as a morning briefing, an end-of-day summary and a weekly review.
- Memory you can read, edit and clear: it keeps what you tell it about yourself and forgets on request.
- An activity log of what it did, what it asked you to approve and what is planned. Steps that reach other people or cannot be undone ask first.
- Connectors (MCP servers) with read-only or full access each, plus the in-app browser and computer use. See [docs/assistant.md](docs/assistant.md).

**PC control**
- [Computer use](docs/0.2.6.md#computer-use) on Windows, with experimental macOS and Linux X11 adapters. Windows supports background screenshots, UI Automation trees and actions, per-app allowlists, a kill switch, and before/after screenshots logged in the thread.
- Appshots: capture a window's screenshot and UI tree into the composer.
- In-app browser with agent browser use over CDP, plus page comments you can send to the agent.

## Screenshots

_Screenshots of the main window, review pane, Doctor and the context view will go here._

<!--
![Thread view](docs/images/thread-light.png)
![Review pane](docs/images/review-dark.png)
![Doctor](docs/images/doctor.png)
-->

## Quick start

### 1. Serve a model with vLLM

vLLM runs on Linux with a GPU. On Windows, use WSL2 or Docker Desktop with GPU support, or a Linux box on your network.

```bash
pip install -U vllm
vllm serve Qwen/Qwen3-Coder-30B-A3B-Instruct \
  --enable-auto-tool-choice --tool-call-parser qwen3_coder \
  --max-model-len 131072 --enable-prefix-caching
```

[`docs/vllm-setup.md`](docs/vllm-setup.md) has the command for every preset (GLM, gpt-oss, DeepSeek, Devstral, Kimi-K2, Llama, ...), multi-GPU setups, API keys and remote endpoints, and troubleshooting.

### 2. Run the desktop app

You need a current stable Rust toolchain ([rustup](https://rustup.rs)); on Windows, that means the MSVC toolchain with the Visual Studio C++ build tools. Building the UI bundle also needs Node.js 22.13 or later (24 LTS recommended). Node is a build tool here only: nothing of it runs or ships in the app. On Linux, install the webview and tray development packages first (`libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev`).

```bash
cd desktop
npm ci
npm run dev          # the app with hot reload for the UI
npm run build        # an optimized binary: engine/target/release/odex(.exe)
```

The engine is compiled into the app, so there is nothing else to build or start. On first run, onboarding detects `localhost:8000`, lets you pick models for each role, runs Doctor, and asks for a default permission mode and a first project.

### 3. Check the endpoint (optional)

The headless engine binary has the same Doctor:

```bash
cd engine && cargo build --release -p odex-engine
target/release/odex-engine --base-url http://localhost:8000/v1 doctor
```

## CLI

`odex-engine` is the engine as a standalone binary (the desktop app links the same code in-process). Use it for scripts and CI.

```text
odex-engine [--home <dir>] [--profile <name>] [--base-url <url>] <command>

  app-server   Serve the JSON-RPC protocol on stdio (for other front ends)
  exec         Run one task headlessly
  doctor       Check vLLM endpoints and models
  generate-ts  Write the TypeScript protocol bindings
```

- `--home` overrides `~/.odex` (also `ODEX_HOME`).
- `--profile` selects a `[profiles.<name>]` from the config.
- `--base-url` sets the endpoint to use when no `[model_providers]` are configured (also `ODEX_BASE_URL`).
- Logs go to stderr. Set the level with `ODEX_LOG`, for example `ODEX_LOG=debug`.

**`exec`** runs one task to completion and prints the final message. The exit code is 0 when the turn completed.

```bash
odex-engine exec "Fix the failing test in tests/test_parser.py" -C ~/code/app --auto-approve
odex-engine exec - < task.md                       # read the task from stdin
odex-engine exec "Summarize the architecture" --permission-mode read-only --plan
odex-engine exec "..." -m local:Qwen/Qwen3-Coder-30B-A3B-Instruct --effort none --json
```

| Flag | Meaning |
|---|---|
| `-C, --cwd <dir>` | Working directory (default: current). |
| `-m, --model <key>` | A `[models]` key, `provider:model`, or a served model id. |
| `--permission-mode` | `read-only`, `auto` (default) or `full-access`. |
| `--effort` | `none`, `minimal`, `low`, `medium`, `high` or `xhigh`. |
| `--auto-approve` | Approve every approval request. Without it, they are denied. |
| `--plan` | Planning mode: read-only, ends with a plan. |
| `--json` | Print every event as a JSON line on stdout. |
| `--resume <thread-id>` | Continue an earlier thread. |
| `--output-last-message <file>` | Also write the final message to a file. |
| `--timeout <secs>` | Abort after this long (default 3600). |

**`doctor`** checks every configured endpoint, or one model with `--model <key>`. Add `--quick` to skip the prefix-cache timing and `--json` for machine-readable output. [`docs/vllm-setup.md#doctor`](docs/vllm-setup.md#doctor) explains each check.

**`app-server`** speaks JSON-RPC 2.0, newline-delimited, on stdin and stdout. The protocol types live in `engine/protocol` and are generated into `desktop/shared-types/src/generated` (`npm run gen:types`). Pass `--no-scheduler` to disable automations.

## Configuration

Settings live in `~/.odex/config.toml`, with optional profiles and a per-project `.odex/config.toml` for trusted folders. Most settings are also editable in the app. [`docs/config.md`](docs/config.md) documents every key. A minimal config:

```toml
model = "coder"

[model_providers.gpu]
base_url = "http://10.0.0.5:8000/v1"
api_key_env = "VLLM_API_KEY"

[models.coder]
provider = "gpu"
model = "Qwen/Qwen3-Coder-30B-A3B-Instruct"
```

## Repository layout

```text
engine/                 Rust workspace; builds the odex-engine binary
  protocol/             Engine <-> UI protocol types (source of truth; TS is generated from here)
  config/               ~/.odex, config layering, profiles, comment-preserving edits, presets
  llm/                  vLLM client: streaming, tool-call fallbacks, retries, discovery, Doctor
  context/              Smart context engine: budget, pruning, compaction, emergency trim, recall
  tools/                Agent tool schemas and host-independent tool logic
  apply-patch/          The apply_patch edit format
  execpolicy/           Shell command classification and approval rules
  sandbox/              Windows restricted token / AppContainer, Linux bubblewrap / Landlock, macOS Seatbelt
  hooks/                Command hooks with trust review
  git/  file-search/    Git (via the git CLI), worktrees, review; fast file search
  mcp-client/           MCP stdio + HTTP client, OAuth, schema sanitizing
  computer-use/         Screenshots, UI Automation, input (Windows first)
  browser-bridge/       Browser use over CDP
  comfyui/              ComfyUI client for image and 3D generation workflows
  automations/  memories/
  core/                 The engine: threads, turns, approvals, tools, subagents, storage, rollouts
  app-server/  exec/  cli/
  mock-vllm/            Mock vLLM server for tests (SSE fixtures, faults, max_model_len enforcement); also a mock ComfyUI
desktop/                The desktop app
  src-tauri/            Rust shell (a member of the engine workspace): hosts the engine in-process, windows,
                        tray, terminals (ConPTY), in-app browser (WebView2 + CDP), files, secrets, updates
  renderer/             React + TypeScript UI (bundled by Vite); src/lib/bridge.ts is its link to the shell
  shared-types/         Generated protocol types plus desktop-only types
  e2e/                  Playwright tests against the mock vLLM (drives the app's webview over CDP)
  scripts/              release-meta.sh (writes latest.yml for the in-app updater)
presets/models.toml     Model presets with their vllm serve flags (compiled into the engine)
docs/                   PARITY, DECISIONS, PROGRESS, config, vllm-setup, research notes
.github/workflows/      CI
```

## Testing

```bash
# Engine: format, lint, unit and end-to-end tests against the mock vLLM (includes the context soak test)
cd engine
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace

# Desktop: typecheck, lint, the shell's unit tests, then Playwright e2e (needs the app and mock binaries)
cargo build -p odex-mock-vllm                     # in engine/
cd desktop && npm run typecheck && npm run lint && npm run build:debug && npx playwright test
cd ../engine && cargo test -p odex-desktop
```

Opt-in suites cover the Windows computer-use harness (Notepad) and a real vLLM server. [`docs/PROGRESS.md#testing`](docs/PROGRESS.md#testing) lists every suite and how to run it.

## Packaging

```bash
cd desktop
npm run dist:win      # NSIS installer  -> engine/target/release/bundle/nsis/
npm run dist:mac      # dmg + .app      -> engine/target/release/bundle/{dmg,macos}/
npm run dist:linux    # AppImage + deb  -> engine/target/release/bundle/{appimage,deb}/
```

Each `dist*` script runs `tauri build`: it bundles the UI, compiles the release app with the engine linked in, and packages it as configured in [`desktop/src-tauri/tauri.conf.json`](desktop/src-tauri/tauri.conf.json). The Windows installer is small because it uses the WebView2 runtime that ships with Windows 11 (and downloads it on older systems). Builds are unsigned unless you configure signing (Tauri's `bundle.windows` signing options, or the `APPLE_*` environment variables on macOS). Tagged commits (`v*`) build installers in CI and attach them to a draft GitHub release.

Installing over a 0.1.x (Electron) copy removes that copy first; settings, threads and saved API keys in `~/.odex` carry over.

### Releases and updates

Installed copies on Windows update themselves from the [GitHub releases page](https://github.com/re4/Odex/releases) ([`desktop/src-tauri/src/updater.rs`](desktop/src-tauri/src/updater.rs)). The app checks the latest release at startup and every 4 hours, downloads a newer installer in the background, verifies its SHA-512, and then asks to restart and install it. Settings → About shows the status, has **Check for updates**, and can turn automatic updates off (then a check only offers the download). macOS and Linux builds don't update themselves yet: download new versions from the releases page.

For that to work, a release must carry the update metadata next to the installer: the NSIS installer (`Odex_<version>_x64-setup.exe`) and `latest.yml`, which names the installer and its SHA-512. `desktop/scripts/release-meta.sh <installer> <version>` writes it, and the CI release job runs it and uploads both. When publishing by hand, upload both files, publish the release (drafts and pre-releases are ignored), and tag it `v<version>`. The format is the one 0.1.x used, so those installs update to the native build on their own. `ODEX_UPDATE_URL` points the updater at another feed (any folder served over HTTP with `latest.yml` and the installer), for mirrors and tests. Updater logs go to `~/.odex/logs/updater.log`.

## Documentation

- [`docs/vllm-setup.md`](docs/vllm-setup.md): serving models, flags, Doctor, troubleshooting
- [`docs/config.md`](docs/config.md): every configuration key
- [`docs/plugins.md`](docs/plugins.md): using, writing and sharing plugins
- [`docs/assistant.md`](docs/assistant.md): the personal assistant
- [`docs/PARITY.md`](docs/PARITY.md): feature audit (keep / adapt / cut / stretch)
- [`docs/DECISIONS.md`](docs/DECISIONS.md): design decisions and their reasons
- [`docs/PROGRESS.md`](docs/PROGRESS.md): status, test suites, known issues

## License

Apache License 2.0. See [`LICENSE`](LICENSE) and [`NOTICE`](NOTICE).
