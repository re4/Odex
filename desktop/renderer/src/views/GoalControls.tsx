import { useEffect, useState } from 'react'
import { Infinity as InfinityIcon, Network, Pause, Pencil, Play, Target, X } from 'lucide-react'
import type { Goal } from '@shared/index'
import { Modal } from '@/components/ui'
import { useApp } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import * as A from '@/lib/actions'
import '@/styles/thread-nav.css'

const GOAL_BADGE: Record<string, string> = { active: 'accent', paused: 'warning', done: 'success', blocked: 'danger', budgetExhausted: 'warning' }
const GOAL_LABEL: Record<string, string> = { budgetExhausted: 'budget used up' }

function goalElapsed(goal: Goal): number | null {
  if (goal.status === 'active') return Math.max(0, Math.floor((Date.now() - goal.startedAt) / 1000))
  if (goal.status === 'paused' && goal.pausedAt) return Math.max(0, Math.floor((goal.pausedAt - goal.startedAt) / 1000))
  return null
}

export function GoalRow({ threadId }: { threadId: string }) {
  const goal = useApp((s) => s.threads[threadId]?.thread.goal)
  const [editing, setEditing] = useState(false)
  const [, tick] = useState(0)
  const active = goal?.status === 'active'
  useEffect(() => {
    if (!active) return
    const t = setInterval(() => tick((x) => x + 1), 1000)
    return () => clearInterval(t)
  }, [active])
  if (!goal || goal.status === 'cleared') return null
  const secs = goalElapsed(goal)
  const run = (m: 'thread/goal/pause' | 'thread/goal/resume' | 'thread/goal/clear') => void call(m, { threadId }).catch((e: Error) => toast(e.message, 'error'))
  const parts = [
    secs != null ? `${A.formatDuration(secs)}${goal.timeBudgetSecs ? ` / ${A.formatDuration(goal.timeBudgetSecs)}` : ''}` : goal.timeBudgetSecs ? `${A.formatDuration(goal.timeBudgetSecs)} budget` : '',
    `${goal.turns} ${goal.turns === 1 ? 'turn' : 'turns'}`,
    `${A.formatTokenCount(goal.tokensUsed)}${goal.tokenBudget ? ` / ${A.formatTokenCount(goal.tokenBudget)}` : ''} tok`,
  ].filter(Boolean)
  return (
    <div className={`goal-row ${goal.status}`} role="status" aria-label="Goal">
      {goal.persistent ? <InfinityIcon size={16} color="var(--accent)" /> : <Target size={14} color="var(--accent)" />}
      <span className="ellipsis grow" title={goal.lastUpdate ? `${goal.objective}\n\nLast update: ${goal.lastUpdate}` : goal.objective}>
        <b>{goal.persistent ? 'Persistent goal' : 'Goal'}</b> · {goal.objective}
        {goal.persistent && goal.lastUpdate && <span className="goal-update ellipsis">{goal.lastUpdate}</span>}
      </span>
      <span className={`badge ${GOAL_BADGE[goal.status] ?? ''}`}>{GOAL_LABEL[goal.status] ?? goal.status}</span>
      <span className="xs subtle goal-metrics">
        {parts.join(' · ')}
      </span>
      <span className="goal-actions">
        {!!goal.swarmWorkers && (
          <button className="icon-btn sm goal-team" aria-label="View goal swarm" title={`View swarm · ${goal.swarmWorkers} workers`}
            onClick={() => useApp.getState().setUi({ sidePanelOpen: true, sidePanelTab: 'swarm', swarmSetup: null })}>
            <Network size={13} />{goal.swarmWorkers}
          </button>
        )}
        {goal.status === 'active' && (
          <button className="icon-btn sm" title="Pause goal and stop this turn" aria-label="Pause goal" onClick={() => run('thread/goal/pause')}>
            <Pause size={13} />
          </button>
        )}
        {(goal.status === 'paused' || goal?.status === 'blocked') && (
          <button className="icon-btn sm" title="Resume goal" aria-label="Resume goal" onClick={() => run('thread/goal/resume')}>
            <Play size={13} />
          </button>
        )}
        <button className="icon-btn sm" title="Edit goal and budgets" aria-label="Edit goal" onClick={() => setEditing(true)}>
          <Pencil size={13} />
        </button>
        <button className="icon-btn sm" title="Clear goal" aria-label="Clear goal" onClick={() => run('thread/goal/clear')}>
          <X size={13} />
        </button>
      </span>
      {editing && <GoalEditor threadId={threadId} goal={goal} onClose={() => setEditing(false)} />}
    </div>
  )
}

export function GoalEditor({ threadId, goal, initialText = '', onClose }: { threadId: string | null; goal?: Goal; initialText?: string; onClose: () => void }) {
  const [persistent, setPersistent] = useState(goal?.persistent ?? false)
  const [swarmWorkers, setSwarmWorkers] = useState(goal?.swarmWorkers ?? 0)
  const kind = useApp(s => threadId ? s.threads[threadId]?.thread.kind : 'normal')
  const [objective, setObjective] = useState(goal?.objective ?? initialText)
  const [time, setTime] = useState(goal?.timeBudgetSecs ? A.formatDuration(goal.timeBudgetSecs) : '')
  const [tokens, setTokens] = useState(() => {
    if (!goal?.tokenBudget) return ''
    const short = A.formatTokenCount(goal.tokenBudget)
    return A.parseTokenCount(short) === goal.tokenBudget ? short : String(goal.tokenBudget)
  })
  const [busy, setBusy] = useState(false)
  const timeSecs = time.trim() ? A.parseDuration(time) : null
  const tokenN = tokens.trim() ? A.parseTokenCount(tokens) : null
  const timeBad = !!time.trim() && timeSecs === null
  const tokensBad = !!tokens.trim() && tokenN === null
  const reopens = goal?.status === 'done' || goal?.status === 'blocked' || goal?.status === 'budgetExhausted'
  const save = async () => {
    if (busy || !objective.trim() || timeBad || tokensBad) return
    setBusy(true)
    try {
      const s = useApp.getState()
      const id = threadId ?? (await A.createHomeThread(true))
      if (!id) return
      await call('thread/goal/set', { threadId: id, objective: objective.trim(), timeBudgetSecs: timeSecs, tokenBudget: tokenN, persistent, swarmWorkers, edit: !!goal })
      const current = useApp.getState()
      if (!goal && initialText) {
        if (threadId && current.threads[id]?.draft === initialText) current.patchThread(id, { draft: '' })
        if (!threadId && current.home === s.home && current.home.text === initialText) current.resetHome()
      }
      onClose()
    } catch (e) {
      toast((e as Error).message, 'error')
    } finally {
      setBusy(false)
    }
  }
  const secs = goal ? goalElapsed(goal) : null
  return (
    <Modal
      title={goal ? 'Edit goal' : 'Set a goal'}
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-primary" disabled={busy || !objective.trim() || timeBad || tokensBad} onClick={() => void save()}>
            {!goal ? 'Start goal' : reopens ? 'Save and resume' : 'Save'}
          </button>
        </>
      }
    >
      <div className="goal-form" onKeyDown={(e) => e.key === 'Enter' && (e.ctrlKey || e.metaKey) && void save()}>
        <div className="field span2">
          <label htmlFor="goal-objective">Objective</label>
          <textarea id="goal-objective" className="textarea" autoFocus placeholder="Build a playable first level with movement, checkpoints and a restart screen." value={objective} onChange={(e) => setObjective(e.target.value)} aria-label="Goal objective" />
        </div>
        <label className="goal-persistent span2">
          <InfinityIcon size={19} />
          <span className="grow">
            <b>Persistent mode</b>
            <span className="hint">Save milestones as you work. Resume from the last checkpoint after a restart.</span>
          </span>
          <input type="checkbox" role="switch" aria-label="Persistent mode" checked={persistent} onChange={(e) => setPersistent(e.target.checked)} />
        </label>
        {(kind === 'normal' || kind === 'side') && (
          <label className="goal-persistent span2 goal-swarm">
            <Network size={18} />
            <span className="grow">
              <b>Swarm</b>
              <span className="hint">Workers check each step in parallel. The lead makes edits. All workers use the goal’s budget.</span>
            </span>
            <select className="select" aria-label="Goal swarm workers" value={swarmWorkers} onChange={(e) => setSwarmWorkers(Number(e.target.value))}>
              <option value={0}>Off</option>
              {[2, 3, 4, 5, 6, 7, 8].map(n => <option key={n} value={n}>{n} workers</option>)}
            </select>
          </label>
        )}
        <div className="field">
          <label htmlFor="goal-time">Time budget</label>
          <input id="goal-time" className="input" placeholder="none (e.g. 30m, 1h30m)" value={time} onChange={(e) => setTime(e.target.value)} aria-label="Time budget" aria-invalid={timeBad} />
          {timeBad ? <span className="err">Use a duration like 30m, 1h30m or 90s</span> : <span className="hint">Paused time does not count.</span>}
        </div>
        <div className="field">
          <label htmlFor="goal-tokens">Token budget</label>
          <input id="goal-tokens" className="input" placeholder="none (e.g. 200k, 1.5m)" value={tokens} onChange={(e) => setTokens(e.target.value)} aria-label="Token budget" aria-invalid={tokensBad} />
          {tokensBad ? <span className="err">Use a count like 200k or 1.5m</span> : <span className="hint">Total tokens across goal turns.</span>}
        </div>
        {goal && <div className="goal-progress span2">
          <span>Status · {GOAL_LABEL[goal.status] ?? goal.status}</span>
          {secs != null && <span>Elapsed · {A.formatDuration(secs)}</span>}
          <span>Turns · {goal.turns}</span>
          <span>Tokens used · {A.formatTokenCount(goal.tokensUsed)}</span>
        </div>}
        {!!goal?.checkpoints?.length && (
          <details className="goal-log span2">
            <summary>Recent checkpoints ({goal.checkpoints.length})</summary>
            <ol>{goal.checkpoints.map((step, i) => <li key={i}>{step}</li>)}</ol>
          </details>
        )}
        {!goal && <div className="hint span2">Odex will keep working until the goal is complete, it needs your input or a budget is reached. You can pause at any time.</div>}
        {reopens && <div className="hint span2">Saving reopens the goal and the agent continues working on it.</div>}
      </div>
    </Modal>
  )
}
