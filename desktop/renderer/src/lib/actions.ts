import type { PermissionMode, ReasoningEffort, RunMode, ThreadKind, TurnMode, UserInput } from '@shared/index'
import { REMOTE_HOST, isRemote } from '@/lib/remote'
import { call, toast } from '@/lib/rpc'
import { sessionScope, useApp } from '@/store/app'

/** Prompt the user for text (simple, keyboard-friendly). */
export function promptText(title: string, initial = ''): Promise<string | null> {
  return new Promise((resolve) => {
    window.dispatchEvent(new CustomEvent('odex:prompt', { detail: { title, initial, resolve } }))
  })
}

export function confirmDialog(title: string, body: string, confirmLabel = 'Confirm', danger = false): Promise<boolean> {
  return new Promise((resolve) => {
    window.dispatchEvent(new CustomEvent('odex:confirm', { detail: { title, body, confirmLabel, danger, resolve } }))
  })
}

export interface NewThreadOpts {
  projectId?: string | null
  cwd?: string
  kind?: ThreadKind
  runMode?: RunMode
  model?: string
  effort?: ReasoningEffort
  permissionMode?: PermissionMode
  baseBranch?: string
  environmentId?: string
  ephemeral?: boolean
  parentThreadId?: string
  name?: string
}

export async function createThread(opts: NewThreadOpts = {}): Promise<string | null> {
  try {
    const origin = useApp.getState()
    const r = await call('thread/start', {
      projectId: opts.projectId ?? undefined,
      cwd: opts.cwd,
      kind: opts.kind,
      runMode: opts.runMode,
      model: opts.model,
      effort: opts.effort,
      permissionMode: opts.permissionMode,
      baseBranch: opts.baseBranch,
      environmentId: opts.environmentId,
      ephemeral: opts.ephemeral,
      parentThreadId: opts.parentThreadId,
      name: opts.name,
    })
    const s = useApp.getState()
    s.applyNotification('thread/started', { thread: r.thread })
    // `/ide-context` was turned on before the thread existed
    if (origin.ui.newThreadIdeContext && !opts.ephemeral && opts.kind !== 'odive') await call('thread/update', { threadId: r.thread.id, ideContext: true }).catch(() => {})
    if (sessionScope(origin) === sessionScope(useApp.getState())) await s.selectThread(r.thread.id)
    return r.thread.id
  } catch (e) {
    toast(`Could not start a thread: ${(e as Error).message}`, 'error')
    return null
  }
}

/** Messages and commands must honor the same Home selections. */
export async function createHomeThread(preserveDraft = false): Promise<string | null> {
  const { ui, home, projects, models, resetHome } = useApp.getState()
  const project = projects.find((p) => p.id === ui.newThreadProjectId)
  const runMode = project?.isGit ? ui.newThreadRunMode : 'local'
  const envs = project?.environments ?? []
  const env = home.environment === '' ? '' : envs.find((e) => e.id === home.environment)?.id
  const id = await createThread({
    projectId: ui.newThreadProjectId,
    runMode,
    baseBranch: runMode === 'worktree' ? (home.branch ?? undefined) : undefined,
    environmentId: env ?? envs.find((e) => e.id === project?.defaultEnvironment)?.id ?? envs[0]?.id,
    model: models.find((m) => m.key === home.model)?.key,
    effort: home.effort ?? undefined,
    permissionMode: home.permission,
  })
  if (id && !preserveDraft && useApp.getState().home === home) resetHome()
  return id
}

/** A portable transcript contains only messages the user can inspect. */
export async function exportConversation(threadId: string) {
  try {
    const { thread, turns } = await call('thread/read', { threadId })
    const messages: { user: boolean; text: string }[] = []
    for (const t of turns) for (const item of t.items ?? []) {
      if (item.type === 'userMessage') {
        const text = item.content.map((part) => part.type === 'text' ? part.text : '').filter(Boolean).join('\n')
        if (text.trim()) messages.push({ user: true, text })
      }
      if (item.type === 'agentMessage' && item.text.trim()) messages.push({ user: false, text: item.text })
    }
    if (!messages.length) return toast('No text messages to transfer.')
    const text = JSON.stringify({ format: 'odex-conversation-1', name: thread.name || 'Transferred thread', messages }, null, 2)
    if (messages.length > 4096 || new TextEncoder().encode(text).length > 2_000_000) return toast('The transcript exceeds 2 MB or 4,096 messages.', 'error')
    const saved = await window.odex.dialog.saveFile({ defaultName: 'conversation.odex.json', text })
    if (saved) toast('Saved conversation text. Open Import conversation on the destination host.', 'success')
  } catch (e) { toast((e as Error).message, 'error') }
}

export async function importConversation() {
  try {
    const [path] = await window.odex.dialog.openFiles()
    if (!path) return
    const file = await window.odex.fs.readPickedFile(path, 2_000_000)
    if (file.kind !== 'text') throw new Error('Select an Odex conversation file under 2 MB.')
    const data = JSON.parse(file.text)
    if (data?.format !== 'odex-conversation-1' || typeof data.name !== 'string' || !Array.isArray(data.messages) ||
        !data.messages.every((m: { user: boolean; text: string }) => typeof m?.user === 'boolean' && typeof m.text === 'string')) {
      throw new Error('Invalid Odex transcript.')
    }
    const s = useApp.getState()
    const projectId = s.ui.newThreadProjectId
    const dest = s.projects.find((p) => p.id === projectId)?.name ?? 'a projectless chat'
    if (!await confirmDialog('Import conversation?', `Copy ${data.messages.length} messages to ${dest} on ${REMOTE_HOST || 'this computer'}? The text will be available to the model when you continue. Only import transcripts you trust.`, 'Import')) return
    const { thread } = await call('thread/handoff', { projectId, name: data.name, messages: data.messages })
    s.applyNotification('thread/started', { thread })
    await s.selectThread(thread.id)
  } catch (e) { toast((e as Error).message, 'error') }
}

/** Start a turn (or queue/steer if busy). */
export async function sendMessage(threadId: string, input: UserInput[], opts: { mode?: TurnMode; steer?: boolean; onError?: () => void } = {}): Promise<void> {
  try {
    const r = await call('turn/start', { threadId, input, mode: opts.mode, ifBusy: opts.steer ? 'steer' : 'queue' })
    if (r.queued) toast('Queued; it will run when the current turn finishes.')
  } catch (e) {
    opts.onError?.()
    toast(`Send failed: ${(e as Error).message}`, 'error')
  }
}

export async function interrupt(threadId: string): Promise<void> {
  await call('turn/interrupt', { threadId }).catch(() => {})
}

// ------------------------------------------------------------- undo stack
// Client-side undo/redo for app actions (archive, pin, rename): Ctrl+Z and
// Ctrl+Shift+Z / Ctrl+Y outside text fields.

interface UndoEntry {
  label: string
  undo: () => Promise<unknown>
  redo?: () => Promise<unknown>
}
const undoStack: UndoEntry[] = []
const redoStack: UndoEntry[] = []

/** Record an undoable action; `redo` re-applies it after an undo. A new action clears the redo stack. */
export function pushUndo(label: string, undo: () => Promise<unknown>, redo?: () => Promise<unknown>): void {
  undoStack.push({ label, undo, redo })
  if (undoStack.length > 50) undoStack.shift()
  redoStack.length = 0
}

export async function undoLast(): Promise<void> {
  const e = undoStack.pop()
  if (!e) {
    toast('Nothing to undo')
    return
  }
  try {
    await e.undo()
    if (e.redo) redoStack.push(e)
    toast(`Undone: ${e.label}${e.redo ? ' · Ctrl+Shift+Z to redo' : ''}`)
  } catch (err) {
    toast(`Could not undo ${e.label}: ${(err as Error).message}`, 'error')
  }
}

export async function redoLast(): Promise<void> {
  const e = redoStack.pop()
  if (!e?.redo) {
    toast('Nothing to redo')
    return
  }
  try {
    await e.redo()
    undoStack.push(e)
    toast(`Redone: ${e.label}`)
  } catch (err) {
    toast(`Could not redo ${e.label}: ${(err as Error).message}`, 'error')
  }
}

export async function archiveThread(threadId: string): Promise<void> {
  const t = useApp.getState().threads[threadId]?.thread
  let removeWorktree = false
  if (t?.worktree) {
    removeWorktree = await confirmDialog('Archive thread', `Also remove its worktree at ${t.worktree.path}? A snapshot is kept so it can be restored.`, 'Remove worktree')
  }
  await call('thread/archive', { threadId, removeWorktree })
  pushUndo(
    'archive',
    async () => {
      await call('thread/unarchive', { threadId })
      await useApp.getState().selectThread(threadId)
    },
    async () => {
      await call('thread/archive', { threadId, removeWorktree: false })
      const s = useApp.getState()
      if (s.selectedThreadId === threadId) await s.selectThread(null)
    },
  )
  toast('Thread archived · Ctrl+Z to undo')
  const s = useApp.getState()
  if (s.selectedThreadId === threadId) await s.selectThread(null)
}

export async function renameThread(threadId: string): Promise<void> {
  const t = useApp.getState().threads[threadId]?.thread
  const before = t?.name ?? null
  const name = await promptText('Rename thread', before ?? '')
  if (name == null || name === before) return
  await call('thread/update', { threadId, name })
  pushUndo('rename', () => call('thread/update', { threadId, name: before ?? '' }), () => call('thread/update', { threadId, name }))
}

export async function togglePin(threadId: string): Promise<void> {
  const t = useApp.getState().threads[threadId]?.thread
  const pinned = !t?.pinned
  await call('thread/update', { threadId, pinned })
  pushUndo(pinned ? 'pin' : 'unpin', () => call('thread/update', { threadId, pinned: !pinned }), () => call('thread/update', { threadId, pinned }))
}

export async function markUnread(threadId: string, unread = true): Promise<void> {
  await call('thread/update', { threadId, unread })
}

// ------------------------------------------------------------ thread sections

function projectById(projectId: string) {
  return useApp.getState().projects.find((p) => p.id === projectId)
}

async function saveSections(projectId: string, sections: { id: string; name: string; collapsed: boolean }[]): Promise<{ id: string; name: string }[] | null> {
  try {
    const r = await call('project/update', { id: projectId, sections })
    return r.project.sections
  } catch (e) {
    toast((e as Error).message, 'error')
    return null
  }
}

/** Ask for a name and add a section to the project. Returns the new section's id. */
export async function newSection(projectId: string): Promise<string | null> {
  const p = projectById(projectId)
  if (!p) return null
  const name = (await promptText('New section'))?.trim()
  if (!name) return null
  const saved = await saveSections(projectId, [...p.sections, { id: '', name, collapsed: false }])
  return saved?.find((s) => s.name.toLowerCase() === name.toLowerCase())?.id ?? null
}

export async function renameSection(projectId: string, sectionId: string): Promise<void> {
  const p = projectById(projectId)
  const cur = p?.sections.find((s) => s.id === sectionId)
  if (!p || !cur) return
  const name = (await promptText('Rename section', cur.name))?.trim()
  if (!name || name === cur.name) return
  await saveSections(projectId, p.sections.map((s) => (s.id === sectionId ? { ...s, name } : s)))
}

/** Delete a section; its threads go back to the project's ungrouped list. */
export async function deleteSection(projectId: string, sectionId: string): Promise<void> {
  const p = projectById(projectId)
  if (!p) return
  await saveSections(projectId, p.sections.filter((s) => s.id !== sectionId))
}

export async function moveSection(projectId: string, sectionId: string, by: -1 | 1): Promise<void> {
  const p = projectById(projectId)
  if (!p) return
  const from = p.sections.findIndex((s) => s.id === sectionId)
  const to = from + by
  if (from < 0 || to < 0 || to >= p.sections.length) return
  const next = [...p.sections]
  ;[next[from], next[to]] = [next[to], next[from]]
  await saveSections(projectId, next)
}

export async function toggleSection(projectId: string, sectionId: string): Promise<void> {
  const p = projectById(projectId)
  if (!p) return
  await saveSections(projectId, p.sections.map((s) => (s.id === sectionId ? { ...s, collapsed: !s.collapsed } : s)))
}

/** File a thread under a section of its project (`''` takes it out). */
export async function setThreadSection(threadId: string, sectionId: string): Promise<void> {
  const before = useApp.getState().threads[threadId]?.thread.sectionId ?? ''
  if (before === sectionId) return
  try {
    await call('thread/update', { threadId, sectionId })
    pushUndo('move to section', () => call('thread/update', { threadId, sectionId: before }), () => call('thread/update', { threadId, sectionId }))
  } catch (e) {
    toast((e as Error).message, 'error')
  }
}

/** Create a section and file the thread under it in one go. */
export async function moveToNewSection(threadId: string): Promise<void> {
  const projectId = useApp.getState().threads[threadId]?.thread.projectId
  if (!projectId) return
  const id = await newSection(projectId)
  if (id) await setThreadSection(threadId, id)
}

// ------------------------------------------------------------ IDE context

/** Turn the IDE context on or off for a thread (or, without one, for new threads). */
export async function setIdeContext(threadId: string | null, on: boolean): Promise<void> {
  if (!threadId) {
    useApp.getState().setUi({ newThreadIdeContext: on })
    toast(on ? 'IDE context on for new threads' : 'IDE context off for new threads')
    return
  }
  try {
    await call('thread/update', { threadId, ideContext: on })
    if (!on) return toast('IDE context off for this thread')
    const r = await call('ide/context', { threadId })
    const file = r.context?.activeFile?.split(/[\\/]/).pop()
    toast(r.context ? `IDE context on · ${r.context.editor || 'editor'}${file ? `: ${file}` : ''}` : 'IDE context on · no editor is reporting for this folder yet')
  } catch (e) {
    toast((e as Error).message, 'error')
  }
}

export async function forkThread(threadId: string, turnId?: string, runMode: RunMode = 'local', side = false): Promise<void> {
  try {
    const r = await call('thread/fork', { threadId, turnId, runMode, kind: side ? 'side' : 'normal', ephemeral: side })
    const s = useApp.getState()
    s.applyNotification('thread/started', { thread: r.thread })
    await s.selectThread(r.thread.id)
  } catch (e) {
    toast(`Fork failed: ${(e as Error).message}`, 'error')
  }
}

export async function addProjectFromDialog(): Promise<string | null> {
  if (isRemote) {
    // the folder is on the remote machine: there is nothing to browse from here
    const folder = (await promptText(`Project folder on ${REMOTE_HOST} (full path)`))?.trim()
    if (!folder) return null
    return addProject([folder])
  }
  const folders = await window.odex.dialog.openFolder({ multi: true })
  if (!folders.length) return null
  return addProject(folders)
}

/** Ask for an ssh host and open a window whose engine runs there. */
export async function openRemoteHost(host?: string): Promise<void> {
  const settings = useApp.getState().settings
  const recent = settings?.remoteHosts ?? []
  const wanted = (host ?? (await promptText('SSH host (user@server, or a name from your ssh config)', recent[0]?.host ?? '')))?.trim()
  if (!wanted) return
  const known = recent.find((h) => h.host === wanted)
  try {
    await window.odex.win.openRemote(wanted, known?.command)
    // most recent first, without duplicates
    await useApp.getState().setSettings({ remoteHosts: [{ host: wanted, command: known?.command }, ...recent.filter((h) => h.host !== wanted)].slice(0, 8) })
  } catch (e) {
    toast((e as Error).message, 'error')
  }
}

export async function addProject(folders: string[]): Promise<string | null> {
  const trust = await call('trust/check', { path: folders[0] })
  if (trust.unknown) {
    const ok = await confirmDialog(
      'Trust this folder?',
      `Odex can load this folder's project configuration (.odex/: settings, hooks, actions, skills).${trust.hasOdexDir ? ' This folder has an .odex directory.' : ''} Only trust folders you control. Untrusted projects still work, but their .odex config is ignored.`,
      'Trust folder',
    )
    await call('trust/set', { path: folders[0], trusted: ok })
  }
  const r = await call('project/add', { folders, create: false })
  await useApp.getState().refreshProjects()
  useApp.getState().setUi({ newThreadProjectId: r.project.id })
  return r.project.id
}

/** A search match's absolute path (`fs/search` paths are relative to their root). */
export function matchPath(m: { path: string; root: string }): { abs: string; rel: string } {
  const isAbs = /^([a-zA-Z]:[\\/]|[\\/])/.test(m.path)
  if (isAbs) {
    const rel = m.path.toLowerCase().startsWith(m.root.toLowerCase()) ? m.path.slice(m.root.length).replace(/^[\\/]/, '') : m.path
    return { abs: m.path, rel }
  }
  const sep = m.root.includes('\\') ? '\\' : '/'
  return { abs: `${m.root.replace(/[\\/]+$/, '')}${sep}${m.path.replace(/\//g, sep)}`, rel: m.path }
}

/** `http://host:8000` → `http://host:8000/v1` (vLLM serves the OpenAI API under /v1). */
export function normalizeBaseUrl(raw: string): string {
  const t = raw.trim().replace(/\/+$/, '')
  if (!t) return t
  try {
    const u = new URL(/^\w+:\/\//.test(t) ? t : `http://${t}`)
    if (u.pathname === '/' || u.pathname === '') u.pathname = '/v1'
    return u.toString().replace(/\/+$/, '')
  } catch {
    return t
  }
}

export function copy(text: string, what = 'Copied'): void {
  void navigator.clipboard.writeText(text)
  toast(what)
}

export function openSettings(panel = 'general'): void {
  useApp.getState().setUi({ view: 'settings', settingsPanel: panel })
}

export async function openOdive() {
  try {
    await window.odex.win.odive()
  } catch (e) {
    toast(`Could not open Odive: ${(e as Error).message}`, 'error')
  }
}

/** Show the assistant page, optionally on one of its tabs. */
export function openAssistant(tab?: import('@/store/app').AssistantTab): void {
  if (tab) useApp.setState({ assistantTab: tab })
  useApp.getState().setUi({ view: 'assistant' })
}

/** Send a message to the assistant: into `threadId` when that is an assistant conversation, else a new one. */
export async function askAssistant(text: string, threadId?: string | null): Promise<string | null> {
  const t = text.trim()
  if (!t) return null
  const cur = threadId ? useApp.getState().threads[threadId]?.thread : undefined
  const reuse = cur?.kind === 'assistant' && !cur.archived
  const id = reuse ? cur.id : await createThread({ kind: 'assistant' })
  if (!id) return null
  if (reuse) await useApp.getState().selectThread(id)
  await sendMessage(id, [{ type: 'text', text: t }])
  return id
}

export function openSidePanel(tab: import('@/store/app').SidePanelTab): void {
  useApp.getState().setUi({ sidePanelOpen: true, sidePanelTab: tab })
}

/** `30m`, `1h30m`, `90s`, `2h`, `45` (minutes) → seconds; null if unparsable. */
export function parseDuration(raw: string): number | null {
  const t = raw.trim().toLowerCase().replace(/\s+/g, '')
  if (!t) return null
  const duration = /^\d+(\.\d+)?$/.test(t) ? `${t}m` : t
  if (!/^(\d+(\.\d+)?[dhms])+$/.test(duration)) return null
  let total = 0
  for (const m of duration.matchAll(/(\d+(?:\.\d+)?)([dhms])/g)) total += Number(m[1]) * { d: 86400, h: 3600, m: 60, s: 1 }[m[2] as 'd' | 'h' | 'm' | 's']
  return Math.round(total) > 0 && Math.round(total) <= 0xffffffff ? Math.round(total) : null
}

/** `200k`, `1.5m`, `50000` → tokens; null if unparsable. */
export function parseTokenCount(raw: string): number | null {
  const m = /^(\d+(?:\.\d+)?)\s*([km]?)$/i.exec(raw.trim().replace(/[,_]/g, ''))
  if (!m) return null
  const unit = m[2].toLowerCase()
  const n = Number(m[1]) * (unit === 'k' ? 1_000 : unit === 'm' ? 1_000_000 : 1)
  return Math.round(n) > 0 && Number.isSafeInteger(Math.round(n)) ? Math.round(n) : null
}

/** 5400 → `1h30m`, 90 → `1m30s`. */
export function formatDuration(secs: number): string {
  const h = Math.floor(secs / 3600)
  const m = Math.floor((secs % 3600) / 60)
  const s = Math.floor(secs % 60)
  return [h ? `${h}h` : '', m ? `${m}m` : '', s ? `${s}s` : ''].filter(Boolean).join('') || '0m'
}

/** 200000 → `200k`, 1500000 → `1.5m`. */
export function formatTokenCount(n: number): string {
  if (n >= 1_000_000) return `${+(n / 1_000_000).toFixed(2)}m`
  if (n >= 1_000) return `${+(n / 1_000).toFixed(1)}k`
  return String(n)
}

export interface GoalArgs {
  objective: string
  persistent?: boolean
  swarmWorkers?: number
  /** undefined: not given; null: removed (`--time none`). */
  timeBudgetSecs?: number | null
  tokenBudget?: number | null
  error?: string
}

/** Parse `/goal` arguments: `--time 30m --tokens 200k objective…` (flags anywhere, `--time=30m` too, `none` removes a budget). */
export function parseGoalArgs(arg: string): GoalArgs {
  const words = arg.trim().split(/\s+/).filter(Boolean)
  const rest: string[] = []
  const out: GoalArgs = { objective: '' }
  for (let i = 0; i < words.length; i++) {
    if (words[i] === '--swarm' || words[i] === '--no-swarm' || words[i].startsWith('--swarm=')) {
      const value = words[i]
      if (value === '--no-swarm') out.swarmWorkers = 0
      else if (value === '--swarm') out.swarmWorkers = 3
      else if (/^--swarm=[2-8]$/.test(value)) out.swarmWorkers = Number(value.slice(8))
      else return { objective: '', error: 'Choose 2–8 workers with --swarm=3 or disable them with --no-swarm.' }
      continue
    }
    if (words[i] === '--persistent' || words[i] === '--no-persistent') {
      out.persistent = words[i] === '--persistent'
      continue
    }
    const m = /^--(time|tokens)(?:=(.*))?$/.exec(words[i])
    if (!m) {
      rest.push(words[i])
      continue
    }
    const v = m[2] ?? words[++i] ?? ''
    const none = /^(none|off|0)$/i.test(v)
    if (m[1] === 'time') {
      const secs = none ? null : parseDuration(v)
      if (secs === null && !none) return { objective: '', error: `Bad --time value "${v}" (try 30m, 1h30m, 90s)` }
      out.timeBudgetSecs = secs
    } else {
      const n = none ? null : parseTokenCount(v)
      if (n === null && !none) return { objective: '', error: `Bad --tokens value "${v}" (try 200k, 1.5m)` }
      out.tokenBudget = n
    }
  }
  out.objective = rest.join(' ')
  return out
}

/** Wait (up to `ms`) until the thread has no turn running. */
async function untilIdle(threadId: string, ms: number): Promise<void> {
  const busy = () => {
    const s = useApp.getState().threads[threadId]?.thread.status
    return s === 'running' || s === 'waitingApproval' || s === 'compacting' || s === 'reconnecting'
  }
  const until = Date.now() + ms
  while (busy() && Date.now() < until) await new Promise((r) => setTimeout(r, 100))
}

/** Roll the thread back to just before `turnId` (drops it and later turns) without resending. */
export async function rollbackTo(threadId: string, turnId: string, restoreFiles: boolean): Promise<boolean> {
  try {
    const t = useApp.getState().threads[threadId]?.thread
    if (t && (t.status === 'running' || t.status === 'waitingApproval' || t.status === 'compacting' || t.status === 'reconnecting')) await interrupt(threadId)
    await call('thread/rollback', { threadId, turnId, restoreFiles })
    await useApp.getState().loadThread(threadId)
    toast(restoreFiles ? 'Rolled back; files restored' : 'Rolled back')
    return true
  } catch (e) {
    toast(`Could not roll back: ${(e as Error).message}`, 'error')
    return false
  }
}

/** Show an image in the lightbox (zoom, save). */
export function openImage(src: string, name = 'image'): void {
  window.dispatchEvent(new CustomEvent('odex:lightbox', { detail: { src, name } }))
}

// Slash commands that installed plugins add (`commands/<name>.md`). The engine expands them when a
// message starts with one; the composer only needs their names for the `/` menu.
let pluginCommandCache: import('@shared/index').PluginCommandInfo[] | null = null
window.addEventListener('odex:plugins-changed', () => {
  pluginCommandCache = null
})

/** The plugin commands, if they were loaded already. */
export function cachedPluginCommands(): import('@shared/index').PluginCommandInfo[] | null {
  return pluginCommandCache
}

export async function pluginCommands(): Promise<import('@shared/index').PluginCommandInfo[]> {
  if (!pluginCommandCache) pluginCommandCache = (await call('plugins/commands', {}).catch(() => ({ commands: [] }))).commands
  return pluginCommandCache
}

/** Slash commands available in the composer. */
export interface SlashCommand {
  name: string
  description: string
  args?: string
  run: (threadId: string | null, arg: string) => Promise<void | boolean> | void
}

export const SLASH_COMMANDS: SlashCommand[] = [
  {
    name: 'swarm',
    description: 'Open a team of parallel agents',
    run: async (tid, arg) => {
      const s = useApp.getState()
      const current = tid ? s.threads[tid]?.draft : s.home.text
      const text = arg || current?.replace(/^\/swarm\b\s*/, '') || ''
      if (tid) s.patchThread(tid, { draft: text })
      else s.patchHome({ text })
      s.setUi({ sidePanelOpen: true, sidePanelTab: 'swarm', sidePanelLayout: 'split', swarmSetup: { threadId: tid, fresh: !!text.trim() } })
      return false
    },
  },
  {
    name: 'plan',
    description: 'Plan first: explore read-only and propose a plan for approval',
    args: '<task>',
    run: async (tid, arg) => {
      if (!arg.trim()) {
        // no task: turn plan mode on for the next message (the composer listens)
        if (!tid && useApp.getState().ui.view !== 'home') useApp.getState().setUi({ view: 'home' })
        window.dispatchEvent(new CustomEvent('odex:plan-mode', { detail: { on: true } }))
        return
      }
      const id = tid ?? (await createHomeThread())
      if (id) await sendMessage(id, [{ type: 'text', text: arg }], { mode: 'plan' })
    },
  },
  {
    name: 'goal',
    description: 'Work toward a goal. Add --persistent for checkpoints and --swarm for parallel workers. Use /goal pause, resume or clear.',
    args: '<objective> [--persistent] [--swarm=3] [--time 30m] [--tokens 200k]',
    run: async (tid, arg) => {
      const a = arg.trim()
      const control = !a || ['clear', 'pause', 'resume'].includes(a)
      const g = parseGoalArgs(a)
      if (g.error || (!tid && (control || !g.objective))) {
        toast(g.error ?? 'Give the goal an objective before starting a thread.', 'error')
        return false
      }
      const id = tid ?? (await createHomeThread())
      if (!id) return false
      const goal = useApp.getState().threads[id]?.thread.goal
      const live = goal && goal.status !== 'cleared' ? goal : null
      try {
        if (!a || a === 'clear') {
          await call('thread/goal/clear', { threadId: id })
          toast('Goal cleared')
          return
        }
        if (a === 'pause') return void (await call('thread/goal/pause', { threadId: id }))
        if (a === 'resume') return void (await call('thread/goal/resume', { threadId: id }))
        if (!g.objective && !live) return toast('Give the goal an objective: /goal [--time 30m] [--tokens 200k] <objective>', 'error')
        if (!g.objective && live) {
          // options alone: edit the current goal's budgets
          await call('thread/goal/set', {
            threadId: id,
            objective: live.objective,
            persistent: g.persistent,
            swarmWorkers: g.swarmWorkers,
            timeBudgetSecs: g.timeBudgetSecs !== undefined ? g.timeBudgetSecs : (live.timeBudgetSecs ?? null),
            tokenBudget: g.tokenBudget !== undefined ? g.tokenBudget : (live.tokenBudget ?? null),
            edit: true,
          })
          toast('Goal updated')
          return
        }
        await call('thread/goal/set', { threadId: id, objective: g.objective, persistent: g.persistent, swarmWorkers: g.swarmWorkers, timeBudgetSecs: g.timeBudgetSecs ?? null, tokenBudget: g.tokenBudget ?? null })
      } catch (e) {
        toast((e as Error).message, 'error')
      }
    },
  },
  {
    name: 'compact',
    description: 'Summarize the conversation to free context',
    args: '[focus]',
    run: async (tid, arg) => {
      if (!tid) return
      // a reply can show before its turn has ended: compact once it has, like a queued message
      await untilIdle(tid, 30_000)
      try {
        await call('thread/compact', { threadId: tid, focus: arg || undefined })
      } catch (e) {
        toast(`Couldn’t compact: ${(e as Error).message}`, 'error')
      }
    },
  },
  {
    name: 'review',
    description: 'Review changes with the reviewer model',
    args: '[base <branch> | commit <sha> | instructions]',
    run: async (tid, arg) => {
      if (!tid) return toast('Open a thread first')
      const a = arg.trim()
      let target: import('@shared/index').DiffTarget = { type: 'uncommitted' }
      let instructions: string | undefined
      if (a.startsWith('base ')) target = { type: 'base', branch: a.slice(5).trim() }
      else if (a.startsWith('commit ')) target = { type: 'commit', sha: a.slice(7).trim() }
      else if (a) instructions = a
      try {
        await call('review/start', { threadId: tid, target, instructions })
      } catch (e) {
        toast((e as Error).message, 'error')
      }
    },
  },
  {
    name: 'init',
    description: 'Generate or improve AGENTS.md for this project',
    run: async (tid) => {
      const id = tid ?? (await createHomeThread())
      if (!id) return false
      await call('thread/initAgentsMd', { threadId: id })
    },
  },
  {
    name: 'status',
    description: 'Show thread id, model, endpoint, token and context usage',
    run: (tid) => {
      if (tid) useApp.getState().setUi({ contextViewOpen: true })
      else toast('Open a thread to see its status')
    },
  },
  { name: 'context', description: 'Open the context view', run: () => useApp.getState().setUi({ contextViewOpen: true }) },
  {
    name: 'assistant',
    description: 'Open your personal assistant, or ask it something',
    args: '[message]',
    run: async (tid, arg) => {
      if (arg.trim()) await askAssistant(arg, tid)
      else openAssistant()
    },
  },
  {
    name: 'remember',
    description: 'Have the assistant remember something about you',
    args: '<fact>',
    run: async (_tid, arg) => {
      if (!arg.trim()) return openAssistant('memory')
      try {
        await call('assistant/memoryAdd', { text: arg.trim() })
        toast('Remembered.', 'success')
      } catch (e) {
        toast(`Could not remember that: ${(e as Error).message}`, 'error')
      }
    },
  },
  {
    name: 'forget',
    description: 'Have the assistant forget what it remembers about something',
    args: '<what>',
    run: async (_tid, arg) => {
      if (!arg.trim()) return openAssistant('memory')
      try {
        const r = await call('assistant/forget', { text: arg.trim() })
        toast(r.removed.length ? `Forgot ${r.removed.length} thing${r.removed.length === 1 ? '' : 's'}: ${r.removed.slice(0, 2).join('; ')}${r.removed.length > 2 ? '…' : ''}` : 'Nothing remembered matched that.')
      } catch (e) {
        toast(`Could not forget that: ${(e as Error).message}`, 'error')
      }
    },
  },
  {
    name: 'remind',
    description: 'Set a reminder through the assistant',
    args: '<when and what, e.g. tomorrow 9am call the dentist>',
    run: async (tid, arg) => {
      if (!arg.trim()) return openAssistant('reminders')
      await askAssistant(`Remind me ${arg.trim()}`, tid)
    },
  },
  {
    name: 'tasks',
    description: "Open the assistant's task list, or add a task",
    args: '[new task]',
    run: async (_tid, arg) => {
      if (!arg.trim()) return openAssistant('tasks')
      try {
        await call('assistant/taskUpsert', { title: arg.trim(), done: false })
        toast('Task added.', 'success')
      } catch (e) {
        toast(`Could not add the task: ${(e as Error).message}`, 'error')
      }
    },
  },
  {
    name: 'briefing',
    description: 'Ask the assistant for a briefing on today',
    run: async (tid) => {
      await askAssistant('Give me my briefing for today: overdue tasks first, then what is due today, today\'s reminders and what is planned. Check connected apps for anything urgent if there are any. Keep it short.', tid)
    },
  },
  { name: 'mcp', description: 'Show MCP server status', run: () => openSettings('mcp') },
  { name: 'plugins', description: 'Browse and install plugins (skills, commands, MCP servers)', run: () => openSettings('plugins') },
  { name: 'model', description: 'Choose the model for this thread', run: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'model' })) },
  { name: 'thinking', description: 'Choose the thinking mode (off, on, or a level)', run: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'effort' })) },
  { name: 'reasoning', description: 'Choose the thinking mode (same as /thinking)', run: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'effort' })) },
  { name: 'permissions', description: 'Choose the permission mode', run: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'permission' })) },
  {
    name: 'memories',
    description: 'Memories for this thread: on, off, or generate (propose memories from this thread now)',
    args: '[on | off | generate]',
    run: async (tid, arg) => {
      if (!tid) return openSettings('memories')
      const a = arg.trim().toLowerCase()
      const t = useApp.getState().threads[tid]?.thread
      try {
        if (a === 'generate' || a === 'gen') {
          toast('Looking for memories in this thread…')
          const r = await call('memory/propose', { threadId: tid })
          toast(r.memories.length ? `Proposed ${r.memories.length} ${r.memories.length === 1 ? 'memory' : 'memories'} · review in Settings → Memories` : 'No new memories found in this thread')
          return
        }
        const on = a === 'on' ? true : a === 'off' ? false : a ? null : !t?.memoriesEnabled
        if (on === null) return toast('Usage: /memories [on | off | generate]', 'error')
        await call('thread/update', { threadId: tid, memoriesEnabled: on })
        toast(`Memories ${on ? 'on' : 'off'} for this thread`)
      } catch (e) {
        toast((e as Error).message, 'error')
      }
    },
  },
  {
    name: 'ide-context',
    description: 'Include what your editor shows (active file, selection, open files) with each message',
    args: '[on | off]',
    run: async (tid, arg) => {
      const a = arg.trim().toLowerCase()
      const s = useApp.getState()
      const cur = tid ? !!s.threads[tid]?.thread.ideContext : s.ui.newThreadIdeContext
      const on = a === 'on' ? true : a === 'off' ? false : a ? null : !cur
      if (on === null) return toast('Usage: /ide-context [on | off]', 'error')
      await setIdeContext(tid, on)
    },
  },
  {
    name: 'approve',
    description: 'Allow the action automatic review denied (once)',
    run: async (tid) => {
      if (!tid) return
      try {
        await call('thread/approveOverride', { threadId: tid })
      } catch (e) {
        toast((e as Error).message, 'error')
      }
    },
  },
  { name: 'skills', description: 'Manage skills', run: () => openSettings('skills') },
  {
    name: 'local',
    description: 'Run new threads in the project folder',
    run: () => {
      useApp.getState().setUi({ newThreadRunMode: 'local' })
      toast('New threads run locally')
    },
  },
  {
    name: 'worktree',
    description: 'Run new threads in a git worktree',
    run: () => {
      useApp.getState().setUi({ newThreadRunMode: 'worktree' })
      toast('New threads run in a worktree')
    },
  },
  { name: 'project', description: 'Choose the project for new threads', run: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'project' })) },
  {
    name: 'fork',
    description: 'Fork this thread (to a new thread, or `worktree`)',
    args: '[worktree]',
    run: async (tid, arg) => {
      if (tid) await forkThread(tid, undefined, arg.trim() === 'worktree' ? 'worktree' : 'local')
    },
  },
  {
    name: 'side',
    description: 'Open a temporary side chat',
    run: async (tid) => {
      if (tid) await forkThread(tid, undefined, 'local', true)
    },
  },
  {
    name: 'task',
    description: 'Start a thread without a project',
    run: async () => {
      useApp.getState().setUi({ newThreadProjectId: null })
      await useApp.getState().selectThread(null)
    },
  },
  {
    name: 'new',
    description: 'Start a new thread in the same project',
    run: async (tid) => {
      const t = tid ? useApp.getState().threads[tid]?.thread : undefined
      useApp.getState().setUi({ newThreadProjectId: t?.projectId ?? useApp.getState().ui.newThreadProjectId })
      await useApp.getState().selectThread(null)
    },
  },
  {
    name: 'doctor',
    description: "Run Doctor (quick checks) for this thread's model",
    run: (tid) => {
      const st = useApp.getState()
      const model = (tid ? st.threads[tid]?.thread.model : null) ?? st.roles.main ?? undefined
      window.dispatchEvent(new CustomEvent('odex:doctor', { detail: { model } }))
    },
  },
  {
    name: 'clear',
    description: 'Start fresh in this project',
    run: async (tid) => {
      const t = tid ? useApp.getState().threads[tid]?.thread : undefined
      useApp.getState().setUi({ newThreadProjectId: t?.projectId ?? null })
      await useApp.getState().selectThread(null)
    },
  },
]
