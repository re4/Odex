// Odex IDE context: tells Odex what this editor window shows (active file, selection, open
// files) by keeping a small JSON file up to date in ~/.odex/ide/. Nothing is sent anywhere:
// Odex reads the file on the same machine, and only for threads with `/ide-context` on.
'use strict'

const fs = require('node:fs')
const os = require('node:os')
const path = require('node:path')
const vscode = require('vscode')
const { buildReport, selectionOf, bridgeDir } = require('./snapshot')

/** Rewrite at least this often, so Odex can tell a closed editor from an idle one. */
const HEARTBEAT_MS = 60_000
/** Selection changes arrive on every cursor move; write once things settle. */
const DEBOUNCE_MS = 150

let file = null
let timer = null
let heartbeat = null
let lastError = null

function editorName() {
  const app = (vscode.env.appName || 'vscode').toLowerCase()
  if (app.includes('cursor')) return 'cursor'
  if (app.includes('windsurf')) return 'windsurf'
  if (app.includes('vscodium')) return 'vscodium'
  return 'vscode'
}

const onDisk = (uri) => (uri && uri.scheme === 'file' ? uri.fsPath : null)

function openFiles() {
  const out = []
  for (const group of vscode.window.tabGroups.all) {
    for (const tab of group.tabs) {
      const input = tab.input
      const f = input && input.uri ? onDisk(input.uri) : null
      if (f) out.push(f)
    }
  }
  return out
}

function currentReport() {
  const editor = vscode.window.activeTextEditor
  const activeFile = editor ? onDisk(editor.document.uri) : null
  return buildReport({
    editor: editorName(),
    folders: (vscode.workspace.workspaceFolders || []).map((f) => onDisk(f.uri)).filter(Boolean),
    activeFile,
    selection: editor && activeFile ? selectionOf(editor.selection, editor.document.getText(editor.selection)) : null,
    openFiles: openFiles(),
    now: Date.now(),
  })
}

function write() {
  if (!file) return
  try {
    fs.mkdirSync(path.dirname(file), { recursive: true })
    // write then rename: Odex never sees half a file
    const tmp = `${file}.tmp`
    fs.writeFileSync(tmp, JSON.stringify(currentReport()))
    fs.renameSync(tmp, file)
    lastError = null
  } catch (e) {
    lastError = String(e && e.message ? e.message : e)
  }
}

function schedule() {
  clearTimeout(timer)
  timer = setTimeout(write, DEBOUNCE_MS)
}

function remove() {
  if (!file) return
  for (const f of [file, `${file}.tmp`]) {
    try {
      fs.unlinkSync(f)
    } catch {
      /* already gone */
    }
  }
}

function start() {
  const configured = vscode.workspace.getConfiguration('odex').get('home')
  const next = path.join(bridgeDir(process.env, os.homedir(), configured), `${editorName()}-${process.pid}.json`)
  if (next !== file) remove()
  file = next
  write()
}

function activate(context) {
  start()
  heartbeat = setInterval(write, HEARTBEAT_MS)
  context.subscriptions.push(
    vscode.window.onDidChangeActiveTextEditor(schedule),
    vscode.window.onDidChangeTextEditorSelection(schedule),
    vscode.window.onDidChangeWindowState(schedule),
    vscode.window.tabGroups.onDidChangeTabs(schedule),
    vscode.workspace.onDidChangeWorkspaceFolders(schedule),
    vscode.workspace.onDidChangeConfiguration((e) => {
      if (e.affectsConfiguration('odex.home')) start()
    }),
    vscode.commands.registerCommand('odex.ideContext.status', () => {
      const r = currentReport()
      const what = r.activeFile ? path.basename(r.activeFile) + (r.selection ? ` (lines ${r.selection.startLine}-${r.selection.endLine})` : '') : 'no file'
      void vscode.window.showInformationMessage(lastError ? `Odex IDE context: could not write ${file}: ${lastError}` : `Odex IDE context: reporting ${what} to ${file}`)
    }),
    { dispose: deactivate },
  )
}

function deactivate() {
  clearTimeout(timer)
  clearInterval(heartbeat)
  remove()
  file = null
}

module.exports = { activate, deactivate }
