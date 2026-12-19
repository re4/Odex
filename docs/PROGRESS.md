# Odex progress

Keep this file current. It is the resume point after a context reset.

## Status by milestone

| MS | Scope | Status |
|---|---|---|
| M0 | Parity audit, monorepo skeleton, protocol crate with TS codegen, config loading, CI | **done**. CI workflow added in M3 (see below) |
| M1 | vLLM client, tool parsing and fallbacks, resilience, Doctor, presets | **done** |
| M2 | Engine core loop, tools, rollouts, app-server JSON-RPC, `exec` | **done** |
| M3 | Desktop shell, thread end to end, onboarding, Models & Endpoints | **done** (onboarding, thread, composer, approvals e2e-tested) |
| M4 | Permissions/approvals UI, sandboxes, exec policy, hooks trust, project trust | **done** (approval cards, `approval_policy`, project `.odex/rules`, Permissions settings, hooks review) |
| M5 | Context engine tiers, recall, meter and view, soak test | **done** (meter ring, Context view, Context settings, `/compact` e2e) |
| M6 | Git/worktrees/review/PR/undo, terminal, actions/environments | **done** (review pane, Git/PR panel, hand-off, terminal, project actions/environments editor) |
| M7 | MCP client + settings, lazy tools, skills, plugins | **done** (MCP, Skills, Plugins, Hooks panels) |
| M8 | Subagents, plan, goal, automations, memories, notifications, tray | **done** (plan approval, goal row, Automations + Activity, Memories) |
| M9 | Computer use, appshots, in-app browser, browser use | **done** (Browser panel, browser + computer-use settings, agent browser e2e) |
| M10 | Palette, shortcuts, multi-window, packaging, docs | **done** (palette, rebindable shortcuts, find, undo, pop-out windows, deep links, packaging, docs). Stretch goals not started |
| M11 | Native shell: Electron and the Node runtime replaced by a Rust (Tauri) shell with the engine in-process | **done** on Windows (D-040 to D-044; all desktop e2e tests pass on it). macOS and Linux code paths are written but have not been compiled or run yet |
| M12 | MCP servers that load on demand and read-only access (D-056, D-060), thinking modes (D-057), plugin directory with seven bundled plugins and Codex / Claude Code plugin compatibility (D-058), the personal assistant (D-059) | **done** on Windows: engine tests and desktop e2e pass. Not run against a live vLLM server |

## Engine crates

All built and tested on Windows 11. `cargo test --workspace`, `cargo clippy --workspace --all-targets -D warnings` and `cargo fmt --check` all pass.

- `protocol`: wire types, method registry, TS codegen (`odex-engine generate-ts`).
- `config`: `~/.odex`, layering, profiles, comment-preserving edits, presets (`presets/models.toml`, verified against vLLM 0.30; Inkling, Gemma 4, Kimi K3, GLM-5.3, MiniMax-M3, DeepSeek-V4.1 and Hy4 follow the vLLM recipe pages as of 2026-11; Muse Glimmer 1.5 follows its model card and chat template as of 2026-12).
- `llm`: streaming client, retries, overflow parsing, fallback tool parsers (16 formats, the model's `tool_call_format` first; D-047), the Responses API as a translation layer (`wire_api = "responses"`, D-049), exact token counts from a `tokenizer.json` (`tokenizer_path`, D-050), JSON repair and validation, registry, Doctor, loop guard.
- `mock-vllm`: axum mock with SSE fixtures, faults, `max_model_len` enforcement, JSON rule policies and `/__mock/*` control endpoints, plus a mock ComfyUI (`comfy`, `--comfy-port`).
- `context`: budget, Tier 1 pruning, Tier 2 compaction (map-reduce, verbatim requirements, extractive fallback), Tier 3 emergency trim, template normalization.
- `tools`: tool schemas (codex/extended/minimal/compact), output capping and refs, edit/write ops.
- `apply-patch`, `execpolicy`, `sandbox`, `hooks`, `file-search`, `git`, `mcp-client`, `computer-use`, `browser-bridge`, `comfyui`, `automations`, `memories`: see each crate's docs.
- `core`: the engine (threads, turns, approvals, tools, extensions, subagents, background jobs, store, rollouts).
- `app-server`: JSON-RPC stdio server, and the request router the desktop app calls in-process. `exec`: headless runs. `cli`: the `odex-engine` binary.
- `../desktop/src-tauri` (`odex-desktop`): the desktop app. Not a default member: build it from `desktop/` or with `-p odex-desktop`.

## Testing

Every suite below runs on Windows 11. CI (`.github/workflows/ci.yml`) runs the default suites on Windows, Ubuntu and macOS. The opt-in suites (Notepad, real vLLM) are local only.

| Suite | Where | Run | In CI |
|---|---|---|---|
| Engine format and lint | `engine/` | `cargo fmt --all --check` and `cargo clippy --workspace --exclude odex-desktop --all-targets -- -D warnings` | yes |
| Engine unit and integration tests | each crate's `src/` and `tests/` | `cargo test` (in `engine/`; the engine crates are the default members) | yes |
| Engine end to end | `engine/core/tests/e2e.rs` | `cargo test -p odex-core --test e2e` | yes |
| Context soak | `engine/core/tests/soak.rs` | `cargo test -p odex-core --test soak -- --nocapture` (~5 s in debug) | yes, own step |
| Parallel endurance | `engine/core/tests/soak_parallel.rs` | `cargo test -p odex-core --test soak_parallel -- --nocapture` (~30 s) | yes |
| Headless browser use | `engine/browser-bridge/tests/headless.rs` | part of `cargo test --workspace` | yes |
| Desktop typecheck and lint | `desktop/` | `npm run typecheck` and `npm run lint` | yes |
| Desktop shell lint and unit tests | `desktop/src-tauri/` | `cargo clippy -p odex-desktop --all-targets -- -D warnings` and `cargo test -p odex-desktop` (in `engine/`) | yes |
| Desktop e2e (Playwright over CDP) | `desktop/e2e/*.spec.ts` | `npm run build:debug && npx playwright test` | Windows only |
| Notepad computer-use harness | `engine/computer-use/tests/notepad.rs` | `cargo test -p odex-computer-use --test notepad -- --ignored --test-threads=1` | no |
| Real-vLLM smoke | `engine/core/tests/real_vllm.rs` | `ODEX_E2E_BASE_URL=http://host:8000/v1 cargo test -p odex-core --test real_vllm -- --nocapture --test-threads=1` | no (skips) |

**Engine tests against the mock.** `odex-mock-vllm` (`engine/mock-vllm`) replays scripted replies: content, reasoning, native and fallback tool calls, malformed arguments, disconnects, 429/503 and overflow 400s. It enforces `max_model_len`. Tests use the in-process `MockServer`. The Playwright suite uses the binary with JSON rule files; the rule format is documented at the top of `engine/mock-vllm/src/rules.rs`.
- `e2e.rs` covers the tool loop, sandboxed shell, approvals, overflow-400 recovery, plan mode, fork and rollback, recall, steer and queue, and interrupt.
- `soak.rs` runs a **4,096-token model through a 200-step task**. It asserts at least 10 compactions, no request over the window, verbatim requirements surviving, and `recall` finding the compacted secret.
- `soak_parallel.rs` runs three worktree threads on a 32k model in parallel. Each must finish without context errors and stay isolated from the others.

**Desktop e2e.** Build the mock and the test helpers (`cargo build -p odex-mock-vllm -p odex-engine` in `engine/`: the mock model server, a stand-in `ssh` and the headless engine it starts for the remote-window tests) and the app (`npm run build:debug` in `desktop/`; `ODEX_APP_BIN` points the tests at another build, e.g. the release one). The harness (`desktop/e2e/harness.ts`) starts the mock, launches the app with an isolated `ODEX_HOME` and webview profile, and drives its UI through the webview's DevTools protocol (`chromium.connectOverCDP`). That only exists in WebView2, so the suite runs on Windows. What the tests used to do through Electron's main process goes through host test hooks (`host(page, …)`, the `e2e:*` commands in `src-tauri/src/ipc.rs`, enabled by `ODEX_E2E`): scripted dialog answers, a record of what would have gone to the OS, the tray, window list, clipboard, and scripting and input for browser tabs. Visual baselines live in `desktop/e2e/__screenshots__/<platform>/`. Refresh them with `npx playwright test --update-snapshots`. In CI, a platform without baselines records them instead of failing, and uploads them as the `visual-baselines-<os>` artifact so they can be committed. A failed run uploads `playwright-report/` and `test-results/` (traces).

**Notepad computer-use harness.** It needs an interactive Windows desktop, briefly takes focus, and opens and closes its own Notepad and password-box windows without saving. It's gated by `#[ignore]`, so `cargo test --workspace` and CI skip it. Run it from `engine/`: `cargo test -p odex-computer-use --test notepad -- --ignored --test-threads=1`. It covers background screenshots, `ui_tree` search, typing through UI Automation, password-field refusal and the clipboard.

**Real-vLLM smoke.** It is opt-in: every test prints "skipped" and passes unless `ODEX_E2E_BASE_URL` is set. Optional variables:
- `ODEX_E2E_MODEL` (default: the first served model)
- `ODEX_E2E_API_KEY`
- `ODEX_E2E_TIMEOUT_SECS` (per turn, default 600)
- `ODEX_E2E_MCP_SERVER`

The tests:
1. `discovery_and_doctor`: `/v1/models` reports the model with `max_model_len`, and a quick Doctor run has no `fail` for connect, streaming or toolCall.
2. `agent_writes_file_and_runs_command`: a real agent turn in a temp dir creates a file with a unique token and prints it with a shell command.
3. `agent_fixes_failing_node_test`: fixes `sum.js` so `node test.js` passes, without touching the test. Skipped without `node`.
4. `mcp_round_trip`: calls `calc.add` on `odex-mcp-test-server`. Build it first with `cargo build -p odex-mcp-client --bins`; the test is skipped otherwise.
5. `small_window_compacts_without_overflow`: overrides the window to 4,096 tokens and sends log chunks until at least one compaction happens, then two more turns. It checks there are no overflow errors and the context stays within the window.

The suite has been verified against `odex-mock-vllm` with a rules file. It has **not yet run against a real server**: the vLLM test endpoint on the developer's LAN was unreachable from the build machine (the suite fails fast with "not reachable").

**exec smoke.** `odex-engine --home <empty dir> --base-url http://host:8000/v1 exec "Create hello.txt containing 'hello from odex', then print it with a shell command." --auto-approve` (see `docs/vllm-setup.md`).

**Packaging.**
- `npm run dist:win` (in `desktop/`) produces `engine/target/release/bundle/nsis/Odex_<version>_x64-setup.exe`. There is no MSIX any more (D-031 is superseded).
- To check a build without installing it, launch `engine/target/release/odex.exe` with a temporary `ODEX_HOME` and `ODEX_USER_DATA`: the engine should report ready and a terminal should open.
- `scripts/release-meta.sh <installer> <version>` writes `latest.yml`; the in-app updater needs it on the GitHub release next to the installer (README "Releases and updates"). v0.1.0 was published without it, so 0.1.0 installs can't update themselves: users of 0.1.0 install a newer version by hand once.
- The installer's upgrade step for 0.1.x (Electron) installs (`src-tauri/windows/hooks.nsh`) has **not been run**: the build machine has 0.1.2 installed and in use. Try it on a spare machine or VM before the first native release.

## Desktop e2e coverage

`desktop/e2e/` (146 tests: 145 pass on Windows against the native app (debug build; the release build was last run at 129 tests), 1 opt-in screenshot test skips; the visual snapshots still match the baselines recorded from the Electron build): onboarding, composer (drag-drop, grouped `@` mentions, `/` mid-draft, branch/environment chips, starter prompts), goal pause/resume/edit, model-change warnings, rollback/redo, `/status` and `/doctor`, Mermaid, lightbox, Ask Odex, Git settings and PR flows against a fake GitHub, environments/worktree retention/move-to-worktree, background sessions, side-panel layout, HTML preview, summary card, always-allow rules, MCP instructions, Quick Chat, thread end to end, approvals (exec escalation), plan mode, `/compact`, terminal, `!cmd`, edit and resend, find, project actions, undo, deep links, review pane (stage/revert/comment, hunks, big diffs, hand-off), files and editor, browser panel and agent browser use, MCP/skills/plugins/hooks, all settings panels with persistence, automations and Activity, app updates against a local release feed (check, background download, checksum failure, the restart prompt; Windows only), thread sections, permanent worktree projects and the IDE context chip (`organize.spec.ts`), remote windows over a stand-in ssh (`remote.spec.ts`), MCP OAuth sign-in against a local OAuth server (`mcp-oauth.spec.ts`), the assistant page (`assistant.spec.ts`: setup, tasks, reminders, routines, memory, a conversation that uses the assistant's tools, a read-only connector), thinking modes in Models & Endpoints down to the request (`models.spec.ts`), the plugin directory and a plugin command reaching the model (`integrations.spec.ts`), and visual snapshots of home and thread in light and dark.

## Parity

A full audit of every keep/adapt/add row in `docs/PARITY.md` (205 rows) found 70 partial or missing rows; all were implemented in the follow-up round except three, which were marked **Deferred** in PARITY.md with reasons: macOS/Linux computer use, in-app self-update, and the Landlock fallback sandbox. In-app updates landed in 0.1.1 (D-039).

## Next

1. Run the real-vLLM smoke suite and Doctor once a server is reachable, then mark the `vllm serve` commands in `docs/vllm-setup.md` as tested.
2. Push to GitHub so CI runs for the first time. The native shell has only been built and run on Windows: expect to fix compile errors in its macOS and Linux paths (`#[cfg(not(windows))]` in `desktop/src-tauri`), then try the app there by hand (there is no e2e on those platforms).
3. Run the installer's 0.1.x upgrade step on a spare machine (see Packaging).
4. Add signing (Windows certificate, Apple credentials).
5. Stretch goals (PROMPT §1): thread handoff between hosts, and remote files in the Files panel of a remote window. (`/ide-context`, thread sections, permanent worktree projects and SSH remote windows are done: D-051, D-052, D-054.) Try a remote window against a real host: it has only been run through a stand-in ssh program.

## Known issues / gaps

- The Qwen4 preset and the `thinking` controls (D-057) follow the vLLM recipe, the model card and the vLLM reasoning docs. They are tested against the mock (the right fields are sent), not against a live server.
- The Muse Glimmer 1.5 preset follows the model card, the model's chat template and the vLLM recipe for Muse Glimmer 30B (1.0); see `docs/research/vllm-flags.md` §2.14. It is tested against the mock only. Its `--tool-call-parser` / `--reasoning-parser` names come from the 1.0 recipe, and the fallback tool-call parser does not read its `<atem:function_calls>` markup, so it needs the server-side parser. Muse Glimmer 1.0 has no preset: it takes its effort from a system prompt line.
- The bundled plugins (`plugins/`) are prompt text and manifests. Their skills and commands quote shell commands (git, test runners, IDA and Roblox Studio tooling) that were written from knowledge of those tools and not executed here. The Roblox Studio and IDA MCP servers they declare were not started in a test: the tests check the manifests, scoping, naming and the duplicate guard.
- Assistant (D-059): reminders and routines fire only while Odex is open or in the tray. There is no cloud runner, no payments, no phone or messaging surface, and no built-in mail or calendar connector: those need an MCP server the user adds. Suggestions are rules, not model output. `docs/assistant.md` lists the differences from Muse.
- Read-only MCP access (D-060) falls back to the tool's name when a server sets no `readOnlyHint`. A server whose reading tools have unusual names loses them in read-only mode; a tool named like a read that in fact writes would be offered, and still asks for approval before it runs.
- New in M12 and not run on macOS or Linux: per-system plugin server tables, the plugin folder handling (copy, remove, git clone), the assistant's files and notifications.
- PR badges refresh when a PR is created or viewed in the Git panel, and in the background for recent threads with an open PR (`[git] pr_poll_secs`, default every 5 minutes; `core/src/pr_watch.rs`). The `gh` code paths are tested against a fake `gh` on `PATH` (`engine/git/tests/gh_cli.rs`; the real CLI isn't installed here), the REST paths against a fake GitHub (`ODEX_GITHUB_API`).
- Dev-server URLs are auto-opened from agent `exec_command` sessions and project actions, not from interactive terminals or the one-shot `shell` tool.
- Model-change warnings are re-checked for loaded threads after an endpoint refresh; other threads are checked when opened or on their next turn.
- The computer-use part of the `@` menu lists real desktop windows, so it isn't e2e-tested.

- The real vLLM endpoint provided for testing (on the developer's LAN) was unreachable from the build machine: a full-tunnel VPN routed LAN traffic into the tunnel. Everything so far is tested against the mock. Run `odex-engine --base-url http://<host>:<port>/v1 doctor` and the real-vLLM smoke suite once a server is reachable.
- The restricted-token sandbox doesn't isolate the network (D-017). Some tools that spawn children inside the sandbox (e.g. node `child_process`) fail with EPERM; the engine offers a retry without the sandbox.
- MCP OAuth tokens (`~/.odex/mcp_tokens.json`) are encrypted with DPAPI by the desktop app on Windows; the headless engine, and the app on macOS/Linux, still write plain JSON (D-022).
- The Linux sandbox's Landlock fallback (D-053) was run for real here, in WSL 2 (kernel 6.18, Landlock ABI 7, no bwrap): `engine/sandbox/tests/linux.rs` and `linux_landlock.rs` pass. That run used a standalone copy of the crate, because the distro's rustc (1.85) is older than the workspace needs. The bubblewrap path, the macOS sandbox and the computer-use paths are still compile-checked only on this machine; CI is the first place they run (the Linux job installs bubblewrap and lifts Ubuntu's unprivileged-userns restriction for bwrap and headless Chrome, and `linux_landlock.rs` forces the fallback there too).
- Native shell on macOS/Linux: not compiled yet (see Next). Known gaps there by design: agent browser use goes through the engine's headless browser instead of the in-app tabs (WebKit has no DevTools protocol), and dropped non-image files can't be attached by path. Written but never run on those systems (D-055): reading API keys saved by the Electron build (the decoder is tested here against OpenSSL; the Keychain and libsecret lookups are not), and self-update (Linux: only when running from an AppImage, which is replaced in place; macOS: the downloaded disk image is opened for you to finish). No macOS or Linux bundle is configured yet (`tauri.conf.json` builds `nsis` only), so there is nothing to update there until one is. macOS/Linux computer use is still not implemented.
- Windows: the caption buttons are drawn by the UI, so hovering Maximize doesn't show the Windows 11 snap-layout flyout (Win+Z and dragging to a screen edge still work).
- In a browser tab, the keys Odex handles (F5, Ctrl+R, F12, Alt+Left/Right and the app shortcuts forwarded to the UI) are tested through the handler, not through real key presses.
- Fixed: the extractive fallback summary could grow the context (it copied every user message, up to 4,000 chars each). It is now bounded (D-036) and covered by a unit test.
- PR flows (create/view/comment) aren't tested through the desktop UI: they need network or the `gh` CLI. The engine paths are covered (fake `gh`, fake GitHub). OAuth sign-in for MCP HTTP servers is e2e-tested against a local OAuth server (`desktop/e2e/mcp-oauth.spec.ts`).
- `wire_api = "responses"` (D-049) and `tokenizer_path` (D-050) take effect, as `tool_call_format` and `[notifications]` do since D-047 and D-048. The Responses API path is tested against the mock's `/v1/responses` only; it has not been run against a live vLLM server.
- The fallback tool-call parser does not read Kimi K3, GLM-4.7/5.x or Hy4 markup: the vLLM docs don't show those raw formats, and they were not guessed. Those models need their server-side `--tool-call-parser`. Whether Inkling's block markers reach the client when the server runs without its parser is unverified (D-047).
- Fixed after a code review (D-045, D-046, with regression tests): two turns could run on one thread; `/review` turns could change files; the HTML preview could serve files outside the previewed folder; on Linux/macOS a `..` behind a new folder passed the workspace check; some "known safe" commands could run other programs; `secrets.json` could be overwritten when unreadable.
