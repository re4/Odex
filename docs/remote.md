# Remote hosts over SSH

A remote window is an ordinary Odex window whose engine runs on another machine. Its projects, threads, commands, sandbox, git and model endpoints are that machine's. Use it to work on code that lives on a server or a GPU box, with the agent running next to the code.

## What you need

- On the remote machine: `odex-engine` on the `PATH` of a non-interactive ssh session (`ssh host odex-engine --version` must print a version), and a `~/.odex/config.toml` there with its model endpoint. The endpoint is reached **from the remote machine**; when vLLM runs on the same box, `http://localhost:8000/v1` is right.
- On this machine: an `ssh` client, and a way to log in without a prompt (a key in an agent, or an entry in `~/.ssh/config`). Odex connects with `BatchMode=yes` and cannot answer a password or host-key question. Run `ssh host` once in a terminal first if the host is new.

## Open a remote window

Command palette (Ctrl+K) → **Open remote host (SSH)…**, then type the host the way you would give it to ssh: `user@server`, a name from your ssh config, or `ssh://user@server:2222`. Hosts you opened before are listed in the palette.

The window shows `SSH: <host>` in its title bar. In it:

- **Add a project** asks for a folder path on the remote machine.
- Threads, turns, approvals, review, git, worktrees and settings all act on the remote engine. Settings → Models shows the remote machine's endpoints.
- The terminal panel opens a login shell on the host (`ssh -t`), in the thread's folder.
- Closing the window ends the connection; the remote engine stops with it. Threads are saved on the remote machine and are there the next time you connect.

If the connection drops, the window says why and offers **Reconnect**.

When `odex-engine` is not on the remote `PATH`, give the command to run there instead of the default `odex-engine app-server`: set `command` for the host in `remoteHosts` in the desktop settings file (`desktop.json`), for example `{ "host": "me@box", "command": "/opt/odex/odex-engine app-server" }`.

## What is and is not sent

Odex runs `ssh -T -o BatchMode=yes -o ServerAliveInterval=30 -- <host> <command>` and speaks the engine's JSON-RPC protocol over that connection. Your messages and the engine's replies travel over ssh. API keys stored by the desktop app on this machine are **not** sent to the remote engine; it uses its own configuration.

`ODEX_SSH` names another ssh program to run (a wrapper script, or a different client).

## Limits

- Open **Files** to browse a trusted remote project and read text or common images up to 8 MB. Use **Save a copy as** to download a supported file. Editing, external editors, HTML previews and file watchers are unavailable in remote windows. Files selected from your computer are attached as inline data when you send the message. Use text or image files up to 512 KB. To refer to an existing remote path, choose **Mention in composer** in the remote file tree.
- The in-app browser and computer use act on this machine, not the remote one. The remote engine uses its own headless browser for agent browsing.
- To continue a conversation on another machine, choose **Export conversation text** from its thread menu. On the destination, select a project and use **Import conversation** from the command palette. Review the file before importing. It can contain sensitive text. Only user and assistant messages transfer, up to 4,096 messages or 2 MB. The new thread uses destination settings. Tool calls, files and approvals stay on the original host.
- Remote windows were tested here against a second engine on the same machine through a stand-in ssh program (`desktop/e2e/remote.spec.ts`), not over a real network connection.
