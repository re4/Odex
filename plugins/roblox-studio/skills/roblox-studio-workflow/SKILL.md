---
name: roblox-studio-workflow
description: Step-by-step workflow for changing a Roblox place through the Studio MCP tools or a Rojo project on disk, including inspecting the instance tree, editing scripts in small steps, play-testing and reading console output. Use when asked to build, edit, debug or play-test anything in Roblox Studio or in a folder that contains default.project.json.
---

# Roblox Studio workflow

## 0. Pick the workflow

- Search the project folder for `default.project.json` or `*.project.json`.
- Found: Rojo workflow. Script files on disk are the source of truth (see the last section).
- Not found: Studio workflow. The place open in Studio is the source of truth.
- Mixed projects are common. Rojo-managed scripts are edited on disk, while maps and UI built in Studio are edited through Studio.

## 1. Connect

- List the Studio MCP tools that are available and use their names and parameters exactly as listed. Do not guess tool names.
- If none are listed, the server is not running. Ask the user to open Roblox Studio with the place loaded and to check that Studio's MCP server option is turned on, then retry. Do not install or launch anything yourself.
- Ask Studio for its state. Find out which Studio windows are open, which place is loaded, and whether it is in edit mode or play mode.
- If several places are open, confirm with the user which one to work on before any write.
- If a play test is running, stop it before editing. Edits made during play are discarded when play stops.

## 2. Look before editing

- Inspect the top-level services, then the subtree you will touch. Do not assume names or paths. Write full paths such as `ServerScriptService.Game.RoundManager`.
- Search all scripts for the names involved (remotes, modules, functions) to find every usage before renaming or changing a signature.
- Read a script completely before changing it. Note its class (Script, LocalScript, ModuleScript) and RunContext, because that decides where it runs.
- Follow the structure that exists (a Remotes folder, shared modules, a framework) instead of creating a parallel one.

## 3. Edit in small steps

- One change at a time, either a targeted edit to one script or one new instance with its properties. Prefer targeted replacements over rewriting a whole script.
- After each script edit, read the edited region again to confirm it applied.
- New instances get the correct class, a clear Name and the correct parent. Scripts go in the container that matches where they must run (see the roblox-luau skill).
- Never delete, clear or replace instances you were not asked to remove. No `:Destroy()` or `:ClearAllChildren()` on existing content. If something looks unused, report it and leave it.
- Do not insert marketplace assets or free models unless asked. Inserted assets can contain scripts, so list and read their scripts if you insert one.
- If a tool can run Luau in Studio, use it to read state and for scripted edits the user asked for. Keep snippets short, print what they change, and record bulk changes so the user can undo them.

```lua
local ChangeHistoryService = game:GetService("ChangeHistoryService")
local recording = ChangeHistoryService:TryBeginRecording("Rename spawn points")
-- make the changes here
if recording then
	ChangeHistoryService:FinishRecording(recording, Enum.FinishRecordingOperation.Commit)
end
```

## 4. Play test loop

1. Start a play test (full play for client and server behavior, run mode for server-only logic).
2. Wait a few seconds for scripts to start, then read the console output.
3. Sort the lines into errors (with a stack trace naming script path and line), warnings and plain prints. Note whether each came from the server or a client.
4. Stop the play test before editing.
5. Fix the first error first, since later errors are often consequences. Read the script at the reported line before changing it.
6. Repeat until a full run shows no errors from the project's own scripts. Stop after about 5 rounds on the same error and report what you tried.

Notes:

- Ignore old output from before the test started.
- Errors from plugins or CoreScripts (`CoreGui`, `CorePackages`) are not from the project. Mention them, do not chase them.
- Behavior that needs a player action (click a button, walk onto a part) can be exercised with input or navigation tools if they are listed. Otherwise add a temporary `print`, ask the user to perform the action, and remove the print afterwards.
- DataStore and HTTP calls can fail in Studio when API access is off or the place is unpublished. That is an environment limit, not a script bug. Report it.

| Console output | Usual cause |
| --- | --- |
| `attempt to index nil with 'X'` | instance or field missing, wrong path, or no WaitForChild on the client |
| `Infinite yield possible on 'A:WaitForChild("B")'` | B never appears there (typo, wrong parent, created on the other side) |
| `X is not a valid member of Y` | wrong name, or the child has not replicated yet |
| `Module code did not return exactly one value` | ModuleScript lacks a final `return` |
| `Requested module experienced an error while loading` | the module itself errored, fix that error first |
| `attempt to call a nil value` | function name typo, or `.` used where `:` is needed |

## 5. Save and report

- Save the place only if a save tool is listed and the changes work. Otherwise tell the user to save. Never publish to Roblox on your own.
- Report the instances created or changed with full paths, the scripts edited, the result of the last play test, and anything left unverified.

## Rojo workflow

- Read `default.project.json` first. Its `tree` maps folders to services, for example `"ServerScriptService": { "$path": "src/server" }`.
- Edit files on disk with the normal file tools. Do not edit the same scripts in Studio, because the Rojo sync overwrites Studio-side changes.
- The file name decides the class.
  - `name.server.luau` is a Script, `name.client.luau` a LocalScript, `name.luau` a ModuleScript.
  - A folder with `init.luau`, `init.server.luau` or `init.client.luau` becomes that script, with the other files as its children.
  - `.lua` works the same way. Use whichever extension the project already uses.
  - `*.model.json` and `*.rbxmx` define instances. `init.meta.json` sets properties.
- Syncing needs `rojo serve` running and the Rojo plugin connected in Studio. Ask the user whether it is running before starting it. If you start it, run it in the background and say so.
- Useful checks, run in the shell from the project root:

```sh
rojo --version
rojo build -o build.rbxlx          # proves the project tree builds
rojo sourcemap -o sourcemap.json   # used by luau-lsp
selene src                         # lint, if selene.toml exists
stylua --check src                 # format check, if stylua.toml exists
```

- `wally.toml` means packages are vendored in `Packages/`. Do not edit them. `aftman.toml` or `rokit.toml` pin tool versions.
- Play-test through the Studio MCP tools as in section 4 once the sync has applied. Fix problems on disk, not in Studio.
- Build outputs (`*.rbxl`, `*.rbxlx`) and `sourcemap.json` normally stay out of version control. Follow the existing `.gitignore`.
