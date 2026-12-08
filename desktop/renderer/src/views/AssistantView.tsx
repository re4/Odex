import { useCallback, useEffect, useMemo, useState, type ReactNode } from 'react'
import {
  Bell,
  Brain,
  CalendarClock,
  Check,
  CircleAlert,
  Clock,
  FolderOpen,
  FolderPlus,
  Globe,
  ListTodo,
  MessageSquare,
  MonitorSmartphone,
  Pencil,
  Play,
  Plug,
  Plus,
  Repeat,
  Send,
  Settings2,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
  Zap,
} from 'lucide-react'
import type { AssistantActivity, AssistantPlanned, AssistantProfile, AssistantReminder, AssistantState, AssistantSuggestion, AssistantTask, Automation, McpServerToml, Thread } from '@shared/index'
import { useApp, type AssistantTab } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import * as A from '@/lib/actions'
import { Modal, Toggle } from '@/components/ui'
import { ScheduleField, ago, buildSchedule, formatWhen, parseSched, until, useScheduleDescriptions, useTick, type Sched } from '@/views/AutomationsView'
import { normalizeMcpServer } from '@/views/settings/McpSettings'
import '@/styles/automations.css'
import '@/styles/integrations.css'
import '@/styles/assistant.css'

/** Run a call that returns the new assistant state; false (and a toast) if it failed. */
type Apply = (what: string, fn: () => Promise<AssistantState>) => Promise<boolean>

const RUNS_NOTE = 'Reminders and routines fire while Odex is open or running in the tray.'

const TABS: Array<{ id: AssistantTab; label: string }> = [
  { id: 'today', label: 'Today' },
  { id: 'tasks', label: 'Tasks' },
  { id: 'reminders', label: 'Reminders' },
  { id: 'routines', label: 'Routines' },
  { id: 'activity', label: 'Activity' },
  { id: 'memory', label: 'Memory' },
  { id: 'connectors', label: 'Connectors' },
]

const setTab = (assistantTab: AssistantTab) => useApp.setState({ assistantTab })

/** `2026-12-08T09:30` (local time) for a datetime-local input. */
function toLocalInput(ms: number): string {
  const d = new Date(ms)
  const p = (n: number) => String(n).padStart(2, '0')
  return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())}T${p(d.getHours())}:${p(d.getMinutes())}`
}

function fromLocalInput(v: string): number | null {
  const t = v ? new Date(v).getTime() : NaN
  return Number.isFinite(t) ? t : null
}

function endOfToday(): number {
  const d = new Date()
  d.setHours(23, 59, 59, 999)
  return d.getTime()
}

/** "Today 14:30", "Tomorrow 09:00", else weekday and date. */
function whenLabel(ms: number): string {
  const d = new Date(ms)
  const time = d.toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime()
  const diff = Math.round((day(d) - day(new Date())) / 86_400_000)
  if (diff === 0) return `Today ${time}`
  if (diff === 1) return `Tomorrow ${time}`
  if (diff === -1) return `Yesterday ${time}`
  return formatWhen(ms)
}

function dayLabel(ms: number): string {
  const d = new Date(ms)
  const day = (x: Date) => new Date(x.getFullYear(), x.getMonth(), x.getDate()).getTime()
  const diff = Math.round((day(d) - day(new Date())) / 86_400_000)
  if (diff === 0) return 'Today'
  if (diff === -1) return 'Yesterday'
  return d.toLocaleDateString(undefined, { weekday: 'long', month: 'short', day: 'numeric' })
}

function greeting(p: AssistantProfile): string {
  const h = new Date().getHours()
  const part = h < 5 ? 'Good evening' : h < 12 ? 'Good morning' : h < 18 ? 'Good afternoon' : 'Good evening'
  return p.userName.trim() ? `${part}, ${p.userName.trim()}` : part
}

function threadTitle(t: Thread): string {
  return t.name || t.preview || 'New conversation'
}

function Card(props: { title: string; icon?: ReactNode; action?: ReactNode; children: ReactNode; testId?: string }) {
  return (
    <section className="asst-card" aria-label={props.title} data-testid={props.testId}>
      <div className="asst-card-head">
        {props.icon}
        <h2 className="grow">{props.title}</h2>
        {props.action}
      </div>
      {props.children}
    </section>
  )
}

function Empty({ children }: { children: ReactNode }) {
  return <div className="asst-empty">{children}</div>
}

// ---------------------------------------------------------------- ask

function AskBox({ name }: { name: string }) {
  const [text, setText] = useState('')
  const [busy, setBusy] = useState(false)
  const send = async () => {
    if (!text.trim() || busy) return
    setBusy(true)
    const id = await A.askAssistant(text)
    setBusy(false)
    if (id) setText('')
  }
  return (
    <div className="asst-ask">
      <textarea
        className="textarea"
        rows={2}
        value={text}
        aria-label={`Ask ${name}`}
        placeholder={`Ask ${name} to plan your day, remember something, set a reminder, or do a task for you…`}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
            e.preventDefault()
            void send()
          }
        }}
      />
      <button className="btn btn-primary" disabled={busy || !text.trim()} onClick={() => void send()} title="Start a conversation (Enter)">
        <Send size={14} /> Ask
      </button>
    </div>
  )
}

// ---------------------------------------------------------------- rows

function TaskRow({ t, apply, onEdit }: { t: AssistantTask; apply: Apply; onEdit?: () => void }) {
  const overdue = !t.done && !!t.due && t.due < Date.now()
  const setDone = (done: boolean) => void apply('Could not update the task', () => call('assistant/taskUpsert', { id: t.id, title: t.title, notes: t.notes ?? null, due: t.due ?? null, done }))
  return (
    <li className={`asst-row ${t.done ? 'done' : ''}`}>
      <button className={`asst-check ${t.done ? 'on' : ''}`} role="checkbox" aria-checked={t.done} aria-label={t.done ? `Reopen ${t.title}` : `Complete ${t.title}`} onClick={() => setDone(!t.done)}>
        {t.done && <Check size={12} />}
      </button>
      <div className="grow" style={{ minWidth: 0 }}>
        <div className="asst-row-title">{t.title}</div>
        {(t.due || t.notes) && (
          <div className="asst-row-meta">
            {t.due && (
              <span className={overdue ? 'asst-overdue' : ''} title={formatWhen(t.due)}>
                {overdue ? 'Overdue · ' : 'Due '}
                {whenLabel(t.due)}
              </span>
            )}
            {t.notes && <span className="ellipsis">{t.notes}</span>}
          </div>
        )}
      </div>
      {onEdit && (
        <button className="icon-btn sm" aria-label={`Edit ${t.title}`} title="Edit" onClick={onEdit}>
          <Pencil size={13} />
        </button>
      )}
      <button className="icon-btn sm danger" aria-label={`Delete ${t.title}`} title="Delete" onClick={() => void apply('Could not delete the task', () => call('assistant/taskDelete', { id: t.id }))}>
        <Trash2 size={13} />
      </button>
    </li>
  )
}

function ReminderRow({ r, apply }: { r: AssistantReminder; apply: Apply }) {
  const due = !r.done && r.at <= Date.now()
  return (
    <li className={`asst-row ${r.done ? 'done' : ''}`}>
      <span className="asst-row-icon">
        <Bell size={14} />
      </span>
      <div className="grow" style={{ minWidth: 0 }}>
        <div className="asst-row-title">{r.text}</div>
        <div className="asst-row-meta">
          <span title={formatWhen(r.at)}>
            {whenLabel(r.at)}
            {!r.done && !due && <span className="subtle"> ({until(r.at)})</span>}
          </span>
          {r.repeat && (
            <span className="badge">
              <Repeat size={10} style={{ marginRight: 3 }} />
              {r.repeat}
            </span>
          )}
          {r.done && r.firedAt && <span className="subtle">fired {ago(r.firedAt)}</span>}
        </div>
      </div>
      {!r.done && (
        <button
          className="btn btn-sm btn-ghost"
          title="Dismiss: it will not fire again"
          onClick={() => void apply('Could not dismiss the reminder', () => call('assistant/reminderUpsert', { id: r.id, text: r.text, at: r.at, repeat: r.repeat ?? null, done: true }))}
        >
          <Check size={13} /> Dismiss
        </button>
      )}
      <button className="icon-btn sm danger" aria-label={`Delete reminder ${r.text}`} title="Delete" onClick={() => void apply('Could not delete the reminder', () => call('assistant/reminderDelete', { id: r.id }))}>
        <Trash2 size={13} />
      </button>
    </li>
  )
}

function ConversationRow({ t }: { t: Thread }) {
  const waiting = t.status === 'waitingApproval'
  const running = t.status === 'running' || t.status === 'compacting' || t.status === 'reconnecting'
  return (
    <li>
      <button className="asst-row asst-row-button" onClick={() => void useApp.getState().selectThread(t.id)}>
        <span className="asst-row-icon">{waiting ? <CircleAlert size={14} color="var(--warning)" /> : running ? <span className="spinner" style={{ width: 12, height: 12 }} /> : <MessageSquare size={14} />}</span>
        <span className="grow ellipsis asst-row-title">{threadTitle(t)}</span>
        {waiting && <span className="badge warning">needs approval</span>}
        {!waiting && t.unread && <span className="dot accent" aria-label="Unread" />}
        <span className="xs subtle">{ago(t.updatedAt)}</span>
      </button>
    </li>
  )
}

const ACTIVITY_ICON: Record<string, ReactNode> = {
  action: <Zap size={13} />,
  approval: <ShieldCheck size={13} />,
  memory: <Brain size={13} />,
  task: <ListTodo size={13} />,
  reminder: <Bell size={13} />,
  routine: <Clock size={13} />,
}

function ActivityRow({ a }: { a: AssistantActivity }) {
  const known = useApp((s) => !!a.threadId && !!s.threads[a.threadId])
  const badge = a.status === 'failed' ? 'danger' : a.status === 'declined' ? 'warning' : a.status === 'approved' ? 'success' : ''
  return (
    <li className="asst-row">
      <span className="asst-row-icon">{ACTIVITY_ICON[a.kind] ?? <Zap size={13} />}</span>
      <div className="grow" style={{ minWidth: 0 }}>
        <div className="asst-row-title">{a.title}</div>
        {a.detail && <div className="asst-row-meta ellipsis selectable">{a.detail}</div>}
      </div>
      {a.status !== 'done' && <span className={`badge ${badge}`}>{a.status}</span>}
      <span className="xs subtle" title={new Date(a.at).toLocaleString()}>
        {new Date(a.at).toLocaleTimeString(undefined, { hour: '2-digit', minute: '2-digit' })}
      </span>
      {known && a.threadId && (
        <button className="icon-btn sm" aria-label="Open the conversation" title="Open the conversation" onClick={() => void useApp.getState().selectThread(a.threadId!)}>
          <MessageSquare size={13} />
        </button>
      )}
    </li>
  )
}

const PLANNED_ICON: Record<string, ReactNode> = { reminder: <Bell size={13} />, routine: <Clock size={13} />, task: <ListTodo size={13} /> }

function PlannedRow({ p }: { p: AssistantPlanned }) {
  return (
    <li className="asst-row">
      <span className="asst-row-icon">{PLANNED_ICON[p.kind] ?? <CalendarClock size={13} />}</span>
      <div className="grow" style={{ minWidth: 0 }}>
        <div className="asst-row-title">{p.title}</div>
        <div className="asst-row-meta">
          <span className="badge">{p.kind}</span>
          {p.detail && <span className="ellipsis">{p.detail}</span>}
        </div>
      </div>
      <span className="xs subtle" title={p.at ? formatWhen(p.at) : undefined}>
        {p.at ? (p.at < Date.now() ? `${whenLabel(p.at)} (due)` : `${whenLabel(p.at)} · ${until(p.at)}`) : 'Not scheduled'}
      </span>
    </li>
  )
}

// ---------------------------------------------------------------- today

function TodayTab({ state, apply, conversations }: { state: AssistantState; apply: Apply; conversations: Thread[] }) {
  const eod = endOfToday()
  const waiting = conversations.filter((t) => t.status === 'waitingApproval' || t.unread)
  const tasks = state.tasks.filter((t) => !t.done && !!t.due && t.due <= eod)
  const reminders = state.reminders.filter((r) => !r.done && r.at <= eod)
  const later = state.planned.filter((p) => !!p.at && p.at > eod).slice(0, 6)
  const recent = state.activity.slice(0, 6)
  return (
    <div className="asst-grid">
      <div className="asst-col">
        {waiting.length > 0 && (
          <Card title="Waiting for you" icon={<CircleAlert size={15} color="var(--warning)" />} testId="assistant-waiting">
            <ul className="asst-list">
              {waiting.map((t) => (
                <ConversationRow key={t.id} t={t} />
              ))}
            </ul>
          </Card>
        )}
        <Card
          title="Today"
          icon={<CalendarClock size={15} />}
          testId="assistant-today"
          action={
            <button className="btn btn-sm btn-ghost" onClick={() => setTab('tasks')}>
              All tasks
            </button>
          }
        >
          {tasks.length + reminders.length === 0 ? (
            <Empty>Nothing is due today.</Empty>
          ) : (
            <ul className="asst-list">
              {tasks.map((t) => (
                <TaskRow key={t.id} t={t} apply={apply} />
              ))}
              {reminders.map((r) => (
                <ReminderRow key={r.id} r={r} apply={apply} />
              ))}
            </ul>
          )}
        </Card>
        <Card
          title="Coming up"
          icon={<Clock size={15} />}
          action={
            <button
              className="btn btn-sm btn-ghost"
              onClick={() => {
                setTab('activity')
                window.dispatchEvent(new CustomEvent('odex:assistant-activity', { detail: 'planned' }))
              }}
            >
              Everything planned
            </button>
          }
        >
          {later.length === 0 ? (
            <Empty>Nothing is planned after today.</Empty>
          ) : (
            <ul className="asst-list">
              {later.map((p) => (
                <PlannedRow key={`${p.kind}-${p.id}`} p={p} />
              ))}
            </ul>
          )}
        </Card>
      </div>
      <div className="asst-col">
        <Card
          title="Conversations"
          icon={<MessageSquare size={15} />}
          testId="assistant-conversations"
          action={
            <button className="btn btn-sm btn-ghost" onClick={() => void A.createThread({ kind: 'assistant' })}>
              <Plus size={13} /> New
            </button>
          }
        >
          {conversations.length === 0 ? (
            <Empty>No conversations yet. Ask something above to start one.</Empty>
          ) : (
            <ul className="asst-list">
              {conversations.slice(0, 8).map((t) => (
                <ConversationRow key={t.id} t={t} />
              ))}
            </ul>
          )}
        </Card>
        <Card
          title="Recently done"
          icon={<Check size={15} />}
          action={
            <button className="btn btn-sm btn-ghost" onClick={() => setTab('activity')}>
              Full log
            </button>
          }
        >
          {recent.length === 0 ? (
            <Empty>What the assistant does for you is listed here.</Empty>
          ) : (
            <ul className="asst-list">
              {recent.map((a) => (
                <ActivityRow key={a.id} a={a} />
              ))}
            </ul>
          )}
        </Card>
      </div>
    </div>
  )
}

// ---------------------------------------------------------------- tasks

function TaskEditor({ task, apply, onClose }: { task: AssistantTask; apply: Apply; onClose: () => void }) {
  const [title, setTitle] = useState(task.title)
  const [notes, setNotes] = useState(task.notes ?? '')
  const [due, setDue] = useState(task.due ? toLocalInput(task.due) : '')
  const save = async () => {
    const ok = await apply('Could not save the task', () => call('assistant/taskUpsert', { id: task.id, title: title.trim(), notes: notes.trim() || null, due: fromLocalInput(due), done: task.done }))
    if (ok) onClose()
  }
  return (
    <Modal
      title="Edit task"
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-primary" disabled={!title.trim()} onClick={() => void save()}>
            Save
          </button>
        </>
      }
    >
      <div className="col" style={{ gap: 12 }}>
        <div className="field">
          <label htmlFor="at-title">Task</label>
          <input id="at-title" className="input" value={title} onChange={(e) => setTitle(e.target.value)} autoFocus />
        </div>
        <div className="field">
          <label htmlFor="at-due">Due</label>
          <div className="row" style={{ gap: 6 }}>
            <input id="at-due" className="input" type="datetime-local" style={{ width: 230 }} value={due} onChange={(e) => setDue(e.target.value)} />
            {due && (
              <button className="btn btn-sm btn-ghost" onClick={() => setDue('')}>
                No due date
              </button>
            )}
          </div>
        </div>
        <div className="field">
          <label htmlFor="at-notes">Notes</label>
          <textarea id="at-notes" className="textarea" rows={3} value={notes} onChange={(e) => setNotes(e.target.value)} />
        </div>
      </div>
    </Modal>
  )
}

function TasksTab({ state, apply }: { state: AssistantState; apply: Apply }) {
  const [title, setTitle] = useState('')
  const [due, setDue] = useState('')
  const [editing, setEditing] = useState<AssistantTask | null>(null)
  const [showDone, setShowDone] = useState(false)
  const open = state.tasks.filter((t) => !t.done)
  const done = state.tasks.filter((t) => t.done)
  const add = async () => {
    if (!title.trim()) return
    const ok = await apply('Could not add the task', () => call('assistant/taskUpsert', { title: title.trim(), due: fromLocalInput(due), done: false }))
    if (ok) {
      setTitle('')
      setDue('')
    }
  }
  return (
    <div className="asst-col">
      <form
        className="asst-add"
        onSubmit={(e) => {
          e.preventDefault()
          void add()
        }}
      >
        <input className="input grow" value={title} aria-label="New task" placeholder="Add a task…" onChange={(e) => setTitle(e.target.value)} />
        <input className="input" type="datetime-local" aria-label="Due" title="Due (optional)" style={{ width: 210 }} value={due} onChange={(e) => setDue(e.target.value)} />
        <button className="btn btn-primary" type="submit" disabled={!title.trim()}>
          <Plus size={14} /> Add
        </button>
      </form>
      <Card title={`Open (${open.length})`} icon={<ListTodo size={15} />} testId="assistant-tasks-open">
        {open.length === 0 ? (
          <Empty>No open tasks. Add one above, or tell the assistant what is on your mind and it will sort it into tasks.</Empty>
        ) : (
          <ul className="asst-list">
            {open.map((t) => (
              <TaskRow key={t.id} t={t} apply={apply} onEdit={() => setEditing(t)} />
            ))}
          </ul>
        )}
      </Card>
      {done.length > 0 && (
        <Card
          title={`Completed (${done.length})`}
          icon={<Check size={15} />}
          action={
            <button className="btn btn-sm btn-ghost" aria-expanded={showDone} onClick={() => setShowDone(!showDone)}>
              {showDone ? 'Hide' : 'Show'}
            </button>
          }
        >
          {showDone && (
            <ul className="asst-list">
              {done.slice(0, 100).map((t) => (
                <TaskRow key={t.id} t={t} apply={apply} />
              ))}
            </ul>
          )}
        </Card>
      )}
      {editing && <TaskEditor task={editing} apply={apply} onClose={() => setEditing(null)} />}
    </div>
  )
}

// ---------------------------------------------------------------- reminders

const REPEATS: Array<{ id: string; label: string }> = [
  { id: '', label: 'Once' },
  { id: 'daily', label: 'Every day' },
  { id: 'weekdays', label: 'Weekdays' },
  { id: 'weekly', label: 'Every week' },
  { id: 'monthly', label: 'Every month' },
]

function nextHour(): string {
  const d = new Date(Date.now() + 3_600_000)
  d.setMinutes(0, 0, 0)
  return toLocalInput(d.getTime())
}

function RemindersTab({ state, apply }: { state: AssistantState; apply: Apply }) {
  const [text, setText] = useState('')
  const [at, setAt] = useState(nextHour)
  const [repeat, setRepeat] = useState('')
  const [showPast, setShowPast] = useState(false)
  const upcoming = state.reminders.filter((r) => !r.done)
  const past = state.reminders.filter((r) => r.done)
  const when = fromLocalInput(at)
  const add = async () => {
    if (!text.trim() || when === null) return
    const ok = await apply('Could not set the reminder', () => call('assistant/reminderUpsert', { text: text.trim(), at: when, repeat: repeat || null, done: false }))
    if (ok) setText('')
  }
  return (
    <div className="asst-col">
      <form
        className="asst-add"
        onSubmit={(e) => {
          e.preventDefault()
          void add()
        }}
      >
        <input className="input grow" value={text} aria-label="New reminder" placeholder="Remind me to…" onChange={(e) => setText(e.target.value)} />
        <input className="input" type="datetime-local" aria-label="When" style={{ width: 210 }} value={at} onChange={(e) => setAt(e.target.value)} />
        <select className="select" aria-label="Repeat" style={{ width: 130 }} value={repeat} onChange={(e) => setRepeat(e.target.value)}>
          {REPEATS.map((r) => (
            <option key={r.id} value={r.id}>
              {r.label}
            </option>
          ))}
        </select>
        <button className="btn btn-primary" type="submit" disabled={!text.trim() || when === null}>
          <Plus size={14} /> Set
        </button>
      </form>
      <Card title={`Upcoming (${upcoming.length})`} icon={<Bell size={15} />} testId="assistant-reminders">
        {upcoming.length === 0 ? (
          <Empty>No reminders. Set one above, or say “remind me tomorrow at 9 to call the dentist” in a conversation.</Empty>
        ) : (
          <ul className="asst-list">
            {upcoming.map((r) => (
              <ReminderRow key={r.id} r={r} apply={apply} />
            ))}
          </ul>
        )}
      </Card>
      {past.length > 0 && (
        <Card
          title={`Past (${past.length})`}
          icon={<Check size={15} />}
          action={
            <button className="btn btn-sm btn-ghost" aria-expanded={showPast} onClick={() => setShowPast(!showPast)}>
              {showPast ? 'Hide' : 'Show'}
            </button>
          }
        >
          {showPast && (
            <ul className="asst-list">
              {past.slice(0, 100).map((r) => (
                <ReminderRow key={r.id} r={r} apply={apply} />
              ))}
            </ul>
          )}
        </Card>
      )}
      <p className="asst-note">A reminder shows a system notification and a note in the app. {RUNS_NOTE}</p>
    </div>
  )
}

// ---------------------------------------------------------------- routines

const ROUTINE_PRESETS: Array<{ id: string; name: string; when: string; about: string }> = [
  { id: 'morning', name: 'Morning briefing', when: 'Every day at 08:00', about: 'Tasks, reminders and what is planned today, plus anything urgent from connected apps.' },
  { id: 'evening', name: 'End-of-day summary', when: 'Every day at 18:00', about: 'What got done, what is still open, and a short plan for tomorrow.' },
  { id: 'weekly', name: 'Weekly review', when: 'Fridays at 16:00', about: 'The week in review, what slipped, and three priorities for next week.' },
]

function RoutineEditor({ routine, apply, onClose }: { routine: Automation | null; apply: Apply; onClose: () => void }) {
  const [name, setName] = useState(routine?.name ?? '')
  const [prompt, setPrompt] = useState(routine?.prompt ?? '')
  const [sched, setSched] = useState<Sched>(() => (routine ? parseSched(routine.schedule) : { preset: 'daily', minute: 0, time: '08:00', day: 1, custom: '0 8 * * 1-5' }))
  const [enabled, setEnabled] = useState(routine?.enabled ?? true)
  const [schedOk, setSchedOk] = useState(false)
  const schedule = buildSchedule(sched)
  const save = async () => {
    const ok = await apply('Could not save the routine', () =>
      call('assistant/routineUpsert', { id: routine?.id ?? null, name: name.trim() || prompt.trim().split('\n')[0].slice(0, 48), schedule, prompt: prompt.trim(), enabled }),
    )
    if (ok) onClose()
  }
  return (
    <Modal
      title={routine ? 'Edit routine' : 'New routine'}
      onClose={onClose}
      className="auto-editor"
      footer={
        <>
          <label className="checkbox small" style={{ marginRight: 'auto' }}>
            <Toggle checked={enabled} onChange={setEnabled} label="Enabled" />
            Enabled
          </label>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-primary" disabled={!prompt.trim() || !schedOk} onClick={() => void save()}>
            {routine ? 'Save' : 'Create'}
          </button>
        </>
      }
    >
      <div className="col auto-form">
        <div className="field">
          <label htmlFor="ar-name">Name</label>
          <input id="ar-name" className="input" value={name} placeholder="Inbox check" onChange={(e) => setName(e.target.value)} />
        </div>
        <div className="field">
          <label htmlFor="ar-prompt">What should the assistant do each time?</label>
          <textarea id="ar-prompt" className="textarea" rows={4} value={prompt} placeholder="Check my inbox for anything that needs an answer today and list it with a one-line summary each." onChange={(e) => setPrompt(e.target.value)} />
        </div>
        <ScheduleField sched={sched} onChange={setSched} onValid={setSchedOk} idPrefix="ar" />
        <p className="asst-note" style={{ margin: 0 }}>
          A routine runs unattended as the assistant, with its memory and tools. Steps that need your approval wait for you. {RUNS_NOTE}
        </p>
      </div>
    </Modal>
  )
}

function RoutinesTab({ state, apply }: { state: AssistantState; apply: Apply }) {
  const [editing, setEditing] = useState<Automation | 'new' | null>(null)
  const descs = useScheduleDescriptions(state.routines.map((a) => a.schedule))
  const has = (preset: string) => state.routines.some((a) => a.name.toLowerCase() === ROUTINE_PRESETS.find((p) => p.id === preset)?.name.toLowerCase())
  const runNow = async (a: Automation) => {
    try {
      await call('automation/runNow', { id: a.id })
      toast(`Started “${a.name}”. The result lands in Activity.`)
    } catch (e) {
      toast(`Could not run: ${(e as Error).message}`, 'error')
    }
  }
  return (
    <div className="asst-col">
      <div className="asst-presets">
        {ROUTINE_PRESETS.map((p) => (
          <div key={p.id} className="asst-preset">
            <div className="asst-row-title">{p.name}</div>
            <div className="xs subtle">{p.when}</div>
            <p>{p.about}</p>
            <button
              className="btn btn-sm"
              disabled={has(p.id)}
              data-testid={`routine-preset-${p.id}`}
              onClick={() => void apply('Could not add the routine', () => call('assistant/routineUpsert', { name: '', schedule: p.id, prompt: '', enabled: true }))}
            >
              {has(p.id) ? (
                <>
                  <Check size={13} /> Added
                </>
              ) : (
                <>
                  <Plus size={13} /> Add
                </>
              )}
            </button>
          </div>
        ))}
      </div>
      <Card
        title={`Routines (${state.routines.length})`}
        icon={<Clock size={15} />}
        testId="assistant-routines"
        action={
          <button className="btn btn-sm btn-primary" onClick={() => setEditing('new')}>
            <Plus size={13} /> New routine
          </button>
        }
      >
        {state.routines.length === 0 ? (
          <Empty>No routines yet. Add one of the three above, or write your own: anything you would ask the assistant, on a schedule.</Empty>
        ) : (
          <ul className="asst-list">
            {state.routines.map((a) => (
              <li key={a.id} className={`asst-row ${a.enabled ? '' : 'done'}`}>
                <span className="asst-row-icon">
                  <Clock size={14} />
                </span>
                <div className="grow" style={{ minWidth: 0 }}>
                  <div className="asst-row-title">{a.name}</div>
                  <div className="asst-row-meta">
                    <span title={a.schedule}>{descs[a.schedule]?.description ?? a.schedule}</span>
                    <span className="subtle">{a.enabled ? (a.nextRunAt ? `next ${until(a.nextRunAt)}` : 'not scheduled') : 'paused'}</span>
                    {a.lastRunAt && <span className="subtle">last run {ago(a.lastRunAt)}</span>}
                  </div>
                </div>
                <Toggle
                  checked={a.enabled}
                  label={`${a.name} enabled`}
                  onChange={(v) => void apply('Could not update the routine', () => call('assistant/routineUpsert', { id: a.id, name: a.name, schedule: a.schedule, prompt: a.prompt, enabled: v }))}
                />
                <button className="btn btn-sm" title="Run now" onClick={() => void runNow(a)}>
                  <Play size={12} /> Run now
                </button>
                <button className="icon-btn sm" aria-label={`Edit ${a.name}`} title="Edit" onClick={() => setEditing(a)}>
                  <Pencil size={13} />
                </button>
                <button
                  className="icon-btn sm danger"
                  aria-label={`Delete ${a.name}`}
                  title="Delete"
                  onClick={async () => {
                    if (!(await A.confirmDialog('Delete routine', `Delete “${a.name}”? Its past runs stay in Activity.`, 'Delete', true))) return
                    void apply('Could not delete the routine', () => call('assistant/routineDelete', { id: a.id }))
                  }}
                >
                  <Trash2 size={13} />
                </button>
              </li>
            ))}
          </ul>
        )}
      </Card>
      <p className="asst-note">
        Each run starts an assistant conversation and reports in{' '}
        <button className="link" onClick={() => useApp.getState().setUi({ view: 'activity' })}>
          Activity
        </button>
        . {RUNS_NOTE}
      </p>
      {editing && <RoutineEditor routine={editing === 'new' ? null : editing} apply={apply} onClose={() => setEditing(null)} />}
    </div>
  )
}

// ---------------------------------------------------------------- activity

function ActivityTab({ state, apply }: { state: AssistantState; apply: Apply }) {
  const [mode, setMode] = useState<'done' | 'planned'>('done')
  useEffect(() => {
    const on = (e: Event) => setMode((e as CustomEvent).detail === 'planned' ? 'planned' : 'done')
    window.addEventListener('odex:assistant-activity', on)
    return () => window.removeEventListener('odex:assistant-activity', on)
  }, [])
  const days = useMemo(() => {
    const out: Array<{ day: string; rows: AssistantActivity[] }> = []
    for (const a of state.activity) {
      const day = dayLabel(a.at)
      const last = out[out.length - 1]
      if (last && last.day === day) last.rows.push(a)
      else out.push({ day, rows: [a] })
    }
    return out
  }, [state.activity])
  return (
    <div className="asst-col">
      <div className="row" style={{ gap: 8 }}>
        <div className="seg" role="tablist" aria-label="Activity">
          <button role="tab" aria-selected={mode === 'done'} onClick={() => setMode('done')}>
            Done
          </button>
          <button role="tab" aria-selected={mode === 'planned'} onClick={() => setMode('planned')}>
            Planned ({state.planned.length})
          </button>
        </div>
        <span className="grow" />
        {mode === 'done' && state.activity.length > 0 && (
          <button
            className="btn btn-sm btn-ghost"
            onClick={async () => {
              if (!(await A.confirmDialog('Clear the activity log', 'Remove every entry from the assistant’s activity log? Tasks, reminders, memories and conversations are kept.', 'Clear', true))) return
              void apply('Could not clear the log', () => call('assistant/activityClear', {}))
            }}
          >
            <Trash2 size={13} /> Clear log
          </button>
        )}
      </div>
      {mode === 'done' ? (
        days.length === 0 ? (
          <Empty>Nothing yet. Everything the assistant does is logged here: actions it took, what it asked you to approve, what it remembered or planned.</Empty>
        ) : (
          days.map((d) => (
            <Card key={d.day} title={d.day}>
              <ul className="asst-list">
                {d.rows.map((a) => (
                  <ActivityRow key={a.id} a={a} />
                ))}
              </ul>
            </Card>
          ))
        )
      ) : state.planned.length === 0 ? (
        <Empty>Nothing is planned. Reminders, routines and tasks with a due date show up here, soonest first.</Empty>
      ) : (
        <Card title="Planned" icon={<CalendarClock size={15} />}>
          <ul className="asst-list">
            {state.planned.map((p) => (
              <PlannedRow key={`${p.kind}-${p.id}`} p={p} />
            ))}
          </ul>
        </Card>
      )}
    </div>
  )
}

// ---------------------------------------------------------------- memory

function MemoryTab({ state, apply, onSetup, setState }: { state: AssistantState; apply: Apply; onSetup: () => void; setState: (s: AssistantState) => void }) {
  const [text, setText] = useState('')
  const [query, setQuery] = useState('')
  const add = async () => {
    if (!text.trim()) return
    const ok = await apply('Could not remember that', () => call('assistant/memoryAdd', { text: text.trim() }))
    if (ok) setText('')
  }
  const forget = async (what: string) => {
    try {
      const r = await call('assistant/forget', { text: what })
      setState(r.state)
      toast(r.removed.length ? `Forgot ${r.removed.length} thing${r.removed.length === 1 ? '' : 's'}.` : 'Nothing remembered matched that.')
      setQuery('')
    } catch (e) {
      toast(`Could not forget that: ${(e as Error).message}`, 'error')
    }
  }
  const p = state.profile
  return (
    <div className="asst-col">
      <Card
        title="About you"
        icon={<Sparkles size={15} />}
        action={
          <button className="btn btn-sm btn-ghost" onClick={onSetup}>
            <Pencil size={13} /> Edit
          </button>
        }
      >
        {p.userName.trim() || p.about.trim() ? (
          <div className="asst-about selectable">
            {p.userName.trim() && <div>Calls you {p.userName.trim()}.</div>}
            {p.about.trim() && <div>{p.about.trim()}</div>}
          </div>
        ) : (
          <Empty>Tell the assistant what it should always know about you: your work, your city, how you like answers.</Empty>
        )}
      </Card>
      <form
        className="asst-add"
        onSubmit={(e) => {
          e.preventDefault()
          void add()
        }}
      >
        <input className="input grow" value={text} aria-label="New memory" placeholder="Something to remember, e.g. “I am vegetarian” or “my sister Ana lives in Lisbon”" onChange={(e) => setText(e.target.value)} />
        <button className="btn btn-primary" type="submit" disabled={!text.trim()}>
          <Plus size={14} /> Remember
        </button>
      </form>
      <Card title={`Remembered (${state.memories.length})`} icon={<Brain size={15} />} testId="assistant-memories">
        {state.memories.length === 0 ? (
          <Empty>Nothing yet. The assistant saves what you tell it about yourself as you talk; you can also add things here.</Empty>
        ) : (
          <ul className="asst-list">
            {state.memories.map((m) => (
              <li key={m.id} className="asst-row">
                <span className="asst-row-icon">
                  <Brain size={13} />
                </span>
                <div className="grow selectable asst-row-title" style={{ minWidth: 0 }}>
                  {m.text}
                </div>
                <span className="xs subtle">{ago(m.createdAt)}</span>
                <button className="icon-btn sm danger" aria-label={`Forget: ${m.text}`} title="Forget this" onClick={() => void apply('Could not forget that', () => call('assistant/memoryDelete', { id: m.id }))}>
                  <Trash2 size={13} />
                </button>
              </li>
            ))}
          </ul>
        )}
      </Card>
      {state.memories.length > 0 && (
        <form
          className="asst-add"
          onSubmit={(e) => {
            e.preventDefault()
            if (query.trim()) void forget(query.trim())
          }}
        >
          <input className="input grow" value={query} aria-label="Forget" placeholder="Forget everything about…" onChange={(e) => setQuery(e.target.value)} />
          <button className="btn" type="submit" disabled={!query.trim()}>
            Forget
          </button>
          <button
            className="btn btn-danger"
            type="button"
            onClick={async () => {
              if (!(await A.confirmDialog('Forget everything', `Remove all ${state.memories.length} things the assistant remembers about you? This cannot be undone.`, 'Forget everything', true))) return
              void forget('everything')
            }}
          >
            Forget everything
          </button>
        </form>
      )}
      <p className="asst-note">
        Memory stays on this computer, in the assistant’s folder. It is separate from coding memories (
        <button className="link" onClick={() => A.openSettings('memories')}>
          Settings → Memories
        </button>
        ) and is only used in assistant conversations.
      </p>
    </div>
  )
}

// ---------------------------------------------------------------- connectors

const STATE_DOT: Record<string, string> = { ready: 'success', starting: 'accent', failed: 'danger', needsAuth: 'warning' }
const STATE_LABEL: Record<string, string> = { ready: 'Ready', starting: 'Starting', failed: 'Failed', needsAuth: 'Sign-in required', disabled: 'Off', stopped: 'Stopped' }

function ConnectorsTab({ onSetup }: { onSetup: () => void }) {
  const servers = useApp((s) => s.mcp)
  const [cfg, setCfg] = useState<Record<string, McpServerToml>>({})
  useEffect(() => {
    let cancelled = false
    void call('config/read', {})
      .then((r) => {
        if (cancelled) return
        const user = (r.user.mcp_servers ?? {}) as Record<string, Partial<McpServerToml> | undefined>
        setCfg(Object.fromEntries(Object.entries(user).map(([k, v]) => [k, normalizeMcpServer(v)])))
      })
      .catch(() => {})
    return () => {
      cancelled = true
    }
  }, [servers.length])
  const save = async (name: string, patch: Partial<McpServerToml>) => {
    const base = cfg[name]
    if (!base) return
    const server = { ...base, ...patch }
    try {
      const r = await call('mcp/upsert', { name, server })
      useApp.setState({ mcp: r.servers })
      setCfg((c) => ({ ...c, [name]: server }))
    } catch (e) {
      toast(`Could not update ${name}: ${(e as Error).message}`, 'error')
    }
  }
  return (
    <div className="asst-col">
      <Card
        title={`Connected apps (${servers.length})`}
        icon={<Plug size={15} />}
        testId="assistant-connectors"
        action={
          <div className="row" style={{ gap: 6 }}>
            <button className="btn btn-sm" onClick={() => A.openSettings('plugins')}>
              Browse plugins
            </button>
            <button className="btn btn-sm btn-primary" onClick={() => A.openSettings('mcp')}>
              <Plus size={13} /> Add a connector
            </button>
          </div>
        }
      >
        {servers.length === 0 ? (
          <Empty>
            No apps are connected. A connector is an MCP server for mail, a calendar, notes, a task tracker or anything else; add one and the assistant can read and act there.
          </Empty>
        ) : (
          <ul className="asst-list">
            {servers.map((s) => {
              const own = cfg[s.name]
              return (
                <li key={s.name} className={`asst-row ${s.enabled ? '' : 'done'}`}>
                  <span className={`dot ${STATE_DOT[s.state] ?? ''}`} title={STATE_LABEL[s.state] ?? s.state} />
                  <div className="grow" style={{ minWidth: 0 }}>
                    <div className="asst-row-title">{s.name}</div>
                    <div className="asst-row-meta">
                      <span>{STATE_LABEL[s.state] ?? s.state}</span>
                      {s.state === 'ready' && (
                        <span>
                          {s.tools.filter((t) => t.enabled).length}/{s.tools.length} tools offered
                        </span>
                      )}
                      {s.purpose && <span className="ellipsis">{s.purpose}</span>}
                      {s.error && <span className="ellipsis asst-overdue">{s.error}</span>}
                    </div>
                  </div>
                  {own ? (
                    <>
                      <select
                        className="select"
                        style={{ width: 150 }}
                        aria-label={`Access for ${s.name}`}
                        title="What the assistant (and every other thread) may do through this app"
                        value={s.readOnly ? 'read_only' : 'full'}
                        onChange={(e) => void save(s.name, { access: e.target.value === 'read_only' ? 'read_only' : null })}
                      >
                        <option value="full">Read and change</option>
                        <option value="read_only">Read only</option>
                      </select>
                      <Toggle checked={s.enabled} label={`${s.name} enabled`} onChange={(v) => void save(s.name, { enabled: v })} />
                    </>
                  ) : (
                    <span className="badge" title="Provided by an installed plugin; turn the plugin off in Settings → Plugins">
                      plugin
                    </span>
                  )}
                </li>
              )
            })}
          </ul>
        )}
      </Card>
      <Card title="What else it can use" icon={<ShieldCheck size={15} />}>
        <ul className="asst-list">
          <li className="asst-row">
            <span className="asst-row-icon">
              <FolderOpen size={14} />
            </span>
            <div className="grow">
              <div className="asst-row-title">Folders</div>
              <div className="asst-row-meta">Its own workspace, plus the folders you allow in the setup.</div>
            </div>
            <button className="btn btn-sm" onClick={onSetup}>
              Choose folders
            </button>
          </li>
          <li className="asst-row">
            <span className="asst-row-icon">
              <Globe size={14} />
            </span>
            <div className="grow">
              <div className="asst-row-title">Browser</div>
              <div className="asst-row-meta">Web search and the in-app browser. A site that is not on your allowed list asks before it opens.</div>
            </div>
            <button className="btn btn-sm" onClick={() => A.openSettings('browser')}>
              Settings
            </button>
          </li>
          <li className="asst-row">
            <span className="asst-row-icon">
              <MonitorSmartphone size={14} />
            </span>
            <div className="grow">
              <div className="asst-row-title">Apps on this computer</div>
              <div className="asst-row-meta">Computer use, for apps without a connector. Off until you turn it on; apps you have not allowed ask first.</div>
            </div>
            <button className="btn btn-sm" onClick={() => A.openSettings('computer-use')}>
              Settings
            </button>
          </li>
        </ul>
      </Card>
      <p className="asst-note">
        A connector set to <b>Read only</b> offers only its reading tools. With <b>Read and change</b>, a call that changes something asks you first unless you auto-approve that tool in{' '}
        <button className="link" onClick={() => A.openSettings('mcp')}>
          Settings → MCP servers
        </button>
        .
      </p>
    </div>
  )
}

// ---------------------------------------------------------------- setup

function SetupDialog({ state, apply, onClose }: { state: AssistantState; apply: Apply; onClose: () => void }) {
  const [p, setP] = useState<AssistantProfile>(state.profile)
  const patch = (x: Partial<AssistantProfile>) => setP((cur) => ({ ...cur, ...x }))
  const addFolders = async () => {
    const picked = await window.odex.dialog.openFolder({ multi: true })
    if (picked?.length) patch({ folders: [...new Set([...p.folders, ...picked])] })
  }
  const save = async () => {
    const ok = await apply('Could not save the setup', () => call('assistant/setProfile', { ...p, name: p.name.trim() || 'Assistant', onboarded: true }))
    if (ok) onClose()
  }
  return (
    <Modal
      title="Set up your assistant"
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-primary" onClick={() => void save()}>
            Save
          </button>
        </>
      }
    >
      <div className="col" style={{ gap: 12 }}>
        <div className="int-form-grid">
          <div className="field">
            <label htmlFor="as-name">Its name</label>
            <input id="as-name" className="input" value={p.name} placeholder="Assistant" onChange={(e) => patch({ name: e.target.value })} />
          </div>
          <div className="field">
            <label htmlFor="as-user">What it calls you</label>
            <input id="as-user" className="input" value={p.userName} placeholder="Your name" onChange={(e) => patch({ userName: e.target.value })} />
          </div>
        </div>
        <div className="field">
          <label htmlFor="as-about">What it should always know about you</label>
          <textarea id="as-about" className="textarea" rows={4} value={p.about} placeholder="Your work, your city and time habits, the people you mention often, how you like answers (short, with sources, …)." onChange={(e) => patch({ about: e.target.value })} />
        </div>
        <div className="field">
          <span className="field-label">Folders it may read and change</span>
          <ul className="asst-list">
            <li className="asst-row">
              <span className="asst-row-icon">
                <FolderOpen size={14} />
              </span>
              <span className="grow ellipsis mono small" title={state.workspace}>
                {state.workspace}
              </span>
              <span className="badge">its workspace</span>
              <button className="icon-btn sm" aria-label="Open the workspace folder" title="Open folder" onClick={() => void window.odex.shell.openPath(state.workspace)}>
                <FolderOpen size={13} />
              </button>
            </li>
            {p.folders.map((f) => (
              <li key={f} className="asst-row">
                <span className="asst-row-icon">
                  <FolderOpen size={14} />
                </span>
                <span className="grow ellipsis mono small" title={f}>
                  {f}
                </span>
                <button className="icon-btn sm" aria-label={`Remove ${f}`} title="Remove" onClick={() => patch({ folders: p.folders.filter((x) => x !== f) })}>
                  <X size={13} />
                </button>
              </li>
            ))}
          </ul>
          <div>
            <button className="btn btn-sm" onClick={() => void addFolders()}>
              <FolderPlus size={13} /> Add a folder
            </button>
          </div>
          <span className="hint">Outside these folders it can read, and asks before it changes anything.</span>
        </div>
        <label className="checkbox small">
          <Toggle checked={p.proactive} onChange={(v) => patch({ proactive: v })} label="Suggest next steps" />
          Suggest next steps on this page and at the end of answers
        </label>
      </div>
    </Modal>
  )
}

// ---------------------------------------------------------------- page

/** The personal assistant: ask box, today, tasks, reminders, routines, activity log, memory and connectors. */
export function AssistantView() {
  const rev = useApp((s) => s.assistantRev)
  const tab = useApp((s) => s.assistantTab)
  const threadsMap = useApp((s) => s.threads)
  const order = useApp((s) => s.threadOrder)
  const [state, setState] = useState<AssistantState | null>(null)
  const [failed, setFailed] = useState<string | null>(null)
  const [setupOpen, setSetupOpen] = useState(false)
  const tick = useTick(30_000)

  useEffect(() => {
    let cancelled = false
    void call('assistant/state', {})
      .then((s) => {
        if (cancelled) return
        setState(s)
        setFailed(null)
      })
      .catch((e: Error) => !cancelled && setFailed(e.message))
    return () => {
      cancelled = true
    }
  }, [rev, tick])

  const apply: Apply = useCallback(async (what, fn) => {
    try {
      setState(await fn())
      return true
    } catch (e) {
      toast(`${what}: ${(e as Error).message}`, 'error')
      return false
    }
  }, [])

  const conversations = useMemo(
    () =>
      order
        .map((id) => threadsMap[id]?.thread)
        .filter((t): t is Thread => !!t && t.kind === 'assistant' && !t.archived && !t.ephemeral)
        .sort((a, b) => b.updatedAt - a.updatedAt),
    [order, threadsMap],
  )

  if (!state) {
    return (
      <div className="auto-page">
        <div className="auto-inner">
          <div className="empty">{failed ? <span className="selectable">Could not load the assistant: {failed}</span> : <span className="spinner" />}</div>
        </div>
      </div>
    )
  }

  const onSuggestion = (s: AssistantSuggestion) => {
    if (s.prompt) return void A.askAssistant(s.prompt)
    if (s.action === 'setup') setSetupOpen(true)
    else if (s.action === 'connectors' || s.action === 'routines' || s.action === 'tasks') setTab(s.action)
  }
  const counts: Partial<Record<AssistantTab, number>> = {
    tasks: state.tasks.filter((t) => !t.done).length,
    reminders: state.reminders.filter((r) => !r.done).length,
    routines: state.routines.filter((a) => a.enabled).length,
    memory: state.memories.length,
  }

  return (
    <div className="auto-page asst-page" data-testid="assistant-page">
      <div className="auto-inner">
        <header className="auto-header">
          <span className="asst-avatar">
            <Sparkles size={20} />
          </span>
          <div className="grow">
            <h1>{state.profile.name}</h1>
            <p>
              {greeting(state.profile)}. Your personal assistant remembers what you tell it, keeps your tasks and reminders, runs routines on a schedule and acts in the apps you connect. Steps that change something outside its
              workspace ask you first.
            </p>
          </div>
          <button className="btn" onClick={() => setSetupOpen(true)}>
            <Settings2 size={14} /> Set up
          </button>
        </header>

        <AskBox name={state.profile.name} />

        {state.suggestions.length > 0 && (
          <div className="asst-suggestions" aria-label="Suggestions">
            {state.suggestions.map((s) => (
              <button key={s.id} className="chip" data-testid={`suggestion-${s.id}`} onClick={() => onSuggestion(s)}>
                <Sparkles size={12} /> {s.title}
              </button>
            ))}
          </div>
        )}

        <div className="seg asst-tabs" role="tablist" aria-label="Assistant">
          {TABS.map((t) => (
            <button key={t.id} role="tab" aria-selected={tab === t.id} data-testid={`assistant-tab-${t.id}`} onClick={() => setTab(t.id)}>
              {t.label}
              {!!counts[t.id] && <span className="asst-count">{counts[t.id]}</span>}
            </button>
          ))}
        </div>

        {tab === 'today' && <TodayTab state={state} apply={apply} conversations={conversations} />}
        {tab === 'tasks' && <TasksTab state={state} apply={apply} />}
        {tab === 'reminders' && <RemindersTab state={state} apply={apply} />}
        {tab === 'routines' && <RoutinesTab state={state} apply={apply} />}
        {tab === 'activity' && <ActivityTab state={state} apply={apply} />}
        {tab === 'memory' && <MemoryTab state={state} apply={apply} setState={setState} onSetup={() => setSetupOpen(true)} />}
        {tab === 'connectors' && <ConnectorsTab onSetup={() => setSetupOpen(true)} />}
      </div>
      {setupOpen && <SetupDialog state={state} apply={apply} onClose={() => setSetupOpen(false)} />}
    </div>
  )
}
