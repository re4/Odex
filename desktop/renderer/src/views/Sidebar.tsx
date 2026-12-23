import { memo, useMemo, useState } from 'react'
import {
  Archive,
  Bell,
  ChevronDown,
  ChevronRight,
  CircleAlert,
  Clock,
  FolderPlus,
  GitBranch,
  SquarePen,
  MoreHorizontal,
  MousePointer2,
  Pin,
  Plus,
  Search,
  Settings,
  Sparkles,
  Zap,
} from 'lucide-react'
import type { Project, Thread, ThreadSection } from '@shared/index'
import { useApp } from '@/store/app'
import * as A from '@/lib/actions'
import { call, toast } from '@/lib/rpc'
import { Menu, MenuItem, ProjectFolder, relativeTime } from '@/components/ui'
import { displayKeys } from '@/lib/shortcuts'
import { isRemote } from '@/lib/remote'
import { ProjectEditor } from '@/views/ProjectEditor'
import { canMoveToWorktree, openMoveToWorktree } from '@/views/MoveToWorktree'
import { PrBadge } from '@/panels/PrBadge'
import { canAddWorktreeProject, deleteWorktreeProject, openNewWorktreeProject } from '@/views/WorktreeProject'

function StateIcon({ t }: { t: Thread }) {
  if (t.status === 'waitingApproval') return <CircleAlert size={13} color="var(--warning)" aria-label="Needs approval" />
  if (t.status === 'running' || t.status === 'compacting') return <span className="spinner" style={{ width: 11, height: 11 }} aria-label="Running" />
  if (t.status === 'reconnecting') return <span className="spinner" style={{ width: 11, height: 11, borderTopColor: 'var(--warning)' }} aria-label="Reconnecting" />
  if (t.status === 'error') return <span className="dot" style={{ background: 'var(--danger)' }} aria-label="Error" />
  if (t.unread) return <span className="dot accent" aria-label="Unread" />
  return null
}

/** "Section" entries of a thread's menu: its project's sections, a new one, and none. */
function sectionMenu(t: Thread): MenuItem[] {
  const project = t.projectId ? useApp.getState().projects.find((p) => p.id === t.projectId) : undefined
  if (!project) return []
  const filed = project.sections.some((s) => s.id === t.sectionId)
  return [
    { header: true, label: 'Section' },
    ...project.sections.map((s) => ({ label: s.name, checked: s.id === t.sectionId, onSelect: () => void A.setThreadSection(t.id, s.id) })),
    { label: 'New section…', onSelect: () => void A.moveToNewSection(t.id) },
    ...(filed ? [{ label: 'Remove from section', onSelect: () => void A.setThreadSection(t.id, '') }] : []),
    { separator: true, label: '' },
  ]
}

export function threadMenu(t: Thread): MenuItem[] {
  return [
    { label: 'Rename', onSelect: () => void A.renameThread(t.id), hint: 'Ctrl+Alt+R' },
    { label: t.pinned ? 'Unpin' : 'Pin', onSelect: () => void A.togglePin(t.id), hint: 'Ctrl+Alt+P' },
    { label: t.unread ? 'Mark as read' : 'Mark as unread', onSelect: () => void A.markUnread(t.id, !t.unread), hint: 'Ctrl+Shift+U' },
    { separator: true, label: '' },
    ...sectionMenu(t),
    { label: 'Fork to new thread', onSelect: () => void A.forkThread(t.id) },
    { label: 'Fork to worktree', onSelect: () => void A.forkThread(t.id, undefined, 'worktree') },
    ...(canMoveToWorktree(t) ? [{ label: 'Move to worktree…', onSelect: () => openMoveToWorktree(t) }] : []),
    ...(t.worktree?.setupStatus && t.worktree.setupStatus !== 'running'
      ? [{ label: 'Rerun setup script', onSelect: () => void call('worktree/setup', { threadId: t.id }).catch((e: Error) => toast(e.message, 'error')) }]
      : []),
    { label: 'Open in new window', onSelect: () => void window.odex.win.newWindow(t.id) },
    { separator: true, label: '' },
    { label: 'Export conversation text…', onSelect: () => void A.exportConversation(t.id) },
    { label: 'Copy deep link', onSelect: () => A.copy(`odex://threads/${t.id}`, 'Deep link copied') },
    { label: 'Copy thread id', onSelect: () => A.copy(t.id, 'Thread id copied') },
    { label: 'Copy working directory', onSelect: () => A.copy(t.cwd, 'Path copied') },
    {
      label: 'Copy rollout path',
      onSelect: () =>
        void call('thread/read', { threadId: t.id })
          .then((r) => (r.rolloutPath ? A.copy(r.rolloutPath, 'Rollout path copied') : undefined))
          .catch(() => {}),
    },
    { label: 'Show working directory', onSelect: () => void window.odex.shell.openPath(t.cwd) },
    { separator: true, label: '' },
    { label: 'Archive', onSelect: () => void A.archiveThread(t.id), danger: true, hint: 'Ctrl+Shift+A' },
  ]
}

const ThreadRow = memo(function ThreadRow({ t, active }: { t: Thread; active: boolean }) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const select = useApp((s) => s.selectThread)
  const title = t.name || t.preview || 'New thread'
  return (
    <>
      <button
        className={`thread-row ${active ? 'active' : ''} ${t.unread ? 'unread' : ''}`}
        onClick={() => void select(t.id)}
        onContextMenu={(e) => {
          e.preventDefault()
          setAnchor(e.currentTarget)
        }}
        title={title}
        aria-current={active ? 'page' : undefined}
      >
        <span className="state">
          <StateIcon t={t} />
        </span>
        <span className="name grow ellipsis">{title}</span>
        {t.pr && <PrBadge pr={t.pr} compact />}
        {t.worktree && <GitBranch size={12} className="subtle" aria-label="worktree" />}
        {t.kind === 'automation' && <Clock size={12} className="subtle" aria-label="automation" />}
        <span className="when">{relativeTime(t.updatedAt)}</span>
        <span
          className="icon-btn sm more"
          role="button"
          tabIndex={-1}
          aria-label="Thread actions"
          onClick={(e) => {
            e.stopPropagation()
            setAnchor(e.currentTarget as HTMLElement)
          }}
        >
          <MoreHorizontal size={14} />
        </span>
      </button>
      {anchor && <Menu anchor={anchor} items={threadMenu(t)} onClose={() => setAnchor(null)} />}
    </>
  )
})

/** One user-named group of threads inside a project. */
function SectionGroup({ p, section, index, threads, selected }: { p: Project; section: ThreadSection; index: number; threads: Thread[]; selected: string | null }) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const items: MenuItem[] = [
    { label: 'Rename section…', onSelect: () => void A.renameSection(p.id, section.id) },
    { label: 'Move up', disabled: index === 0, onSelect: () => void A.moveSection(p.id, section.id, -1) },
    { label: 'Move down', disabled: index === p.sections.length - 1, onSelect: () => void A.moveSection(p.id, section.id, 1) },
    { separator: true, label: '' },
    { label: 'Delete section', danger: true, onSelect: () => void A.deleteSection(p.id, section.id) },
  ]
  return (
    <div className="thread-section" data-section={section.name}>
      <div
        className="thread-section-header"
        role="button"
        tabIndex={0}
        aria-expanded={!section.collapsed}
        onClick={() => void A.toggleSection(p.id, section.id)}
        onKeyDown={(e) => {
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault()
            void A.toggleSection(p.id, section.id)
          }
        }}
        onContextMenu={(e) => {
          e.preventDefault()
          setAnchor(e.currentTarget)
        }}
      >
        {section.collapsed ? <ChevronRight size={12} className="subtle" /> : <ChevronDown size={12} className="subtle" />}
        <span className="ellipsis">{section.name}</span>
        <span className="count">{threads.length}</span>
        <span className="actions">
          <button className="icon-btn sm" aria-label={`Section actions: ${section.name}`} onClick={(e) => (e.stopPropagation(), setAnchor(e.currentTarget))}>
            <MoreHorizontal size={13} />
          </button>
        </span>
      </div>
      {!section.collapsed && threads.map((t) => <ThreadRow key={t.id} t={t} active={t.id === selected} />)}
      {!section.collapsed && threads.length === 0 && <div className="xs subtle thread-section-empty">Empty: use a thread's menu to move it here</div>}
      {anchor && <Menu anchor={anchor} items={items} onClose={() => setAnchor(null)} />}
    </div>
  )
}

function ProjectSection({ p, index, threads, selected }: { p: Project; index: number; threads: Thread[]; selected: string | null }) {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const [showAll, setShowAll] = useState(false)
  const [editing, setEditing] = useState(false)
  const setUi = useApp((s) => s.setUi)
  const selectThread = useApp((s) => s.selectThread)
  const collapsed = p.collapsed
  const toggleProject = () => void call('project/update', { id: p.id, collapsed: !collapsed })
  // threads filed under a section that still exists; the rest stay in the plain list
  const { loose, bySection } = useMemo(() => {
    const known = new Set(p.sections.map((s) => s.id))
    const bySection = new Map<string, Thread[]>()
    const loose: Thread[] = []
    for (const t of threads) {
      if (t.sectionId && known.has(t.sectionId)) bySection.set(t.sectionId, [...(bySection.get(t.sectionId) ?? []), t])
      else loose.push(t)
    }
    return { loose, bySection }
  }, [threads, p.sections])
  const visible = showAll ? loose : loose.slice(0, 12)
  const newThread = () => {
    setUi({ newThreadProjectId: p.id })
    void selectThread(null)
  }
  const folder = p.folders[p.primary] ?? p.folders[0]
  const items: MenuItem[] = [
    { label: 'New thread', onSelect: newThread },
    ...(p.worktree ? [] : [{ label: 'New thread in worktree', onSelect: () => (setUi({ newThreadProjectId: p.id, newThreadRunMode: 'worktree' }), void selectThread(null)) }]),
    { label: 'New section…', onSelect: () => void A.newSection(p.id) },
    ...(canAddWorktreeProject(p) ? [{ label: 'New permanent worktree…', onSelect: () => openNewWorktreeProject(p) }] : []),
    { separator: true, label: '' },
    { label: 'Edit project…', onSelect: () => setEditing(true) },
    { label: 'Open in file manager', onSelect: () => void window.odex.shell.openPath(folder) },
    { label: p.trusted ? 'Untrust folder' : 'Trust folder', onSelect: () => void call('trust/set', { path: folder, trusted: !p.trusted }) },
    { separator: true, label: '' },
    {
      label: 'Archive all threads',
      onSelect: async () => {
        if (await A.confirmDialog('Archive all threads', `Archive ${threads.length} thread(s) in ${p.name}?`, 'Archive all')) {
          for (const t of threads) await call('thread/archive', { threadId: t.id, removeWorktree: false })
        }
      },
    },
    { label: 'Remove from sidebar', danger: true, hint: p.worktree ? 'keeps the folder' : undefined, onSelect: () => void call('project/remove', { id: p.id }) },
    ...(p.worktree ? [{ label: 'Delete worktree…', danger: true, onSelect: () => void deleteWorktreeProject(p) }] : []),
  ]
  return (
    <div className="sidebar-section" data-project={p.name}>
      <div
        className="sidebar-section-header"
        onClick={toggleProject}
        onKeyDown={(e) => {
          if (e.currentTarget === e.target && (e.key === 'Enter' || e.key === ' ')) {
            e.preventDefault()
            toggleProject()
          }
        }}
        role="button"
        aria-expanded={!collapsed}
        tabIndex={0}
      >
        <ProjectFolder index={index} />
        <span className="ellipsis project-name" title={p.folders.join('\n')}>
          {p.name}
        </span>
        {p.worktree && (
          <span className="worktree-mark" title={`Permanent worktree on ${p.worktree.branch}\n${p.worktree.repoRoot}`} aria-label={`Permanent worktree on ${p.worktree.branch}`}>
            <GitBranch size={12} />
          </span>
        )}
        {!p.trusted && (
          <span className="badge" title="Untrusted: .odex config is ignored">
            untrusted
          </span>
        )}
        <span className="project-chevron subtle">
          {collapsed ? <ChevronRight size={13} /> : <ChevronDown size={13} />}
        </span>
        <span className="actions">
          <button className="icon-btn sm" aria-label={`New thread in ${p.name}`} title="New thread" onClick={(e) => (e.stopPropagation(), newThread())}>
            <Plus size={13} />
          </button>
          <button className="icon-btn sm" aria-label="Project actions" onClick={(e) => (e.stopPropagation(), setAnchor(e.currentTarget))}>
            <MoreHorizontal size={13} />
          </button>
        </span>
      </div>
      {!collapsed && (
        <div className="project-threads">
          {visible.map((t) => (
            <ThreadRow key={t.id} t={t} active={t.id === selected} />
          ))}
          {loose.length > 12 && (
            <button className="nav-item xs" onClick={() => setShowAll(!showAll)}>
              {showAll ? 'Show less' : `Show ${loose.length - 12} more`}
            </button>
          )}
          {p.sections.map((section, i) => (
            <SectionGroup key={section.id} p={p} section={section} index={i} threads={bySection.get(section.id) ?? []} selected={selected} />
          ))}
          {threads.length === 0 && p.sections.length === 0 && <div className="xs subtle" style={{ padding: '5px 10px' }}>No threads yet</div>}
        </div>
      )}
      {anchor && <Menu anchor={anchor} items={items} onClose={() => setAnchor(null)} />}
      {editing && <ProjectEditor project={p} onClose={() => setEditing(false)} />}
    </div>
  )
}

function EndpointStatus() {
  const providers = useApp((s) => s.providers)
  const ready = useApp((s) => s.engine.state === 'ready')
  if (!ready || !providers.length) return null
  const enabled = providers.filter((p) => p.enabled)
  const healthy = enabled.filter((p) => p.health === 'healthy').length
  const single = enabled.length === 1 ? enabled[0] : null
  const allHealthy = healthy > 0 && healthy === enabled.length
  const tone = allHealthy ? 'success' : enabled.some((p) => p.health === 'unreachable') ? 'danger' : enabled.some((p) => p.health === 'degraded') ? 'warning' : ''
  const status = !enabled.length ? 'Endpoints disabled'
    : single ? `${single.name} · ${allHealthy ? 'connected' : single.health}`
    : `${healthy} of ${enabled.length} endpoints connected`
  return (
    <button className="nav-item endpoint-status" title={status} onClick={() => A.openSettings('models')}>
      <span className={`dot ${tone}`} />
      <span className="ellipsis">{status}</span>
    </button>
  )
}

export function Sidebar({ width }: { width: number }) {
  const threadsMap = useApp((s) => s.threads)
  const order = useApp((s) => s.threadOrder)
  const projects = useApp((s) => s.projects)
  const selected = useApp((s) => s.selectedThreadId)
  const ui = useApp((s) => s.ui)
  const setUi = useApp((s) => s.setUi)
  const selectThread = useApp((s) => s.selectThread)
  const automationUnread = useApp((s) => s.automationUnread)
  const newThreadKeys = displayKeys(useApp((s) => s.settings?.shortcuts?.newThread) ?? 'Mod+N')
  const odiveKeys = useApp((s) => s.settings?.odiveHotkey)?.replace('Control+', 'Ctrl+')
  const selectedKind = useApp((s) => (s.selectedThreadId ? s.threads[s.selectedThreadId]?.thread.kind : undefined))

  const { pinned, byProject, loose, unreadCount, assistantCount } = useMemo(() => {
    const all = order.map((id) => threadsMap[id]?.thread).filter((t): t is Thread => !!t && !t.archived && !t.ephemeral && t.kind !== 'subagent' && t.kind !== 'side')
    // assistant conversations live on the assistant page (a pinned one still shows under Pinned)
    const list = all.filter((t) => t.kind !== 'assistant' || t.pinned)
    const assistantCount = all.filter((t) => t.kind === 'assistant' && (t.unread || t.status === 'waitingApproval')).length
    const pinned = list.filter((t) => t.pinned)
    const byProject = new Map<string, Thread[]>()
    const loose: Thread[] = []
    for (const t of list) {
      if (t.pinned) continue
      if (t.projectId) byProject.set(t.projectId, [...(byProject.get(t.projectId) ?? []), t])
      else loose.push(t)
    }
    for (const arr of byProject.values()) arr.sort((a, b) => b.updatedAt - a.updatedAt)
    loose.sort((a, b) => b.updatedAt - a.updatedAt)
    return { pinned, byProject, loose, assistantCount, unreadCount: all.filter((t) => t.unread || t.status === 'waitingApproval').length }
  }, [order, threadsMap])

  return (
    <nav className="sidebar" style={{ width }} aria-label="Threads">
      <div className="sidebar-top">
        <button
          className={`nav-item ${ui.view === 'home' ? 'active' : ''}`}
          onClick={() => void selectThread(null)}
          title={newThreadKeys ? `New thread (${newThreadKeys})` : 'New thread'}
        >
          <SquarePen size={17} /> New thread
          <span className="nav-shortcut ellipsis" aria-hidden="true">{newThreadKeys}</span>
        </button>
        <button className={`nav-item ${ui.view === 'search' ? 'active' : ''}`} onClick={() => setUi({ view: 'search' })}>
          <Search size={17} /> Search
        </button>
        <button
          className={`nav-item ${ui.view === 'assistant' || (ui.view === 'thread' && selectedKind === 'assistant') ? 'active' : ''}`}
          onClick={() => A.openAssistant()}
          title="Your personal assistant: tasks, reminders, routines and memory"
        >
          <Sparkles size={17} /> Assistant
          {assistantCount > 0 && <span className="badge accent count">{assistantCount}</span>}
        </button>
        <button className={`nav-item ${ui.view === 'automations' ? 'active' : ''}`} onClick={() => setUi({ view: 'automations' })}>
          <Clock size={17} /> Automations
          {automationUnread > 0 && <span className="badge accent count">{automationUnread}</span>}
        </button>
        <button className={`nav-item ${ui.view === 'activity' ? 'active' : ''}`} onClick={() => setUi({ view: 'activity' })} title="Activity (Ctrl+Alt+U)">
          <Bell size={17} /> Activity
          {unreadCount > 0 && <span className="badge accent count">{unreadCount}</span>}
        </button>
      </div>
      <div className="sidebar-scroll">
        {pinned.length > 0 && (
          <div className="sidebar-section">
            <div className="sidebar-section-header" style={{ cursor: 'default' }}>
              <Pin size={12} className="subtle" />
              <span className="section-title">Pinned</span>
            </div>
            {pinned.map((t) => (
              <ThreadRow key={t.id} t={t} active={t.id === selected} />
            ))}
          </div>
        )}
        <div className="sidebar-section">
          <div className="sidebar-section-header" style={{ cursor: 'default' }}>
            <span className="section-title">Projects</span>
            <span className="actions" style={{ display: 'flex' }}>
              <button className="icon-btn sm" aria-label="Add project" title="Add project (Ctrl+O)" onClick={() => void A.addProjectFromDialog()}>
                <FolderPlus size={15} />
              </button>
            </span>
          </div>
          {projects.map((p, index) => (
            <ProjectSection key={p.id} p={p} index={index} threads={byProject.get(p.id) ?? []} selected={selected} />
          ))}
          {projects.length === 0 && (
            <button className="nav-item small" onClick={() => void A.addProjectFromDialog()}>
              <FolderPlus size={14} /> Add a project folder
            </button>
          )}
        </div>
        {loose.length > 0 && (
          <div className="sidebar-section">
            <div className="sidebar-section-header" style={{ cursor: 'default' }}>
              <span className="section-title">Chats</span>
            </div>
            {loose.slice(0, 40).map((t) => (
              <ThreadRow key={t.id} t={t} active={t.id === selected} />
            ))}
          </div>
        )}
      </div>
      <div className="sidebar-footer">
        {!isRemote && (
          <button className="nav-item" onClick={() => void A.openOdive()} title="Open Odive to get help in desktop apps">
            <MousePointer2 size={17} /> Odive
            {odiveKeys && <span className="nav-shortcut ellipsis" aria-hidden="true">{odiveKeys}</span>}
          </button>
        )}
        <EndpointStatus />
        <div className="row">
          <button className={`nav-item grow ${ui.view === 'settings' ? 'active' : ''}`} onClick={() => A.openSettings('general')} title="Settings (Ctrl+,)">
            <Settings size={17} /> Settings
          </button>
          <button className="icon-btn" aria-label="Quick chat" onClick={() => void window.odex.win.quickChat()} title="Quick chat (Ctrl+Alt+N)">
            <Zap size={16} />
          </button>
          <button className="icon-btn" aria-label="Archived" title="Archived threads" onClick={() => A.openSettings('archived')}>
            <Archive size={16} />
          </button>
        </div>
      </div>
    </nav>
  )
}
