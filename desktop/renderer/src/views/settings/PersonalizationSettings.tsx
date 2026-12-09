import { useCallback, useEffect, useState } from 'react'
import { ExternalLink, FolderOpen, RotateCcw, Save, Undo2 } from 'lucide-react'
import type { ConfigEdit, ConfigReadResponse } from '@shared/index'
import { toast } from '@/lib/rpc'
import { confirmDialog, openSettings } from '@/lib/actions'
import { Row } from '@/views/settings/GeneralSettings'
import { Callout, NumberField, SaveState, Section, joinPath, readText, useOdexHome, useAutosave, useEngineConfig } from '@/views/settings/ConfigSettings'

function CustomInstructions({ initial, save }: { initial: string; save: (v: string) => Promise<unknown> }) {
  const [text, setText] = useState(initial)
  const auto = useAutosave(save)
  return (
    <>
      <textarea
        className="textarea sx-prose"
        value={text}
        placeholder="e.g. Prefer small, focused commits. Explain trade-offs briefly. Use British spelling in docs."
        onChange={(e) => {
          setText(e.target.value)
          auto.schedule(e.target.value)
        }}
        onBlur={() => void auto.flush()}
        aria-label="Custom instructions"
        rows={6}
      />
      <div className="row xs subtle" style={{ marginTop: 4 }}>
        <span className="grow">{text.length.toLocaleString()} characters</span>
        <SaveState state={auto.state} />
      </div>
    </>
  )
}

/**
 * The base prompt of coding threads. Shows the built-in text until the user saves
 * their own (`system_prompt`); saved explicitly, because threads pick it up on their next turn.
 */
function SystemPrompt({ cfg, write }: { cfg: ConfigReadResponse; write: (edits: ConfigEdit[]) => Promise<boolean> }) {
  const builtin = cfg.defaultSystemPrompt
  const custom = !!cfg.user.system_prompt?.trim()
  const [saved, setSaved] = useState(custom ? (cfg.user.system_prompt ?? '') : builtin)
  const [text, setText] = useState(saved)
  const [busy, setBusy] = useState(false)
  const dirty = text !== saved
  const profile = cfg.activeProfile ? cfg.user.profiles[cfg.activeProfile] : undefined

  const store = async (value: string | null, done: string) => {
    setBusy(true)
    const ok = await write([{ keyPath: 'system_prompt', value }])
    setBusy(false)
    if (!ok) return
    setSaved(value ?? builtin)
    setText(value ?? builtin)
    toast(done, 'success')
  }
  // saving the built-in text (or nothing) means "no override"
  const save = () => {
    const own = text.trim() !== '' && text.trim() !== builtin.trim()
    return store(own ? text : null, own ? 'System prompt saved' : 'Using the built-in system prompt')
  }
  const backToBuiltin = async () => {
    if (!(await confirmDialog('Use the built-in system prompt?', 'This removes your custom system prompt from config.toml.', 'Use built-in', true))) return
    await store(null, 'Using the built-in system prompt')
  }

  return (
    <Section
      title="System prompt"
      desc="The base instructions every coding thread starts with. Edit and save to replace the built-in prompt. Odex still adds the environment, AGENTS.md, your custom instructions, skills, MCP servers and memories after it."
      actions={
        <>
          <SaveState state={dirty ? 'dirty' : 'idle'} />
          <span className={`badge ${custom ? 'accent' : ''}`} role="status" aria-label="System prompt in use">
            {custom ? 'Custom' : 'Built-in'}
          </span>
          <button className="btn btn-sm" disabled={!custom || busy} title="Remove your prompt and go back to the built-in one" onClick={() => void backToBuiltin()}>
            <Undo2 size={13} /> Use built-in
          </button>
          <button className="btn btn-sm" disabled={!dirty || busy} aria-label="Revert system prompt" onClick={() => setText(saved)}>
            <RotateCcw size={13} /> Revert
          </button>
          <button className="btn btn-sm btn-primary" disabled={!dirty || busy} aria-label="Save system prompt" onClick={() => void save()}>
            <Save size={13} /> Save
          </button>
        </>
      }
    >
      {profile?.system_prompt?.trim() && (
        <div style={{ marginBottom: 8 }}>
          <Callout kind="warning">
            The active profile <b>{cfg.activeProfile}</b> sets its own system prompt, which replaces this one while it is active.
          </Callout>
        </div>
      )}
      <textarea
        className="textarea sx-prompt"
        spellCheck={false}
        value={text}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
            e.preventDefault()
            if (dirty && !busy) void save()
          }
        }}
        aria-label="System prompt"
      />
      <div className="row xs subtle" style={{ marginTop: 4 }}>
        <span className="grow">{text.length.toLocaleString()} characters</span>
        <span>Applies from each thread&apos;s next turn</span>
      </div>
      <p className="sx-desc" style={{ margin: '8px 0 0' }}>
        The built-in prompt tells the model how to use Odex&apos;s tools (plans, escalated commands, recall after a compaction), so keep the parts your model needs. Small-window models get your prompt as it is, not a compact version. The Assistant has its own prompt.
      </p>
    </Section>
  )
}

function GlobalAgentsMd() {
  const home = useOdexHome()
  const path = home ? joinPath(home, 'AGENTS.md') : ''
  const [text, setText] = useState<string | null>(null)
  const [disk, setDisk] = useState('')
  const [exists, setExists] = useState(false)
  const [busy, setBusy] = useState(false)

  const load = useCallback(async () => {
    if (!path) return
    try {
      const t = await readText(path)
      setExists(t != null)
      setText(t ?? '')
      setDisk(t ?? '')
    } catch (e) {
      toast((e as Error).message, 'error')
    }
  }, [path])
  useEffect(() => {
    void load()
  }, [load])

  const dirty = text != null && text !== disk
  const save = async () => {
    if (text == null) return
    setBusy(true)
    try {
      await window.odex.fs.write(path, text)
      setDisk(text)
      setExists(true)
      toast('Global AGENTS.md saved', 'success')
    } catch (e) {
      toast(`Could not save: ${(e as Error).message}`, 'error')
    } finally {
      setBusy(false)
    }
  }

  return (
    <Section
      title="Global AGENTS.md"
      desc={
        <>
          Instructions for every project, read from <code className="selectable">{path || '~/.odex/AGENTS.md'}</code> at the start of each turn.
        </>
      }
      actions={
        <>
          <SaveState state={dirty ? 'dirty' : 'idle'} />
          {exists && (
            <>
              <button className="icon-btn sm" title="Open in editor" aria-label="Open AGENTS.md in editor" onClick={() => void window.odex.shell.openInEditor(path)}>
                <ExternalLink size={13} />
              </button>
              <button className="icon-btn sm" title="Reveal in folder" aria-label="Reveal AGENTS.md" onClick={() => void window.odex.shell.showItem(path)}>
                <FolderOpen size={13} />
              </button>
            </>
          )}
          <button className="btn btn-sm" disabled={!dirty || busy} onClick={() => setText(disk)}>
            <RotateCcw size={13} /> Revert
          </button>
          <button className="btn btn-sm btn-primary" disabled={!dirty || busy} onClick={() => void save()}>
            <Save size={13} /> Save
          </button>
        </>
      }
    >
      <textarea
        className="textarea sx-editor"
        spellCheck={false}
        value={text ?? ''}
        placeholder={'# My conventions\n\n- Run the tests before saying a change is done.\n- Prefer the standard library over new dependencies.'}
        onChange={(e) => setText(e.target.value)}
        onKeyDown={(e) => {
          if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === 's') {
            e.preventDefault()
            if (dirty) void save()
          }
        }}
        aria-label="Global AGENTS.md"
      />
    </Section>
  )
}

export function PersonalizationSettings() {
  const { cfg, write } = useEngineConfig()
  const saveInstructions = useCallback((v: string) => write([{ keyPath: 'custom_instructions', value: v.trim() ? v : null }]), [write])
  if (!cfg) return <div className="spinner" aria-label="Loading" />
  const profile = cfg.activeProfile ? cfg.user.profiles[cfg.activeProfile] : undefined
  return (
    <div className="sx-panel">
      <Section title="Custom instructions" desc="Added to the system prompt of every thread. Use it for how you like to work; put project rules in the project's AGENTS.md instead.">
        {profile?.custom_instructions && (
          <div style={{ marginBottom: 8 }}>
            <Callout kind="warning">
              The active profile <b>{cfg.activeProfile}</b> sets its own custom instructions, which replace these while it is active.
            </Callout>
          </div>
        )}
        <CustomInstructions initial={cfg.user.custom_instructions ?? ''} save={saveInstructions} />
      </Section>

      <SystemPrompt cfg={cfg} write={write} />

      <GlobalAgentsMd />

      <Section title="Project instructions">
        <div className="sx-help" style={{ marginBottom: 8 }}>
          <p style={{ margin: '0 0 6px' }}>For each turn Odex collects, in order:</p>
          <ol style={{ margin: '0 0 6px', paddingLeft: 20 }}>
            <li>the global AGENTS.md above;</li>
            <li>
              <code>AGENTS.md</code> in every folder from the project root down to the thread&apos;s working directory. An <code>AGENTS.override.md</code> in the same folder replaces it.
            </li>
          </ol>
          <p style={{ margin: 0 }}>
            Deeper files take precedence over shallower ones. Files inside an untrusted project are only read from its working directory. Use <code>/init</code> in a thread to generate one for a repository.
          </p>
        </div>
        <Row label="Maximum AGENTS.md size" hint="project_doc_max_bytes: the combined text is cut at this size (default 32 768 bytes) and never takes more than about 12% of the model's window.">
          <NumberField label="Maximum AGENTS.md size" value={cfg.user.project_doc_max_bytes} def={32768} min={1024} max={1_048_576} step={1024} unit="bytes" onCommit={(v) => void write([{ keyPath: 'project_doc_max_bytes', value: v }])} />
        </Row>
      </Section>

      <Section title="Memories" desc="Odex can remember your preferences, conventions and stack across threads once you approve them.">
        <button className="btn btn-sm" onClick={() => openSettings('memories')}>
          Manage memories
        </button>
      </Section>
    </div>
  )
}
