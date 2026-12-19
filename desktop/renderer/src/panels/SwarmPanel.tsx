import { useCallback, useEffect, useRef, useState } from 'react'
import {
  ArrowUpRight, Check, ChevronDown, CircleAlert, CircleCheck, CircleDashed,
  Crown, GitBranch, GitMerge, LoaderCircle, MessageSquare, Network, Plus, Send,
  Square, Trash2, UsersRound,
} from 'lucide-react'
import type { SwarmBoard, SwarmJob, SwarmRole } from '@shared/index'
import { useApp, isRunning } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import { confirmDialog, createHomeThread } from '@/lib/actions'
import '@/styles/swarm.css'

const roles = ['Researcher', 'Builder', 'Reviewer', 'Tester', 'Architect', 'Designer', 'Writer', 'Analyst']
const presets: Record<string, string[]> = {
  Explore: ['Researcher', 'Architect', 'Reviewer'],
  Build: ['Architect', 'Builder', 'Tester'],
  Review: ['Correctness', 'Performance', 'Test coverage'],
}
const makeRole = (role: string): SwarmRole => ({ role, task: '', write: false })
const initial = () => presets.Explore.map(makeRole)
const active = (phase?: string) => ['planning', 'working', 'summarizing', 'combining'].includes(phase ?? '')
const canMessage = (job: SwarmJob) => ['queued', 'starting', 'running'].includes(job.status)
const live = (job: SwarmJob) => canMessage(job) || ['finishing', 'stopping'].includes(job.status)
const modelName = (key?: string | null) => key?.split(':').slice(-1)[0] || 'Lead model'
const titles: Record<string, string> = {
  planning: 'Planning assignments', working: 'Team at work', summarizing: 'Preparing final report',
  stopped: 'Swarm stopped', failed: 'Run failed', partial: 'Finished with issues', completed: 'Work complete', combining: 'Combining changes',
}

function Hero({ board, count, slots }: { board?: SwarmBoard; count: number; slots: number }) {
  const done = board?.jobs.filter(j => !live(j)).length ?? 0
  return <header className="sw-hero">
    <svg aria-hidden="true" viewBox="0 0 130 110">
      <circle cx="65" cy="55" r="45" className="sw-orbit" />
      <circle cx="65" cy="55" r="32" className="sw-orbit" />
      {Array.from({ length: count }, (_, i) => {
        const angle = (i / count) * Math.PI * 2 - 1.15
        const x = 65 + 44 * Math.cos(angle)
        const y = 55 + 44 * Math.sin(angle)
        return <g key={i} data-status={board?.jobs[i].status}>
          <line x1="65" y1="55" x2={x} y2={y} />
          <circle cx={x} cy={y} r="5.5" />
        </g>
      })}
      <circle cx="65" cy="55" r="15" className="sw-hub" />
      <Crown x={57} y={47} width={16} height={16} color="white" />
    </svg>
    <div className="sw-overline"><Network size={13} /> Swarm mode</div>
    <h2>{board ? titles[board.phase] : 'Build a team'}</h2>
    <span aria-live="polite">{board ? `${done} of ${count} finished` : `1 lead · ${count} worker${count === 1 ? '' : 's'}`} · {slots === 1 ? 'one at a time' : `up to ${slots} at once`}</span>
    {board && <progress max={count} value={done} aria-label="Team progress" />}
  </header>
}

export function SwarmPanel() {
  const selected = useApp(s => s.selectedThreadId)
  const current = useApp(s => selected ? s.threads[selected]?.thread : undefined)
  const lead = current?.kind === 'subagent' ? current.parentThreadId : selected
  const board = useApp(s => lead ? s.threads[lead]?.swarm : null)
  const fresh = useApp(s => !!lead && s.ui.swarmSetup?.threadId === lead && s.ui.swarmSetup.fresh)
  const [error, setError] = useState('')
  useEffect(() => {
    if (!lead) return
    let stale = false
    setError('')
    const before = useApp.getState().threads[lead]?.swarm
    void call('swarm/read', { threadId: lead }).then(async r => {
      if (!useApp.getState().threads[lead]) await useApp.getState().refreshThreads()
      const s = useApp.getState()
      if (stale) return
      if (!s.threads[lead]) return setError('The lead thread is unavailable.')
      if (s.threads[lead].swarm === before) s.patchThread(lead, { swarm: r.board ?? null })
    }).catch((e: Error) => { if (!stale) setError(e.message) })
    return () => { stale = true }
  }, [lead])
  if (lead && board === undefined) return <div className="empty">{error || 'Loading team…'}</div>
  if (board && lead !== selected && !board.jobs.some(j => j.threadId === selected)) {
    return <div className="empty">This worker is outside the latest swarm.</div>
  }
  if (board && (!fresh || active(board.phase) || lead !== selected)) return <Dashboard key={board.id} board={board} />
  if (current && current.kind !== 'normal' && current.kind !== 'side') return <div className="empty">Open a regular chat to lead a swarm.</div>
  return <Setup key={lead || 'home'} id={lead ?? null} previous={board} />
}

function Setup({ id, previous }: { id: string | null; previous?: SwarmBoard | null }) {
  const home = useApp(s => s.home)
  const ts = useApp(s => id ? s.threads[id] : undefined)
  const models = useApp(s => s.models)
  const fallback = useApp(s => s.defaultModel)
  const projectId = useApp(s => id ? ts?.thread.projectId : s.ui.newThreadProjectId)
  const git = useApp(s => s.projects.find(p => p.id === projectId)?.isGit)
  const [workers, setWorkers] = useState<SwarmRole[]>(() => previous?.jobs.filter(j => j.parent === 'lead').map(j => ({ ...j.assignment, task: '', write: false })) ?? initial())
  const [preset, setPreset] = useState(previous ? '' : 'Explore')
  const [slots, setSlots] = useState(previous?.concurrency ?? 3)
  const [delegate, setDelegate] = useState(false)
  const [busy, setBusy] = useState(false)
  const lock = useRef(false)
  const thread = ts?.thread
  const draft = id ? ts?.draft ?? '' : home.text
  const attached = (id ? ts?.attachments : home.attachments)?.length ?? 0
  const model = (id ? thread?.model : home.model) ?? fallback
  const canWrite = !!git && (thread?.permissionMode ?? home.permission) !== 'read-only'
  const running = isRunning(thread)
  const reason = busy ? 'Starting swarm…' : running ? 'Wait for the current turn to finish.'
    : attached ? 'Swarm objectives use text. Remove attachments to start.'
    : !model ? 'Select a lead model in the composer.'
    : !draft.trim() ? 'Enter an objective to start.'
    : workers.some(w => !w.role.trim()) ? 'Give every worker a role.'
    : workers.some(w => w.write && !canWrite) ? 'Select a writable Git project or turn off editing.'
    : workers.some(w => w.model && !models.some(m => m.available && m.key === w.model)) ? 'Choose an available worker model.'
    : ''
  const change = (i: number, patch: Partial<SwarmRole>) => {
    setWorkers(list => list.map((w, index) => index === i ? { ...w, ...patch } : w))
    setPreset('')
  }
  const start = useCallback(async () => {
    if (lock.current) return
    if (reason) return toast(reason)
    lock.current = true
    setBusy(true)
    let target = id
    try {
      target ??= await createHomeThread(true)
      if (!target) return
      const response = await call('swarm/start', { threadId: target, objective: draft.trim(), workers, concurrency: slots, allowDelegation: delegate })
      const s = useApp.getState()
      const cur = s.threads[target]
      if (cur?.swarm?.id !== response.id) s.patchThread(target, { swarm: response })
      if (!id && s.home === home) s.resetHome()
      if (id && cur?.draft === draft) s.patchThread(id, { draft: '' })
      if (s.ui.swarmSetup?.threadId === id) s.setUi({ swarmSetup: null })
    } catch (e) {
      if (!id && target) {
        const s = useApp.getState()
        if (!s.threads[target]?.draft) s.patchThread(target, { draft })
      }
      toast((e as Error).message, 'error')
    } finally {
      setBusy(false)
      lock.current = false
    }
  }, [reason, draft, id, workers, slots, delegate, home])
  useEffect(() => {
    const submit = () => {
      if (useApp.getState().ui.swarmSetup?.threadId === id) void start()
    }
    window.addEventListener('odex:swarm-submit', submit)
    return () => window.removeEventListener('odex:swarm-submit', submit)
  }, [start, id])

  return <section className="sw-panel" aria-label="Set up swarm">
    <div className="sw-scroll">
      <Hero count={workers.length} slots={slots} />
      <label className="sw-label" htmlFor="sw-objective">Team objective</label>
      <textarea className="input sw-objective" id="sw-objective" rows={3} placeholder="What should the team accomplish?" value={draft}
        onChange={e => id ? useApp.getState().patchThread(id, { draft: e.target.value }) : useApp.getState().patchHome({ text: e.target.value })} />
      <div className="sw-lead"><Crown size={15} /> Team lead <span title={model ?? ''}>{modelName(model)}</span></div>
      <div className="sw-label">Team preset</div>
      <div className="sw-presets">
        {Object.entries(presets).map(([name, list]) => <button key={name} aria-pressed={preset === name}
          onClick={() => { setWorkers(list.map(makeRole)); setPreset(name) }}>{name}</button>)}
      </div>
      <div className="sw-label">Workers <button className="btn btn-ghost btn-sm" disabled={workers.length >= 8} onClick={() => {
        setWorkers([...workers, makeRole(roles.find(r => !workers.some(w => w.role === r)) || 'Specialist')]); setPreset('')
      }}><Plus size={13} /> Add worker</button></div>
      <div className="sw-stack">
        {workers.map((w, i) => <div key={i} className="sw-card sw-config">
          <div className="sw-row">
            <span className="sw-avatar" data-index={i % 4}>{i + 1}</span>
            <input className="sw-name" aria-label={`Worker ${i + 1} role`} maxLength={60} placeholder="Role" value={w.role} onChange={e => change(i, { role: e.target.value })} />
            <button className="icon-btn sm" aria-label={`Remove worker ${i + 1}`} disabled={workers.length === 1} onClick={() => { setWorkers(workers.filter((_, k) => k !== i)); setPreset('') }}><Trash2 size={13} /></button>
          </div>
          <div className="sw-row">
            <select className="select" aria-label={`Worker ${i + 1} model`} value={w.model ?? ''} onChange={e => change(i, { model: e.target.value || null })}>
              <option value="">Same as lead</option>
              {models.filter(m => m.available).map(m => <option key={m.key} value={m.key}>{m.displayName}{models.some(other => other.key !== m.key && other.displayName === m.displayName) && ` · ${m.providerId}`}</option>)}
            </select>
            <label className="sw-check" title={canWrite ? 'Use an isolated Git worktree' : 'Select a writable Git project to enable editing'}>
              <input type="checkbox" aria-label={`Worker ${i + 1} editing`} checked={w.write} disabled={!canWrite && !w.write} onChange={e => change(i, { write: e.target.checked })} />
              <GitBranch size={12} /> Edit
            </label>
          </div>
          <input className="input" aria-label={`Worker ${i + 1} task`} value={w.task} placeholder="Let the lead assign a task" maxLength={2000} onChange={e => change(i, { task: e.target.value })} />
        </div>)}
      </div>
      <div className="sw-row sw-options">
        <label htmlFor="sw-slots">Parallel workers</label>
        <select className="select" id="sw-slots" value={slots} onChange={e => setSlots(Number(e.target.value))}>
          {Array.from({ length: 8 }, (_, i) => <option key={i + 1}>{i + 1}</option>)}
        </select>
      </div>
      <label className="sw-check"><input type="checkbox" checked={delegate} onChange={e => setDelegate(e.target.checked)} /> Allow nested delegation</label>
      <p className="sw-hint">{delegate ? 'Each initial worker can queue two read-only specialists. The team shares one limit of 16 tasks.' : 'Workers stay read-only unless you select Edit. Each editor gets an isolated Git worktree from HEAD.'}</p>
    </div>
    <footer className="sw-footer">
      <div className="sw-hint">{reason || (workers.some(w => w.write) ? 'Edits stay in worktrees until you combine them.' : 'The lead assigns tasks and summarizes results here.')}</div>
      <div className="sw-row">
        {previous && <button className="btn" onClick={() => useApp.getState().setUi({ swarmSetup: null })}>Back</button>}
        <button className="btn btn-primary" disabled={!!reason} onClick={() => void start()}><UsersRound size={15} /> Start swarm</button>
      </div>
    </footer>
  </section>
}

function Dashboard({ board }: { board: SwarmBoard }) {
  const selected = useApp(s => s.selectedThreadId)
  const select = useApp(s => s.selectThread)
  const [recipient, setRecipient] = useState('all')
  const [text, setText] = useState('')
  const [sending, setSending] = useState(false)
  const running = active(board.phase)
  const messaging = ['planning', 'working'].includes(board.phase)
  const editable = board.jobs.filter(j => j.assignment.write && j.status === 'completed')
  const open = board.jobs.filter(canMessage)
  const available = recipient === 'lead' || recipient === 'all' || open.some(j => j.id === recipient)
  const names = (id: string) => ({ all: 'Everyone', user: 'You', lead: 'Lead' }[id] || board.jobs.find(j => j.id === id)?.assignment.role || id)
  async function control(action: string, target = 'all', message?: string) {
    try {
      if (action === 'combine' && !await confirmDialog('Combine worker changes?', 'Apply the completed editing workers’ changes to the current clean checkout? The result stays unstaged. Conflicts leave the destination unchanged.', 'Combine')) return
      setSending(true)
      await call('swarm/control', { threadId: board.threadId, runId: board.id, action, target, text: message })
      if (action === 'message') setText(current => current.trim() === message ? '' : current)
    } catch (e) { toast((e as Error).message, 'error') }
    finally { setSending(false) }
  }
  return <section className="sw-panel" aria-label="Swarm dashboard">
    <div className="sw-scroll">
      <Hero board={board} count={board.jobs.length} slots={board.concurrency} />
      <div className="sw-goal">{board.objective}</div>
      <button className="sw-lead" onClick={() => void select(board.threadId)} title="Open team lead"><Crown size={15} /> Team lead <span>{modelName(board.leaderModel)}</span><ArrowUpRight size={14} /></button>
      <div className="sw-label">Task board <span className="sw-hint">{board.jobs.filter(j => j.status === 'running').length} running · {board.jobs.filter(j => j.status === 'queued').length} queued</span></div>
      <div className="sw-stack">{board.jobs.map((j, i) => <Job key={j.id} job={j} index={i} cancel={() => void control('cancel', j.id)} />)}</div>
      {editable.length > 0 && ['completed', 'partial'].includes(board.phase) && <div className="sw-merge">
        {board.integration === 'applied' ? <div className="sw-row"><Check size={15} /> Applied to your checkout for review</div> : board.integration === 'unchanged' ? 'No worker changes to apply.' : <>
          <button className="btn" disabled={sending} onClick={() => void control('combine')}><GitMerge size={14} /> Combine changes</button>
          <p className="sw-hint">{board.integration || 'Review each editing worker before combining. Git will merge clean changes and stop on conflicts.'}</p>
        </>}
      </div>}
      <div className="sw-label"><span className="sw-row"><MessageSquare size={14} /> Team messages</span> <span className="sw-hint">{board.messages.length}</span></div>
      <div className="sw-log" role="log" aria-label="Team messages">
        {!board.messages.length && <p className="sw-hint">Updates between workers and the lead appear here.</p>}
        {board.messages.map((m, i) => <div key={i} className="sw-post">
          <div><strong>{names(m.from)}</strong> → {names(m.to)} <time>{new Date(m.sentAt).toLocaleTimeString([], { hour: '2-digit', minute: '2-digit' })}</time></div>
          <p>{m.text}</p>
        </div>)}
      </div>
    </div>
    <footer className="sw-footer">
      {messaging && <form onSubmit={e => { e.preventDefault(); if (available && text.trim() && !sending) void control('message', recipient, text.trim()) }}>
        <div className="sw-row">
          <select className="select" aria-label="Message recipient" value={recipient} onChange={e => setRecipient(e.target.value)}>
            {!available && <option disabled value={recipient}>{recipient} stopped</option>}
            <option value="all">Everyone</option><option value="lead">Lead</option>
            {open.map(j => <option key={j.id} value={j.id}>{j.id} · {j.assignment.role}</option>)}
          </select>
          <input className="input" aria-label="Team message" placeholder="Send a note…" maxLength={2000} value={text} onChange={e => setText(e.target.value)} />
          <button className="icon-btn" aria-label="Send team message" disabled={!available || !text.trim() || sending}><Send size={15} /></button>
        </div>
      </form>}
      {running ? <button className="btn sw-stop" disabled={sending || board.phase === 'combining'} onClick={() => void control('cancel')}><Square size={12} /> Stop swarm</button>
        : selected !== board.threadId ? <button className="btn" onClick={() => void select(board.threadId)}>Return to lead</button>
          : <button className="btn" onClick={() => useApp.getState().setUi({ swarmSetup: { threadId: board.threadId, fresh: true } })}><Plus size={14} /> New swarm</button>}
    </footer>
  </section>
}

function Job({ job, index, cancel }: { job: SwarmJob; index: number; cancel: () => void }) {
  const t = useApp(s => job.threadId ? s.threads[job.threadId]?.thread : undefined)
  const waiting = t?.status === 'waitingApproval' && live(job)
  const state = waiting ? 'approval needed' : job.status
  const Icon = waiting || state === 'failed' ? CircleAlert : state === 'completed' ? CircleCheck : state === 'running' || state === 'starting' ? LoaderCircle : CircleDashed
  return <div className="sw-card sw-job" data-status={state}>
    <div className="sw-row">
      <span className="sw-avatar" data-index={index % 4}>{index + 1}</span>
      <strong>{job.assignment.role}</strong>
      <span className="sw-state"><Icon size={12} /> {state}</span>
      {canMessage(job) && <button className="icon-btn sm" title="Cancel task" aria-label={`Cancel ${job.id}`} onClick={cancel}><Square size={11} /></button>}
    </div>
    <p>{job.assignment.task || 'Waiting for the team lead…'}</p>
    <div className="sw-row sw-hint">
      {job.parent !== 'lead' && <span>From {job.parent}</span>}
      <span className="sw-model" title={job.assignment.model ?? ''}>{modelName(job.assignment.model)}</span>
      {job.threadId && <button className="sw-open" onClick={() => void useApp.getState().selectThread(job.threadId!)}>{waiting ? 'Review request' : 'Open worker'} <ArrowUpRight size={12} /></button>}
    </div>
    {job.branch && <div className="sw-branch"><GitBranch size={12} /> {job.branch}</div>}
    {job.report && <details><summary><ChevronDown size={13} /> Worker report</summary><p>{job.report}</p></details>}
  </div>
}
