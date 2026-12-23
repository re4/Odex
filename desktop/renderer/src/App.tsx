import { lazy, Suspense, useEffect, useMemo, useState } from 'react'
import { Moon, PanelLeft, PanelRight, SquareTerminal, Sun } from 'lucide-react'
import { afterReady, isRunning, sessionScope, useApp } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import { useShortcuts } from '@/lib/shortcuts'
import * as A from '@/lib/actions'
import { Modal, ResizeHandle, Toasts } from '@/components/ui'
import { Sidebar } from '@/views/Sidebar'
import { ThreadHeader, ThreadView } from '@/views/ThreadView'
import { HomeView, RecentThreads } from '@/views/HomeView'
import { ServerRequests } from '@/views/ServerRequests'
import { Onboarding } from '@/views/Onboarding'
import { DetachedReview } from '@/panels/ReviewPanel'
import { openReview } from '@/panels/gitShared'
import { CommandPalette } from '@/views/CommandPalette'
import { ContextView } from '@/views/ContextView'
import { ActivityView } from '@/views/ActivityView'
import { AutomationsView } from '@/views/AutomationsView'
import { AssistantView } from '@/views/AssistantView'
import { SearchView } from '@/views/SearchView'
import { QuickChat } from '@/views/QuickChat'
import { Odive } from '@/views/Odive'
import { AskOdex } from '@/components/AskOdex'
import { ImageLightbox } from '@/components/ImageLightbox'
import { DoctorHost } from '@/views/DoctorModal'
import { UpdatePrompt } from '@/views/UpdatePrompt'
import { handleDeepLink } from '@/lib/deeplinks'
import { REMOTE_HOST } from '@/lib/remote'
import '@/styles/sidepanel.css'

// A chat-only session needn't load the terminal emulator or settings panels.
const SettingsView = lazy(async () => ({ default: (await import('@/views/settings/SettingsView')).SettingsView }))
const SidePanel = lazy(async () => ({ default: (await import('@/panels/SidePanel')).SidePanel }))
const BottomPanel = lazy(async () => ({ default: (await import('@/panels/BottomPanel')).BottomPanel }))

function applyTheme(): void {
  const s = useApp.getState().settings
  const root = document.documentElement
  if (!s) return
  const dark = s.theme === 'dark' || (s.theme === 'system' && window.matchMedia('(prefers-color-scheme: dark)').matches)
  root.dataset.theme = dark ? 'dark' : 'light'
  root.dataset.density = s.density
  // reducedMotion 'on' means less motion: data-motion='off' disables transitions
  root.dataset.motion = s.reducedMotion === 'system' ? '' : s.reducedMotion === 'on' ? 'off' : 'on'
  root.style.setProperty('--accent', s.accent)
  root.style.setProperty('--font-ui', s.uiFont)
  root.style.setProperty('--font-code', s.codeFont)
  root.style.setProperty('--font-size', `${s.fontSize}px`)
  // background / foreground overrides (Settings → General → Appearance)
  for (const [v, c] of [['--bg', s.bgColor], ['--fg', s.fgColor]] as const) {
    if (c) root.style.setProperty(v, c)
    else root.style.removeProperty(v)
  }
}

/** The Quick Chat window (`?quickchat=1`): thread view + composer for one projectless chat. */
const QUICK_CHAT = new URLSearchParams(location.search).has('quickchat')
const ODIVE = new URLSearchParams(location.search).has('odive')

function PromptHost() {
  const [p, setP] = useState<{ title: string; initial: string; resolve: (v: string | null) => void } | null>(null)
  const [c, setC] = useState<{ title: string; body: string; confirmLabel: string; danger: boolean; resolve: (v: boolean) => void } | null>(null)
  const [val, setVal] = useState('')
  useEffect(() => {
    const onPrompt = (e: Event) => {
      const d = (e as CustomEvent).detail
      setVal(d.initial)
      setP(d)
    }
    const onConfirm = (e: Event) => setC((e as CustomEvent).detail)
    window.addEventListener('odex:prompt', onPrompt)
    window.addEventListener('odex:confirm', onConfirm)
    return () => {
      window.removeEventListener('odex:prompt', onPrompt)
      window.removeEventListener('odex:confirm', onConfirm)
    }
  }, [])
  return (
    <>
      {p && (
        <Modal
          title={p.title}
          onClose={() => {
            p.resolve(null)
            setP(null)
          }}
          footer={
            <>
              <button className="btn" onClick={() => (p.resolve(null), setP(null))}>
                Cancel
              </button>
              <button className="btn btn-primary" onClick={() => (p.resolve(val), setP(null))}>
                OK
              </button>
            </>
          }
        >
          <input
            className="input"
            autoFocus
            value={val}
            onChange={(e) => setVal(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter') {
                p.resolve(val)
                setP(null)
              }
            }}
          />
        </Modal>
      )}
      {c && (
        <Modal
          title={c.title}
          onClose={() => (c.resolve(false), setC(null))}
          footer={
            <>
              <button className="btn" onClick={() => (c.resolve(false), setC(null))}>
                Cancel
              </button>
              <button className={`btn ${c.danger ? 'btn-danger' : 'btn-primary'}`} autoFocus onClick={() => (c.resolve(true), setC(null))}>
                {c.confirmLabel}
              </button>
            </>
          }
        >
          <p className="selectable" style={{ margin: 0, whiteSpace: 'pre-wrap' }}>
            {c.body}
          </p>
        </Modal>
      )}
    </>
  )
}

function TitleBar({ homeToolsRef }: { homeToolsRef: (node: HTMLDivElement | null) => void }) {
  const ui = useApp((s) => s.ui)
  const setUi = useApp((s) => s.setUi)
  const thread = useApp((s) => (s.selectedThreadId ? s.threads[s.selectedThreadId]?.thread : undefined))
  const engine = useApp((s) => s.engine)
  const mac = window.odex.platform === 'darwin'
  const sidebar = ui.sidebarOpen && !ui.popout
  const toggleTheme = () => {
    const theme = document.documentElement.dataset.theme === 'dark' ? 'light' : 'dark'
    void useApp.getState().setSettings({ theme })
  }
  return (
    <div className={`titlebar workspace-bar ${mac ? 'mac' : ''}`}>
      <div className="brand" style={sidebar ? { width: ui.sidebarWidth + 1 } : undefined}>
        <span className="odex-mark" aria-hidden="true" />
        <span className="brand-name">Odex</span>
        {!ui.popout && (
          <button className="icon-btn" aria-label="Toggle sidebar" aria-expanded={sidebar} title="Toggle sidebar (Ctrl+B)" onClick={() => setUi({ sidebarOpen: !sidebar })}>
            <PanelLeft size={16} />
          </button>
        )}
      </div>
      <div className="workspace-tools">
        {REMOTE_HOST && (
          <span className="badge accent no-drag ellipsis" data-remote-host={REMOTE_HOST} title={`This window works on ${REMOTE_HOST} over SSH: its projects, threads, commands and models are that machine's.`}>
            SSH: {REMOTE_HOST}
          </span>
        )}
        {ui.view === 'home' && <div className="home-tools" ref={homeToolsRef} />}
        {ui.view === 'thread' && thread ? <ThreadHeader thread={thread} /> : <div className="spacer" />}
        {engine.state !== 'ready' && (
          <span className={`badge ${engine.state === 'failed' ? 'danger' : 'warning'} no-drag`} title={engine.error ?? ''}>
            {REMOTE_HOST ? (engine.state === 'failed' ? 'not connected' : 'connecting') : `engine ${engine.state}`}
          </span>
        )}
        {ui.view === 'home' && <RecentThreads />}
        <button className={`icon-btn ${ui.bottomOpen ? 'active' : ''}`} aria-label="Toggle terminal panel" title="Toggle bottom panel (Ctrl+J)" onClick={() => setUi({ bottomOpen: !ui.bottomOpen })}>
          <SquareTerminal size={17} />
        </button>
        <button className={`icon-btn ${ui.sidePanelOpen ? 'active' : ''}`} aria-label="Toggle side panel" title="Toggle side panel" onClick={() => setUi({ sidePanelOpen: !ui.sidePanelOpen })}>
          <PanelRight size={17} />
        </button>
        <button className="icon-btn theme-toggle" aria-label="Toggle light and dark mode" title="Toggle light and dark mode" onClick={toggleTheme}>
          <Sun size={17} className="theme-sun" />
          <Moon size={17} className="theme-moon" />
        </button>
      </div>
    </div>
  )
}

export function App() {
  const scope = useApp(sessionScope)
  const [homeTools, setHomeTools] = useState<HTMLDivElement | null>(null)
  const settings = useApp((s) => s.settings)
  const ui = useApp((s) => s.ui)
  const setUi = useApp((s) => s.setUi)
  const engine = useApp((s) => s.engine)
  const cu = useApp((s) => s.computerUseActive)
  const killSwitch = useApp((s) => s.killSwitch)
  const hooks = useApp((s) => s.hooksNeedingReview)

  // engine + IPC wiring
  useEffect(() => {
    const s = useApp.getState()
    const params = new URLSearchParams(location.search)
    if (params.get('popout')) setUi({ popout: true, sidebarOpen: false })
    void s.bootstrap().then(() => {
      const t = params.get('thread')
      if (t) void useApp.getState().selectThread(t)
    })
    const offs = [
      window.odex.onEngineState((st) => {
        const prev = useApp.getState().engine.state
        useApp.setState({ engine: { state: st.state, error: st.error, init: st.init } })
        if (st.state === 'ready' && prev !== 'ready') void afterReady()
        if (st.state === 'restarting') toast('The engine stopped unexpectedly and is restarting…', 'error')
      }),
      window.odex.onNotification(({ method, params }) => useApp.getState().applyNotification(method, params)),
      window.odex.onServerRequest((r) => useApp.getState().addServerRequest(r)),
      window.odex.onServerRequestResolved((id) => useApp.getState().dropServerRequest(id)),
      window.odex.settings.onChange((st) => {
        useApp.setState({ settings: st })
        applyTheme()
      }),
      window.odex.onNativeTheme(() => applyTheme()),
      window.odex.onKillSwitch((on) => useApp.setState({ killSwitch: on })),
      window.odex.updates.onState((u) => useApp.setState({ update: u })),
      window.odex.onDeepLink((url) => { if (!ODIVE) void handleDeepLink(url) }),
      window.odex.onCommand((c) => {
        if (ODIVE) return
        if (c.command === 'newThread') void useApp.getState().selectThread(null)
        if (c.command === 'quickChat') void window.odex.win.quickChat()
        if (c.command === 'computerUseSettings') A.openSettings('computer-use')
        if (c.command === 'modelsSettings') A.openSettings('models')
        if (c.command === 'openThread' && c.threadId) void useApp.getState().selectThread(c.threadId)
        if (c.command === 'nextAttention') nextAttention()
      }),
      window.odex.onAppshot((shot) => window.dispatchEvent(new CustomEvent('odex:attach', { detail: { type: 'appshot', ...shot } }))),
      // Local server links are opened once by the native host in the owning browser.
      window.odex.browser.onOpen(() => useApp.getState().setUi({ sidePanelOpen: true, sidePanelTab: 'browser' })),
      window.odex.onNotification(({ method, params }) => {
        if (REMOTE_HOST && method === 'openUrl' && params.target === 'inApp' && params.threadId && params.threadId === useApp.getState().selectedThreadId && /^(https?|file):/.test(params.url)) {
          void window.odex.browser.newTab(params.url)
          useApp.getState().setUi({ sidePanelOpen: true, sidePanelTab: 'browser' })
        }
      }),
      // show the browser when the agent starts driving a tab for the thread on screen
      (() => {
        const driving = new Set<string>()
        return window.odex.browser.onState((st: { tabs: Array<{ id: string; threadId: string | null; agentActive: boolean }> }) => {
          const s = useApp.getState()
          for (const t of st.tabs) {
            const was = driving.has(t.id)
            if (t.agentActive && !was) {
              driving.add(t.id)
              if (t.threadId && t.threadId === s.selectedThreadId && s.ui.view === 'thread' && !(s.ui.sidePanelOpen && s.ui.sidePanelTab === 'browser')) {
                s.setUi({ sidePanelOpen: true, sidePanelTab: 'browser' })
              }
            } else if (!t.agentActive && was) driving.delete(t.id)
          }
        })
      })(),
    ]
    void window.odex.updates
      .state()
      .then((u) => useApp.setState({ update: u }))
      .catch(() => {})
    const mq = window.matchMedia('(prefers-color-scheme: dark)')
    mq.addEventListener('change', applyTheme)
    return () => {
      offs.forEach((o) => o())
      mq.removeEventListener('change', applyTheme)
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  useEffect(applyTheme, [settings])

  const handlers = useMemo(
    () => ({
      palette: () => setUi({ paletteOpen: true, paletteMode: 'commands' }),
      palette2: () => setUi({ paletteOpen: true, paletteMode: 'commands' }),
      fileSearch: () => setUi({ paletteOpen: true, paletteMode: 'files' }),
      settings: () => A.openSettings('general'),
      shortcuts: () => A.openSettings('shortcuts'),
      openFolder: () => void A.addProjectFromDialog(),
      toggleSidebar: () => setUi({ sidebarOpen: !useApp.getState().ui.sidebarOpen }),
      toggleBottom: () => setUi({ bottomOpen: !useApp.getState().ui.bottomOpen }),
      toggleTerminal: () => {
        const u = useApp.getState().ui
        if (useApp.getState().settings?.terminalLocation === 'right') setUi({ sidePanelOpen: !(u.sidePanelOpen && u.sidePanelTab === 'terminal'), sidePanelTab: 'terminal' })
        else setUi({ bottomOpen: !u.bottomOpen })
      },
      openReview: () => openReview(),
      toggleFileTree: () => {
        // open Files (or switch to it); close the panel when Files is already showing
        const u = useApp.getState().ui
        if (u.sidePanelOpen && u.sidePanelTab === 'files') setUi({ sidePanelOpen: false, sidePanelLayout: 'split' })
        else setUi({ sidePanelOpen: true, sidePanelTab: 'files' })
      },
      cycleLayout: () => {
        // hidden → split → full width (chat hidden) → hidden
        const u = useApp.getState().ui
        if (!u.sidePanelOpen) setUi({ sidePanelOpen: true, sidePanelLayout: 'split' })
        else if (u.sidePanelLayout !== 'full') setUi({ sidePanelLayout: 'full' })
        else setUi({ sidePanelOpen: false, sidePanelLayout: 'split' })
      },
      newBrowserTab: () => {
        setUi({ sidePanelOpen: true, sidePanelTab: 'browser' })
        void window.odex.browser.newTab()
      },
      newThread: () => void useApp.getState().selectThread(null),
      newThread2: () => void useApp.getState().selectThread(null),
      newStandalone: () => {
        setUi({ newThreadProjectId: null })
        void useApp.getState().selectThread(null)
      },
      quickChat: () => void window.odex.win.quickChat(),
      archive: () => withThread((id) => A.archiveThread(id)),
      markUnread: () => withThread((id) => A.markUnread(id)),
      pin: () => withThread((id) => A.togglePin(id)),
      rename: () => withThread((id) => A.renameThread(id)),
      sideChat: () => withThread((id) => A.forkThread(id, undefined, 'local', true)),
      find: () => setUi({ findOpen: true }),
      back: () => navigateHistory(-1),
      forward: () => navigateHistory(1),
      prevThread: () => cycleThread(-1),
      nextThread: () => cycleThread(1),
      nextAttention,
      clearUnread: () => {
        for (const ts of Object.values(useApp.getState().threads)) if (ts.thread.unread) void call('thread/update', { threadId: ts.thread.id, unread: false })
      },
      activity: () => {
        const { ui, selectedThreadId } = useApp.getState()
        setUi({ view: ui.view === 'activity' ? (selectedThreadId ? 'thread' : 'home') : 'activity' })
      },
      modelPicker: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'model' })),
      projectPicker: () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'project' })),
      zoomIn: () => void window.odex.win.zoom(Math.min(2, (useApp.getState().settings?.zoom ?? 1) + 0.1)),
      zoomOut: () => void window.odex.win.zoom(Math.max(0.6, (useApp.getState().settings?.zoom ?? 1) - 0.1)),
      zoomReset: () => void window.odex.win.zoom(1),
      fullscreen: () => void window.odex.win.fullscreen(),
      copyDeepLink: () => withThread((id) => A.copy(`odex://threads/${id}`, 'Deep link copied')),
      copyThreadId: () => withThread((id) => A.copy(id, 'Thread id copied')),
      copyCwd: () => withThread((id) => A.copy(useApp.getState().threads[id]?.thread.cwd ?? '', 'Working directory copied')),
      runAction1: () => window.dispatchEvent(new CustomEvent('odex:run-action', { detail: 0 })),
      undo: () => void A.undoLast(),
      redo: () => void A.redoLast(),
      redo2: () => void A.redoLast(),
      interrupt: (e?: KeyboardEvent) => interruptSelected(e),
      quit: () => void window.odex.app.quit(),
      ...Object.fromEntries(Array.from({ length: 9 }, (_, i) => [`goto${i + 1}`, () => gotoThread(i)])),
      ...Object.fromEntries(Array.from({ length: 6 }, (_, i) => [`recent${i + 1}`, () => gotoRecent(i)])),
    }),
    [setUi],
  )
  // The floating assistant owns its own shortcuts and must never switch into a coding thread.
  useShortcuts(ODIVE ? {} : handlers)

  if (!settings) return <div className="app" />
  if (ODIVE) return <><Odive /><Toasts /></>
  if (QUICK_CHAT) {
    return (
      <QuickChat>
        <PromptHost />
        <Toasts />
      </QuickChat>
    )
  }
  if (new URLSearchParams(location.search).get('panel') === 'review') {
    // detached review: a pop-out window with only the thread's review panel
    return (
      <div className="app">
        <DetachedReview />
        <PromptHost />
        <Toasts />
      </div>
    )
  }
  const showSide = ui.sidePanelOpen && (ui.view === 'thread' || ui.view === 'home')
  const fullSide = ui.sidePanelLayout === 'full'
  return (
    <div className="app workspace">
      <TitleBar homeToolsRef={setHomeTools} />
      {engine.state === 'failed' && (
        <div className="banner danger" role="alert">
          <span className="grow selectable">{REMOTE_HOST ? `Not connected to ${REMOTE_HOST}: ${engine.error}` : `The Odex engine is not running: ${engine.error}`}</span>
          <button className="btn btn-sm" onClick={() => void window.odex.restartEngine()}>
            {REMOTE_HOST ? 'Reconnect' : 'Restart engine'}
          </button>
        </div>
      )}
      {killSwitch && (
        <div className="banner danger" role="alert">
          <span className="grow">Kill switch engaged: computer and browser actions are stopped.</span>
          <button className="btn btn-sm" onClick={() => void window.odex.app.killSwitch(false)}>
            Release
          </button>
        </div>
      )}
      {hooks.length > 0 && (
        <div className="banner info">
          <span className="grow">{hooks.length} hook(s) need your review before they can run.</span>
          <button className="btn btn-sm" onClick={() => A.openSettings('hooks')}>
            Review hooks
          </button>
        </div>
      )}
      <UpdatePrompt />
      <div className="main">
        {ui.sidebarOpen && !ui.popout && (
          <>
            <Sidebar width={ui.sidebarWidth} />
            <ResizeHandle axis="x" value={ui.sidebarWidth} min={200} max={480} onChange={(v) => setUi({ sidebarWidth: v })} label="Resize sidebar" />
          </>
        )}
        <div className="center">
          <div className={`center-split ${showSide && ui.sidePanelSwap && ui.sidePanelLayout !== 'full' ? 'swapped' : ''}`}>
            <div className={`center-main ${showSide && ui.sidePanelLayout === 'full' ? 'chat-hidden' : ''}`}>
              {ui.view === 'settings' ? (
                <Suspense fallback={<span className="spinner" aria-label="Opening settings" />}>
                  <SettingsView />
                </Suspense>
              ) : ui.view === 'activity' ? (
                <ActivityView />
              ) : ui.view === 'automations' ? (
                <AutomationsView />
              ) : ui.view === 'assistant' ? (
                <AssistantView />
              ) : ui.view === 'search' ? (
                <SearchView />
              ) : ui.view === 'thread' ? (
                <ThreadView />
              ) : (
                <HomeView key={scope} homeTools={homeTools} />
              )}
            </div>
            {showSide && (
              <>
                {ui.sidePanelLayout !== 'full' && (
                  <ResizeHandle axis="x" invert={!ui.sidePanelSwap} value={ui.sidePanelWidth} min={300} max={Math.max(320, window.innerWidth - 420)} onChange={(v) => setUi({ sidePanelWidth: v })} label="Resize side panel" />
                )}
                <aside
                  aria-label="Side panel"
                  className={`side-panel ${fullSide ? 'side-panel-full' : ''} ${ui.sidePanelSwap && !fullSide ? 'side-panel-left' : ''}`}
                  style={fullSide ? undefined : { width: ui.sidePanelWidth }}
                >
                  <Suspense fallback={<span className="spinner" aria-label="Opening side panel" />}>
                    <SidePanel key={scope} width={ui.sidePanelWidth} full={fullSide} />
                  </Suspense>
                </aside>
              </>
            )}
          </div>
          {ui.bottomOpen && (
            <>
              <ResizeHandle axis="y" invert value={ui.bottomHeight} min={120} max={Math.max(140, window.innerHeight - 260)} onChange={(v) => setUi({ bottomHeight: v })} label="Resize bottom panel" />
              <Suspense fallback={<div aria-busy="true" style={{ height: ui.bottomHeight }} />}>
                <BottomPanel key={scope} height={ui.bottomHeight} />
              </Suspense>
            </>
          )}
        </div>
      </div>
      <ServerRequests />
      {ui.paletteOpen && <CommandPalette />}
      {ui.contextViewOpen && <ContextView />}
      {ui.onboardingOpen && <Onboarding />}
      <PromptHost />
      <AskOdex />
      <ImageLightbox />
      <DoctorHost />
      <Toasts />
      {cu.active && cu.takeover && (
        <>
          <div className="takeover" />
          <div className="takeover-label">
            Odex is controlling {cu.app || 'the computer'} — press {useApp.getState().settings?.killSwitchHotkey ?? 'Ctrl+Alt+Esc'} to stop
          </div>
        </>
      )}
    </div>
  )
}

function withThread(f: (id: string) => unknown): void {
  const id = useApp.getState().selectedThreadId
  if (id) void f(id)
}

function sortedThreadIds(): string[] {
  const s = useApp.getState()
  return s.threadOrder.filter((id) => s.threads[id] && !s.threads[id].thread.archived)
}

function cycleThread(dir: number): void {
  const ids = sortedThreadIds()
  if (!ids.length) return
  const cur = useApp.getState().selectedThreadId
  const i = cur ? ids.indexOf(cur) : -1
  void useApp.getState().selectThread(ids[(i + dir + ids.length) % ids.length])
}

function gotoThread(i: number): void {
  const ids = sortedThreadIds()
  if (ids[i]) void useApp.getState().selectThread(ids[i])
}

function navigateHistory(dir: number): void {
  const s = useApp.getState()
  const idx = s.historyIndex + dir
  const id = s.history[idx]
  if (!id) return
  useApp.setState({ historyIndex: idx, selectedThreadId: id })
  s.setUi({ view: 'thread' })
  if (!s.threads[id]?.loaded) void s.loadThread(id)
}

/** Recently viewed threads, most recent first (navigation history, distinct, excluding the current one). */
function recentThreadIds(): string[] {
  const s = useApp.getState()
  const out: string[] = []
  for (let i = s.history.length - 1; i >= 0; i--) {
    const id = s.history[i]
    const t = s.threads[id]?.thread
    if (id === s.selectedThreadId || out.includes(id) || !t || t.archived) continue
    out.push(id)
  }
  return out
}

function gotoRecent(i: number): void {
  const id = recentThreadIds()[i]
  if (id) void useApp.getState().selectThread(id)
}

/** The `interrupt` shortcut: stop the selected thread's running turn unless something else owns the key. */
function interruptSelected(e?: KeyboardEvent): boolean | void {
  const s = useApp.getState()
  const id = s.selectedThreadId
  if (!id || s.ui.view !== 'thread' || !isRunning(s.threads[id]?.thread)) return false
  if (e) {
    // a component already used the key (composer suggestions, editors)
    if (e.defaultPrevented) return false
    if (s.ui.paletteOpen || s.ui.contextViewOpen || document.querySelector('.modal-backdrop, .menu, .mention-menu, .lightbox')) return false
    // plain keys stay with other text fields (find bar, message editor, terminal)
    const t = e.target as HTMLElement | null
    const editable = !!t && (t.tagName === 'INPUT' || t.tagName === 'TEXTAREA' || t.isContentEditable)
    if (editable && !(e.ctrlKey || e.metaKey || e.altKey) && t.getAttribute('aria-label') !== 'Message') return false
  }
  void A.interrupt(id)
}

function nextAttention(): void {
  const s = useApp.getState()
  const ids = sortedThreadIds()
  const pick =
    ids.find((id) => s.threads[id].thread.status === 'waitingApproval') ??
    ids.find((id) => s.threads[id].thread.unread && id !== s.selectedThreadId) ??
    ids.find((id) => s.threads[id].thread.status === 'error')
  if (pick) void s.selectThread(pick)
}
