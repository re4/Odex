import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { useVirtualizer } from '@tanstack/react-virtual'
import { AlertTriangle, ArrowDown, ChevronDown, ChevronUp, ExternalLink, GitBranch, MoreHorizontal, Pin, X } from 'lucide-react'
import type { Thread, ThreadItem } from '@shared/index'
import { GoalRow } from '@/views/GoalControls'
import { threadItems, useApp, useRemovedServed } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import { ItemView } from '@/views/items'
import { ApprovalCard } from '@/views/ApprovalCard'
import { Composer } from '@/views/Composer'
import { RemovedModelsBanner } from '@/views/RemovedModelsBanner'
import { ProjectActions } from '@/views/ProjectActions'
import { openReview } from '@/panels/gitShared'
import { PrBadge } from '@/panels/PrBadge'
import { Menu, ProjectFolder } from '@/components/ui'
import { threadMenu } from '@/views/Sidebar'
import * as A from '@/lib/actions'
import '@/styles/thread-nav.css'

/** Warn when the thread's model changed under it (engine check) or is not served right now. */
function ModelWarning({ threadId }: { threadId: string }) {
  const thread = useApp((s) => s.threads[threadId]?.thread)
  const models = useApp((s) => s.models)
  const roles = useApp((s) => s.roles)
  const providers = useApp((s) => s.providers)
  const defaultModel = useApp((s) => s.defaultModel)
  const removed = useRemovedServed()
  const [dismissed, setDismissed] = useState<number | null>(null)
  if (!thread) return null
  const w = thread.modelWarning
  const switchModel = () => window.dispatchEvent(new CustomEvent('odex:open-picker', { detail: 'model' }))
  if (w && dismissed !== w.at) {
    const alt = w.servedModel ? models.find((m) => m.available && (m.modelId === w.servedModel || m.key === w.servedModel)) : undefined
    return (
      <div className="banner model-warning" role="alert" aria-label="Model warning">
        <AlertTriangle size={14} className="mw-icon" />
        <span className="grow small selectable">
          <b>{w.code === 'windowShrank' ? 'Context window shrank' : w.code === 'modelChanged' ? 'Model changed' : 'Model not served'}.</b> {w.message}
        </span>
        <span className="mw-actions">
          {alt && w.code === 'notServed' && (
            <button className="btn btn-sm" onClick={() => void call('thread/update', { threadId, model: alt.key }).catch((e: Error) => toast(e.message, 'error'))}>
              Use {alt.displayName || alt.modelId}
            </button>
          )}
          <button className="btn btn-sm" onClick={switchModel}>
            Switch model
          </button>
          <button className="btn btn-sm btn-ghost" onClick={() => setDismissed(w.at)}>
            Dismiss
          </button>
        </span>
      </div>
    )
  }
  if (providers.length === 0) return null
  // The thread's own model; without one it runs on the default. A model that names nothing (its
  // endpoint was removed) is passed over by the engine, which then runs the default as well.
  const key = thread.model ?? defaultModel ?? roles.main ?? null
  const m = key ? models.find((x) => x.key === key || x.modelId === key) : undefined
  const prov = key ? providers.find((p) => p.id === (m?.providerId ?? key.split(':')[0])) : undefined
  if (m?.available && prov?.health !== 'unreachable') return null
  const fallback = !prov && defaultModel && defaultModel !== key ? models.find((x) => x.key === defaultModel && x.available) : undefined
  // nothing to run on, though an endpoint serves models that were taken off the list
  if (!fallback && !defaultModel && removed.length) return <RemovedModelsBanner threadId={threadId} />
  if (!key) return null
  const why = !prov ? 'its endpoint is not configured' : prov.health === 'unreachable' ? `${prov.name} is unreachable` : 'the endpoint does not serve it'
  return (
    <div className="banner info" style={{ borderRadius: 'var(--radius)', marginBottom: 8 }} role="status">
      <span className="grow small">
        Model <b>{m?.displayName ?? key}</b> is unavailable: {why}.{fallback && <> Messages here run on <b>{fallback.displayName}</b> instead.</>}
      </span>
      {fallback && (
        <button className="btn btn-sm" onClick={() => void call('thread/update', { threadId, model: fallback.key }).catch((e: Error) => toast(e.message, 'error'))}>
          Use {fallback.displayName}
        </button>
      )}
      <button className="btn btn-sm" onClick={switchModel}>
        Switch model
      </button>
      <button className="btn btn-sm btn-ghost" onClick={() => void useApp.getState().refreshModels(true)}>
        Retry
      </button>
    </div>
  )
}

function Queued({ threadId }: { threadId: string }) {
  const queued = useApp((s) => s.threads[threadId]?.queued ?? [])
  if (!queued.length) return null
  const set = (q: typeof queued) => void call('thread/queue/set', { threadId, queued: q })
  return (
    <div className="queued" aria-label="Queued messages">
      {queued.map((q, i) => {
        const text = q.map((c) => (c.type === 'text' ? c.text : `[${c.type}]`)).join(' ')
        return (
          <div key={i} className="queued-item">
            <span className="xs subtle">queued</span>
            <span className="ellipsis grow">{text}</span>
            {i > 0 && (
              <button className="icon-btn sm" aria-label="Move up" onClick={() => set([...queued.slice(0, i - 1), queued[i], queued[i - 1], ...queued.slice(i + 1)])}>
                ↑
              </button>
            )}
            <button
              className="btn btn-sm btn-ghost"
              onClick={async () => {
                const edited = await A.promptText('Edit queued message', text)
                if (edited != null) set(queued.map((x, k) => (k === i ? [{ type: 'text', text: edited }] : x)))
              }}
            >
              Edit
            </button>
            <button
              className="btn btn-sm btn-ghost"
              title="Send now (steer the running turn)"
              onClick={() => {
                set(queued.filter((_, k) => k !== i))
                void call('turn/steer', { threadId, input: q }).catch(() => void A.sendMessage(threadId, q))
              }}
            >
              Send now
            </button>
            <button className="icon-btn sm" aria-label="Delete queued message" onClick={() => set(queued.filter((_, k) => k !== i))}>
              <X size={12} />
            </button>
          </div>
        )
      })}
    </div>
  )
}

function FindBar({ onClose, onQuery, count, index }: { onClose: () => void; onQuery: (q: string) => void; count: number; index: number }) {
  const [q, setQ] = useState('')
  const step = (d: number) => window.dispatchEvent(new CustomEvent('odex:find-next', { detail: d }))
  return (
    <div className="find-bar" role="search">
      <input
        className="input"
        style={{ height: 26, maxWidth: 300 }}
        autoFocus
        placeholder="Find in thread"
        aria-label="Find in thread"
        value={q}
        onChange={(e) => {
          setQ(e.target.value)
          onQuery(e.target.value)
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape') onClose()
          if (e.key === 'Enter') step(e.shiftKey ? -1 : 1)
        }}
      />
      <span className="xs subtle" style={{ minWidth: 54 }} aria-live="polite">
        {q ? (count ? `${index + 1} of ${count}` : 'No results') : ''}
      </span>
      <button className="icon-btn sm" aria-label="Previous match" title="Previous (Shift+Enter)" disabled={!count} onClick={() => step(-1)}>
        <ChevronUp size={13} />
      </button>
      <button className="icon-btn sm" aria-label="Next match" title="Next (Enter)" disabled={!count} onClick={() => step(1)}>
        <ChevronDown size={13} />
      </button>
      <button className="icon-btn sm" aria-label="Close find" onClick={onClose}>
        <X size={13} />
      </button>
    </div>
  )
}

/** Searchable text of an item (what the user sees, not ids). */
function itemText(item: ThreadItem): string {
  switch (item.type) {
    case 'userMessage':
      return item.content.map((c) => (c.type === 'text' ? c.text : '')).join(' ')
    case 'agentMessage':
    case 'reasoning':
      return item.text
    case 'commandExecution':
      return `${item.command}\n${item.output}`
    case 'fileChange':
      return item.changes.map((c) => c.path).join(' ')
    case 'toolCall':
      return `${item.tool} ${item.summary ?? ''}`
    case 'mcpToolCall':
      return `${item.server} ${item.tool}`
    case 'plan':
      return item.steps.map((p) => p.step).join(' ')
    case 'proposedPlan':
      return item.markdown
    case 'review':
      return `${item.summary} ${item.findings.map((f) => `${f.title} ${f.body}`).join(' ')}`
    case 'notice':
    case 'error':
      return item.message
    default:
      return ''
  }
}

/** Highlight every occurrence of `q` under `root` (CSS Custom Highlight API). */
function paintHighlights(root: HTMLElement | null, q: string, currentRow: number | null): void {
  const reg = (CSS as unknown as { highlights?: Map<string, unknown> }).highlights
  if (!reg) return
  reg.delete('odex-find')
  reg.delete('odex-find-current')
  if (!root || !q) return
  const needle = q.toLowerCase()
  const all: Range[] = []
  const current: Range[] = []
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT)
  for (let n = walker.nextNode(); n; n = walker.nextNode()) {
    const text = (n.nodeValue ?? '').toLowerCase()
    let i = text.indexOf(needle)
    if (i < 0) continue
    const row = (n.parentElement?.closest('[data-index]') as HTMLElement | null)?.dataset.index
    while (i >= 0) {
      const r = new Range()
      r.setStart(n, i)
      r.setEnd(n, i + needle.length)
      if (currentRow != null && row === String(currentRow)) current.push(r)
      else all.push(r)
      i = text.indexOf(needle, i + needle.length)
    }
  }
  const H = (window as unknown as { Highlight: new (...r: Range[]) => unknown }).Highlight
  reg.set('odex-find', new H(...all))
  reg.set('odex-find-current', new H(...current))
}

export function ThreadHeader({ thread: t }: { thread: Thread }) {
  const id = t.id
  const projects = useApp((s) => s.projects)
  const project = projects.find((p) => p.id === t.projectId)
  const popout = useApp((s) => s.ui.popout)
  const setUi = useApp((s) => s.setUi)
  const [menu, setMenu] = useState<HTMLElement | null>(null)
  const [onTop, setOnTop] = useState(false)

  return (
    <div className="thread-header">
      {project && (
        <span className="thread-project no-drag" title={project.name}>
          <ProjectFolder index={projects.indexOf(project)} />
          <span className="ellipsis">{project.name}</span>
        </span>
      )}
      <span className="name title ellipsis no-drag" title={t.name || t.preview || 'New thread'}>
        {t.name || t.preview || 'New thread'}
      </span>
      {t.kind === 'side' && <span className="badge">side chat</span>}
      {t.kind === 'odive' && <span className="badge accent">Odive · {t.permissionMode === 'read-only' ? 'Guide' : 'Act'}</span>}
      {t.kind === 'subagent' && <span className="badge">subagent</span>}
      {t.kind === 'assistant' && (
        <button className="badge accent" style={{ cursor: 'pointer' }} title="Back to the assistant page" onClick={() => A.openAssistant()}>
          assistant
        </button>
      )}
      {t.worktree && (
        <span className="badge accent" title={t.worktree.path}>
          <GitBranch size={11} style={{ marginRight: 3 }} /> {t.worktree.branch}
        </span>
      )}
      {!t.worktree && t.branch && (
        <span className="thread-branch xs subtle row" title={t.branch}>
          <GitBranch size={12} /> <span className="ellipsis">{t.branch}</span>
        </span>
      )}
      {t.worktree?.setupStatus && t.worktree.setupStatus !== 'ok' && (
        <span className={`badge ${t.worktree.setupStatus === 'running' ? '' : 'danger'}`} title={t.worktree.setupStatus}>
          setup {t.worktree.setupStatus.startsWith('failed') ? 'failed' : t.worktree.setupStatus}
        </span>
      )}
      {t.pr && <PrBadge pr={t.pr} onClick={() => setUi({ sidePanelOpen: true, sidePanelTab: 'git' })} />}
      <span className="spacer" />
      <ProjectActions projectId={t.projectId} threadId={t.id} cwd={t.worktree?.path ?? t.cwd} />
      {t.diffStats && t.diffStats.filesChanged > 0 && (
        <button className="chip" onClick={() => openReview()} title="Open review (Ctrl+Shift+G)">
          {t.diffStats.filesChanged} {t.diffStats.filesChanged === 1 ? 'file' : 'files'} <span className="text-add">+{t.diffStats.additions}</span> <span className="text-del">-{t.diffStats.deletions}</span>
        </button>
      )}
      {t.parentThreadId && (
        <button className="btn btn-sm btn-ghost" onClick={() => void useApp.getState().selectThread(t.parentThreadId!)}>
          Parent thread
        </button>
      )}
      {popout ? (
        <button
          className={`icon-btn ${onTop ? 'active' : ''}`}
          aria-label="Keep window on top"
          aria-pressed={onTop}
          title="Always on top"
          onClick={() => {
            void window.odex.win.alwaysOnTop(!onTop)
            setOnTop(!onTop)
          }}
        >
          <Pin size={14} />
        </button>
      ) : (
        <button className="icon-btn" aria-label="Open in new window" title="Pop out" onClick={() => void window.odex.win.newWindow(id)}>
          <ExternalLink size={14} />
        </button>
      )}
      <button className="icon-btn" aria-label="Thread actions" onClick={(e) => setMenu(e.currentTarget)}>
        <MoreHorizontal size={15} />
      </button>
      {menu && <Menu anchor={menu} items={threadMenu(t)} align="right" onClose={() => setMenu(null)} />}
    </div>
  )
}

export function ThreadView({ inlineHeader = false }: { inlineHeader?: boolean }) {
  const id = useApp((s) => s.selectedThreadId)
  return id ? <Conversation key={id} id={id} inlineHeader={inlineHeader} /> : null
}

function Conversation({ id, inlineHeader }: { id: string; inlineHeader: boolean }) {
  const ts = useApp((s) => s.threads[id])
  const requests = useApp((s) => s.serverRequests)
  const ui = useApp((s) => s.ui)
  const setUi = useApp((s) => s.setUi)
  const scrollRef = useRef<HTMLDivElement>(null)
  const innerRef = useRef<HTMLDivElement>(null)
  const [saved] = useState(ts?.readingPosition)
  const stick = useRef(!saved)
  const [reading, setReading] = useState(!!saved)
  const turns = ts?.turns
  const [find, setFind] = useState('')
  const [findIdx, setFindIdx] = useState(0)

  const rows = useMemo(() => {
    // a plan turn's final message is shown by its proposed-plan card instead
    const planTexts = new Set<string>()
    for (const t of turns ?? []) for (const i of t.items) if (i.type === 'proposedPlan') planTexts.add(i.markdown.trim())
    // a review turn's structured reply is shown by its review card instead
    const reviewTurns = new Set((turns ?? []).filter((t) => t.mode === 'review' && t.items.some((i) => i.type === 'review')).map((t) => t.id))
    const r = threadItems(turns).filter(({ item, turn }) => {
      if (item.type === 'agentMessage' && (!item.text.trim() || planTexts.has(item.text.trim()) || reviewTurns.has(turn.id))) return false
      if (item.type === 'reasoning' && !item.text.trim()) return false
      return true
    })
    return r
  }, [turns])

  const matches = useMemo(() => {
    if (!find) return [] as number[]
    const q = find.toLowerCase()
    const out: number[] = []
    rows.forEach(({ item }, i) => {
      if (itemText(item).toLowerCase().includes(q)) out.push(i)
    })
    return out
  }, [rows, find])

  const virt = useVirtualizer({
    count: rows.length,
    getScrollElement: () => scrollRef.current,
    estimateSize: () => 80,
    initialOffset: saved?.top ?? 0,
    initialMeasurementsCache: saved?.measurements ?? [],
    overscan: 8,
    getItemKey: (i) => rows[i].item.id,
  })

  // ResizeObserver fires for streaming text, late images, virtual row measurements
  // and composer resizing. Never enqueue a jump that can outlive user input.
  useLayoutEffect(() => {
    const el = scrollRef.current
    const inner = innerRef.current
    if (!el || !inner || !ts?.loaded) return
    if (saved) el.scrollTop = saved.top
    let previous = el.scrollTop
    const follow = (value: boolean) => {
      if (stick.current === value) return
      stick.current = value
      setReading(!value)
    }
    const onResize = () => {
      if (!el.clientHeight) return
      if (el.scrollHeight <= el.clientHeight) follow(true)
      if (stick.current) {
        el.scrollTop = el.scrollHeight
        previous = el.scrollTop
      }
    }
    const onScroll = () => {
      if (!el.clientHeight) return
      const bottom = el.scrollHeight - el.scrollTop - el.clientHeight <= 1
      if (!bottom && el.scrollTop < previous) follow(false)
      else if (bottom && el.scrollTop > previous) follow(true)
      previous = el.scrollTop
    }
    const onWheel = (e: WheelEvent) => {
      if (!e.deltaY || e.ctrlKey || e.shiftKey || e.defaultPrevented) return
      // Let a scrollable tool result consume its wheel until it reaches an edge.
      for (let n = e.target as HTMLElement | null; n && n !== el; n = n.parentElement) {
        if (n.scrollHeight <= n.clientHeight || !/auto|scroll/.test(getComputedStyle(n).overflowY)) continue
        if (e.deltaY < 0 ? n.scrollTop > 0 : n.scrollTop + n.clientHeight < n.scrollHeight - 1) return
      }
      virt.cancelScroll()
      if (e.deltaY < 0 && el.scrollTop > 0) follow(false)
      if (e.deltaY > 0 && el.scrollHeight - el.scrollTop - el.clientHeight <= 1) follow(true)
    }
    const onKey = (e: KeyboardEvent) => {
      if (e.target !== el || e.defaultPrevented || e.shiftKey || e.altKey) return
      // Native animated Home/End can be cancelled halfway through when a
      // newly measured row above the viewport changes the scroll offset.
      if (e.key === 'Home' || e.key === 'End') {
        e.preventDefault()
        virt.cancelScroll()
        const end = e.key === 'End' || el.scrollHeight <= el.clientHeight
        follow(end)
        el.scrollTop = end ? el.scrollHeight : 0
        previous = el.scrollTop
        return
      }
      if (['PageUp', 'ArrowUp'].includes(e.key) && el.scrollTop > 0) {
        virt.cancelScroll()
        follow(false)
      }
    }
    const resize = new ResizeObserver(onResize)
    resize.observe(inner)
    resize.observe(el)
    el.addEventListener('wheel', onWheel, { passive: true })
    el.addEventListener('scroll', onScroll)
    el.addEventListener('keydown', onKey)
    onResize()
    return () => {
      resize.disconnect()
      el.removeEventListener('wheel', onWheel)
      el.removeEventListener('scroll', onScroll)
      el.removeEventListener('keydown', onKey)
      // No global store updates on every wheel tick. Retain measured heights so
      // restoring a long, variable-height conversation lands on the same text.
      if (!stick.current || saved) useApp.getState().patchThread(id, {
        readingPosition: stick.current ? undefined : { top: previous, measurements: virt.takeSnapshot() },
      })
    }
  }, [id, ts?.loaded, saved, virt])

  const jumpToLatest = () => {
    virt.cancelScroll()
    stick.current = true
    setReading(false)
    const el = scrollRef.current
    if (el) el.scrollTop = el.scrollHeight
  }

  // find: jump between matching rows and highlight the text
  useEffect(() => setFindIdx(0), [find])
  useEffect(() => {
    const onNext = (e: Event) => {
      if (!matches.length) return
      const d = (e as CustomEvent<number>).detail ?? 1
      setFindIdx((i) => (i + d + matches.length) % matches.length)
    }
    window.addEventListener('odex:find-next', onNext)
    return () => window.removeEventListener('odex:find-next', onNext)
  }, [matches])
  const currentRow = matches.length ? matches[Math.min(findIdx, matches.length - 1)] : null
  useEffect(() => {
    if (ui.findOpen && currentRow != null) {
      stick.current = false
      setReading(true)
      virt.scrollToIndex(currentRow, { align: 'center' })
    }
  }, [ui.findOpen, currentRow, virt])
  useEffect(() => {
    let raf2 = 0
    // paint after the virtualizer has rendered the target rows
    const raf = requestAnimationFrame(() => {
      raf2 = requestAnimationFrame(() => paintHighlights(ui.findOpen ? scrollRef.current : null, find, currentRow))
    })
    return () => {
      cancelAnimationFrame(raf)
      cancelAnimationFrame(raf2)
    }
  })
  useEffect(() => () => paintHighlights(null, '', null), [])

  if (!id || !ts) return null
  const t = ts.thread
  const pending = requests.filter((r) => r.method === 'approval/request' && r.params.threadId === id)
  const running = t.status === 'running' || t.status === 'waitingApproval' || t.status === 'compacting' || t.status === 'reconnecting'

  return (
    <div className="thread-view">
      {inlineHeader && <ThreadHeader thread={t} />}
      {ui.findOpen && (
        <FindBar
          count={matches.length}
          index={Math.min(findIdx, Math.max(0, matches.length - 1))}
          onClose={() => {
            setUi({ findOpen: false })
            setFind('')
          }}
          onQuery={setFind}
        />
      )}
      <div
        className="thread-scroll"
        ref={scrollRef}
        tabIndex={0}
        role="log"
        aria-live="polite"
        aria-label="Conversation"
      >
        <div className="thread-inner" ref={innerRef}>
          {!ts.loaded && <div className="empty"><span className="spinner" /> Loading…</div>}
          {ts.loaded && rows.length === 0 && <div className="empty">Send a message to start.</div>}
          <div style={{ height: virt.getTotalSize(), position: 'relative' }}>
            {virt.getVirtualItems().map((v) => {
              const { item, turn } = rows[v.index]
              const previous = rows[v.index - 1]
              const startsReply = item.type !== 'userMessage' && (previous?.turn.id !== turn.id || previous.item.type === 'userMessage')
              return (
                <div key={v.key} data-index={v.index} ref={virt.measureElement} style={{ position: 'absolute', top: 0, left: 0, right: 0, transform: `translateY(${v.start}px)` }}>
                  {startsReply && (
                    <div className="reply-author">
                      <span className="odex-mark" aria-hidden="true" /> Odex
                    </div>
                  )}
                  <ItemView item={item} turn={turn} threadId={id} />
                </div>
              )
            })}
          </div>
          {running && pending.length === 0 && (
            <div className="row small muted" style={{ padding: '6px 0' }}>
              <span className="spinner" />
              {t.status === 'compacting' ? 'Compacting context…' : t.status === 'reconnecting' ? 'Reconnecting…' : 'Working…'}
            </div>
          )}
          {pending.map((r) => (
            <ApprovalCard key={r.id} req={r} />
          ))}
        </div>
      </div>
      <div className="composer-area">
        {reading && (
          <button className="btn jump-latest" aria-label="Jump to latest" title="Jump to latest" onClick={jumpToLatest}>
            <ArrowDown size={16} />
          </button>
        )}
        <div className="inner">
          <ModelWarning threadId={id} />
          <GoalRow threadId={id} />
          <Queued threadId={id} />
          {!running && ts.followups.length > 0 && (
            <div className="followups" aria-label="Suggested follow-ups">
              {ts.followups.map((f) => (
                <button key={f} className="chip" onClick={() => void A.sendMessage(id, [{ type: 'text', text: f }])}>
                  {f}
                </button>
              ))}
            </div>
          )}
          <Composer threadId={id} />
        </div>
      </div>
    </div>
  )
}
