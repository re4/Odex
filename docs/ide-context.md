# IDE context

With the IDE context on, each message you send in a thread also tells the model what your editor shows: the active file, the selected lines and the other open files. Ask "why does this fail?" with a function selected, and the model knows which function you mean.

## Turn it on

- In a thread, type `/ide-context` (or `/ide-context on` / `off`). It is a per-thread setting.
- On the home screen the same command sets it for the threads you start next.
- The composer shows an editor chip while it is on, with the file and lines it will send. Click the chip to turn it off. The chip also appears, dimmed, whenever an editor with the thread's folder open is reporting; click it to turn the context on.

The context is attached to messages you type. It is not added to automations, goal continuations or reviews, and it is not shown in the transcript. Each message carries the editor's state at the moment it is sent.

## The editor side

Odex does not talk to the editor. The editor keeps a small file up to date and Odex reads it:

1. Install the extension from `editors/vscode` in VS Code, Cursor, Windsurf or VSCodium (see its README).
2. Open the same folder in the editor that the thread works in: the project folder, a folder inside it, or a folder that contains it. For a thread in a worktree, the local checkout counts too.

Nothing is sent over the network and nothing listens on a port. Only files saved on disk are reported: untitled buffers and remote files are left out.

## The file format

Any editor can take part by writing one JSON file per editor window to `~/.odex/ide/` (`$ODEX_HOME/ide/` when `ODEX_HOME` is set):

```json
{
  "editor": "vscode",
  "workspaceFolders": ["/home/me/app"],
  "activeFile": "/home/me/app/src/main.rs",
  "selection": { "startLine": 10, "endLine": 14, "text": "fn main() {\n…" },
  "openFiles": ["/home/me/app/Cargo.toml"],
  "updatedAt": 1764500000000
}
```

| Key | Meaning |
|---|---|
| `editor` | A short name for the editor. Shown in the UI. |
| `workspaceFolders` | Absolute paths of the folders open in this window. A report is used for a thread when one of them is the thread's folder, inside it, or around it. |
| `activeFile` | Absolute path of the file in the focused tab, or `null`. |
| `selection` | The selected text with its 1-based, inclusive line range, or `null`. Text beyond 6,000 characters is cut. |
| `openFiles` | Absolute paths of the other open files, most recently used first. The first 20 are sent. |
| `updatedAt` | Milliseconds since the Unix epoch when the file was written. |

Rules for writers:

- Rewrite the file on every change and at least once a minute. A report older than 3 minutes is treated as a closed editor and ignored; files older than a day are deleted.
- Write to a temporary name and rename it over the file, so a reader never sees half a file.
- Use a file name that is unique per window (the VS Code extension uses `<editor>-<pid>.json`) and delete it when the window closes.
- Keep the file under 512 KB; larger files are ignored.

When several editors report for the same folder, the most recently updated one is used.

To see what Odex would send for a thread, call `ide/context` with `{ "threadId": "…" }` (or `{ "cwd": "…" }`): it returns the chosen report and the folder editors should write to.
