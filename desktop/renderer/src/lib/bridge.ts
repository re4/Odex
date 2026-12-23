// The bridge between the UI and the native host (`src-tauri`): `window.odex`.
//
// Calls go out as `odex_call(id, cmd, args)`. Everything the host says comes
// back on one ordered channel per window: results of this window's calls and
// events (engine notifications, terminal output, settings changes, …), so a
// result never overtakes the notifications the engine sent before it.

import { isRemote as remoteFiles } from './remote'
import { Channel, invoke } from '@tauri-apps/api/core'
import type { DesktopSettings, UpdateState } from '@shared/desktop'

type Listener<T> = (payload: T) => void
export type RogueProfile = { email: string; keyName: string }

interface Boot {
  platform: 'win32' | 'darwin' | 'linux'
  label: string
  e2e: boolean
  dev: boolean
  version: string
}

type HostMessage = { c: string; p: unknown } | { r: number; ok: true; v?: unknown } | { r: number; ok: false; e?: string; code?: number }

const boot: Boot = (window as unknown as { __ODEX_BOOT__?: Boot }).__ODEX_BOOT__ ?? {
  platform: /Mac/.test(navigator.platform) ? 'darwin' : /Win/.test(navigator.platform) ? 'win32' : 'linux',
  label: 'main',
  e2e: false,
  dev: true,
  version: '',
}

// ------------------------------------------------------------------ transport

const listeners = new Map<string, Set<Listener<any>>>()
const pending = new Map<number, { resolve: (v: any) => void; reject: (e: Error) => void }>()
/** Events kept until the UI starts listening (a link can arrive before the app has mounted). */
const HELD = new Set(['odex:deeplink'])
const held = new Map<string, unknown[]>()
let seq = 0

function emit(channel: string, payload: unknown): void {
  const set = listeners.get(channel)
  if (!set || set.size === 0) {
    if (HELD.has(channel)) held.set(channel, [...(held.get(channel) ?? []), payload])
    return
  }
  for (const cb of [...set]) {
    try {
      cb(payload)
    } catch (e) {
      console.error(e)
    }
  }
}

const channel = new Channel<HostMessage[]>()
channel.onmessage = (batch) => {
  for (const m of batch) {
    if ('r' in m) {
      const p = pending.get(m.r)
      if (!p) continue
      pending.delete(m.r)
      if (m.ok) p.resolve(m.v)
      else {
        const err = new Error(m.e || 'request failed') as Error & { code?: number }
        err.code = m.code
        p.reject(err)
      }
    } else {
      emit(m.c, m.p)
    }
  }
}
const attached = invoke('odex_attach', { channel })

/** Call a host command. Trailing `undefined` arguments are dropped (as IPC did). */
function call<T = unknown>(cmd: string, ...args: unknown[]): Promise<T> {
  while (args.length && args[args.length - 1] === undefined) args.pop()
  const id = ++seq
  return new Promise<T>((resolve, reject) => {
    pending.set(id, { resolve, reject })
    attached
      .then(() => invoke('odex_call', { id, cmd, args }))
      .catch((e) => {
        pending.delete(id)
        reject(e instanceof Error ? e : new Error(String(e)))
      })
  })
}

function on<T>(name: string, cb: Listener<T>): () => void {
  let set = listeners.get(name)
  if (!set) listeners.set(name, (set = new Set()))
  set.add(cb)
  const queued = held.get(name)
  if (queued?.length) {
    held.delete(name)
    queueMicrotask(() => queued.forEach((p) => cb(p as T)))
  }
  return () => {
    set.delete(cb)
  }
}

// ------------------------------------------------------------------------ api

type ServerRequest = { id: number; method: string; params: any }

async function workspaceFile<T>(operation: string, path: string, maxBytes?: number): Promise<T> {
  const result = await call<{ value: T }>('odex:request', 'workspace/file', { operation, path, maxBytes })
  return result.value
}

let currentBrowserScope = ''

const api = {
  /** Call an engine JSON-RPC method. */
  request: (method: string, params?: unknown): Promise<unknown> => call('odex:request', method, params ?? {}),
  onNotification: (cb: Listener<{ method: string; params: any }>) => on('odex:notification', cb),
  /** Requests from the engine (approvals, elicitations). Requests that are already open are replayed. */
  onServerRequest: (cb: Listener<ServerRequest>) => {
    const seen = new Set<number>()
    const once = (r: ServerRequest) => {
      if (seen.has(r.id)) return
      seen.add(r.id)
      cb(r)
    }
    const off = on<ServerRequest>('odex:server-request', once)
    void call<ServerRequest[]>('odex:server-requests').then(
      (open) => open.forEach(once),
      () => {},
    )
    return off
  },
  onServerRequestResolved: (cb: Listener<number>) => on('odex:server-request-resolved', cb),
  respond: (id: number, result?: unknown, error?: string) => call<void>('odex:server-response', id, result ?? null, error),
  onEngineState: (cb: Listener<{ state: string; error?: string | null; init?: any }>) => on('odex:engine-state', cb),
  engineInfo: () => call<{ state: string; error?: string | null; init?: any; remote?: { host: string; command: string } }>('odex:engine-info'),
  restartEngine: () => call<void>('odex:engine-restart'),
  onCommand: (cb: Listener<{ command: string; threadId?: string }>) => on('odex:command', cb),
  onDeepLink: (cb: Listener<string>) => on('odex:deeplink', cb),
  onAppshot: (cb: Listener<any>) => on('odex:appshot', cb),
  onKillSwitch: (cb: Listener<boolean>) => on('odex:kill-switch', cb),
  onNativeTheme: (cb: Listener<'dark' | 'light'>) => on('odex:native-theme', cb),

  settings: {
    get: () => call<DesktopSettings>('settings:get'),
    set: (patch: Record<string, unknown>) => call<DesktopSettings>('settings:set', patch),
    onChange: (cb: Listener<any>) => on('odex:settings', cb),
  },
  secrets: {
    set: (key: string, value: string | null) => call<void>('secrets:set', key, value),
    has: (key: string) => call<boolean>('secrets:has', key),
  },
  rogue: {
    account: () => call<RogueProfile | null>('rogue:account'),
    connect: () => call<RogueProfile | null>('rogue:connect'),
    cancel: () => call<void>('rogue:cancel'),
    disconnect: () => call<void>('rogue:disconnect'),
  },
  terminals: {
    create: (opts: { threadId?: string | null; cwd?: string; shell?: string; cols?: number; rows?: number; title?: string; env?: Record<string, string> }) =>
      call<any>('term:create', { ...opts, browserScope: currentBrowserScope }),
    run: (opts: { threadId?: string | null; cwd: string; command: string; title?: string; env?: Record<string, string>; detectUrls?: boolean }) => call<any>('term:run', { ...opts, browserScope: currentBrowserScope }),
    write: (id: string, data: string) => call<void>('term:write', id, data),
    resize: (id: string, cols: number, rows: number) => call<void>('term:resize', id, cols, rows),
    kill: (id: string) => call<void>('term:kill', id),
    list: (threadId?: string | null) => call<any>('term:list', threadId),
    buffer: (id: string) => call<string>('term:buffer', id),
    onData: (cb: Listener<{ id: string; data: string }>) => on('odex:terminal-data', cb),
    onExit: (cb: Listener<{ id: string; exitCode: number }>) => on('odex:terminal-exit', cb),
  },
  browser: {
    setScope: (scope: string) => {
      if (scope === currentBrowserScope) return
      currentBrowserScope = scope
      void call<void>('browser:scope', scope)
    },
    state: () => call<any>('browser:state'),
    newTab: (url?: string) => call<string | null>('browser:new', url ?? '', currentBrowserScope),
    show: (id: string | null) => call<void>('browser:show', id, currentBrowserScope),
    setBounds: (b: { x: number; y: number; width: number; height: number } | null, scope = currentBrowserScope) => call<void>('browser:bounds', b, scope),
    navigate: (id: string, url: string) => call<void>('browser:navigate', id, url),
    command: (id: string, cmd: 'back' | 'forward' | 'reload' | 'hardReload' | 'stop' | 'devtools') => call<void>('browser:command', id, cmd),
    close: (id: string) => call<void>('browser:close', id),
    pick: (id: string) => call<any>('browser:pick', id),
    pickCancel: (id: string) => call<void>('browser:pickCancel', id),
    /** App shortcuts pressed while a page had focus (e.g. "Mod+K"). */
    onKey: (cb: Listener<{ tabId: string; keys: string }>) => on('odex:browser-key', cb),
    history: () => call<any>('browser:history'),
    clearHistory: (since?: number, scope = currentBrowserScope) => call<void>('browser:clearHistory', since, scope),
    clearData: (scope = currentBrowserScope) => call<void>('browser:clearData', scope),
    onState: (cb: Listener<any>) => on<any>('odex:browser-state', state => {
      if (state.scope === currentBrowserScope) cb(state)
    }),
    onOpen: (cb: () => void) => on<string>('odex:browser-open', scope => {
      if (scope === currentBrowserScope) cb()
    }),
  },
  speechWarm: () => call<void>('speech:warm'),
  speechPreview: (pcm: string, live: boolean, language: string, id: string, offset: number) =>
    call<{ text: string; device?: 'cpu' | 'vulkan'; reset?: boolean }>('speech:preview', pcm, live, language, id, offset),
  transcribe: (pcm: string, live = false, language?: string, id?: string) =>
    call<string>('speech:transcribe', pcm, live, language, id),
  testNotification: () => call<void>('notifications:test'),
  dialog: {
    openFolder: (opts?: { multi?: boolean }) => call<string[]>('dialog:openFolder', opts),
    openFiles: () => call<string[]>('dialog:openFiles'),
    /** Save a data URL (or text) to a file the user picks; resolves to the path, or null if cancelled. */
    saveFile: (opts: { defaultName: string; dataUrl?: string; text?: string }) => call<string | null>('dialog:saveFile', opts),
    /** "Save as…": copy a file on disk where the user picks; resolves to the new path, or null if cancelled. */
    saveCopy: async (src: string, opts?: { title?: string }) => {
      if (!remoteFiles) return call<string | null>('dialog:saveCopy', src, opts)
      const file = await workspaceFile<any>('read', src, 8_000_000)
      if (file.kind !== 'text' && file.kind !== 'media') throw new Error('Only text and supported images up to 8 MB can be copied.')
      const defaultName = src.split(/[\\/]/).pop() || 'download'
      const content = file.kind === 'media' ? { dataUrl: file.dataUrl } : { text: file.text }
      return call<string | null>('dialog:saveFile', { defaultName, ...content })
    },
  },
  /** Live HTML previews: a sandboxable URL that serves the file and its folder's assets. */
  preview: {
    url: (file: string) => call<string>('preview:url', file),
  },
  shell: {
    openExternal: (url: string) => call<void>('shell:openExternal', url),
    openPath: (p: string) => remoteFiles ? Promise.resolve('Remote paths cannot be opened locally') : call<string>('shell:openPath', p),
    showItem: (p: string) => remoteFiles ? Promise.resolve() : call<void>('shell:showItem', p),
    /** Move a file to the Recycle Bin / Trash. */
    trashItem: (p: string) => remoteFiles ? Promise.reject<void>(new Error('Remote files are read-only')) : call<void>('shell:trashItem', p),
    openInEditor: (p: string, line?: number) => remoteFiles ? Promise.resolve('Remote paths cannot be opened locally') : call<string>('shell:openInEditor', p, line),
  },
  fs: {
    /**
     * Absolute path of a dropped/pasted `File` ('' for in-memory files). The webview doesn't expose
     * paths to the page; the host reads them off the `File` object itself (WebView2).
     */
    pathForFile: async (file: File): Promise<string> => {
      const webview = (window as unknown as { chrome?: { webview?: { postMessageWithAdditionalObjects?: (m: unknown, o: unknown[]) => void } } }).chrome?.webview
      if (!webview?.postMessageWithAdditionalObjects) return ''
      const token = `${Date.now().toString(36)}-${Math.random().toString(36).slice(2)}`
      try {
        // A string, shaped like the webview's own IPC messages: the host's handlers run in order and
        // stop at the first one that rejects a message, and the IPC handler only takes strings. (It
        // then ignores this one; ours reads the token and the File's path.)
        const envelope = JSON.stringify({ cmd: 'odex-files', callback: 0, error: 0, payload: { odexFiles: token }, __TAURI_INVOKE_KEY__: '' })
        webview.postMessageWithAdditionalObjects(envelope, [file])
      } catch {
        // not a file on disk (e.g. a pasted screenshot)
        return ''
      }
      const paths = await call<string[]>('fs:droppedPaths', token).catch(() => [] as string[])
      return paths[0] ?? ''
    },
    readPickedFile: (p: string, maxBytes: number) => call<any>('fs:read', p, maxBytes),
    read: (p: string, maxBytes?: number) => remoteFiles ? workspaceFile<any>('read', p, maxBytes) : call<any>('fs:read', p, maxBytes),
    write: (p: string, text: string) => remoteFiles ? Promise.reject<number>(new Error('Remote files are read-only')) : call<number>('fs:write', p, text),
    exists: (p: string) => remoteFiles ? workspaceFile<{ exists: boolean }>('stat', p).then((s) => s.exists) : call<boolean>('fs:exists', p),
    /** Directory entries (unfiltered) with size/mtime. */
    list: (dir: string) => remoteFiles ? workspaceFile<Array<{ name: string; path: string; isDir: boolean; isSymlink: boolean; size: number; mtime: number }>>('list', dir) : call<Array<{ name: string; path: string; isDir: boolean; isSymlink: boolean; size: number; mtime: number }>>('fs:list', dir),
    stat: (p: string) => remoteFiles ? workspaceFile<{ exists: boolean; isDir: boolean; size: number; mtime: number; real: string }>('stat', p) : call<{ exists: boolean; isDir: boolean; size: number; mtime: number; real: string }>('fs:stat', p),
    /** Watch a directory (recursive where native) or file (polled); ref-counted; events arrive via `onChange`. */
    watch: (p: string, ignore?: string[]) => remoteFiles ? Promise.resolve(null) : call<'recursive' | 'flat' | 'file' | null>('fs:watch', p, ignore),
    unwatch: (p: string) => remoteFiles ? Promise.resolve() : call<void>('fs:unwatch', p),
    onChange: (cb: Listener<{ path: string; names: string[]; all?: boolean }>) => on('odex:fs-changed', cb),
  },
  win: {
    /** Pop-out window for a thread; `panel: 'review'` shows only its review panel (detached review). */
    newWindow: (threadId?: string, panel?: 'review') => call<void>('win:new', threadId ?? null, panel),
    /** Open (or focus) the Quick Chat window. */
    quickChat: () => call<void>('win:quickChat'),
    odive: () => call<void>('win:odive'),
    odiveHeight: (height: number) => call<void>('win:odiveHeight', height),
    odiveSettings: (section: 'computer-use' | 'models' = 'computer-use') => call<void>('win:odiveSettings', section),
    odiveClear: () => call<void>('win:odiveClear'),
    minimize: () => call<void>('win:minimize'),
    /** Open a window whose engine runs on `host`, over ssh. `command` starts the engine there (default: `odex-engine app-server`). */
    openRemote: (host: string, command?: string) => call<string>('remote:open', host, command ?? null),
    /** Show a thread in the main window. */
    openInMain: (threadId: string) => call<void>('win:openInMain', threadId),
    alwaysOnTop: (on: boolean) => call<void>('win:alwaysOnTop', on),
    close: () => call<void>('win:close'),
    zoom: (factor: number) => call<void>('win:zoom', factor),
    fullscreen: () => call<void>('win:fullscreen'),
  },
  app: {
    info: () => call<{ version: string; platform: string; odexHome: string; isPackaged: boolean; logs: string }>('app:info'),
    quit: () => call<void>('app:quit'),
    killSwitch: (on?: boolean) => call<void>('app:killSwitch', on),
    killSwitchState: () => call<boolean>('app:killSwitchState'),
    theme: () => call<'dark' | 'light'>('app:theme'),
  },
  /** App updates from the GitHub releases page (src-tauri/src/updater.rs). */
  updates: {
    state: () => call<UpdateState>('update:state'),
    /** Check now; resolves once the check is done (a download may continue in the background). */
    check: () => call<UpdateState>('update:check'),
    download: () => call<void>('update:download'),
    /** Quit, install the downloaded update and relaunch. */
    install: () => call<void>('update:install'),
    onState: (cb: Listener<UpdateState>) => on('odex:update-state', cb),
  },
  platform: boot.platform,
}

export type OdexApi = typeof api

// ------------------------------------------------------------ window chrome

interface WindowState {
  maximized: boolean
  fullscreen: boolean
  focused: boolean
}

const ICONS = {
  minimize: '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M0 5.5h10" fill="none" stroke="currentColor"/></svg>',
  maximize: '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><rect x=".5" y=".5" width="9" height="9" rx="1.2" fill="none" stroke="currentColor"/></svg>',
  restore:
    '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><rect x=".5" y="2.5" width="7" height="7" rx="1.2" fill="none" stroke="currentColor"/><path d="M2.5 2.5V1.7A1.2 1.2 0 0 1 3.7.5h4.6a1.2 1.2 0 0 1 1.2 1.2v4.6a1.2 1.2 0 0 1-1.2 1.2H7.5" fill="none" stroke="currentColor"/></svg>',
  close: '<svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true"><path d="M.5.5l9 9M9.5.5l-9 9" fill="none" stroke="currentColor"/></svg>',
}

const CHROME_CSS = `
#odex-window-controls { position: fixed; top: 0; right: 0; height: var(--titlebar-h, 38px); display: flex; z-index: 2147483000; -webkit-app-region: no-drag; color: #3c4150; }
:root[data-theme='dark'] #odex-window-controls { color: #c9ccd6; }
#odex-window-controls[data-fullscreen] { display: none; }
#odex-window-controls[data-blurred] button { color: color-mix(in srgb, currentColor 55%, transparent); }
#odex-window-controls button { all: unset; width: 46px; height: 100%; display: grid; place-items: center; color: inherit; -webkit-app-region: no-drag; }
#odex-window-controls button:hover { background: rgba(0, 0, 0, 0.06); }
#odex-window-controls button:active { background: rgba(0, 0, 0, 0.1); }
:root[data-theme='dark'] #odex-window-controls button:hover { background: rgba(255, 255, 255, 0.08); }
:root[data-theme='dark'] #odex-window-controls button:active { background: rgba(255, 255, 255, 0.05); }
/* over the (always dark) image viewer the glyphs are light, whatever the theme */
:root:has(.lightbox) #odex-window-controls { color: #e6e7ec; }
:root:has(.lightbox) #odex-window-controls button:hover { background: rgba(255, 255, 255, 0.1); }
#odex-window-controls button[data-act='close']:hover { background: #c42b1c; color: #fff; }
#odex-window-controls button[data-act='close']:active { background: #b3271a; color: #fff; }
`

/**
 * Minimize / maximize / close buttons. The window has no native frame (the UI draws its own title
 * bar), so the caption buttons that the OS used to overlay on it are drawn here, in the space the
 * title bar already leaves for them.
 */
function installWindowControls(): void {
  if (boot.platform === 'darwin') return
  const style = document.createElement('style')
  style.textContent = CHROME_CSS
  document.head.appendChild(style)
  const bar = document.createElement('div')
  bar.id = 'odex-window-controls'
  const button = (act: string, label: string, icon: string, run: () => void) => {
    const b = document.createElement('button')
    b.type = 'button'
    b.dataset.act = act
    b.tabIndex = -1
    b.setAttribute('aria-label', label)
    b.title = label
    b.innerHTML = icon
    b.addEventListener('click', run)
    bar.appendChild(b)
    return b
  }
  button('min', 'Minimize', ICONS.minimize, () => void call('win:minimize'))
  const max = button('max', 'Maximize', ICONS.maximize, () => void call('win:toggleMaximize'))
  button('close', 'Close', ICONS.close, () => void call('win:close'))
  const apply = (s: WindowState | null) => {
    if (!s) return
    max.innerHTML = s.maximized ? ICONS.restore : ICONS.maximize
    max.title = s.maximized ? 'Restore' : 'Maximize'
    max.setAttribute('aria-label', max.title)
    bar.toggleAttribute('data-fullscreen', s.fullscreen)
    bar.toggleAttribute('data-blurred', !s.focused)
  }
  on<WindowState>('odex:window-state', apply)
  void call<WindowState | null>('win:state').then(apply, () => {})
  const mount = () => document.body.appendChild(bar)
  if (document.body) mount()
  else document.addEventListener('DOMContentLoaded', mount, { once: true })
}

/** Dragging the window by the title bar where `-webkit-app-region` isn't honored (WebKit). */
function installDragFallback(): void {
  if (boot.platform === 'win32') return
  const inDragRegion = (target: EventTarget | null): boolean => {
    for (let el = target as HTMLElement | null; el && el !== document.body; el = el.parentElement) {
      if (el.matches('button, input, textarea, select, a, [contenteditable], .no-drag')) return false
      if (el.classList.contains('titlebar')) return true
    }
    return false
  }
  document.addEventListener('mousedown', (e) => {
    if (e.button !== 0 || !inDragRegion(e.target)) return
    if (e.detail === 2) void call('win:toggleMaximize')
    else void call('win:startDrag')
  })
}

function installChrome(): void {
  // styles that depend on where the window's caption buttons are key off this
  document.documentElement.dataset.platform = boot.platform
  if (boot.label !== 'odive') installWindowControls()
  installDragFallback()
  // No browser context menu: the UI shows its own menus where it has them.
  // (Development builds keep it on Shift+right-click, for Inspect.)
  window.addEventListener('contextmenu', (e) => {
    if (!(boot.dev && e.shiftKey)) e.preventDefault()
  })
}

;(window as unknown as { odex: OdexApi }).odex = api
if (boot.e2e) {
  // test hooks (host commands under `e2e:`; inert unless ODEX_E2E is set)
  ;(window as unknown as { __odexE2E: unknown }).__odexE2E = (cmd: string, ...args: unknown[]) => call(`e2e:${cmd}`, ...args)
}
installChrome()
