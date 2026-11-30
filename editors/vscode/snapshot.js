// The report Odex reads from ~/.odex/ide/*.json (see docs/ide-context.md).
// Kept free of the `vscode` module so it can be tested with plain node.
'use strict'

/** Selected text beyond this is cut; Odex cuts at the same length. */
const MAX_SELECTION_CHARS = 6000
/** Open files listed. */
const MAX_OPEN_FILES = 30

/**
 * @param {{
 *   editor: string,
 *   folders: string[],
 *   activeFile?: string | null,
 *   selection?: { startLine: number, endLine: number, text: string } | null,
 *   openFiles?: string[],
 *   now: number,
 * }} state  Lines are 1-based and inclusive; paths are absolute file-system paths.
 */
function buildReport(state) {
  const activeFile = state.activeFile || null
  let selection = null
  if (activeFile && state.selection && state.selection.text.trim() !== '') {
    const text = state.selection.text
    selection = {
      startLine: Math.max(1, state.selection.startLine),
      endLine: Math.max(state.selection.startLine, state.selection.endLine),
      text: text.length > MAX_SELECTION_CHARS ? text.slice(0, MAX_SELECTION_CHARS) : text,
    }
  }
  const seen = new Set(activeFile ? [activeFile] : [])
  const openFiles = []
  for (const f of state.openFiles || []) {
    if (!f || seen.has(f)) continue
    seen.add(f)
    openFiles.push(f)
    if (openFiles.length >= MAX_OPEN_FILES) break
  }
  return {
    editor: state.editor,
    workspaceFolders: (state.folders || []).filter(Boolean),
    activeFile,
    selection,
    openFiles,
    updatedAt: state.now,
  }
}

/**
 * The selection as Odex wants it. VS Code positions are 0-based, and a selection that ends at
 * column 0 of a line does not include that line.
 * @param {{ start: { line: number }, end: { line: number, character: number }, isEmpty: boolean }} sel
 * @param {string} text
 */
function selectionOf(sel, text) {
  if (!sel || sel.isEmpty) return null
  const endLine = sel.end.character === 0 && sel.end.line > sel.start.line ? sel.end.line - 1 : sel.end.line
  return { startLine: sel.start.line + 1, endLine: endLine + 1, text }
}

/** Where reports go: `$ODEX_HOME/ide`, else `~/.odex/ide`. */
function bridgeDir(env, homedir, configured) {
  const path = require('node:path')
  const root = (configured && configured.trim()) || (env.ODEX_HOME && env.ODEX_HOME.trim()) || path.join(homedir, '.odex')
  return path.join(root, 'ide')
}

module.exports = { buildReport, selectionOf, bridgeDir, MAX_SELECTION_CHARS, MAX_OPEN_FILES }
