# Building and running Odex

[Back to the README](../README.md) · [Desktop](#desktop) · [CLI](#cli) · [Tests](#tests) · [Packaging](#packaging)

The [Tauri shell](../desktop/src-tauri) embeds the Rust engine and displays the React interface in the operating system’s webview. A desktop build includes the engine. Build the standalone CLI separately if you want to run tasks from a terminal or CI.

## Desktop

Install [stable Rust](https://rustup.rs) and Node.js 22.13 or later. The repository selects the stable Rust channel. Run `rustup update stable` to update an existing toolchain. CI uses Node.js 24. The packaged desktop app runs without Node.js.

- On Windows, use the MSVC Rust toolchain and the Visual Studio C++ build tools. The app uses WebView2.
- On Linux, install the webview and tray libraries. The Debian and Ubuntu package names are `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev` and `libxdo-dev`. CI also installs `bubblewrap` for the sandbox.

Run each command block from the repository root unless noted otherwise. These commands install the UI dependencies and launch a development window with live updates.

```sh
cd desktop
npm ci
npm run dev
```

Once dependencies are installed, `npm run build` in `desktop/` produces an optimized executable at `engine/target/release/odex` (`odex.exe` on Windows). The desktop app and CLI share [configuration](config.md) in `~/.odex/config.toml`. On first launch, the app can discover a server on `localhost:8000`.

## CLI

```sh
cd engine
cargo build --locked --release -p odex-engine
./target/release/odex-engine --base-url http://localhost:8000/v1 doctor
```

The next examples assume `odex-engine` is on your `PATH` and you have [configured an endpoint](vllm-setup.md#quick-start).

```sh
odex-engine exec "Explain how checkout calculates shipping" -C ./bookshop --permission-mode read-only
odex-engine exec "Plan a regression test for the shipping threshold" --plan
odex-engine exec - < task.md
odex-engine exec "List the failing tests" -m local:Qwen3-Coder --effort none --json
```

`exec` prints the final message and exits with status 0 when the turn completes. Use `-` to read the task from standard input.

| Option | Effect |
| --- | --- |
| `-C, --cwd <dir>` | Run in this directory. Defaults to the current directory. |
| `-m, --model <key>` | Choose a configured model key, `provider:model` or served model ID. |
| `--permission-mode <mode>` | Choose `read-only`, `auto` (default) or `full-access`. |
| `--effort <level>` | Choose `none`, `minimal`, `low`, `medium`, `high` or `xhigh`. |
| `--auto-approve` | Approve every approval request. The CLI denies them by default. |
| `--plan` | Explore read-only and return a plan. |
| `--json` | Print each event as a JSON line on standard output. |
| `--resume <thread-id>` | Continue a previous thread. |
| `--output-last-message <file>` | Save a copy of the final message. |
| `--timeout <secs>` | Stop the run after this many seconds. Defaults to 3600. |

Use `--home` or `ODEX_HOME` to change the configuration directory, `--profile` to select a named profile and `--base-url` or `ODEX_BASE_URL` to set a fallback endpoint when no providers are configured. Logs go to standard error. Set `ODEX_LOG=debug` for more detail.

### Other commands

- [`doctor`](vllm-setup.md#doctor) checks the configured endpoints. Use `--model <key>` to test one model, `--quick` to skip prefix-cache timing or `--json` for machine-readable output.
- `app-server` reads and writes newline-delimited JSON-RPC 2.0 on standard input and output. Use `--no-scheduler` to disable automations.
- `generate-ts` writes the TypeScript bindings. Run `npm run gen:types` from `desktop/` after changing the [protocol](../engine/protocol).

## Repository layout

| Path | What lives there |
| --- | --- |
| [`engine/core`](../engine/core) | Threads, turns, approvals, Swarm coordination, storage and conversation history |
| [`engine/llm`](../engine/llm) and [`engine/context`](../engine/context) | Streaming, tool call parsing, model discovery, token budgets, compaction and recall |
| [`engine/config`](../engine/config) and [`presets/models.toml`](../presets/models.toml) | Profiles, project settings, model presets and server flags |
| [`engine`](../engine) | The Rust workspace, including tools, Git, search, sandboxing, MCP, browser and computer use, automations and memories |
| [`desktop/src-tauri`](../desktop/src-tauri) | Window management, terminals, browser, secrets and updates |
| [`desktop/renderer`](../desktop/renderer) and [`desktop/shared-types`](../desktop/shared-types) | React UI, TypeScript bridge and generated types |
| [`desktop/e2e`](../desktop/e2e) and [`engine/mock-vllm`](../engine/mock-vllm) | Desktop test scenarios and the mock server they use |

## Tests

Run the Rust checks from the engine workspace.

```sh
cd engine
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

To run the Windows desktop tests, build the mock server and the desktop app first. Playwright drives the app through WebView2 with temporary profiles and repositories.

```sh
cd engine
cargo build -p odex-mock-vllm -p odex-engine
cargo test -p odex-desktop
cd ../desktop
npm ci
npm run typecheck
npm run lint
npm run build:debug
npm run test:e2e
```

For Swarm and goal tests, run `npm run test:e2e -- swarm.spec.ts long-work.spec.ts` in `desktop/`. The optional real-model suite in `engine/core/tests/real_vllm.rs` requires `ODEX_E2E_BASE_URL`. The Notepad harness requires an interactive Windows desktop.

On Windows, `npm run test:e2e -- dictation.spec.ts` tests silence, draft editing, live voice, steering and mute with simulated audio. Set `ODEX_SPEECH_TEST_WAV` to a local copy of the [JFK test recording](https://github.com/NVIDIA/NeMo-Speech.cpp/blob/v0.3.1/test_files/asr/wav/test/jfk.wav) to exercise streaming and measure latency. The tests use a virtual audio stream and a local mock chat endpoint.

Set `ODEX_SPEECH_SAMPLES` to a fixture directory for additional speech tests. Supply mono 16 kHz signed 16-bit PCM WAVs. The greeting test plays `clips/David-Hello Odex.wav`, `clips/David-Hi.wav`, `clips/David-Bye.wav` and `clips/David-Hello Rex.wav` through the WebView. The multilingual test uses the first training recording from each [MINDS-14](https://huggingface.co/datasets/PolyAI/minds14) subset in `langs/{fr-FR,es-ES,de-DE,zh-CN,ko-KR}.wav`. It checks automatic and explicit recognition and verifies the CPU-only setting.

## Computer use

Windows uses the built-in backend. For the experimental macOS and Linux X11 adapters, install PyWinCtl, PyAutoGUI, Pyperclip, MSS and Pillow 12.1 or newer in a trusted Python 3 environment. Set `ODEX_DESKTOP_PYTHON` to the absolute interpreter path if needed. Python runs in isolated mode, so use a virtual environment or system packages.

- On Linux, use X11 with an accessibility bus, `pyatspi`, Python Xlib and a clipboard provider such as `xclip`. Give the environment access to the distribution’s AT-SPI packages. Wayland sessions are unsupported.
- On macOS, install PyObjC with ApplicationServices and Quartz. Grant the desktop process Accessibility and Screen Recording permissions.

Check availability under **Settings → Computer Use**. Review the app allowlist, keep approvals on during testing and leave the target window visible.

## Packaging

Run the command for your platform in `desktop/` after `npm ci`. Each command builds the UI and packages the executable using [Tauri’s bundle settings](../desktop/src-tauri/tauri.conf.json).

| Platform | Command | Output under `engine/target/release/bundle/` |
| --- | --- | --- |
| Windows | `npm run dist:win` | `nsis/` |
| macOS | `npm run dist:mac` | `dmg/` and `macos/` |
| Linux | `npm run dist:linux` | `appimage/` and `deb/` |

Windows Tauri builds run [prepare-speech.mjs](../desktop/scripts/prepare-speech.mjs) before starting the UI. The first build downloads the pinned x64 Vulkan and CPU archives of [NeMo-Speech.cpp v0.3.1](https://github.com/NVIDIA/NeMo-Speech.cpp/releases/tag/v0.3.1) and NVIDIA’s multilingual [Nemotron 3.5 ASR Streaming Q8_0](https://huggingface.co/nvidia/nemotron-3.5-asr-streaming-0.6b) model (about 773 MB combined). The script checks SHA-256 hashes, caches downloads in `desktop/out/nemo/` and compiles [the private speech worker](../desktop/scripts/speech-worker.cpp) using the Visual Studio x64 C++ build tools. Both runtimes use a single copy of the weights. The installer places them and their licenses under `speech/` beside `odex.exe`. Keep this folder with the executable when testing an unpacked build.

Pushing a `v*` tag triggers [CI installer builds](../.github/workflows/ci.yml) and creates a draft GitHub release if the tag has no release yet.

### Windows signing

Local builds are unsigned by default. To require signing, set `ODEX_REQUIRE_SIGNING=1`, `ODEX_WINDOWS_CERT_THUMBPRINT` to the installed certificate’s 40-digit hexadecimal thumbprint, and `ODEX_WINDOWS_TIMESTAMP_URL` to the issuer’s RFC 3161 endpoint. The build checks Authenticode validity, the signer thumbprint and timestamp on the executable and installer. Keep private keys outside the repository. See [Tauri’s Windows signing guide](https://v2.tauri.app/distribute/sign/windows/).

### Windows updates

The [updater](../desktop/src-tauri/src/updater.rs) checks [GitHub Releases](https://github.com/re4/Odex/releases) at startup and every four hours. It verifies the installer’s SHA-512 checksum and asks before restarting. You can check manually or turn off automatic updates in **Settings → About**. On macOS and Linux, download new builds from the releases page.

When publishing manually, run `scripts/release-meta.sh <installer> <version>` from `desktop/` after packaging and any signing step. Upload both `Odex_<version>_x64-setup.exe` and `latest.yml` to the matching `v<version>` release. The updater skips drafts and prereleases. For a mirror or a test feed, point `ODEX_UPDATE_URL` at a folder served over HTTP containing both files. Logs are in `~/.odex/logs/updater.log`.

The Windows installer removes the older 0.1.x Electron app during upgrades. Settings, threads and saved API keys in `~/.odex` carry over.

## Website

The static site for [getodex.app](https://getodex.app) uses Cloudflare Pages. The build reads the published Windows version and exact installer name from [release.json](../website/release.json). Edit the files in [website/public](../website/public). Keep the full checkout available for artwork, screenshots and font licenses.

From `website/`, use Node.js 22 or newer to run `npm ci`, `npm run check` and `npm run dev`. Open the [local preview](http://127.0.0.1:8788/).

- **Direct Upload** — Upload the built `dist` folder to the `getodex` Pages project. For a ZIP, run `Compress-Archive -Path dist/* -DestinationPath getodex-pages.zip -Force` in PowerShell. The ZIP must have `index.html` at its root. For CLI uploads use `npx wrangler login` and `npm run deploy`.
- **Git integration** — Set the project root to `website`, the build command to `npm run check` and the output directory to `dist`.

Verify the assigned `pages.dev` preview before attaching [the custom domain](https://developers.cloudflare.com/pages/configuration/custom-domains/).
