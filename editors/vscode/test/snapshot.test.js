'use strict'

const test = require('node:test')
const assert = require('node:assert/strict')
const path = require('node:path')
const { buildReport, selectionOf, bridgeDir, MAX_SELECTION_CHARS, MAX_OPEN_FILES } = require('../snapshot')

test('a report carries the active file, the selection and the other open files', () => {
  const r = buildReport({
    editor: 'vscode',
    folders: ['/work/app'],
    activeFile: '/work/app/src/main.rs',
    selection: { startLine: 3, endLine: 5, text: 'let x = 1;\nlet y = 2;\nrun();' },
    openFiles: ['/work/app/src/main.rs', '/work/app/Cargo.toml', '', '/work/app/Cargo.toml'],
    now: 1700000000000,
  })
  assert.deepEqual(r, {
    editor: 'vscode',
    workspaceFolders: ['/work/app'],
    activeFile: '/work/app/src/main.rs',
    selection: { startLine: 3, endLine: 5, text: 'let x = 1;\nlet y = 2;\nrun();' },
    openFiles: ['/work/app/Cargo.toml'],
    updatedAt: 1700000000000,
  })
})

test('no file, an empty selection and oversized input', () => {
  const none = buildReport({ editor: 'cursor', folders: [], now: 1 })
  assert.equal(none.activeFile, null)
  assert.equal(none.selection, null)
  assert.deepEqual(none.openFiles, [])

  const blank = buildReport({ editor: 'vscode', folders: ['/w'], activeFile: '/w/a.txt', selection: { startLine: 1, endLine: 1, text: '  \n' }, now: 1 })
  assert.equal(blank.selection, null)

  // a selection without a file on disk (an untitled buffer) is not reported
  const untitled = buildReport({ editor: 'vscode', folders: ['/w'], activeFile: null, selection: { startLine: 1, endLine: 1, text: 'secret' }, now: 1 })
  assert.equal(untitled.selection, null)

  const big = buildReport({
    editor: 'vscode',
    folders: ['/w'],
    activeFile: '/w/a.txt',
    selection: { startLine: 1, endLine: 900, text: 'x'.repeat(MAX_SELECTION_CHARS * 2) },
    openFiles: Array.from({ length: 100 }, (_, i) => `/w/f${i}.txt`),
    now: 1,
  })
  assert.equal(big.selection.text.length, MAX_SELECTION_CHARS)
  assert.equal(big.openFiles.length, MAX_OPEN_FILES)
})

test('editor selections become 1-based inclusive line ranges', () => {
  const pos = (line, character) => ({ line, character })
  assert.equal(selectionOf({ start: pos(2, 0), end: pos(2, 0), isEmpty: true }, ''), null)
  assert.deepEqual(selectionOf({ start: pos(2, 4), end: pos(2, 9), isEmpty: false }, 'hello'), { startLine: 3, endLine: 3, text: 'hello' })
  assert.deepEqual(selectionOf({ start: pos(0, 0), end: pos(4, 7), isEmpty: false }, 'a\nb'), { startLine: 1, endLine: 5, text: 'a\nb' })
  // whole lines selected: the caret sits at column 0 of the line after the last one
  assert.deepEqual(selectionOf({ start: pos(0, 0), end: pos(3, 0), isEmpty: false }, 'a\nb\nc\n'), { startLine: 1, endLine: 3, text: 'a\nb\nc\n' })
})

test('reports go to the configured home, else ODEX_HOME, else ~/.odex', () => {
  assert.equal(bridgeDir({}, '/home/me', ''), path.join('/home/me', '.odex', 'ide'))
  assert.equal(bridgeDir({ ODEX_HOME: '/data/odex' }, '/home/me', undefined), path.join('/data/odex', 'ide'))
  assert.equal(bridgeDir({ ODEX_HOME: '/data/odex' }, '/home/me', ' /custom '), path.join('/custom', 'ide'))
  assert.equal(bridgeDir({ ODEX_HOME: '  ' }, '/home/me', null), path.join('/home/me', '.odex', 'ide'))
})
