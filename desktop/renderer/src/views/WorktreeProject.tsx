import { useEffect, useState } from 'react'
import { createRoot } from 'react-dom/client'
import { GitBranch } from 'lucide-react'
import type { GitBranch as GitBranchInfo, Project } from '@shared/index'
import { call, toast } from '@/lib/rpc'
import * as A from '@/lib/actions'
import { Modal } from '@/components/ui'

/** Can a permanent worktree be made from this project? (A git checkout that is not one itself.) */
export function canAddWorktreeProject(p: Project): boolean {
  return p.isGit && !p.worktree
}

function NewWorktreeProjectDialog({ project, onClose }: { project: Project; onClose: () => void }) {
  const folder = project.folders[project.primary] ?? project.folders[0]
  const [branches, setBranches] = useState<GitBranchInfo[]>([])
  const [branch, setBranch] = useState('')
  const [base, setBase] = useState('')
  const [name, setName] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    call('git/branches', { cwd: folder })
      .then((r) => setBranches(r.branches.filter((b) => !b.remote)))
      .catch(() => setBranches([]))
  }, [folder])

  const wanted = branch.trim()
  const existing = branches.find((b) => b.name === wanted)
  const current = branches.find((b) => b.current)?.name
  const create = async () => {
    setBusy(true)
    setError(null)
    try {
      const r = await call('project/addWorktree', { projectId: project.id, branch: wanted, base: existing ? null : base || null, name: name.trim() || null })
      toast(`Worktree ready: ${r.project.name}`, 'success')
      onClose()
    } catch (e) {
      setError((e as Error).message)
      setBusy(false)
    }
  }

  return (
    <Modal
      title="New permanent worktree"
      onClose={onClose}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-primary" disabled={busy || !wanted} onClick={() => void create()}>
            {busy ? <span className="spinner" style={{ width: 11, height: 11 }} /> : <GitBranch size={13} />} Create worktree
          </button>
        </>
      }
    >
      <form
        className="col"
        style={{ gap: 12 }}
        onSubmit={(e) => {
          e.preventDefault()
          if (wanted && !busy) void create()
        }}
      >
        <p className="small" style={{ margin: 0 }}>
          A second checkout of {project.name} on its own branch, added to the sidebar as a project. Unlike a thread's worktree it is never cleaned up automatically: it stays until you delete it.
        </p>
        <div className="field">
          <label htmlFor="wtp-branch">Branch</label>
          <input id="wtp-branch" className="input" list="wtp-branches" value={branch} placeholder="release/1.x" autoComplete="off" spellCheck={false} onChange={(e) => setBranch(e.target.value)} />
          <datalist id="wtp-branches">
            {branches
              .filter((b) => !b.current)
              .map((b) => (
                <option key={b.name} value={b.name} />
              ))}
          </datalist>
          <span className="hint">{existing ? (existing.current ? 'This branch is checked out in the project folder; pick another.' : 'An existing branch: it is checked out as it is.') : 'A new branch is created.'}</span>
        </div>
        {!existing && (
          <div className="field">
            <label htmlFor="wtp-base">Start from</label>
            <select id="wtp-base" className="select" value={base} onChange={(e) => setBase(e.target.value)}>
              <option value="">{current ? `${current} (current branch)` : 'Current commit'}</option>
              {branches
                .filter((b) => !b.current)
                .map((b) => (
                  <option key={b.name} value={b.name}>
                    {b.name}
                  </option>
                ))}
            </select>
          </div>
        )}
        <div className="field">
          <label htmlFor="wtp-name">Name in the sidebar</label>
          <input id="wtp-name" className="input" value={name} placeholder={wanted ? `${project.name} (${wanted})` : `${project.name} (branch)`} onChange={(e) => setName(e.target.value)} />
        </div>
        {error && (
          <div className="gp-note error" role="alert">
            {error}
          </div>
        )}
      </form>
    </Modal>
  )
}

/** Show the "New permanent worktree" dialog for a git project. */
export function openNewWorktreeProject(project: Project): void {
  const host = document.createElement('div')
  document.body.appendChild(host)
  const root = createRoot(host)
  const close = () => {
    root.unmount()
    host.remove()
  }
  root.render(<NewWorktreeProjectDialog project={project} onClose={close} />)
}

/** Delete a permanent worktree (after asking), keeping its branch. */
export async function deleteWorktreeProject(p: Project): Promise<void> {
  const branch = p.worktree?.branch ?? 'its branch'
  const ok = await A.confirmDialog(
    'Delete worktree',
    `Delete the worktree “${p.name}” and its folder?\n\n${p.folders[p.primary] ?? p.folders[0]}\n\nThe branch ${branch} is kept. Threads in this project are archived.`,
    'Delete worktree',
    true,
  )
  if (!ok) return
  try {
    await call('project/removeWorktree', { id: p.id, force: false })
    toast('Worktree deleted')
  } catch (e) {
    const msg = (e as Error).message
    if (!/uncommitted changes/.test(msg)) return toast(`Could not delete the worktree: ${msg}`, 'error')
    const force = await A.confirmDialog('Uncommitted changes', `“${p.name}” has changes that are not committed. Deleting the worktree discards them.`, 'Discard and delete', true)
    if (!force) return
    try {
      await call('project/removeWorktree', { id: p.id, force: true })
      toast('Worktree deleted')
    } catch (e2) {
      toast(`Could not delete the worktree: ${(e2 as Error).message}`, 'error')
    }
  }
}
