# Odex configuration reference

Odex reads its settings from `~/.odex/config.toml`. Trusted projects can add `.odex/config.toml` on top. Every key is optional: with an empty file, Odex talks to a vLLM server at `http://localhost:8000/v1` and picks the first model it serves.

The schema below comes from `engine/protocol/src/config_types.rs` (`ConfigToml` and the structs it nests). Defaults come from `engine/config/src/resolved.rs`, and per-model defaults come from the matching preset in `presets/models.toml`. The Settings window edits the same file and keeps your comments and formatting. Unknown top-level keys are ignored, with a warning in the engine log.

Contents:
[Files and directories](#files-and-directories) ·
[Layering, profiles and trust](#layering-profiles-and-trust) ·
[Top-level keys](#top-level-keys) ·
[`[model_providers]`](#model_providersid) ·
[`[models]`](#modelskey) ·
[`[roles]`](#roles) ·
[`[comfyui]`](#comfyui) ·
[`[context]`](#context) ·
[`[sandbox]`](#sandbox) ·
[`[mcp_servers]` / `[mcp]`](#mcp_serversname) ·
[`[hooks]`](#hooks) ·
[`[computer_use]`](#computer_use) ·
[`[browser]`](#browser) ·
[`[memories]`](#memories) ·
[`[notifications]`](#notifications) ·
[`[automatic_review]`](#automatic_review) ·
[`[git]`](#git) ·
[`[worktrees]`](#worktrees) ·
[`[skills]`](#skills) ·
[`[features]`](#features) ·
[`[profiles]`](#profilesname) ·
[`[projects]`](#projectspath) ·
[Secrets](#secrets) ·
[Other files](#other-project-files)

---

## Files and directories

Set `ODEX_HOME` (or pass `odex-engine --home <dir>`) to use a directory other than `~/.odex`. On Windows, `~` is `%USERPROFILE%`.

| Path | What it is |
|---|---|
| `~/.odex/config.toml` | This file. Created with commented examples on first run. |
| `~/.odex/presets.toml` | Optional user model presets. Same format as `presets/models.toml`. An entry with an existing id replaces the built-in one, and new entries are matched before the built-ins. |
| `~/.odex/AGENTS.md` | Global agent instructions, injected before the project's AGENTS.md files. |
| `~/.odex/sessions/` | Append-only JSONL rollouts, one per thread. Threads are replayed from these after a restart or crash. |
| `~/.odex/odex.sqlite` | Index of threads, full-text search and `recall`, automations, memories metadata and token usage. |
| `~/.odex/outputs/` | Full tool outputs, addressed by `ref:` ids (`read_output`). |
| `~/.odex/media/` | Screenshots, appshots and attachments. |
| `~/.odex/worktrees/<project>/<thread>` | Worktrees for threads in Worktree mode (see `worktrees_dir`). |
| `~/.odex/skills/<name>/SKILL.md` | User skills. |
| `~/.odex/plugins/` | Installed local plugins (`<id>/odex-plugin.toml`) and their registry `plugins.json`. |
| `~/.odex/rules/*.toml` | Exec-policy rules: command prefixes marked `allow`, `prompt` or `forbid`. |
| `~/.odex/memories/` | Approved and proposed memories: `global.json` and `MEMORIES.md`, plus one file per project under `projects/`. |
| `~/.odex/models_cache.json` | Discovered models, Doctor results and calibrated chars-per-token ratios, per endpoint. An endpoint's entries are dropped when it is removed or its `base_url` changes: they describe the server it pointed at before. |
| `~/.odex/comfyui/*.json` | ComfyUI workflows for image and 3D generation (see [`[comfyui]`](#comfyui)). |
| `~/.odex/trusted_hooks.json` | Hashes of hooks you approved in the trust review. |
| `~/.odex/mcp_tokens.json` | OAuth tokens for MCP HTTP servers (written by the engine). |
| `~/.odex/secrets.json` | Endpoint API keys and the GitHub token, encrypted by the desktop app (see [Secrets](#secrets)). |
| `~/.odex/desktop.json` | Desktop-only preferences: theme, fonts, shortcuts, notifications, keep-awake, tray, automatic updates (`autoUpdate`). |
| `~/.odex/logs/`, `~/.odex/tmp/` | Logs and scratch space. |

Exec-policy rule files look like this:

```toml
[[rule]]
prefix = ["git", "push"]
decision = "prompt"            # allow | prompt | forbid
justification = "Publishing commits"
# pattern = "regex matched against the whole simple command"
```

The engine loads rule files from `~/.odex/rules/` when it starts (restart the engine after editing them). A trusted project can add its own rules in `.odex/rules/*.toml` (in the project folder or a thread's worktree); these are read on every command, so edits apply immediately. Project rules are ignored for untrusted folders.

## Layering, profiles and trust

Odex merges settings in this order. A later layer wins key by key, and tables merge recursively.

1. Built-in defaults (listed with each key below).
2. `~/.odex/config.toml`.
3. The active profile: `profile = "<name>"` in the file, or `odex-engine --profile <name>`.
4. The project's `.odex/config.toml`, only when the folder is trusted.
5. Per-thread choices made in the composer: model, reasoning effort and permission mode.

**Project layer restrictions.** A cloned repository must not be able to redirect your endpoints or loosen your sandbox. So these keys in `.odex/config.toml` are ignored: `model_providers`, `sandbox`, `sandbox_mode`, `approval_policy`, `projects`, `profiles`, `profile`, and `permission_mode = "full-access"`. A project can set everything else, for example `model`, `[models]` entries that point at your existing providers, `[context]`, `[mcp_servers]`, `[hooks]`, `system_prompt` and `custom_instructions`.

**Trust.** When you open a folder for the first time, the app asks whether to trust it. The answer is stored in the user config under `[projects]`. A folder inherits the trust of its closest configured ancestor. An untrusted project ignores its `.odex/` directory entirely: config, hooks, skills, actions and environments. Hooks need their own trust review even in trusted projects (see [`[hooks]`](#hooks)).

---

## Top-level keys

| Key | Type | Default | Description |
|---|---|---|---|
| `model` | string | first discovered chat model | Model key for the `main` role. Shorthand for `roles.main`, and it wins over it. A key can be a `[models.<key>]` name, `provider:served-model-id`, or a bare served model id found on any endpoint. |
| `profile` | string | none | Active profile from `[profiles]`. |
| `permission_mode` | `"read-only"` \| `"auto"` \| `"full-access"` | `"auto"` | Default permission mode for new threads. `read-only` means no writes and approval for anything not known to be safe. `auto` means a workspace-write sandbox that asks before escalating or using the network. `full-access` means no sandbox and no approvals; the app shows a warning first. |
| `sandbox_mode` | `"read-only"` \| `"workspace-write"` \| `"danger-full-access"` | derived | Compatibility alias. Used only when `permission_mode` is unset: it maps to `read-only`, `auto` and `full-access`. |
| `approval_policy` | `"untrusted"` \| `"on-failure"` \| `"on-request"` \| `"never"` | `"on-request"` | Refines `permission_mode = "auto"`. `untrusted`: ask before any command that isn't a known-safe read. `on-failure`: run everything in the sandbox and ask only to retry a command the sandbox blocked. `on-request`: ask when the agent requests escalation or network access. `never`: never ask; anything needing approval is refused back to the agent. Read-only and full access ignore it. Command rules marked `prompt` still ask (except under `never`, where they are refused). |
| `reasoning_effort` | `"none"` \| `"minimal"` \| `"low"` \| `"medium"` \| `"high"` \| `"xhigh"` | the model's `default_reasoning_effort` | Default effort for new threads. It only has an effect when the model's `reasoning_effort_map` has an entry for the level. |
| `project_doc_max_bytes` | integer | `32768` | Cap on the AGENTS.md text injected into the prompt (global file plus project root down to the cwd). Small-window models (≤ 8,192 tokens) are capped further, at about 12% of the window. |
| `system_prompt` | string | the built-in prompt | Replaces the built-in base instructions of coding threads, at every window size (small windows otherwise get a compact prompt). Odex still adds the environment, AGENTS.md, `custom_instructions`, skills, MCP servers and memories after it. Blank or unset means the built-in prompt. The Assistant keeps its own prompt. See [System prompt](#system-prompt). |
| `custom_instructions` | string | none | Text appended to every system prompt ("Personalization"). |
| `default_shell` | string | `powershell` on Windows, `zsh` on macOS, else `bash` | Shell for the agent's `shell` tool: `powershell`, `pwsh`, `cmd`, `bash`, `zsh` or `sh`. |
| `worktrees_dir` | path | `~/.odex/worktrees` | Root directory for thread worktrees. |
| `review_instructions` | string | none | Standing guidelines appended to every review the agent runs (`/review`, "Ask agent to review"). Settings → Code review. The reviewer model is `roles.reviewer`. |
| `hidden_models` | array of `provider:served-model-id` | `[]` | Discovered models left out of the model list, the pickers and bare-id lookup. The trash button in Settings → Models & Endpoints adds to it (and deletes a model's `[models]` entry and any role pointing at it); "Removed models" there restores one. A `[models.<key>]` entry for the same model still shows. When every model the endpoints serve is on this list there is nothing to run on: the home screen, the model picker and that settings page then name the removed models and restore one in a click. An entry whose endpoint is not configured hides nothing, is not listed as removed, is dropped the next time Odex writes this key, and does not carry over to an endpoint added under that id. |

```toml
model = "coder"
permission_mode = "auto"
reasoning_effort = "medium"
custom_instructions = "Prefer small, reviewable commits. Use pnpm, never npm."
```

### System prompt

Every coding thread starts with a base prompt that tells the model how to work with Odex's tools. `system_prompt` replaces it with your own text. Use `custom_instructions` when you only want to add to it.

```toml
system_prompt = """
You are a careful pair programmer working in the user's project through tools.

- Read the code before you change it, and run the tests after.
- Use update_plan for tasks with several steps.
- Finish with a short summary of what changed and how you checked it.
"""
```

- Settings → Personalization → **System prompt** shows the built-in prompt, so you can start from it. **Use built-in** removes your override.
- Only the base is replaced. The environment, AGENTS.md, custom instructions, the skills list, MCP server notes, memories and the `/plan` and `/review` instructions are still added after it.
- The built-in prompt explains things your own prompt may still need: `update_plan`, running a blocked command again with `escalated=true`, and `recall` / `read_output` after a compaction.
- It can be set per profile and in a trusted project's `.odex/config.toml`. A change applies from each thread's next turn.
- Keep it short for small models: unlike the built-in prompt, it is not swapped for a compact one on windows of 8,192 tokens or less.

---

## `[model_providers.<id>]`

For hosted models, open **Settings → Models & Endpoints → Connect Rogue** in a local desktop window. Sign in on `rogue.st` and approve the request on the same computer. Odex adds `rogue-account`, discovers the available models and encrypts a dedicated API key in its local secret store. Keep that provider ID for the managed account. You can add vLLM servers independently with **Add endpoint**.

Odex automatically uses `https://rogue.st/v1` for accounts linked through earlier versions. Model selections and the dedicated device key stay in place. If you added Rogue as a manual endpoint, edit its API base URL yourself.

Choosing a Rogue model sends its prompt and relevant project context to Rogue and uses your account balance. **Disconnect** revokes this device’s key and removes its endpoint. To revoke a lost device, use [Rogue API keys](https://rogue.st/keys) and match the **Odex Desktop** name shown in settings. Signing out of the browser alone leaves desktop access active.

Odex fits screenshots and other image attachments to Rogue’s limit of 2 MiB per image and 2,048 pixels per side. It preserves the original and tries a lossless PNG before using JPEG for large screenshots. This also applies to images in saved chats, so you can use **Retry** after an image size error. If an attachment is empty or unreadable, paste a fresh copy. Direct vLLM connections keep the original image unless the endpoint reports the same limits.

One Chat Completions endpoint, usually a vLLM server. You can configure several and use them at the same time, for example a coder model on one GPU box and a vision model on another. When none are configured, Odex uses a provider called `local` at `$ODEX_BASE_URL` (or `odex-engine --base-url`), else `http://localhost:8000/v1`. In that case onboarding runs in the app.

Removing an endpoint in Settings → Models & Endpoints also removes what names it: its stored API key, `[models]` entries with that `provider`, its `hidden_models`, and `roles` (or `model`) that point at one of its models. A role that names a model no endpoint lists (after editing this file by hand, say) is shown as unavailable there. A `main` role that resolves to nothing, because its endpoint is gone, is passed over: the first configured or discovered model stands in, and that is the model the composer shows for a new thread. A thread that names such a model runs on that default too, and says so above its composer.

| Key | Type | Default | Description |
|---|---|---|---|
| `name` | string | the id | Display name. |
| `base_url` | string | `http://localhost:8000/v1` | Must include `/v1` for vLLM. A trailing `/` is removed. Odex derives `/health`, `/version` and `/tokenize` from the server root. |
| `api_key` | string | none | Plain-text key, sent as `Authorization: Bearer`. Prefer `api_key_env` or the desktop's encrypted store. |
| `api_key_env` | string | none | Name of an environment variable that holds the key. If it is set, it takes precedence over `api_key`. |
| `headers` | table of strings | `{}` | Extra HTTP headers on every request. |
| `query_params` | table of strings | `{}` | Extra query parameters on every request (some gateways need them). |
| `wire_api` | `"chat"` \| `"responses"` | `"chat"` | Which API Odex calls. `chat` is `POST /v1/chat/completions`. `responses` is vLLM's Responses API, `POST /v1/responses`: the same turns, tools, reasoning and structured output, sent as input items and read back from the Responses event stream (D-049). Nothing is stored on the server (`store = false`); every request carries the whole conversation. Use `chat` unless the server or a gateway in front of it only offers `/v1/responses`. |
| `max_concurrent_requests` | integer | `8` | Requests in flight against this endpoint across all threads. More requests queue. vLLM batches concurrent requests, so parallel agents are cheap. |
| `request_max_retries` | integer | `4` | Retries for connection errors, HTTP 429 and 5xx, with backoff and jitter. |
| `stream_max_retries` | integer | `5` | Retries for streams that drop mid-response or go idle. |
| `stream_idle_timeout_ms` | integer | `300000` | No bytes for this long counts as a dead stream, which is retried rather than left hanging. |
| `connect_timeout_ms` | integer | `10000` | TCP and TLS connect timeout. |
| `request_timeout_ms` | integer | none | Optional cap on a whole request. |
| `enabled` | bool | `true` | Disabled providers are skipped by discovery and role resolution. |

On start, and when you press Refresh, Odex calls `GET /v1/models` on every enabled provider. Each model's `max_model_len` becomes its context window unless `context_window` overrides it. A model that doesn't report one gets 32,768.

```toml
[model_providers.gpu1]
name = "Workstation"
base_url = "http://10.0.0.5:8000/v1"
api_key_env = "GPU1_VLLM_KEY"
max_concurrent_requests = 16

[model_providers.vision-box]
base_url = "https://vllm.example.internal/v1"
headers = { "X-Team" = "platform" }
```

## `[models.<key>]`

Per-model settings are layered on a preset. Odex gives discovered models the key `provider:served-model-id` and uses the first preset whose `match` patterns fit the served id, falling back to `generic`. Add an entry to pin a provider, give a short key, override sampling or the context window, or pick a different preset.

In `~/.odex/presets.toml`, a `match` list can mix whole-id globs and regular expressions. Both are case-insensitive by default. Prefix a regular expression with `regex:` and use `^` and `$` to match the entire id. Single-quoted TOML strings preserve backslashes. This example matches `lab/code-42`, `lab/chat-7` and any id starting with `local-coder-`.

```toml
[presets.lab]
display_name = "Lab models"
match = ['regex:^lab/(code|chat)-\d+$', 'local-coder-*']
```

| Key | Type | Default | Description |
|---|---|---|---|
| `provider` | string | first configured provider | Provider id from `[model_providers]`. |
| `model` | string | the key | Model id as served (`--served-model-name`, as listed by `/v1/models`). |
| `preset` | string | first matching preset, else `generic` | Preset id from `presets/models.toml` or `~/.odex/presets.toml`. |
| `display_name` | string | last path segment of `model` | Name shown in pickers. |
| `context_window` | integer | discovered `max_model_len` | Overrides the window used for budgeting. Set it lower than the server's limit to save KV cache, or to test compaction. Never set it higher than the server's limit. |
| `max_output_tokens` | integer | preset value, else `8192` | Cap on generated tokens per request. Each request asks for `min(max_output_tokens, window − prompt − margin)`. |
| `temperature`, `top_p`, `top_k`, `min_p`, `repetition_penalty`, `presence_penalty`, `frequency_penalty` | numbers (`top_k` is an integer) | preset values | Sampling parameters, sent on every request. vLLM never reads `presence_penalty` from the model's `generation_config.json`, so set it here if you need it. |
| `capabilities` | inline table | preset values; otherwise tools `true`, others `false` | `{ tools, vision, parallel_tools, reasoning }`. Without this table, Doctor's findings (cached in `models_cache.json`) adjust the preset: they can turn off `tools` and `parallel_tools`, and detect `vision` and `reasoning`. Setting the table here pins the values. |
| `chat_template_kwargs` | table | none | Sent verbatim as `chat_template_kwargs`, for example `{ enable_thinking = false }`. |
| `extra_body` | table | none | Merged verbatim into every request body, after the effort mapping. |
| `reasoning_effort_map` | table: effort → table | preset values | For each effort level, JSON merged into the request body. Examples: `high = { reasoning_effort = "high" }` (gpt-oss), or `none = { chat_template_kwargs = { enable_thinking = false } }` (Qwen3, GLM). The levels listed here become the model's [thinking modes](#thinking-modes). |
| `default_reasoning_effort` | effort | preset value | Effort used when the thread doesn't choose one. |
| `thinking` | `"auto"` \| `"enable_thinking"` \| `"thinking"` \| `"reasoning_effort"` \| `"template_effort"` \| `"always"` \| `"none"` | `"auto"` | How this model's thinking is switched, for a model whose preset has it wrong or that has no preset. See [Thinking modes](#thinking-modes). |
| `tool_profile` | `"codex"` \| `"extended"` \| `"minimal"` | `"extended"` | The `codex` profile includes shell, exec sessions, `apply_patch`, `update_plan` and `view_image`. The `extended` profile adds [project tools](#project-tools), `read_file`, `list_dir`, `grep`, `glob`, `edit_file`, `write_file`, `read_output` and `recall`. The `minimal` profile offers shell, edit, read and plan. Models with a window ≤ 8,192 tokens always get the compact 7-tool set (D-014). |
| `reasoning_history` | `"drop"` \| `"current_turn"` \| `"all"` | `"current_turn"` | How much earlier reasoning is sent back. Interleaved-thinking models (Kimi-K2-Thinking, MiniMax-M2) need `all`. |
| `coordinate_space` | `"pixels"` \| `"normalized_1000"` \| `"normalized_1"` | `"pixels"` | How a vision model expresses screen coordinates in computer use. Qwen-VL and GLM-V use `normalized_1000`. |
| `structured_output` | `"auto"` \| `"json_schema"` \| `"guided_json"` \| `"none"` | `"auto"` | How compaction summaries, commit messages, reviews and auto-review verdicts are constrained. `auto` and `json_schema` send `response_format: {type: "json_schema"}`. `guided_json` is the legacy vLLM field, which v0.12 and later ignore **silently**; only use it for old servers. `none` sends no constraint and repairs JSON on the client. |
| `tool_call_format` | string | preset value, else `auto` | The model's native tool-call markup: `hermes`, `qwen3_coder`, `glm45`, `llama3_json`, `mistral`, `deepseek` (V3 tokens), `deepseek_v4` (DSML, also V3.2 and V4.1), `kimi_k2`, `inkling`, `gemma4` (also FunctionGemma), `minimax_m2`, `minimax_m3`, `olmo3`, `zaya`, `function_tag` or `pythonic`. It matters only when the server returns tool calls as text (no or the wrong `--tool-call-parser`): the client-side fallback parser then reads the content in this format first, before trying the others in a fixed order. For `pythonic`, `llama3_json` and `inkling`, a reply that opens like a bare call is also held back while streaming instead of being shown as prose. `auto` tries every format in the fixed order. |
| `max_image_px` | integer | `1568` | Longest image edge sent to this model. Larger screenshots are downscaled. |
| `tokenizer_path` | path | none | The model's Hugging Face `tokenizer.json`, or the model folder that holds it (`~` is your home folder). With it, Odex counts the text of the prompt with the model's own tokenizer instead of a characters-per-token estimate, so compaction starts at the right moment (D-050). Without it, or when the file cannot be read, counts are estimated and corrected from the server's usage numbers. Doctor compares the file's count with the server's `/tokenize` and warns when they differ. |

```toml
[models.coder]
provider = "gpu1"
model = "Qwen/Qwen3-Coder-30B-A3B-Instruct"
temperature = 0.7
max_output_tokens = 16384

[models.thinker]
provider = "gpu1"
model = "Qwen/Qwen3.6-35B-A3B"
default_reasoning_effort = "low"
[models.thinker.reasoning_effort_map]
none = { chat_template_kwargs = { enable_thinking = false } }
low = { chat_template_kwargs = { enable_thinking = true }, max_tokens = 8192 }

[models.vl]
provider = "vision-box"
model = "Qwen/Qwen3-VL-30B-A3B-Instruct"
capabilities = { tools = true, vision = true, parallel_tools = true, reasoning = false }
coordinate_space = "normalized_1000"
```

### Project tools

With the default extended profile, Odex gives the model a short inventory of the project and tools on the host PATH. A Python launcher on Windows can be visible even when its interpreter is inaccessible. Ask Odex to check the project tools to see which executables are visible inside the sandbox. The `project_tools` check reads filenames and version metadata without executing the project's scripts. A successful command provides stronger evidence that its runtime works.

`run_task` accepts `test`, `build`, `script`, `python` or `node` and a list of literal arguments. Set `workdir` to the folder containing the manifest. For example, to run a package script in a subfolder the model can send

```json
{"task":"script","script":"lint","workdir":"desktop","args":["src/file name.ts"]}
```

Odex prefers a local `.venv` for Python, recognizes uv projects, and checks `packageManager` before lockfiles for npm, pnpm, Yarn and Bun. It also recognizes Cargo and Go projects. If several projects share one directory, set `runner` explicitly. The model sees the available runners in `project_tools`.

The resolved command goes through the same `shell` hooks, sandbox and approval rules as a typed command. Plan and review turns omit `run_task`. Click a command in the thread to see the exact invocation and its output. Odex caches runtime names and numeric versions in memory per working directory and execution environment. Calling `project_tools` refreshes the inventory.

### Thinking modes

A model's thinking modes are the *different* requests its effort levels make. Efforts that send the same thing are one mode, so a model with an on/off switch shows **Off / On**, a Qwen4 shows **Off / Low / High / Extra high**, and a thinking-only model shows nothing to choose. The composer's Thinking menu (`/thinking`, or `/reasoning`) lists them, with **Model default** to go back to `default_reasoning_effort`. **Settings → Models** shows each model's modes; the button in the **Thinking** column opens the editor for the three settings below.

Where the modes come from, first match wins:

1. `reasoning_effort_map` in `[models.<key>]`: you write what each effort sends.
2. `thinking` in `[models.<key>]`: one of the controls in the table below. It replaces the preset's map.
3. The preset's `reasoning_effort_map` or `thinking`.
4. For a model that reasons (preset or Doctor says so) and has none of the above: the `reasoning_effort` control.

| `thinking` | What is sent | Modes | For |
|---|---|---|---|
| `enable_thinking` | `chat_template_kwargs.enable_thinking` = `true` / `false` | Off / On | Qwen3 hybrids, GLM, Gemma, most chat templates with a thinking switch |
| `thinking` | `chat_template_kwargs.thinking` = `true` / `false` | Off / On | DeepSeek, Kimi |
| `reasoning_effort` | the `reasoning_effort` request field (`none`, `low`, `medium`, `high`), plus `enable_thinking` for servers that do not derive it | Off / Low / Medium / High | gpt-oss and any model behind a vLLM 0.30+ reasoning parser |
| `template_effort` | `chat_template_kwargs.reasoning_effort` | Off / Low / Medium / High | Templates that read the level themselves |
| `always` | nothing | none | Thinking-only models. Their reasoning is still shown. |
| `none` | nothing | none | Models that do not think |

```toml
# A fine-tune served under a name no preset matches
[models."gpu1:my-qwen-finetune"]
provider = "gpu1"
model = "my-qwen-finetune"
thinking = "enable_thinking"
default_reasoning_effort = "none"     # start new threads with thinking off

# Four modes, each with its own sampling
[models.q4]
provider = "gpu1"
model = "Qwen/Qwen4-35B-A3B"
[models.q4.reasoning_effort_map]
none  = { reasoning_effort = "none", chat_template_kwargs = { enable_thinking = false }, temperature = 0.7, top_p = 0.8 }
low   = { reasoning_effort = "low" }
high  = { reasoning_effort = "high" }
xhigh = { reasoning_effort = "xhigh" }
```

`reasoning_history = "all"` is the "Keep thinking between turns" switch: the model gets its own earlier thinking back (preserved or interleaved thinking). Qwen4, Kimi-K2 Thinking and MiniMax-M2 expect it; other models save context with the default.

The built-in **`qwen4`** preset (any served name containing `qwen4`) sets all of this for Qwen4: the four modes above, `high` as the default, `preserve_thinking`, vision, and the sampling the model card gives for thinking and non-thinking use. Serve it with `--tool-call-parser qwen4 --reasoning-parser qwen4` (vLLM 0.36 or later).

The built-in **`muse-glimmer-1_5`** preset recognizes Muse Glimmer 1.5 names with optional size or quantization suffixes and treats short aliases such as `muse-glimmer`, `local/Muse_Glimmer` and `MuseGlimmer` as 1.5. The older `Muse-Glimmer-30B` selects `muse-glimmer-1_0`, which sets reasoning strength in the system message. If your 1.0 server uses the short alias, pin that preset in the model settings. Thinking is always on for 1.5. Its modes are **Low / Medium / High / Extra high**, with `xhigh` as the default. Each mode sends its level as the `reasoning_effort` request field and as `chat_template_kwargs.reasoning_effort`. The template accepts only these four levels, so `none` and `minimal` send `low`. Serve it with `--tool-call-parser muse_glimmer --reasoning-parser muse_glimmer`.

In **Settings → Models & Endpoints → Presets**, type the exact served ID to inspect the matched rule and thinking levels. **Reload presets** rereads configuration, refreshes discovered models and reports invalid rules. A failed regex does not disable other valid rules. Fix any file-level TOML syntax error before reloading.

## `[roles]`

Maps each role to a model key. Every role falls back to `main`, and `main` falls back to the first discovered chat model.

| Role | Used for |
|---|---|
| `main` | The agent. The top-level `model` key sets it too. |
| `compactor` | Context summaries during compaction. `[context] compactor_model` overrides it. |
| `reviewer` | `/review` and automatic review of escalation requests. |
| `vision` | Describing screenshots and locating UI elements when `main` can't see images. |
| `utility` | Thread titles, commit messages, PR drafts, follow-up suggestions and memory proposals. |
| `embedding` | Reserved for embedding-based recall. Recall uses SQLite FTS5 (BM25) today. |

```toml
[roles]
main = "coder"
compactor = "gpu1:Qwen/Qwen3-30B-A3B-Instruct-2507"
utility = "gpu1:Qwen/Qwen3-30B-A3B-Instruct-2507"
vision = "vl"
```

Image and 3D generation are roles too in Settings, but they pick ComfyUI workflows rather than chat models; see [`[comfyui]`](#comfyui).

## `[comfyui]`

Image and 3D generation through a [ComfyUI](https://github.com/comfyanonymous/ComfyUI) server. With a URL and a workflow set, the agent gets `generate_image` and/or `generate_3d`. Each run queues the workflow on `/prompt`, waits for it on `/history`, and saves every file its output nodes wrote (`SaveImage`, `SaveGLB`, ...) into the workspace, by default as `generated/<first prompt words>.<ext>` (never overwriting). Writes follow the thread's permission mode like any file edit. Not offered in plan or review mode.

| Key | Type | Default | Description |
|---|---|---|---|
| `url` | string | none | Server URL, for example `http://127.0.0.1:8188`. Generation is off without it. |
| `api_key` | string | none | Plain API key for a server behind an authenticating proxy (nginx, Caddy, Cloudflare). Prefer the desktop's encrypted store (Settings → Models & Endpoints → ComfyUI → API key), which takes precedence, or `api_key_env`. |
| `api_key_env` | string | none | Environment variable holding the API key. |
| `api_key_header` | string | none | Header that carries the key. Unset: `Authorization: Bearer <key>` (a key that already starts with `Bearer `, `Basic ` or `Token ` is sent as it is). Set, for example to `X-API-Key`: the key as-is in that header. |
| `headers` | table | `{}` | Extra headers sent with every request, for example Cloudflare Access service-token headers. |
| `comfy_org_api_key` | string | none | Comfy.org API key for partner (API) nodes such as Ideogram, sent with each run as `extra_data.api_key_comfy_org` (ComfyUI's own page uses your sign-in instead, but a workflow queued over the API needs the key). Create one at [platform.comfy.org](https://platform.comfy.org/login). Prefer the desktop's encrypted store (Settings → Models & Endpoints → ComfyUI → Comfy.org API key) or `comfy_org_api_key_env`. |
| `comfy_org_api_key_env` | string | none | Environment variable holding the Comfy.org API key. |
| `image_workflow` | string | none | Workflow (file name without `.json`) behind `generate_image`. Settings → Models & Endpoints → Roles → Image generation. |
| `model3d_workflow` | string | none | Workflow behind `generate_3d`. |
| `workflows_dir` | path | `~/.odex/comfyui` | Folder of workflow files. "Import workflow" in Settings copies a file here after checking it. |
| `timeout_secs` | integer | `900` | Longest wait for one run. An interrupted turn removes the run from ComfyUI's queue. |

**Node packs.** When the server has the ComfyUI-Ideogram4 nodes (`Ideogram4PipelineLoader`, `Ideogram4Generate`) or the ComfyUI_RH_Pixal3D nodes (`RunningHubPixal3DModelLoader`, `RunningHubPixal3DImageTo3D`, `RunningHubPixal3DSaveGLB`), Odex builds their workflow itself and lists it first under "Ready on your ComfyUI": "Ideogram 4.0 (ComfyUI-Ideogram4 nodes)" for images (prompt, width and height from the agent) and "Pixal3D (ComfyUI_RH_Pixal3D nodes)" for 3D (the agent's image through Load Image, saved as GLB, with the loader's `attention_backend` set to `sdpa`, PyTorch's built-in attention, so no flash-attention build is needed, and `low_vram` on so it fits smaller GPUs). Every other setting is the node's own default from `/object_info` (for example Ideogram's default weights and sampler preset, Pixal3D's sparse-convolution backend); edit the saved workflow in `workflows_dir` to change them. Random seeds stay below 2^31, the limit some nodes (Pixal3D) have.

**Ideogram 4.** Ideogram 4 was trained on structured JSON captions, and its built-in safety filter refuses short or context-free prompts more often (a gray image reading "Image blocked by safety filter"; a bare "a scythe" is one). For any Ideogram 4 workflow (the ComfyUI-Ideogram4 nodes, the IdeogramV4 partner node, or the local template) the agent is asked to write a full JSON caption (`high_level_description`, `style_description`, `compositional_deconstruction`) that gives objects their everyday context, and a plain-text prompt is sent as `{"high_level_description": ...}`. When the result is the gray refusal image, nothing is saved and the agent is told to rewrite the prompt with more context.

**ComfyUI's templates.** The Image generation and 3D generation dropdowns also offer the templates of ComfyUI's own library ("Browse Templates", read from the server's `/templates/index.json`) that the server can run: the text-to-image ones for images and the image-to-3D ones for 3D, each checked against `/object_info` for every node type and every model file it uses. "Ready on your ComfyUI" lists the local ones (for example Ideogram v4 Int8 or Pixal3D & TRELLIS.2); "Comfy.org partners (credits)" lists the cloud ones, which appear once a Comfy.org API key is set. Picking a template converts it, adds its placeholders (for image-to-3D only `{{image}}`), saves it under its title and assigns it. Settings says how many are ready and, under "What the other templates need", which model files or nodes the others are missing. The check runs when the page opens (cached for 10 minutes; "Check again" refreshes it).

**Picking a workflow.** The dropdowns also list the workflows already imported and, under "Saved in ComfyUI", the ones saved on the server (`user/<user>/workflows`, read through ComfyUI's `/userdata` API). Picking a saved one converts it from ComfyUI's UI format to API format with the server's node definitions (`/object_info`), saves it in `workflows_dir` and assigns it. Only workflows saved on the server are listed (in ComfyUI: Workflow → Save, or Ctrl+S); tabs open in the browser live only there. Settings says when nothing is saved yet, or why the list couldn't be read (servers or proxies without `/userdata` are listed through `/v2/userdata`), and lists again when the window regains focus. "Import workflow" takes either an API export (Workflow → Export (API)) or a saved workflow file; the latter is converted the same way, so the server must be reachable. Conversion unpacks subgraphs the way ComfyUI does (nodes inside instance `98` become `98:24`), follows links through subgraph inputs and outputs, Reroute, Get/Set and bypassed nodes, leaves out muted and frontend-only nodes (notes, primitives), and keeps only what the workflow's Save nodes need, so previews and prompt helpers don't run. Legacy group nodes aren't converted: export those with Workflow → Export (API). The trash button next to an imported workflow moves its file to the Recycle Bin (Trash) and turns off the roles that used it.

**Placeholders.** Odex fills placeholders in the widgets the agent controls. When a workflow has none, importing adds them: `{{prompt}}` goes into the positive prompt (found by following a sampler's `positive` input, or a guider's `conditioning`, to its text encoder; else the only text encoder; else the only node with a `prompt` text input, as partner nodes like Ideogram have), and `{{image}}` into a lone Load Image node. The negative prompt and every other widget keep the values saved in ComfyUI. To choose other widgets, type the placeholders into them in ComfyUI before saving or exporting:

| Placeholder | Filled with |
|---|---|
| `{{prompt}}` | The agent's prompt. Required for image workflows. |
| `{{negative_prompt}}` | What to avoid (empty when not given). |
| `{{width}}`, `{{height}}` | Pixels, default 1024. A widget holding only the placeholder gets a number. |
| `{{seed}}` | The agent's seed, else random. Without this placeholder, every `seed` / `noise_seed` input gets a fresh random seed per run, like ComfyUI's "randomize". |
| `{{image}}` | A workspace image the agent passes as `image`; Odex uploads it with `/upload/image`. Put it in a Load Image node for image-to-3D. |

The tools' parameters follow the placeholders the workflow uses. `[models.<key>]` settings do not apply here.

```toml
[comfyui]
url = "http://127.0.0.1:8188"
image_workflow = "flux-dev"
model3d_workflow = "hunyuan3d-2"
```

A server behind a proxy that checks an API key answers `HTTP 401`; Settings shows "the server needs an API key" (none sent) or "the server rejected the API key" (wrong key or header). Every request carries the key: `/system_stats`, `/prompt`, `/history`, `/view`, `/upload/image`, `/queue` and `/interrupt`.

```toml
[comfyui]
url = "https://comfy.example.com"
api_key_env = "COMFYUI_API_KEY"
api_key_header = "X-API-Key"   # omit for Authorization: Bearer
```

## `[context]`

Some gateways also limit the number of chat messages. Tool calls and results can reach that limit while the token meter still shows free space. Odex reads `max_chat_messages` from `/v1/models` when available. If a gateway first reports its limit in a rejected request, Odex retries the same step once with a local summary of older exchanges. It keeps the current request and recent tool calls with their results. The shorter context takes effect after a successful response. The conversation remains visible in the thread.

Smart context engine settings, also editable in Settings → Context. Ratios are fractions: thresholds are fractions of the **budget**, which is `window − reserved output − margin` (D-013). Out-of-range values are clamped to the range shown.

| Key | Type | Default (range) | Description |
|---|---|---|---|
| `prune_at` | float | `0.70` (0.2–0.98) | Tier 1 (no LLM call): old tool outputs become one-line stubs, superseded file reads and old screenshots are dropped, duplicates are collapsed. |
| `compact_at` | float | `0.85` (≥ `prune_at`, ≤ 0.99) | Tier 2: the compactor summarizes older history into a structured handoff. |
| `keep_recent_ratio` | float | `0.20` (0.02–0.45) | Fraction of the window kept verbatim as recent turns when compacting. |
| `target_after_compact` | float | `0.50` (0.2–0.8) | Fraction of the window to aim for after compaction. |
| `reserve_output_ratio` | float | `0.25` (0.05–0.5) | Fraction of the window reserved for output, capped by the model's `max_output_tokens`. |
| `margin_ratio` | float | `0.03` (0–0.2) | Safety margin for token-estimate error. |
| `tool_output_max_tokens` | integer | `0` | Maximum tokens of a single tool output kept inline (head plus tail, with a `ref:` for the rest). `0` scales the cap to the window. |
| `stub_after_turns` | integer | `3` | Tool outputs older than this many turns are eligible for stubbing in Tier 1. |
| `max_images` | integer | `2` | Screenshots kept as images. Older ones become text stubs. |
| `mcp_tool_budget_ratio` | float | `0.15` (0.01–0.9) | When MCP tool schemas exceed this fraction of the window, they are loaded lazily through `search_tools` (see `[mcp] lazy_tools`). |
| `notes_max_bytes` | integer | `8192` | Cap on `.odex/NOTES.md` (the agent's working notes), which is pinned through compactions. |
| `memories_max_tokens` | integer | `1500` | Token budget for approved memories in the system prompt (the smaller of this and `memories.max_tokens` applies). |
| `compactor_model` | string | `compactor` role | Model key used for compaction. |

Tier 3 (emergency) needs no setting. It runs when the server returns a context-overflow 400 or an estimate turns out wrong: prune aggressively, compact, hard-trim the oldest unpinned items, then retry. Your newest message is never dropped.

```toml
[context]
compact_at = 0.80
keep_recent_ratio = 0.25
compactor_model = "gpu1:Qwen/Qwen3-30B-A3B-Instruct-2507"
```

## `[sandbox]`

User config only; projects can't set it.

| Key | Type | Default | Description |
|---|---|---|---|
| `windows_backend` | `"restricted-token"` \| `"appcontainer"` \| `"none"` | `"appcontainer"` | Windows sandbox for commands in `auto` and `read-only` mode (D-017). `restricted-token` uses a write-restricted, Low-integrity token in a Job Object. It can read your toolchains but **does not isolate the network**, so commands that look like network access ask first. `appcontainer` isolates the network but can't read toolchains under your profile. `none` disables sandboxing, so every command needs approval. Linux uses bubblewrap (`bwrap`); where it is missing or user namespaces are switched off, it uses Landlock with a seccomp network filter instead (Linux 6.2 or newer; inside it only the workspace and `$TMPDIR` are writable, not `/tmp`). macOS uses `sandbox-exec`. Settings → Permissions shows which one is in use. When no backend is available, commands need approval; they never run unsandboxed silently. |
| `network_access` | bool | `false` | Allow network inside the workspace-write sandbox. |
| `writable_roots` | array of paths | `[]` | Extra directories writable in workspace-write mode, besides the thread's cwd, worktree and temp dir. |

```toml
[sandbox]
writable_roots = ["C:\\Users\\me\\.cargo\\registry"]
```

## `[mcp_servers.<name>]`

MCP servers, also editable in Settings → MCP. Servers start in parallel. A failing server shows a warning and never blocks a thread. Tools are exposed to the model as `mcp__<server>__<tool>` (sanitized to 64 characters).

| Key | Type | Default | Description |
|---|---|---|---|
| `command` | string | none | stdio transport: the executable (`npx`, `uvx`, `node`, a path…). On Windows, `.cmd` shims are resolved. |
| `args` | array of strings | `[]` | Arguments. |
| `env` | table of strings | `{}` | Extra environment variables. |
| `cwd` | path | the engine's cwd | Working directory. |
| `url` | string | none | Streamable HTTP transport endpoint. Set either `command` or `url`. |
| `bearer_token` | string | none | Static bearer token for HTTP servers. |
| `bearer_token_env_var` | string | none | Environment variable holding the bearer token. |
| `headers` | table of strings | `{}` | Extra HTTP headers. |
| `oauth` | bool | `false` | Use OAuth (sign in from Settings → MCP). Tokens are stored in `~/.odex/mcp_tokens.json`. |
| `startup_timeout_ms` | integer | `30000` | Initialize timeout. |
| `tool_timeout_ms` | integer | `120000` | Per-call timeout. |
| `enabled` | bool | `true` | Disabled servers aren't started. |
| `enabled_tools` | array of strings | all | Allow-list of tool names. |
| `disabled_tools` | array of strings | `[]` | Tools to hide. |
| `auto_approve_tools` | array of strings | `[]` | Tools that never ask for approval. "Don't ask again" in an approval card adds to this list. |
| `purpose` | string | recognized servers have one | What the server is for, in a few words. The agent is told to use the server's tools for that kind of task only. |
| `keywords` | array of strings | recognized servers have some | Words that mark a message as being about the server's job. Matched as whole words, without regard to case. The server's name always counts. |
| `project_files` | array of strings | recognized servers have some | File or folder names, with `*` wildcards, that mark a project folder as being about the server's job (`*.rbxl`, `default.project.json`). Checked in the thread's working folder, not in subfolders. |
| `activation` | `"auto"` \| `"always"` \| `"on_demand"` | `"auto"` | When the server's tools are offered. `always`: in every thread. `on_demand`: only in threads whose task matches (see below). `auto`: `on_demand` when the server has a purpose, keywords or project files, otherwise `always`. |
| `access` | `"full"` \| `"read_only"` | `"full"` | Read-only connectors offer enabled tools only when `readOnlyHint` is true and `destructiveHint` is absent or false. Use `enabled_tools` to narrow that list. In Auto and Read Only modes, tools require approval unless you approved them for the session or via `auto_approve_tools`. |

### Servers that load on demand

A model that sees forty Roblox Studio tools in every request reaches for them in tasks that have nothing to do with Roblox. A server with a scope (`purpose`, `keywords`, `project_files`) is therefore offered **on demand**: its tools and its instructions stay out of a thread until one of these happens.

- A message you send mentions one of the keywords or the server's name ("decompile this function", "in my Roblox game").
- You attach one of the server's resources with `@`.
- The thread's working folder contains one of the `project_files`.
- The agent decides the task is about the server's purpose and loads it with `search_tools("<server name>")`. The system prompt lists each scoped server with its purpose and whether it is loaded.

Once loaded, the server stays loaded for that thread (and for its subagents), and a note in the thread says why it was loaded. Other threads are not affected. Changing a scope never restarts the server.

Odex recognizes these single-purpose servers by their name, command or arguments and scopes them without any configuration: Roblox Studio, IDA Pro, Ghidra, Binary Ninja, Blender, Unity, Unreal Engine, Godot and Figma. Set `activation = "always"` to offer one of them everywhere, or set your own `purpose` and `keywords` to replace the built-in ones.

```toml
[mcp_servers.github]
command = "npx"
args = ["-y", "@modelcontextprotocol/server-github"]
env = { GITHUB_PERSONAL_ACCESS_TOKEN = "..." }
disabled_tools = ["delete_repository"]

[mcp_servers.search]
url = "https://mcp.example.com/mcp"
oauth = true
auto_approve_tools = ["web_search"]

# recognized: loads only for Roblox work, nothing to configure
[mcp_servers.roblox-studio]
command = "cmd.exe"
args = ["/c", '%LOCALAPPDATA%\Roblox\mcp.bat']

# your own scope for a server Odex does not know
[mcp_servers.billing-db]
command = "billing-mcp"
purpose = "Looking up customers and invoices in the billing database"
keywords = ["invoice", "billing", "customer account"]
```

## `[mcp]`

| Key | Type | Default | Description |
|---|---|---|---|
| `lazy_tools` | `"auto"` \| `"always"` \| `"never"` | `"auto"` | `auto` switches to lazy tool loading when the MCP schemas a thread can see exceed `context.mcp_tool_budget_ratio` of the window. The model then sees a `search_tools(query)` tool instead of every schema. This is about size; whether a server belongs in a thread at all is its [`activation`](#servers-that-load-on-demand). |

## `[hooks]`

Command hooks, one array of tables per event: `session_start`, `user_prompt_submit`, `pre_tool_use`, `post_tool_use`, `stop`, `notification`. Hooks come from the user config, trusted projects and plugins. **No hook runs until you approve it in the trust review** (Settings → Hooks). The approval records a hash of the command, the matcher and any script file the command refers to, so editing the hook or its script requires a new review.

| Key | Type | Default | Description |
|---|---|---|---|
| `command` | string | required | Shell command. It receives the event as JSON on stdin, with `"hook_event"` set to the event name. |
| `matcher` | string (regex) | all tools | Tool-name filter, for `pre_tool_use` and `post_tool_use` only. |
| `timeout_ms` | integer | `60000` | A timed-out hook is reported as an error and doesn't block. |
| `name` | string | none | Label shown in the UI. |

How the engine reads the result:

- Exit code **2** blocks the action. stderr (or stdout) is the reason.
- Exit code **0** with JSON on stdout, `{"decision": "block" | "allow", "reason": "...", "modified_input": {...}, "additional_context": "..."}`, can block the action, rewrite the tool input, or add context. Any other non-empty stdout is added as context.
- Any other exit code, a timeout or a spawn failure is reported and doesn't block.
- A `stop` hook that blocks makes the agent continue, at most 3 times in a row (D-030).

```toml
[[hooks.pre_tool_use]]
name = "no force push"
matcher = "^(shell|exec_command)$"
command = "node C:/tools/odex-hooks/deny-force-push.js"
timeout_ms = 5000

[[hooks.stop]]
command = "pwsh -File C:/tools/odex-hooks/run-lint.ps1"
```

## `[computer_use]`

Enable this in Settings → Computer Use. It defaults to off. Windows uses the built-in backend. Experimental macOS and Linux X11 support uses an optional Python 3 environment. See the [desktop setup notes](development.md#computer-use).

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | Expose the computer-use tools (`screenshot`, `ui_tree`, `ui_action`, `mouse`, `keyboard`, `window`, `clipboard`, `wait`). |
| `odive_full_access` | bool | `true` | Start new Odive tasks in Act with Full access. This setting leaves coding chat permissions unchanged. |
| `allowed_apps` | array of strings | `[]` | Executables the agent may act on, for example `notepad.exe` or `Code.exe`. With Full access, Odive can control all eligible apps when this list is empty. Adding entries limits Odive to those apps. |
| `require_approval` | bool | `true` | Ask before each action unless the chat has Full access. |
| `kill_switch` | string | `"Ctrl+Alt+Escape"` | Global hotkey that stops all computer and browser actions. The desktop app registers it (Settings → Computer Use). |
| `prefer_background` | bool | `true` | Prefer non-intrusive UI Automation patterns and background capture over real mouse and keyboard input. |

Password fields, UAC and credential prompts are never touched, whatever these settings say.

### Odive

Open **Odive** from the local desktop sidebar, command palette or tray. **Ctrl+Shift+Space** brings the floating panel to the front. Change or clear this shortcut in **Settings → Computer Use**. The desktop stores it as `odiveHotkey` in `desktop.json`.

Odive uses the user-level computer use settings. Enabling computer use from the panel enables it across Odex. New Odive tasks start in **Act** with **Full access**. Odive can inspect windows, focus or restore them, click and type without app or action approval prompts. The kill switch and any configured app limits still apply.

Choose **Guide** for view-only help. It can list open windows, inspect a window’s accessible controls, capture it and highlight a location. To start new tasks in Guide and use the usual approval settings when you switch to Act, turn off **Settings → Computer use → Full access for Odive**. A session approval to inspect an app does not authorize input. Both modes leave out the shell, file tools, clipboard and MCP servers.

The model name beside the microphone shows which model handles Odive requests. Click it or press **Ctrl+Shift+M** between turns to switch models. During Live voice, the name appears in the title bar. Mute first to switch. Your choice applies to this task and future Odive tasks. The desktop saves the model key as `odiveModel` in `desktop.json`. Choose **Use Odex default** to follow the [main model](#roles) again. This choice leaves coding chats and local speech recognition unchanged.

Choose a model with **Tools** to control apps. For screenshots, choose one with **Vision** or assign a [vision model](#roles). Open **Models & endpoints** from the picker to connect another model. If a selected model disappears, choose a replacement before continuing.

Odive captures individual windows on request. The camera lets you preview and remove a snapshot before sending it. On Windows, choose [Live voice or dictation](#windows-dictation). Conversations and captured previews are kept in Odex chat history.

Send an update to interrupt a pending reply or approval. Use **Stop** or press **Esc** twice in the panel to interrupt just this task. An action already sent to another app may finish. The global kill switch stops computer use across Odex until you release it.

## `[browser]`

Each chat has its own browser tabs, history, cookies and site data. On the new-chat screen, each project has a separate browser, and **No project** has its own. Starting a chat opens a fresh browser. Switch back to a project or chat to return to its tabs while Odex is running. **Settings → Browser** clears history and site data only for the current browser.

Earlier versions used a shared browser profile. Odex leaves that profile on disk and starts the separate browsers without importing its sign-ins or history.

In **Full access**, Odex skips site approvals and saves downloads from active agent tabs under `Downloads/Odex` without opening them. Tabs you opened yourself still use the download dialog. Switching back to **Auto** restores prompts for sites you have not approved. Visits in Full access do not add sites to your allowlist. Blocked sites, disabled tools and the emergency stop still apply.

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `true` | Expose the `browser_*` tools. |
| `allowed_sites` | array of host globs | `[]` | Sites the agent may use without asking, for example `localhost`, `*.example.com`. |
| `blocked_sites` | array of host globs | `[]` | Sites the agent may never open. |
| `developer_mode` | bool | `false` | Enable `browser_eval` and page-level CDP commands. Use the browser tab tools to manage tabs within this chat. |
| `cdp_url` | string | none | CDP endpoint for headless `exec` runs, for example `http://127.0.0.1:9222`. The endpoint must support a separate Chromium browser context for each chat. Without it, `exec` launches headless Edge or Chrome. |

## `[memories]`

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | Inject approved memories into the system prompt. Memories are opt-in and stored locally in `~/.odex/memories/`. |
| `generate` | bool | same as `enabled` | Have the `utility` model propose memories when a thread ends. Proposals wait for approval in Settings → Memories. |
| `max_tokens` | integer | `1500` | Token cap for memories in the prompt. The smaller of this and `context.memories_max_tokens` applies. |

## Windows dictation

**Live voice** in Odive listens until you mute it or stop the task. Start with an empty draft and choose Guide or Act before turning it on. Captions update as you speak. After about 0.85 seconds of quiet, Odive automatically sends the confirmed text to your configured model as soon as it is ready. Speaking again while the task runs steers the same turn. A continuous phrase is limited to one minute.

**Mute** or **Esc** discards pending speech while leaving the current task running. **Stop** ends listening and interrupts the task. You can also say “Stop” as a separate phrase. Use the button for an immediate interruption. Speech can be misheard, and nearby voices may be picked up. Keep the mic muted when discussing sensitive information.

For an **editable draft**, select the regular microphone in Odive or beside Send in a chat. You’ll see captions as you speak. Select the check mark to insert the final transcript, or press Esc to discard. This mode stops recording at one minute and leaves sending to you.

The Windows x64 installer includes [NVIDIA Nemotron 3.5 ASR Streaming 0.6B](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b) and [NeMo-Speech.cpp](https://github.com/NVIDIA/NeMo-Speech.cpp). Recognition works offline. The audio stays in memory on this PC. Live voice sends the recognized text to your configured chat model, which may be hosted elsewhere.

Open **Settings → Computer use → Voice input** to change recognition for both Odive and chat dictation.

- **Spoken language** defaults to **Detect automatically**. Pick a language for short commands or a regional accent. The list covers 32 supported language and region combinations, including English, German, Spanish, French, Arabic, Mandarin, Korean, Japanese and Hindi. Start the microphone again to apply a change.
- **Use GPU for voice** defaults to on. Live captions use Vulkan when available, with automatic CPU fallback. The indicator beside **Auto-send on pause** shows the caption device. Short recordings use a separate full-phrase CPU pass with the same model. Turn off GPU use to keep recognition on the CPU. The app releases idle speech workers after 30 seconds.

Captions can change as more audio arrives. In live English greetings, Odive uses the product spelling for close pronunciations of “Odex”. Use the editable microphone mode for names that need review.

## `[notifications]`

Open **Settings → General** to choose when Odex alerts you. Windows defaults to **Always** for new profiles. You can choose **When in background** or **Never** and control approval alerts separately. Select **Send test notification** on Windows to check delivery. Click a task alert to open its conversation.

Odex announces completed replies, questions, proposed plans, and failed tasks. Interrupted turns and individual subagent completions stay quiet. The desktop saves preferences in `~/.odex/desktop.json`. A setting under `[notifications]` overrides the matching preference, and the control in Settings shows which key set it.

| Key | Type | Description |
|---|---|---|
| `turn_complete` | bool | `false` disables completion alerts. `true` enables background alerts and keeps **Always** if selected. |
| `approval_needed` | bool | Whether to notify when a thread waits for an approval. |
| `keep_awake` | bool | Whether to keep the computer awake while threads run. |

## `[automatic_review]`

| Key | Type | Default | Description |
|---|---|---|---|
| `enabled` | bool | `false` | The `reviewer` model judges each escalation request (sandbox escape, network, writes outside the workspace) against your goal and a risk rubric. It allows, denies or asks you. `/approve` overrides one denial. |
| `rubric` | string | none | Extra rubric text appended to the reviewer prompt. |

## `[git]`

Settings → Git edits this table.

| Key | Type | Default | Description |
|---|---|---|---|
| `branch_prefix` | string | `"odex/"` | Prefix of the branch created for each worktree thread (`<prefix><thread-name>-<id>`). `""` means no prefix. Characters that are not valid in a ref name become `-`. |
| `allow_force_push` | bool | `false` | Offer "Force with lease" in the push dialog. While it is off, `git/push` refuses `--force-with-lease`. Only the user config counts: a project's `.odex/config.toml` cannot turn it on. |
| `commit_prompt` | string | none | Extra instructions appended to the `utility` model's prompt when it writes a commit message. |
| `pr_prompt` | string | none | Extra instructions appended to the prompt that drafts a pull request title and description. |
| `pr_poll_secs` | integer | `300` | Seconds between background checks of open pull requests that belong to recent threads (touched in the last 14 days), so their badges follow merges and check results. At most 20 pull requests per round, the ones checked longest ago first; a round costs up to three GitHub requests per pull request. Values below 60 count as 60; `0` turns the checks off. Only the user config counts. |

```toml
review_instructions = "Flag SQL built with string formatting. New endpoints need tests."

[git]
branch_prefix = "me/"
allow_force_push = true
commit_prompt = "Use Conventional Commits (feat:, fix:, chore:)."
pr_prompt = "Add a Risks section."
```

**GitHub access.** Pull requests (create, view, inbox, reviews, check logs) use the GitHub CLI (`gh`) when it is installed, otherwise the REST API. The token is, in order: the one saved in Settings → Git (stored encrypted as the `github:token` secret, see [Secrets](#secrets); `gh` is run with it as `GH_TOKEN`), then `GITHUB_TOKEN`, then `GH_TOKEN`. The repository is taken from the `origin` remote; GitHub Enterprise hosts use `https://<host>/api/v3`. `ODEX_GITHUB_API` (environment) overrides the REST base URL and always selects the REST API, for proxies and tests.

## `[worktrees]`

Retention of thread worktrees (Settings → Worktrees edits this table; `worktrees_dir` above sets where they live).

| Key | Type | Default | Description |
|---|---|---|---|
| `keep` | integer | `15` | Worktrees to keep on disk. When there are more (counting active and archived threads), the oldest worktrees of **archived** threads are removed, least recently updated first. Worktrees of active threads are never removed automatically. |
| `auto_cleanup` | bool | `true` | Apply `keep` automatically after a thread is archived and after a worktree is created. When off, Settings → Worktrees → "Clean up now" (`worktree/prune`) applies it on demand. |

Before a worktree is removed (by retention, by archiving with "remove worktree", or from Settings), its full working tree, including uncommitted and untracked files, is saved under the hidden ref `refs/odex/archived/<thread-id>`; a worktree whose snapshot fails is kept. The thread keeps its branch and worktree info, so **unarchiving the thread re-creates the worktree** from its branch and restores the snapshot. If that is impossible (the branch is gone), the thread continues in the local checkout.

```toml
[worktrees]
keep = 30
auto_cleanup = true
```

## `[skills]`

Skills live in `~/.odex/skills/<name>/SKILL.md` and in a trusted project's `.odex/skills/`. Only the front-matter `name` and `description` go into the prompt; the body loads when the skill is used.

| Key | Type | Default | Description |
|---|---|---|---|
| `disabled` | array of strings | `[]` | Skill names that stay out of the prompt. |

## `[features]`

| Key | Type | Default | Description |
|---|---|---|---|
| `follow_up_suggestions` | bool | `true` | Suggest follow-up prompts after a turn (`utility` model). |
| `auto_title` | bool | `true` | Name new threads automatically (`utility` model). |
| `undo_snapshots` | bool | `true` | Snapshot the working tree as a hidden git ref after each turn, so a thread can be rolled back. |

## `[profiles.<name>]`

A profile overrides a subset of settings. Select it with `profile = "<name>"` or `odex-engine --profile <name>`. These keys are allowed:

`model`, `permission_mode`, `approval_policy`, `sandbox_mode`, `reasoning_effort`, `system_prompt`, `custom_instructions`, `[profiles.<name>.roles]` and `[profiles.<name>.context]`.

```toml
profile = "laptop"

[profiles.laptop]
model = "gpu1:Qwen/Qwen3-30B-A3B-Instruct-2507"
reasoning_effort = "none"
[profiles.laptop.context]
compact_at = 0.75

[profiles.careful]
permission_mode = "read-only"
[profiles.careful.roles]
reviewer = "thinker"
```

## `[projects."<path>"]`

Per-folder trust, written by the app when you answer the trust prompt.

| Key | Type | Description |
|---|---|---|
| `trust_level` | `"trusted"` \| `"untrusted"` | Trust for this folder and its subfolders. The longest matching path wins. Paths compare case-insensitively on Windows. |

```toml
[projects.'C:\code\my-app']
trust_level = "trusted"
```

Use a TOML literal string (single quotes) for Windows paths so you don't have to escape the backslashes.

---

## Secrets

Prefer one of these to `api_key` in plain text:

1. **The desktop app's encrypted store.** Keys you enter in Settings → Models & Endpoints, and the GitHub token for PRs, are encrypted by the operating system (DPAPI on Windows, the Keychain on macOS, libsecret on Linux) and saved in `~/.odex/secrets.json`. When the engine starts, the desktop decrypts them and hands them over before the endpoints are first probed (a client that talks to `odex-engine app-server` passes them in the `initialize` request, and the engine probes its endpoints again if that changes a key); a key saved later is pushed to the running engine with `secrets/set`, so it applies without a restart. The engine keeps them in memory only and never writes them to disk or logs. A stored key (`provider:<id>:api_key`) takes precedence over `api_key` and `api_key_env`. On Linux without a keyring, the app refuses to store keys in plain text; use `api_key_env` instead.
2. **`api_key_env`.** The engine reads the variable when it loads the config. This is the right choice for `odex-engine exec`, CI and the smoke suite.

The engine and desktop protect `~/.odex/mcp_tokens.json` with Windows DPAPI or a key stored in macOS Keychain or Linux Secret Service. Linux requires `secret-tool` and an unlocked keyring. Legacy plaintext migrates on access when protection is available. If storage is unavailable, new credentials cannot be saved and the previous file is preserved.

## Other project files

Inside a trusted project's `.odex/` directory:

| File | Purpose |
|---|---|
| `.odex/config.toml` | Project config layer (see [restrictions](#layering-profiles-and-trust)). |
| `.odex/actions.toml` | Run buttons: `[[action]]` with `id`, `name`, `command`, optional `commands = { windows = "...", macos = "...", linux = "..." }` (the entry for the current OS replaces `command`), `cwd`, `icon` (`play`, `test`, `lint`, `build`, `server`) and `openUrl` (opened in the in-app browser once the action is running). Actions run in the integrated terminal with the thread's environment variables. |
| `.odex/environments.toml` | Environments: `[[environment]]` with `id`, `name`, `setup_script` (the default), per-OS `setup_scripts = { windows = "...", macos = "...", linux = "..." }` (the entry for the current OS replaces `setup_script`) and `env`. See [Environments](#environments). |
| `.odex/skills/<name>/SKILL.md` | Project skills. |
| `.odex/NOTES.md` | The agent's working notes. Pinned through compactions, capped by `context.notes_max_bytes`. |
| `AGENTS.md` / `AGENTS.override.md` | Project instructions, discovered from the project root down to the cwd. An override file replaces the `AGENTS.md` in the same directory. Deeper files take precedence. `/init` generates one. |

```toml
# .odex/actions.toml
[[action]]
id = "dev"
name = "Dev server"
command = "npm run dev"
icon = "server"
openUrl = "http://localhost:5173"

[[action]]
id = "test"
name = "Tests"
command = "cargo test"
cwd = "engine"
icon = "test"
```

```toml
# .odex/environments.toml
[[environment]]
id = "default"
name = "Install deps"
setup_script = "npm ci"
setup_scripts = { windows = "npm.cmd ci --no-audit" }
env = { NODE_ENV = "development" }
```

### Environments

**Which environment a thread uses.** `thread/start` takes an optional `environmentId`: an id from the project's `environments.toml` selects it (an unknown id is an error), and `""` means no environment. Without one, the thread uses the project's default environment (set in Edit project → Environments or Settings → Local environments; the default lives in the app's project list, not in the repository), and when no default is set, the **first** environment in the file. The first-environment fallback keeps a repository's committed `environments.toml` working in a fresh clone where nobody chose a default. The choice is stored on the thread (`Thread.environmentId`); "Move to worktree…" also offers a choice.

**Setup script.** When a worktree is created for a thread (worktree mode, fork to worktree, or "Move to worktree…"), the environment's setup script for the current OS runs in the worktree in the background, without the sandbox, in the agent's `default_shell` (PowerShell on Windows unless configured otherwise), for at most 30 minutes. Its output goes to `~/.odex/logs/setup-<thread-id>.log`. The worktree's `setupStatus` is `running`, then `ok` or `failed (exit N): <last output>`; the thread header, the Git panel and Settings → Worktrees show it, with "Rerun setup" (`worktree/setup`) and the log. An agent turn started meanwhile waits for the script to finish. Besides the environment's variables, the script gets `ODEX_WORKTREE_PATH` (the new worktree), `ODEX_SOURCE_TREE_PATH` (the main checkout, e.g. to copy `.env` files) and `ODEX_ENVIRONMENT` (the environment id).

**Variables.** `env` applies to the setup script, every command the agent runs (`shell`, `exec_command`), `!cmd` commands, and the integrated terminals and project actions opened for the thread. Odex's own variables (`ODEX`, `GIT_TERMINAL_PROMPT`, `PAGER`, …) win over them.

Projects edited in the app keep both the default and the per-OS scripts; a client that sends an environment without `setupScripts` keeps the per-OS scripts already in the file (likewise `commands` of actions).

### Desktop preferences for projects

These live in `~/.odex/desktop.json` (not in the repository):

| Setting | Where | Description |
|---|---|---|
| `editor` | Settings → General → "Open files in" | Command for "Open in editor". `{file}` and `{line}` (and `{col}`) are replaced inside each word, so `vim +{line} {file}` or `"C:\Program Files\Sublime Text\subl.exe" {file}:{line}` work with paths that contain spaces; each argument is quoted for `cmd.exe` on Windows and passed as-is elsewhere. Without `{file}`, `code`/`cursor`/`windsurf`/`codium` get `-g file:line` and other editors get the file appended. `system` opens the file with its default app. |
| `projectEditors` | Edit project → General → "Open files with" | Per-project editor command (same format), keyed by project id. It applies to files under the project's folders and under worktrees of its threads. |
| `openDevServerUrls` | Settings → General | Default on. When an agent's `exec_command` process or a project action's terminal prints a local URL with a port (`http://localhost:5173`, `127.0.0.1`, `0.0.0.0`, `[::1]`), it opens once per port in the in-app browser panel. Actions with an `openUrl` open that URL instead. |
