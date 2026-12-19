import { useEffect, useState } from 'react'
import { BookOpen, Bug, FileDiff, FlaskConical, FolderPlus, History, Sparkles } from 'lucide-react'
import { useApp, useRemovedServed } from '@/store/app'
import { call } from '@/lib/rpc'
import { Composer } from '@/views/Composer'
import { RemovedModelsBanner } from '@/views/RemovedModelsBanner'
import { Menu, relativeTime } from '@/components/ui'
import * as A from '@/lib/actions'

const SUGGESTIONS = [
  { label: 'Review changes', prompt: 'Review my uncommitted changes', icon: FileDiff },
  { label: 'Fix a bug', prompt: 'Find and fix a bug in the most recently changed file', icon: Bug },
  { label: 'Write tests', prompt: 'Write tests for an untested module', icon: FlaskConical },
  { label: 'Explore code', prompt: 'Explain the structure of this codebase', icon: BookOpen },
]

/** Starter prompts per project for this session (empty list = use the static ones). */
const starterCache = new Map<string, string[]>()
const starterInflight = new Map<string, Promise<string[]>>()
const STARTER_TIMEOUT_MS = 30_000

function fetchStarters(projectId: string): Promise<string[]> {
  const cached = starterCache.get(projectId)
  if (cached) return Promise.resolve(cached)
  let p = starterInflight.get(projectId)
  if (!p) {
    const timeout = new Promise<string[]>((resolve) => setTimeout(() => resolve([]), STARTER_TIMEOUT_MS))
    p = Promise.race([call('project/suggestPrompts', { id: projectId }).then((r) => r.prompts, () => [] as string[]), timeout]).then((list) => {
      starterCache.set(projectId, list)
      starterInflight.delete(projectId)
      return list
    })
    starterInflight.set(projectId, p)
  }
  return p
}

/** Context-aware starter prompts from the utility model when a project is selected, else the static list. */
function useStarterPrompts(projectId: string | null, ready: boolean): string[] | null {
  const [state, setState] = useState<{ id: string; list: string[] } | null>(null)
  useEffect(() => {
    if (!projectId || !ready) return
    let off = false
    void fetchStarters(projectId).then((list) => !off && setState({ id: projectId, list }))
    return () => {
      off = true
    }
  }, [projectId, ready])
  const list = projectId ? (state?.id === projectId ? state.list : starterCache.get(projectId)) : undefined
  return list?.length ? list : null
}

export function RecentThreads() {
  const [anchor, setAnchor] = useState<HTMLElement | null>(null)
  const projectId = useApp((s) => s.ui.newThreadProjectId)
  const threads = useApp((s) => s.threads)
  const order = useApp((s) => s.threadOrder)
  const recent = order
    .map((id) => threads[id]?.thread)
    .filter((t) => t && !t.archived && (!projectId || t.projectId === projectId))
    .slice(0, 5)
  if (!recent.length) return null
  return (
    <>
      <button className="icon-btn" aria-label="Recent threads" aria-expanded={!!anchor} title="Recent threads" onClick={(e) => setAnchor(e.currentTarget)}>
        <History size={17} />
      </button>
      {anchor && (
        <Menu
          anchor={anchor}
          align="right"
          onClose={() => setAnchor(null)}
          items={recent.map((t) => ({
            label: t.name || t.preview || 'New thread',
            hint: relativeTime(t.updatedAt),
            onSelect: () => void useApp.getState().selectThread(t.id),
          }))}
        />
      )}
    </>
  )
}

export function HomeView({ homeTools }: { homeTools: HTMLElement | null }) {
  const projects = useApp((s) => s.projects)
  const projectId = useApp((s) => s.ui.newThreadProjectId)
  const models = useApp((s) => s.models)
  const providers = useApp((s) => s.providers)
  const removed = useRemovedServed()
  const engineReady = useApp((s) => s.engine.state === 'ready')
  const project = projects.find((p) => p.id === projectId)
  const starters = useStarterPrompts(project ? project.id : null, engineReady && models.length > 0)
  const suggestions = starters?.map((prompt) => ({ prompt, label: prompt, icon: Sparkles })) ?? SUGGESTIONS

  return (
    <div className="home">
      <div className="orbit-art" aria-hidden="true" />
      <h1>What should we build?</h1>
      {models.length === 0 && providers.length === 0 && (
        <div className="banner info">
          <span className="grow">No model endpoint is set up yet.</span>
          <button className="btn btn-sm btn-primary" onClick={() => useApp.getState().setUi({ onboardingOpen: true })}>
            Set up
          </button>
        </div>
      )}
      {/* an endpoint is set up, so "set up an endpoint" would be wrong: say what is in the way */}
      {models.length === 0 && providers.length > 0 && removed.length > 0 && <RemovedModelsBanner />}
      {models.length === 0 && providers.length > 0 && removed.length === 0 && providers.every((p) => p.health !== 'unknown') && (
        <div className="banner info" role="status">
          <span className="grow">None of your endpoints is serving a model right now.</span>
          <button className="btn btn-sm" onClick={() => A.openSettings('models')}>
            Models & endpoints
          </button>
        </div>
      )}
      <div className="composer-wrap">
        <Composer threadId={null} homeTools={homeTools} placeholder="Ask Odex to build, fix, or explain…" />
      </div>
      <div className="row starter-prompts" aria-label="Starter prompts" data-generated={!!starters || undefined}>
        {suggestions.map(({ prompt, label, icon: Icon }) => (
          <button key={prompt} className="chip" title={prompt} onClick={() => window.dispatchEvent(new CustomEvent('odex:attach', { detail: { type: 'text', text: prompt } }))}>
            <Icon size={15} aria-hidden="true" />
            <span>{label}</span>
          </button>
        ))}
      </div>
      {projects.length === 0 && (
        <button className="btn" onClick={() => void A.addProjectFromDialog()}>
          <FolderPlus size={14} /> Add a project folder
        </button>
      )}
    </div>
  )
}
