import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import {
  ArrowUp, Camera, Check, ChevronDown, ChevronUp, ExternalLink, Eye, Minus, Monitor, MousePointer2,
  Plus, Settings2, ShieldCheck, Square, X,
} from 'lucide-react'
import type { Appshot, ComputerUseStatus, PermissionMode, ThreadItem, UserInput, WindowInfo } from '@shared/index'
import { Markdown } from '@/components/Markdown'
import { createThread } from '@/lib/actions'
import { call, toast } from '@/lib/rpc'
import { isRunning, useApp } from '@/store/app'
import { ApprovalCard } from './ApprovalCard'
import { Dictation } from './Dictation'
import { OdivePoint } from './OdivePoint'
import '@/styles/odive.css'

const win = window.odex.win

function OdiveItem({ item }: { item: ThreadItem }) {
  switch (item.type) {
    case 'userMessage':
      return <div className="odive-request selectable">{item.content.map((part, i) => {
        if (part.type === 'text') return part.text
        if (part.type === 'appshot') return <small key={i}><Camera size={12} /> {part.title}</small>
      })}</div>
    case 'agentMessage':
      return item.text ? <Markdown text={item.text} /> : null
    case 'computerUse':
      if (item.action === 'point') return <OdivePoint item={item} />
      return (
        <details className="odive-step">
          <summary>
            <Monitor size={13} /> {item.action.replaceAll('_', ' ')}
            {item.app && item.app !== 'desktop' && <span> · {item.app}</span>}
            {item.status === 'failed' && <b> · Failed</b>}
          </summary>
          {item.afterImage && <img src={item.afterImage} alt="Window after action" />}
          <pre className="selectable">{item.output}</pre>
        </details>
      )
    case 'error':
    case 'notice':
      return <div className="small selectable" role="status">{item.message}</div>
    default:
      return null
  }
}

/** Picking a window attaches one local snapshot. No continuous capture or automatic send. */
function WindowPicker({ onPick, onClose }: { onPick: (shot: Appshot) => void; onClose: () => void }) {
  const [windows, setWindows] = useState<WindowInfo[]>()
  const [capturing, setCapturing] = useState(false)
  const [error, setError] = useState('')
  const alive = useRef(true)
  useEffect(() => {
    alive.current = true
    void call('computerUse/windows', {}).then(({ windows }) => {
      setWindows(windows.filter((w) => !w.minimized && w.title.trim() && w.title !== 'Odive'))
    }).catch((e: Error) => setError(e.message))
    return () => { alive.current = false }
  }, [])

  const capture = async (w: WindowInfo) => {
    setCapturing(true)
    try {
      const { appshot } = await call('appshot/capture', { handle: w.handle, includeUiTree: true })
      if (alive.current) onPick(appshot)
    } catch (e) {
      setError((e as Error).message)
      setCapturing(false)
    }
  }

  return (
    <section className="odive-picker" aria-label="Attach a window">
      <div className="row">
        <b className="grow">{capturing ? 'Capturing…' : 'Attach a screenshot and accessible text'}</b>
        <button className="icon-btn sm" aria-label="Cancel window selection" onClick={onClose}><X size={14} /></button>
      </div>
      {error && <div role="alert">{error}</div>}
      {!error && !windows && <span className="spinner" />}
      {windows?.length === 0 && <div>No visible windows. Open or restore an app and try again.</div>}
      {windows?.map((w) => (
        <button className="odive-window" key={w.handle} onClick={() => void capture(w)} disabled={capturing}>
          <Monitor size={14} /><span className="grow ellipsis">{w.title}</span><span className="subtle">{w.app}</span>
        </button>
      ))}
    </section>
  )
}

/** Render inside the panel so the native window can grow to fit the choices. */
function ModelPicker({ selected, onChoose, onClose }: {
  selected: string
  onChoose: (key: string) => void
  onClose: () => void
}) {
  const models = useApp((s) => s.models)
  const providers = useApp((s) => s.providers)
  const defaultKey = useApp((s) => s.defaultModel)
  const defaultName = models.find((m) => m.key === defaultKey)?.displayName ?? defaultKey
  const [query, setQuery] = useState('')
  const needle = query.trim().toLowerCase()
  const filtered = models.filter((m) => [m.displayName, m.key, m.modelId].some((s) => s.toLowerCase().includes(needle)))
  const groups = new Map<string, typeof filtered>()
  for (const m of filtered) {
    const group = groups.get(m.providerId)
    if (group) group.push(m)
    else groups.set(m.providerId, [m])
  }
  const option = (key: string, name: string, hint: string) => (
    <button key={key} className="odive-model-option" aria-pressed={selected === key}
      autoFocus={selected === key && models.length <= 6}
      onClick={() => onChoose(key)} title={key || 'Follow the main model in Odex'}>
      <Check size={14} aria-hidden="true" />
      <span className="grow ellipsis">{name}</span>
      <span className="subtle ellipsis">{hint}</span>
    </button>
  )
  return (
    <section id="odive-models" className="odive-picker odive-models" aria-label="Choose an Odive model">
      <div className="row">
        <b className="grow">Odive model</b>
        <button className="btn btn-ghost btn-sm" onClick={() => { onClose(); void win.odiveSettings('models') }}>
          Models &amp; endpoints <ExternalLink size={12} />
        </button>
        <button className="icon-btn sm" aria-label="Close model picker" onClick={onClose}><X size={14} /></button>
      </div>
      <div className="subtle">Applies to this task and future Odive tasks.</div>
      {models.length > 6 && <input className="input" type="search" placeholder="Search models" aria-label="Search models"
        autoFocus value={query} onChange={(e) => setQuery(e.target.value)} />}
      <div className="odive-model-list">
        {!needle && option('', 'Use Odex default', defaultName ?? 'No model')}
        {!models.length && <p>Connect a model with tool support in Models &amp; endpoints.</p>}
        {!!models.length && !filtered.length && <p>No matching models.</p>}
        {Array.from(groups, ([providerId, group]) => (
          <div key={providerId}>
            <div className="odive-provider subtle">{providers.find((p) => p.id === providerId)?.name || providerId}</div>
            {group.map((m) => option(m.key, m.displayName,
              [m.capabilities.tools ? 'Tools' : 'No tools', m.capabilities.vision && 'Vision', !m.available && 'Offline'].filter(Boolean).join(' · ')))}
          </div>
        ))}
      </div>
    </section>
  )
}

export function Odive() {
  const engine = useApp((s) => s.engine)
  const tid = useApp((s) => s.selectedThreadId)
  const session = useApp((s) => tid ? s.threads[tid] : undefined)
  const active = useApp((s) => s.computerUseActive)
  const killSwitch = useApp((s) => s.killSwitch)
  const hotkey = useApp((s) => s.settings?.killSwitchHotkey)
  const preferredModel = useApp((s) => s.settings?.odiveModel ?? '')
  const defaultModel = useApp((s) => s.defaultModel)
  const modelKey = tid ? session?.thread.model ?? '' : preferredModel
  const model = useApp((s) => s.models.find((m) => m.key === (modelKey || defaultModel)))
  const missingModel = !!modelKey && !model
  const modelName = model?.displayName ?? (missingModel ? 'Unavailable' : defaultModel || 'Choose model')
  const approval = useApp((s) => s.serverRequests.find((r) => r.method === 'approval/request' && r.params.threadId === tid))
  const [status, setStatus] = useState<ComputerUseStatus>()
  const [error, setError] = useState('')
  const [pickedMode, setPickedMode] = useState<PermissionMode>()
  const fullByDefault = status?.odiveFullAccess === true
  const threadMode = session?.thread.permissionMode
  const selectedMode = pickedMode ?? threadMode ?? (fullByDefault ? 'full-access' : 'read-only')
  const permissionMode = selectedMode === 'full-access' && !fullByDefault ? 'auto' : selectedMode
  const acting = permissionMode !== 'read-only'
  const fullAccess = permissionMode === 'full-access'
  const [draft, setDraft] = useState('')
  const [dictating, setDictating] = useState(false)
  const [live, setLive] = useState(false)
  const [caption, setCaption] = useState('')
  const [picking, setPicking] = useState<'window' | 'model' | null>(null)
  const [savingModel, setSavingModel] = useState(false)
  const [shot, setShot] = useState<Appshot>()
  const [collapsed, setCollapsed] = useState(false)
  const [sending, setSending] = useState(false)
  const [enabling, setEnabling] = useState(false)
  const [micKey, setMicKey] = useState(0)
  const root = useRef<HTMLDivElement>(null)
  const box = useRef<HTMLTextAreaElement>(null)
  const log = useRef<HTMLDivElement>(null)
  const follow = useRef(true)
  const statusRequest = useRef(0)
  const pending = useRef<AbortController | null>(null)
  const listening = useRef(false)
  const running = isRunning(session?.thread)
  const busy = running || sending
  const killed = killSwitch || !!status?.killed
  const ready = engine.state === 'ready' && !!status?.supported && status.enabled && !killed && !error
  const last = session?.turns.at(-1)
  const controlling = active.active && active.threadId === tid
  const showLog = !picking && !approval && !collapsed && !!last
  const canSend = ready && !!draft.trim() && !sending && !dictating && !picking && !savingModel && !missingModel

  // Once the turn has stored the choice, honor later permission changes made
  // from the full conversation in Odex.
  useEffect(() => {
    if (pickedMode && threadMode === pickedMode) setPickedMode(undefined)
  }, [pickedMode, threadMode])

  useLayoutEffect(() => {
    if (caption && box.current) box.current.scrollTop = box.current.scrollHeight
  }, [caption])

  const refresh = useCallback(async () => {
    const sequence = ++statusRequest.current
    if (engine.state !== 'ready') return
    try {
      const [cu, stopped] = await Promise.all([call('computerUse/status', {}), window.odex.app.killSwitchState()])
      if (sequence !== statusRequest.current) return
      setStatus(cu)
      if (stopped !== useApp.getState().killSwitch) useApp.setState({ killSwitch: stopped })
      setError('')
    } catch (e) {
      if (sequence === statusRequest.current) setError((e as Error).message)
    }
  }, [engine.state])

  useEffect(() => {
    void refresh()
    window.addEventListener('focus', refresh)
    const off = window.odex.onCommand((c) => {
      if (c.command !== 'refreshOdive' && c.command !== 'focusOdive') return
      void refresh()
      void useApp.getState().refreshModels().catch((e: Error) => toast(e.message, 'error'))
      if (c.command === 'focusOdive') box.current?.focus()
    })
    return () => {
      window.removeEventListener('focus', refresh)
      off()
    }
  }, [refresh, killSwitch])

  useLayoutEffect(() => {
    const observer = new ResizeObserver(([entry]) => {
      void win.odiveHeight(Math.ceil(entry.borderBoxSize[0].blockSize))
    })
    observer.observe(root.current!)
    return () => observer.disconnect()
  }, [])

  useLayoutEffect(() => {
    if (showLog && follow.current && log.current) log.current.scrollTop = log.current.scrollHeight
  }, [last, showLog])

  useEffect(() => {
    if (approval || !ready || (busy && picking === 'model')) setPicking(null)
    if (ready && !dictating && !picking && !approval) box.current?.focus()
  }, [ready, dictating, picking, approval, busy])

  const stop = useCallback(() => {
    listening.current = false
    pending.current?.abort()
    setMicKey((k) => k + 1)
    setPicking(null)
    void win.odiveClear()
    if (tid) void call('turn/interrupt', { threadId: tid }).catch((e: Error) => toast(e.message, 'error'))
  }, [tid])

  useEffect(() => {
    let previous = 0
    const key = (e: KeyboardEvent) => {
      if (e.repeat || e.defaultPrevented) return
      if (e.shiftKey && (e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 'm' && ready && !busy && !dictating && !savingModel && !approval) {
        e.preventDefault()
        return setPicking(picking === 'model' ? null : 'model')
      }
      if (e.key !== 'Escape') return
      if (picking) return setPicking(null)
      if (!busy) return
      if (e.timeStamp - previous < 1000 && previous > 0) stop()
      previous = e.timeStamp
    }
    window.addEventListener('keydown', key)
    return () => window.removeEventListener('keydown', key)
  }, [ready, busy, dictating, savingModel, approval, picking, stop])

  const enable = async () => {
    setEnabling(true)
    try {
      await call('config/write', { edits: [{ keyPath: 'computer_use.enabled', value: true }] })
      await refresh()
    } catch (e) {
      toast((e as Error).message, 'error')
    } finally {
      setEnabling(false)
    }
  }

  const chooseModel = async (key: string) => {
    if (busy || dictating || savingModel || (tid && session?.thread.kind !== 'odive')) return
    setSavingModel(true)
    try {
      // An empty model clears a thread override and follows Odex's main model.
      if (tid && key !== modelKey) await call('thread/update', { threadId: tid, model: key })
      await useApp.getState().setSettings({ odiveModel: key })
      setPicking(null)
    } catch (e) {
      toast(`Could not switch Odive model: ${(e as Error).message}`, 'error')
    } finally {
      setSavingModel(false)
    }
  }

  const submit = async (spoken?: string) => {
    if (pending.current || !ready) return false
    if (tid && session?.thread.kind !== 'odive') return false
    if (spoken) {
      if (!live || draft.trim() || shot || picking || savingModel) return false
      if (/^(?:odive[,. ]+)?(?:stop(?: now| odive)?|cancel(?: task)?)[.!?]*$/i.test(spoken)) {
        stop()
        return false
      }
      if (missingModel) {
        setDraft(spoken)
        return false
      }
    } else if (!canSend) return false
    const request = new AbortController()
    pending.current = request
    setSending(true)
    setCollapsed(false)
    follow.current = true
    void win.odiveClear()
    try {
      const id = tid ?? await createThread({ kind: 'odive', permissionMode, model: modelKey || undefined })
      if (request.signal.aborted || (spoken && !listening.current)) return false
      if (!id) {
        if (spoken) setDraft(spoken)
        return false
      }
      const input: UserInput[] = [{ type: 'text', text: spoken || draft.trim() }]
      if (shot) input.push({ type: 'appshot', title: shot.title, app: shot.app, image_url: shot.imageUrl, ui_tree: shot.uiTree })
      await call('turn/start', { threadId: id, input, permissionMode, ifBusy: 'steer' })
      if (request.signal.aborted) {
        await call('turn/interrupt', { threadId: id })
        return false
      }
      setDraft('')
      setShot(undefined)
      return true
    } catch (e) {
      if (spoken && !request.signal.aborted) setDraft(spoken)
      toast((e as Error).message, 'error')
      return false
    } finally {
      pending.current = null
      setSending(false)
      box.current?.focus()
    }
  }

  const newTask = () => {
    void win.odiveClear()
    void useApp.getState().selectThread(null)
    setDraft('')
    setShot(undefined)
    setPicking(null)
    setPickedMode(undefined)
    setCollapsed(false)
    box.current?.focus()
  }
  const state = killed ? 'Stopped' : approval ? 'Needs approval' : controlling ? `Using ${active.app || 'desktop'}`
    : busy ? 'Working' : !ready ? 'Setup' : last?.status === 'interrupted' ? 'Stopped' : 'Ready'
  const access = fullAccess ? 'Full access' : acting ? 'Can click and type' : 'View only'
  const statusHint = live ? modelName : busy && hotkey ? hotkey.replace('Control+', 'Ctrl+').replace('Escape', 'Esc') : access

  return (
    <div className={`odive${controlling && active.takeover ? ' takeover' : ''}`} ref={root}>
      <header className="titlebar">
        <span className="odive-mark"><MousePointer2 size={16} fill="currentColor" /></span>
        <strong>Odive</strong>
        <span className="odive-state ellipsis" role="status" title={ready && fullAccess ? 'Full desktop access' : undefined}>
          {busy && !approval ? <span className="spinner" /> : <span className={`dot ${killed ? 'danger' : ready && !approval ? 'success' : 'warning'}`} />}
          {live ? `${acting ? 'Act' : 'Guide'} · ${busy || approval ? state : 'Live'}` : state}
        </span>
        {ready && !approval && (
          <span className="odive-hint xs subtle ellipsis" title={live ? `${modelName} · Mute to change models` : busy && hotkey ? 'Emergency stop for all computer use' : undefined}>
            {statusHint}
          </span>
        )}
        <span className="spacer" />
        {(busy || live) && <button className="btn btn-sm odive-stop" onClick={stop} title="Stop this task and microphone"><Square size={10} fill="currentColor" /> Stop</button>}
        {last && !approval && <button className="icon-btn" aria-label={collapsed ? 'Show conversation' : 'Hide conversation'} title={collapsed ? 'Show conversation' : 'Hide conversation'} onClick={() => setCollapsed(!collapsed)}>
          {collapsed ? <ChevronDown size={16} /> : <ChevronUp size={16} />}
        </button>}
        {tid && !busy && <button className="icon-btn" aria-label="New Odive task" title="New task" disabled={dictating || savingModel} onClick={newTask}><Plus size={16} /></button>}
        {tid && <button className="icon-btn" aria-label="Open in Odex" title="Show full conversation in Odex" onClick={() => void win.openInMain(tid)}><ExternalLink size={14} /></button>}
        <button className="icon-btn" aria-label="Computer use settings" title="Computer use settings" disabled={dictating} onClick={() => void win.odiveSettings()}><Settings2 size={16} /></button>
        <button className="icon-btn" aria-label="Minimize Odive" title="Minimize" disabled={dictating} onClick={() => void win.minimize()}><Minus size={15} /></button>
        <button className="icon-btn" aria-label="Close Odive" title={busy || live ? 'Stop task and close' : 'Close'} onClick={() => void win.close()}><X size={16} /></button>
      </header>

      {showLog && <div ref={log} className="odive-log" role="log" aria-label="Odive conversation"
        onScroll={(e) => { const el = e.currentTarget; follow.current = el.scrollHeight - el.scrollTop - el.clientHeight < 32 }}>
        {session?.turns.slice(-12).map((turn) => <div className="odive-turn" key={turn.id}>
          {turn.items.map((item) => <OdiveItem key={item.id} item={item} />)}
          {turn.status === 'interrupted' && <span className="small subtle">Task stopped</span>}
        </div>)}
      </div>}
      {approval && <ApprovalCard key={approval.id} req={approval} />}
      {!ready ? (
        <div className="odive-setup">
          {engine.state === 'failed' ? <>
            <span role="alert">{engine.error || 'The Odex engine is unavailable.'}</span>
            <button className="btn" onClick={() => void window.odex.restartEngine()}>Restart engine</button>
          </> : error ? <>
            <span role="alert">{error}</span>
            <button className="btn" onClick={() => void refresh()}>Retry</button>
          </> : killed ? <>
            <b>Computer use is stopped</b>
            <p>The kill switch is on. Release it in Computer Use settings to start a new task.</p>
            <button className="btn" onClick={() => void win.odiveSettings()}>Open settings</button>
          </> : !status || engine.state !== 'ready' ? <span>Checking computer use…</span>
          : !status.supported ? <>
            <b>Computer use is unavailable</b>
            <p>{status.notes.join(' ')}</p>
            <button className="btn" onClick={() => void refresh()}>Check again</button>
          </> : <>
            <h2>Get help in your apps</h2>
            <p>{fullByDefault
              ? <><b>Act</b> starts with full desktop access. Odive can inspect windows, click and type without asking. Switch to <b>Guide</b> for view-only help.</>
              : <><b>Guide</b> can read windows and show you where to click. <b>Act</b> can also click and type under your approval settings.</>}</p>
            <p>Enabling computer use makes these tools available across Odex. Window titles, screenshots and text can reach your model and be saved in chat history.</p>
            <div className="row">
              <button className="btn btn-primary" disabled={enabling} onClick={() => void enable()}><ShieldCheck size={14} /> Enable computer use</button>
              <button className="btn btn-ghost" onClick={() => void win.odiveSettings()}>Review permissions</button>
            </div>
          </>}
        </div>
      ) : <>
        {picking === 'window' && !approval && <WindowPicker onClose={() => setPicking(null)} onPick={(s) => { setShot(s); setPicking(null) }} />}
        {picking === 'model' && !approval && <ModelPicker selected={modelKey} onChoose={(key) => void chooseModel(key)} onClose={() => setPicking(null)} />}
        <div className={`odive-compose${live ? ' is-live' : ''}`}>
          {missingModel && !picking && <div className="small" role="alert">{modelKey} is unavailable. Choose another Odive model.</div>}
          {shot && <div className="odive-shot row">
            <img src={shot.imageUrl} alt="Attached window preview" />
            <span className="grow ellipsis">{shot.title || shot.app}</span>
            <button className="icon-btn sm" aria-label="Remove window snapshot" onClick={() => setShot(undefined)}><X size={14} /></button>
          </div>}
          <textarea ref={box} rows={1} value={caption ? [draft.trimEnd(), caption].filter(Boolean).join(' ') : draft}
            aria-label="Odive message" readOnly={sending || dictating}
            onFocus={() => { if (picking === 'model') setPicking(null) }}
            placeholder={dictating ? (running && live ? 'Speak to change direction…' : 'Speak now…') : running ? 'Change direction or add a detail…' : acting ? 'What should I do in your apps?' : 'What would you like help with?'}
            onChange={(e) => setDraft(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault()
                void submit()
              }
            }}
          />
          <div className="odive-bar row">
            {!dictating && <>
              <div className="odive-modes" role="group" aria-label="Odive mode">
                <button aria-pressed={!acting} disabled={busy} title="Inspect and explain without sending input" onClick={() => setPickedMode('read-only')}><Eye size={14} /> Guide</button>
                <button aria-pressed={acting} disabled={busy} title={fullByDefault ? 'Control apps without approval prompts' : 'Click and type under your computer use permissions'} onClick={() => setPickedMode(fullByDefault ? 'full-access' : 'auto')}><MousePointer2 size={14} /> Act</button>
              </div>
              <button className="icon-btn" title="Attach one window snapshot" aria-label="Attach window snapshot" disabled={!!approval || sending} aria-pressed={picking === 'window'} onClick={() => setPicking(picking === 'window' ? null : 'window')}>
                <Camera size={16} />
              </button>
              <button className="odive-model" aria-label={`Odive model, ${modelName}`} aria-expanded={picking === 'model'}
                aria-controls={picking === 'model' ? 'odive-models' : undefined} disabled={busy || savingModel || !!approval}
                title={`${modelKey || 'Odex default'} · ${modelName} · ${busy ? 'Switch when the task finishes' : 'Change model (Ctrl+Shift+M)'}`}
                onClick={() => setPicking(picking === 'model' ? null : 'model')}>
                <span className="ellipsis">{modelName}</span><ChevronDown size={13} />
              </button>
            </>}
            {window.odex.platform === 'win32' && <Dictation key={micKey}
              onActive={(active, voice) => {
                listening.current = voice
                setDictating(active)
                setLive(voice)
                if (active) setPicking(null)
              }}
              onPreview={setCaption}
              onText={(text) => setDraft((v) => [v.trimEnd(), text].filter(Boolean).join(' '))}
              onLive={submit} liveDisabled={!!draft.trim() || !!shot || !!picking || sending || savingModel || missingModel}
            />}
            {!dictating && <button className="send-btn" aria-label={running ? 'Steer Odive' : 'Send to Odive'} title={running ? 'Update instructions' : 'Send'} onClick={() => void submit()} disabled={!canSend}><ArrowUp size={18} strokeWidth={2.5} /></button>}
          </div>
        </div>
      </>}
    </div>
  )
}
