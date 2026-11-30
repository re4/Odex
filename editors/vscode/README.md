# Odex IDE context for VS Code

Tells Odex which file, selection and tabs this editor window shows, so a thread with `/ide-context` turned on can include them with your messages. Works in VS Code and editors built on it (Cursor, Windsurf, VSCodium).

It writes one small JSON file per window to `~/.odex/ide/` and keeps it up to date. Nothing is sent over the network; Odex reads the file on the same machine. The format is described in [`docs/ide-context.md`](../../docs/ide-context.md).

## Install

The extension has no dependencies and no build step.

**From this folder** (quickest): copy or link it into your editor's extensions folder, then reload the window.

```sh
# macOS / Linux
ln -s "$PWD" ~/.vscode/extensions/odex.odex-ide-context-0.1.0
```

```powershell
# Windows
New-Item -ItemType Junction -Path "$env:USERPROFILE\.vscode\extensions\odex.odex-ide-context-0.1.0" -Target (Get-Location)
```

Cursor uses `~/.cursor/extensions`, Windsurf `~/.windsurf/extensions`, VSCodium `~/.vscode-oss/extensions`.

**As a package**: `npx @vscode/vsce package` in this folder, then *Extensions: Install from VSIX…* in the editor.

## Use

1. Open the folder your Odex thread works in.
2. In Odex, type `/ide-context` in the thread. The composer shows the file and lines that will be sent.

Run **Odex: Show IDE context status** from the command palette to see what is being reported and where.

## Settings

| Setting | Default | Meaning |
|---|---|---|
| `odex.home` | empty | Odex's home folder when it is not `~/.odex` (the same folder as `ODEX_HOME`). Reports go to its `ide/` subfolder. The `ODEX_HOME` environment variable is used when this is empty. |

## What is reported

- The folders open in the window.
- The path of the active file, and the selected text with its line range (up to 6,000 characters).
- The paths of the other open tabs (up to 30).

Only files saved on disk are reported. Untitled buffers, remote files and virtual documents are left out. The file is deleted when the window closes.

## Tests

```sh
npm test
```

covers the report builder. The extension itself has not been run inside an editor by the Odex test suite.
