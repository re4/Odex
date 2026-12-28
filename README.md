<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="desktop/renderer/src/assets/orbit-dark.webp">
    <img src="desktop/renderer/src/assets/orbit-light.webp" width="340" alt="">
  </picture>
  <br>
  Odex
</h1>

<p align="center"><strong>Write and review code in Odex. Control your apps by voice with Odive.</strong></p>

<p align="center">
  <a href="https://github.com/re4/Odex/releases/latest">Download Odex</a> ·
  <a href="#get-started">Get started</a> ·
  <a href="#odive">Odive</a> ·
  <a href="#persistent-goals">Persistent goals</a> ·
  <a href="docs/vllm-setup.md">Set up vLLM</a> ·
  <a href="docs/swarm.md">Swarm Mode</a> ·
  <a href="docs/development.md">Build from source</a>
</p>

Odex is a desktop coding agent. Connect a [Rogue account](https://rogue.st/odex/connect), [vLLM](docs/vllm-setup.md) or another server that supports the OpenAI Chat Completions API. Open a repository, describe a bug and review the Git diff beside the conversation.

[Odex 3.0.3](https://github.com/re4/Odex/releases/tag/v3.0.3) moves linked Rogue accounts to [rogue.st](https://rogue.st) automatically. Your device key and model choices carry over. If you added Rogue manually, set its API base URL to `https://rogue.st/v1`.

## Odive

[Odex 3.0.2](https://github.com/re4/Odex/releases/tag/v3.0.2) adds **Odive**, a floating panel for your desktop. Press <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>Space</kbd> or open it from the sidebar or tray. You can type a request or speak while you work in another app.

Choose **Enable computer use** to make desktop tools available across Odex. New Odive tasks start in **Act** with **Full access**. Odive can focus windows, click and type without asking for approval. Choose **Guide** for view-only help.

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>Act by voice</strong>
      <p>In <strong>Act</strong>, select <strong>Live voice</strong> and say “Bring my project window back.” Captions appear as you speak.</p>
      <a href="website/public/images/odive-voice.png">
        <img src="website/public/images/odive-voice.png" width="100%" alt="Odive shows the partial caption “Bring my project” above a live waveform and the Mute button.">
      </a>
      <p>Pause to send the request. Here, Odive restores the minimized window.</p>
      <a href="website/public/images/odive-act.png">
        <img src="website/public/images/odive-act.png" width="100%" alt="Odive runs a window action on odex.exe and replies “Your project window is back.”">
      </a>
    </td>
    <td width="50%" valign="top">
      <strong>Find a control with Guide</strong>
      <p>Select <strong>Guide</strong> and ask “Where can I schedule a task?” Odive marks <strong>Automations</strong> in the sidebar and explains what to click next.</p>
      <a href="website/public/images/odive-guide.png">
        <img src="website/public/images/odive-guide.png" width="100%" alt="Guide circles Automations in a snapshot of the Odex window and suggests choosing New automation.">
      </a>
      <p>On Windows, the ring also appears over the control in the app when it’s visible.</p>
    </td>
  </tr>
</table>

*Odex 3.0.2 on Windows. These examples use a test window, synthetic speech and scripted model replies.*

### Live voice and dictation on Windows

The Windows x64 installer includes **NVIDIA Nemotron 3.5** for offline speech recognition. Live captions use a compatible Vulkan GPU when available and fall back to the CPU. Odive detects your language automatically. For short commands, try selecting one of 32 language and region options under **Settings → Computer use → Voice input**.

- **Live voice** sends the transcript after a short pause. Speak again to correct a request while Odive works. **Mute** ends listening and leaves the task running.
- **Dictation** lets you review the transcript first. Click the microphone in Odive or a coding chat, speak, then select the check mark to insert an editable draft.

**What leaves your PC?** Audio stays local. Your configured model receives the text you send and may also receive window titles, screenshots and accessible text. Use the camera to preview a single window before attaching it. Odex saves conversations and captured previews in chat history. [Voice settings and privacy](docs/config.md#windows-dictation)

### Choose a model for Odive

Between requests, click the model name beside the microphone or press <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>M</kbd>. Mute Live voice first if it’s listening. Choose a model with **Tools** to control apps and **Vision** to read screenshots, or configure a separate [vision model](docs/config.md#roles).

<p align="center">
  <a href="website/public/images/odive-models.png">
    <img src="website/public/images/odive-models.png" width="510" alt="Odive’s model picker shows Use Odex default and two models from a demo endpoint, both marked Tools and Vision.">
  </a>
</p>

Odive remembers your choice for typed and spoken requests. **Use Odex default** follows the main model again. Switching models here leaves coding chats and local speech recognition unchanged.

### Control access and stop a task

| What you want to do | How |
| --- | --- |
| Start in Guide and use normal approvals in Act | Turn off **Settings → Computer use → Full access for Odive**. Coding chats keep their own permissions. |
| Limit which apps Odive can control | Add executable names such as `notepad.exe` to [Allowed apps](docs/config.md#computer_use). With Full access, an empty list allows all eligible apps. |
| Interrupt the current task | Click **Stop** or close the panel. Minimize it to let the task continue. |
| Stop computer use across Odex | Press **Ctrl+Alt+Esc**. |

## Why did a \$50 order cost \$55?

The bookshop promises free shipping on orders of \$50 or more. Its tests covered \$49.99 and \$50.01. Both passed, even though checkout charged a \$5 fee at exactly \$50. The patch changes `>` to `>=` and adds the missing test.

<a href="docs/images/review-dark.png">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/review-dark.png">
    <img src="docs/images/review-light.png" width="100%" alt="Odex changes the free shipping cutoff in shipping.py and adds a regression test. The conversation and both Git diffs are visible side by side.">
  </picture>
</a>

*The bookshop walkthrough shows Odex 0.2.7 on Windows with scripted model replies and real edits in a temporary Git repository.*

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>Before editing</strong>
      <p>Choose <strong>Plan</strong> to see which files and tests the agent intends to change. Edit the plan or approve it as written.</p>
      <a href="docs/images/plan-dark.png">
        <picture>
          <source media="(prefers-color-scheme: dark)" srcset="docs/images/plan-dark.png">
          <img src="docs/images/plan-light.png" width="100%" alt="Proposed plan to test the shipping fee one cent below, at and one cent above the cutoff.">
        </picture>
      </a>
    </td>
    <td width="50%" valign="top">
      <strong>During review</strong>
      <p>Click a line in the diff to ask a follow-up. Odex sends the comment and the selected code back to the agent.</p>
      <a href="docs/images/comment-dark.png">
        <picture>
          <source media="(prefers-color-scheme: dark)" srcset="docs/images/comment-dark.png">
          <img src="docs/images/comment-light.png" width="100%" alt="A comment on the changed comparison asks for a test where a coupon takes the subtotal below $50.">
        </picture>
      </a>
    </td>
  </tr>
</table>

Stage the changes you want to keep, revert individual hunks, or send another comment. For a separate checkout, choose **Worktree** when starting a thread.

## A second question for Swarm

> A coupon takes a \$52 order down to \$47. Does the customer still get free shipping? Check the code, cart copy and tests.

Select **Swarm** or type `/swarm` followed by the question. Here, one worker traces the calculation, another reads the storefront, and a third looks for missing tests. The lead brings their findings back to the original chat.

<a href="docs/images/swarm-dark.png">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/swarm-dark.png">
    <img src="docs/images/swarm-light.png" width="100%" alt="Three workers finish the checkout, storefront and test reviews. The lead shows how the $5 shipping fee cancels out the $5 coupon.">
  </picture>
</a>

**The customer pays $52 either way.** Checkout applies the coupon first, so the order loses free shipping. The cart never mentions that rule.

Workers start read-only. You can give each one a different model, message it while it works or let it edit in its own Git worktree. **Combine changes** applies compatible edits after review and stops on conflicts. [How Swarm works →](docs/swarm.md)

## Get started

Windows 11 is the primary desktop platform. You can use hosted models and self-hosted endpoints side by side.

1. **[Download Odex](https://github.com/re4/Odex/releases/latest)** or [build it locally](docs/development.md#desktop).
2. **Choose a model.** Select **Connect Rogue** and approve Odex in your browser. For your own server, enter its API base URL, such as `http://localhost:8000/v1`, and select **Test connection**. Choose your coding model from the list.
3. **Open a project.** Choose a permission mode and a folder. To explore first, try `/plan Trace the checkout flow and tell me which tests cover shipping.`

<details>
<summary><strong>Connect an existing Rogue account</strong></summary>

In **Settings → Models & Endpoints**, choose **Connect Rogue**. Check the account in your browser and choose **Allow and connect**. Odex saves a dedicated key on this computer and adds the available models alongside your existing endpoints. Choose which model to use in the composer.

![Rogue approval screen with a demo account](docs/images/rogue-connect.png)

Rogue model requests use your wallet. To remove access, select **Disconnect** in Odex or revoke the device in [API keys](https://rogue.st/keys).

</details>

<details>
<summary><strong>I need to start a model server</strong></summary>

Here’s one example for a Linux or WSL2 machine with enough GPU memory for Qwen3-Coder.

```sh
pip install -U vllm
vllm serve Qwen/Qwen3-Coder-30B-A3B-Instruct \
  --enable-auto-tool-choice --tool-call-parser qwen3_coder \
  --max-model-len 131072 --enable-prefix-caching
```

Check `http://localhost:8000/v1/models` on the server. For other models, see the [per-model commands](docs/vllm-setup.md#per-model-commands), [presets](presets/models.toml) and [remote endpoint setup](docs/vllm-setup.md#api-keys-and-remote-endpoints).

</details>

<details>
<summary><strong>My model replies in chat but never calls a tool</strong></summary>

A server can stream text while failing tool calls. In this example the test endpoint replies “Ready” when Doctor asks it to call a function. Doctor suggests the parser flags for the selected model.

<a href="docs/images/doctor-dark.png">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/doctor-dark.png">
    <img src="docs/images/doctor-light.png" width="100%" alt="Doctor shows successful streaming, failed native and streamed tool calls, and a suggested vLLM command for Qwen3-Coder.">
  </picture>
</a>

Check the [Doctor results](docs/vllm-setup.md#doctor) against your [model’s launch flags](docs/vllm-setup.md#per-model-commands).

</details>

## Working in your own project

| Task | Where to start |
| --- | --- |
| Ask about a selection in your editor | Enable [IDE context](docs/ide-context.md) and send the selected code with your question. |
| Work on a remote checkout | Open an [SSH window](docs/remote.md). The engine runs on the remote machine. |
| Keep a long debugging session going | Click the context ring for a [token breakdown](docs/images/context.png). Use `/compact` to summarize the thread. |
| Build a game or feature across sessions | Click **Goal** beside **Plan**. Turn on [Persistent mode](#persistent-goals) and set a time or token budget. |
| Use different models for coding and review | Set [model roles](docs/config.md#roles) and adjust [thinking levels](docs/config.md#thinking-modes). |
| Connect other tools | Add an [MCP server](docs/config.md#mcp_serversname), install a [plugin](docs/plugins.md) or enable [computer use](docs/config.md#computer_use). |
| Schedule a morning briefing | Set up a routine in [Assistant](docs/assistant.md) and review its activity. |
| Get help in an open app | Open [Odive](#odive) from the sidebar or press **Ctrl+Shift+Space**. |

### Persistent goals

Give Odex a result you can test. For example, enter this in the chat composer.

```text
/goal --persistent --swarm=3 --time 1h --tokens 100k Restore the last checkpoint when the player restarts.
```

Choose **Swarm** in the goal editor to add 2–8 read-only workers. In this example, three workers check the project before the lead makes changes. The whole team shares one budget. [Learn how goal swarms work](docs/swarm.md#use-a-team-on-a-goal).

<table>
  <tr>
    <td width="50%" valign="top">
      <strong>Set the budget</strong>
      <p>Give the team one hour and 100,000 tokens to fix the player’s restart position.</p>
      <a href="website/public/images/editor.png">
        <img src="website/public/images/editor.png" width="100%" alt="Set a goal with Persistent mode on, three Swarm workers, a one-hour limit and a 100,000-token budget.">
      </a>
    </td>
    <td width="50%" valign="top">
      <strong>Review the last checkpoint</strong>
      <p>While the goal is paused, check what changed and what still needs testing.</p>
      <a href="website/public/images/history.png">
        <img src="website/public/images/history.png" width="100%" alt="The paused goal shows one saved checkpoint. The spawn logic is updated and both paths still need testing.">
      </a>
    </td>
  </tr>
</table>

Persistent mode keeps the five most recent checkpoints in that chat. Click the pencil beside the goal to review them or change the budget. **Pause** stops the current turn. After you restart Odex, open the chat and click **Resume**. The agent checks the workspace before continuing.

The goal stops when it finishes, needs input, repeats a checkpoint or reaches a budget. Budgets are checked between model requests, so an in-flight request can exceed a limit. Time spent paused is excluded. **Clear** removes the goal and stops an active turn. The same controls are available as `/goal pause`, `/goal resume` and `/goal clear`.

### Full access

Coding chats have a separate **Full access** setting in the permission menu below the composer. Enable it only in a trusted chat. Odex can run commands outside the sandbox, modify files, visit sites and save downloads without asking. Switch back to **Auto** to restore approval prompts. See [browser permissions](docs/config.md#browser) for download locations and limits.

### Switching between projects

Each project keeps its own unsent text, attachments and permission choice while Odex is open. Each chat remembers its reading position, file tabs and terminals. Scroll up to read older messages while a reply streams. Click **Jump to latest** to follow new text again.

Two chats in the same checkout still work on the same files. Use separate **Worktrees** if you want each chat to make independent edits.

## From the terminal

The desktop app embeds the Rust engine. For scripts and CI, you can run the same engine without opening a window. This example uses your [configured endpoint](docs/vllm-setup.md#quick-start) and starts at the repository root.

```sh
cd engine
cargo build --release -p odex-engine
./target/release/odex-engine exec \
  "Trace a chat request" \
  -C .. --permission-mode read-only
```

[CLI reference](docs/development.md#cli) · [Configuration](docs/config.md) · [Tests](docs/development.md#tests) · [Packaging](docs/development.md#packaging) · [Releases](https://github.com/re4/Odex/releases)

## License

[Apache 2.0](LICENSE) · [Notices](NOTICE)
