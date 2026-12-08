import { useEffect, useMemo, useState } from 'react'
import { ArrowUpCircle, Check, Download, FolderOpen, Info, Package, Play, Plus, RefreshCw, Search, ShieldAlert, ShieldCheck, Store, Trash2 } from 'lucide-react'
import type { HookToml, HooksToml, PluginCatalogEntry, PluginCatalogResponse, PluginInfo, PluginManifest } from '@shared/index'
import { useApp } from '@/store/app'
import { call, toast } from '@/lib/rpc'
import * as A from '@/lib/actions'
import { Modal, Toggle } from '@/components/ui'
import { SectionHead } from '@/views/settings/IntegrationsShared'

const HOOK_KEYS: Array<[keyof HooksToml, string]> = [
  ['session_start', 'Session start'],
  ['user_prompt_submit', 'User prompt submit'],
  ['pre_tool_use', 'Before tool use'],
  ['post_tool_use', 'After tool use'],
  ['stop', 'Stop'],
  ['notification', 'Notification'],
]

function errText(e: unknown): string {
  return e instanceof Error ? e.message : String(e)
}

function pluginHooks(m: PluginManifest): Array<{ event: string; hook: HookToml }> {
  const out: Array<{ event: string; hook: HookToml }> = []
  for (const [k, label] of HOOK_KEYS) for (const hook of (m.hooks?.[k] as HookToml[] | undefined) ?? []) out.push({ event: label, hook })
  return out
}

function quoteArg(a: string): string {
  return /[\s"]/.test(a) ? `"${a.replace(/"/g, '\\"')}"` : a
}

/** The review covered the plugin's hook commands, so trust them along with the plugin. */
async function trustPluginHooks(id: string): Promise<void> {
  const { hooks } = await call('hooks/list', { cwd: null })
  for (const h of hooks) if (h.source === `plugin:${id}` && h.trust !== 'trusted') await call('hooks/trust', { id: h.id, hash: h.hash, trusted: true })
  const pending = useApp.getState().hooksNeedingReview.filter((h) => h.source !== `plugin:${id}`)
  useApp.setState({ hooksNeedingReview: pending })
}

async function refreshMcp(): Promise<void> {
  await call('mcp/list', {})
    .then((r) => useApp.setState({ mcp: r.servers }))
    .catch(() => {})
}

/** The composer keeps the plugin commands it listed; tell it they changed. */
function pluginsChanged(): void {
  window.dispatchEvent(new CustomEvent('odex:plugins-changed'))
}

function titleOf(m: PluginManifest): string {
  return m.displayName || m.name
}

/** A plugin's MCP server among all servers (the engine uses the same rule). */
function serverName(pluginId: string, name: string): string {
  return name === pluginId ? name : `${pluginId}-${name}`
}

function plural(n: number, word: string): string {
  return `${n} ${word}${n === 1 ? '' : 's'}`
}

function provides(m: PluginManifest, skills: string[]): string {
  const parts = [plural(skills.length, 'skill')]
  if (m.commands?.length) parts.push(plural(m.commands.length, 'command'))
  const servers = Object.keys(m.mcpServers ?? {}).length
  if (servers) parts.push(plural(servers, 'MCP server'))
  const hooks = pluginHooks(m).length
  if (hooks) parts.push(plural(hooks, 'hook'))
  if (m.actions?.length) parts.push(plural(m.actions.length, 'action'))
  return parts.join(' \u00b7 ')
}

/** Fill the composer of a new thread with a starter prompt. */
function tryPrompt(text: string): void {
  useApp.getState().setUi({ view: 'home' })
  window.setTimeout(() => window.dispatchEvent(new CustomEvent('odex:attach', { detail: { type: 'text', text } })), 120)
}

/** What a plugin holds: skills, commands, MCP servers, starter prompts. Used for directory entries and installed plugins. */
function PluginContents({ id, manifest: m, skills, installed }: { id: string; manifest: PluginManifest; skills: string[]; installed: boolean }) {
  const mcp = useApp((s) => s.mcp)
  const servers = Object.entries(m.mcpServers ?? {})
  return (
    <div className="col" style={{ gap: 12 }}>
      {skills.length > 0 && (
        <section aria-label="Skills">
          <div className="int-sub-title">Skills ({skills.length})</div>
          <div className="row" style={{ gap: 6, flexWrap: 'wrap' }}>
            {skills.map((k) => (
              <span key={k} className="badge mono">
                ${k}
              </span>
            ))}
          </div>
          <div className="xs subtle" style={{ marginTop: 4 }}>
            The agent reads a skill when a task matches its description. You can also mention one with <code>$name</code>.
          </div>
        </section>
      )}
      {(m.commands ?? []).length > 0 && (
        <section aria-label="Commands">
          <div className="int-sub-title">Commands ({m.commands.length})</div>
          <ul className="int-review-list">
            {m.commands.map((c) => (
              <li key={c.name}>
                <span className="small">
                  <b className="mono">/{c.name}</b>
                  {c.argumentHint ? <span className="xs subtle mono"> {c.argumentHint}</span> : null}
                  {c.description ? <span className="muted"> {'\u2014'} {c.description}</span> : null}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
      {servers.length > 0 && (
        <section aria-label="MCP servers">
          <div className="int-sub-title">MCP servers ({servers.length})</div>
          <ul className="int-review-list">
            {servers.map(([name, sv]) => {
              const full = serverName(id, name)
              const status = installed ? mcp.find((x) => x.name === full) : undefined
              return (
                <li key={name}>
                  <span className="small">
                    <b className="mono">{full}</b> {sv?.activation !== 'always' && sv?.purpose ? <span className="badge">on demand</span> : null}
                    {status ? <span className="xs subtle"> {'\u00b7'} {status.state === 'ready' ? 'connected' : status.state}</span> : installed ? <span className="xs subtle"> {'\u00b7'} not running (turned off, or you already have this server in Settings {'\u2192'} MCP)</span> : null}
                  </span>
                  {sv?.purpose && <div className="xs muted">Used only for: {sv.purpose}</div>}
                  <pre className="int-code">{sv?.url ? sv.url : [sv?.command ?? '', ...(sv?.args ?? [])].map(quoteArg).join(' ')}</pre>
                </li>
              )
            })}
          </ul>
        </section>
      )}
      {(m.prompts ?? []).length > 0 && (
        <section aria-label="Try it">
          <div className="int-sub-title">Try it</div>
          <div className="col" style={{ gap: 6 }}>
            {m.prompts.map((t) => (
              <button key={t} className="chip" style={{ justifyContent: 'flex-start', textAlign: 'left' }} disabled={!installed} title={installed ? 'Start a new thread with this prompt' : 'Install the plugin first'} onClick={() => tryPrompt(t)}>
                <Play size={12} /> <span>{t}</span>
              </button>
            ))}
          </div>
        </section>
      )}
    </div>
  )
}

/** A directory entry in full, with its install button. */
function CatalogDetails(props: { entry: PluginCatalogEntry; market: string; busy: boolean; onInstall: () => void; onClose: () => void }) {
  const e = props.entry
  const m = e.manifest
  return (
    <Modal
      wide
      title={titleOf(m)}
      onClose={props.onClose}
      footer={
        <>
          <button className="btn" onClick={props.onClose}>
            Close
          </button>
          {(!e.installed || e.updateAvailable) && (
            <button className="btn btn-primary" disabled={props.busy} onClick={props.onInstall}>
              <Download size={13} /> {e.updateAvailable ? 'Update' : 'Install'}
            </button>
          )}
        </>
      }
    >
      <div className="int-form" data-testid="plugin-details">
        <div>
          <div className="row" style={{ gap: 6, flexWrap: 'wrap' }}>
            {m.category && <span className="badge">{m.category}</span>}
            {m.version && <span className="badge">v{m.version}</span>}
            {m.author && <span className="xs subtle">by {m.author}</span>}
            <span className="xs subtle">from {props.market}</span>
            {m.format && m.format !== 'odex' && <span className="badge">{m.format === 'codex' ? 'Codex plugin' : 'Claude Code plugin'}</span>}
          </div>
          {m.description && (
            <div className="small muted" style={{ marginTop: 6 }}>
              {m.description}
            </div>
          )}
        </div>
        <PluginContents id={e.id} manifest={m} skills={e.skillNames} installed={e.installed} />
        {e.marketplace !== 'builtin' && <div className="xs subtle">A plugin from a marketplace is installed disabled. You review what it adds, then trust it.</div>}
      </div>
    </Modal>
  )
}

/** Everything the plugin adds, so the user can decide before it runs. */
function PluginReview(props: { plugin: PluginInfo; onClose: () => void; onChanged: () => void }) {
  const p = props.plugin
  const m = p.manifest
  const servers = Object.entries(m.mcpServers ?? {})
  const hooks = pluginHooks(m)
  const skillDirs = m.skills?.length ? m.skills : ['skills']
  const actions = m.actions ?? []
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const decide = async (trusted: boolean) => {
    setBusy(true)
    setError(null)
    try {
      await call('plugins/trust', { id: p.id, hash: p.hash, trusted })
      if (trusted) await trustPluginHooks(p.id)
      await refreshMcp()
      toast(trusted ? `${m.name} is trusted and enabled` : `${m.name} stays disabled`, trusted ? 'success' : 'info')
      pluginsChanged()
      props.onChanged()
      props.onClose()
    } catch (e) {
      setError(errText(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <Modal
      wide
      title={`Review ${m.name}`}
      onClose={props.onClose}
      footer={
        <>
          <button className="btn" disabled={busy} onClick={() => void decide(false)}>
            Keep disabled
          </button>
          <button className="btn btn-primary" disabled={busy} onClick={() => void decide(true)}>
            <ShieldCheck size={13} /> Trust and enable
          </button>
        </>
      }
    >
      <div className="int-form">
        <div>
          <div className="row" style={{ gap: 6 }}>
            <b>{m.name}</b>
            {m.version && <span className="badge">v{m.version}</span>}
            {m.author && <span className="xs subtle">by {m.author}</span>}
          </div>
          {m.description && <div className="small muted" style={{ marginTop: 4 }}>{m.description}</div>}
          <div className="xs subtle mono selectable" style={{ marginTop: 4, wordBreak: 'break-all' }}>
            From {p.source}
          </div>
        </div>
        <div className="int-review">
          <div className="int-review-head">
            <ShieldAlert size={16} color="var(--warning)" />
            <b>Only trust plugins from sources you trust.</b>
          </div>
          <div className="small muted">Trusting lets Odex run this plugin’s MCP servers and hooks (listed below) on your computer with your permissions, and adds its skills and actions. Nothing runs until you trust it.</div>
        </div>

        <section aria-label="MCP servers">
          <div className="int-sub-title">MCP servers ({servers.length})</div>
          {servers.length === 0 ? (
            <div className="xs subtle">None</div>
          ) : (
            <ul className="int-review-list">
              {servers.map(([name, s]) => (
                <li key={name}>
                  <span className="small">
                    <b className="mono">{name}</b> <span className="badge">{s?.url ? 'HTTP' : 'stdio'}</span>
                    {s?.env && Object.keys(s.env).length > 0 && <span className="xs subtle"> · env {Object.keys(s.env).join(', ')}</span>}
                  </span>
                  <pre className="int-code">{s?.url ? s.url : [s?.command ?? '', ...(s?.args ?? [])].map(quoteArg).join(' ')}</pre>
                </li>
              ))}
            </ul>
          )}
        </section>

        <section aria-label="Hooks">
          <div className="int-sub-title">Hooks ({hooks.length})</div>
          {hooks.length === 0 ? (
            <div className="xs subtle">None</div>
          ) : (
            <ul className="int-review-list">
              {hooks.map(({ event, hook }, i) => (
                <li key={i}>
                  <span className="small">
                    <b>{event}</b>
                    {hook.name ? ` · ${hook.name}` : ''}
                    {hook.matcher ? (
                      <span className="xs subtle">
                        {' '}
                        · tools matching <code>{hook.matcher}</code>
                      </span>
                    ) : null}
                  </span>
                  <pre className="int-code">{hook.command}</pre>
                </li>
              ))}
            </ul>
          )}
        </section>

        {actions.length > 0 && (
          <section aria-label="Project actions">
            <div className="int-sub-title">Project actions ({actions.length})</div>
            <ul className="int-review-list">
              {actions.map((a) => (
                <li key={a.id}>
                  <span className="small">
                    <b>{a.name}</b>
                  </span>
                  <pre className="int-code">{a.command}</pre>
                </li>
              ))}
            </ul>
          </section>
        )}

        <section aria-label="Skills">
          <div className="int-sub-title">Skills ({p.skillNames.length})</div>
          <div className="xs muted">
            {p.skillNames.length > 0 && <span className="mono">{p.skillNames.map((k) => `$${k}`).join(', ')}. </span>}
            Instructions loaded from {skillDirs.map((d, i) => (
              <span key={d}>
                {i > 0 ? ', ' : ''}
                <code>{d}/</code>
              </span>
            ))}{' '}
            in the plugin folder. Their names and descriptions join the prompt.
          </div>
        </section>

        {(m.commands ?? []).length > 0 && (
          <section aria-label="Commands">
            <div className="int-sub-title">Commands ({m.commands.length})</div>
            <ul className="int-review-list">
              {m.commands.map((c) => (
                <li key={c.name}>
                  <span className="small">
                    <b className="mono">/{c.name}</b>
                    {c.description ? <span className="muted"> {'\u2014'} {c.description}</span> : null}
                  </span>
                  <pre className="int-code" style={{ maxHeight: 120, overflow: 'auto' }}>{c.prompt}</pre>
                </li>
              ))}
            </ul>
          </section>
        )}
        <div className="xs subtle">
          Reviewed content hash <span className="mono">{p.hash}</span>. If any plugin file changes, it needs review again.
        </div>
        {error && (
          <div className="int-item-error" style={{ margin: 0 }} role="alert">
            {error}
          </div>
        )}
      </div>
    </Modal>
  )
}

export function PluginsSettings() {
  const [plugins, setPlugins] = useState<PluginInfo[] | null>(null)
  const [source, setSource] = useState('')
  const [installing, setInstalling] = useState(false)
  const [installError, setInstallError] = useState<string | null>(null)
  const [review, setReview] = useState<PluginInfo | null>(null)
  const [busy, setBusy] = useState<string | null>(null)
  const [catalog, setCatalog] = useState<PluginCatalogResponse | null>(null)
  const [query, setQuery] = useState('')
  const [category, setCategory] = useState<string | null>(null)
  const [details, setDetails] = useState<PluginCatalogEntry | null>(null)
  const [opened, setOpened] = useState<string | null>(null)
  const [marketSource, setMarketSource] = useState('')
  const [marketBusy, setMarketBusy] = useState<string | null>(null)
  const [marketError, setMarketError] = useState<string | null>(null)

  const load = async () => {
    try {
      const [list, cat] = await Promise.all([call('plugins/list', {}), call('plugins/catalog', {})])
      setPlugins(list.plugins)
      setCatalog(cat)
    } catch (e) {
      toast(`Plugins: ${errText(e)}`, 'error')
      setPlugins((p) => p ?? [])
    }
  }

  const marketName = (id: string) => catalog?.marketplaces.find((m) => m.id === id)?.name ?? id
  const categories = useMemo(() => [...new Set((catalog?.plugins ?? []).map((e) => e.manifest.category).filter((c): c is string => !!c))].sort(), [catalog])
  const shown = useMemo(() => {
    const q = query.trim().toLowerCase()
    return (catalog?.plugins ?? []).filter((e) => {
      if (category && e.manifest.category !== category) return false
      if (!q) return true
      const m = e.manifest
      return [m.name, m.displayName ?? '', m.description ?? '', m.category ?? '', ...(m.keywords ?? []), ...e.skillNames, ...(m.commands ?? []).map((c) => c.name)].some((x) => x.toLowerCase().includes(q))
    })
  }, [catalog, query, category])

  const installFromDirectory = async (e: PluginCatalogEntry) => {
    setBusy(`catalog:${e.marketplace}/${e.id}`)
    try {
      const r = await call('plugins/catalogInstall', { marketplace: e.marketplace, id: e.id })
      await Promise.all([load(), refreshMcp()])
      pluginsChanged()
      setDetails(null)
      if (r.plugin.trusted) toast(`${titleOf(r.plugin.manifest)} is installed`, 'success')
      else setReview(r.plugin)
    } catch (err) {
      toast(errText(err), 'error')
    } finally {
      setBusy(null)
    }
  }

  const addMarketplace = async () => {
    const src = marketSource.trim()
    if (!src) return
    setMarketBusy('add')
    setMarketError(null)
    try {
      setCatalog(await call('plugins/marketplaceAdd', { source: src }))
      setMarketSource('')
    } catch (e) {
      setMarketError(errText(e))
    } finally {
      setMarketBusy(null)
    }
  }

  const refreshMarketplace = async (id: string) => {
    setMarketBusy(id)
    try {
      setCatalog(await call('plugins/marketplaceRefresh', { id }))
      await load()
    } catch (e) {
      toast(errText(e), 'error')
    } finally {
      setMarketBusy(null)
    }
  }

  const removeMarketplace = async (id: string) => {
    setMarketBusy(id)
    try {
      setCatalog(await call('plugins/marketplaceRemove', { id }))
    } catch (e) {
      toast(errText(e), 'error')
    } finally {
      setMarketBusy(null)
    }
  }
  useEffect(() => {
    void load()
  }, [])

  const install = async () => {
    const src = source.trim()
    if (!src) return
    setInstalling(true)
    setInstallError(null)
    try {
      const r = await call('plugins/install', { source: src })
      pluginsChanged()
      setSource('')
      await load()
      setReview(r.plugin)
    } catch (e) {
      setInstallError(errText(e))
    } finally {
      setInstalling(false)
    }
  }

  const setEnabled = async (p: PluginInfo, enabled: boolean) => {
    if (enabled && !p.trusted) {
      setReview(p)
      return
    }
    setBusy(p.id)
    try {
      setPlugins((await call('plugins/setEnabled', { name: p.id, enabled })).plugins)
      await refreshMcp()
      pluginsChanged()
    } catch (e) {
      toast(errText(e), 'error')
    } finally {
      setBusy(null)
    }
  }

  const remove = async (p: PluginInfo) => {
    if (!(await A.confirmDialog('Remove plugin', `Remove ${p.manifest.name}? Its skills, MCP servers, hooks and actions go away and its folder is deleted.`, 'Remove', true))) return
    setBusy(p.id)
    try {
      await call('plugins/remove', { id: p.id })
      await Promise.all([load(), refreshMcp()])
      pluginsChanged()
      toast(`Removed ${p.manifest.name}`)
    } catch (e) {
      toast(errText(e), 'error')
    } finally {
      setBusy(null)
    }
  }

  return (
    <div className="int-panel">
      <p className="int-intro">
        A plugin adds skills, slash commands, MCP servers, hooks and project actions in one install. Pick one from the directory, add a marketplace (a git repository or folder of plugins), or install a single plugin from a folder or git URL. Plugins made for Codex or Claude Code install too. Nothing from outside Odex runs until you review and trust it.
      </p>
      <section>
        <SectionHead title={`Directory${catalog ? ` (${catalog.plugins.length})` : ''}`}>
          <div className="row" style={{ gap: 6 }}>
            <Search size={13} color="var(--fg-subtle)" />
            <input className="input" style={{ width: 200 }} value={query} onChange={(e) => setQuery(e.target.value)} placeholder="Search plugins" aria-label="Search plugins" data-testid="plugin-search" />
          </div>
        </SectionHead>
        {categories.length > 1 && (
          <div className="row" style={{ gap: 6, flexWrap: 'wrap', marginBottom: 8 }} role="group" aria-label="Category">
            <button className={`chip ${category == null ? 'active' : ''}`} aria-pressed={category == null} onClick={() => setCategory(null)}>
              All
            </button>
            {categories.map((c) => (
              <button key={c} className={`chip ${category === c ? 'active' : ''}`} aria-pressed={category === c} onClick={() => setCategory(category === c ? null : c)}>
                {c}
              </button>
            ))}
          </div>
        )}
        {catalog == null ? (
          <span className="spinner" />
        ) : shown.length === 0 ? (
          <div className="int-empty">No plugin matches.</div>
        ) : (
          <div className="plugin-grid" data-testid="plugin-directory">
            {shown.map((e) => {
              const m = e.manifest
              const key = `catalog:${e.marketplace}/${e.id}`
              return (
                <div key={key} className="plugin-card" data-testid={`catalog-${e.id}`}>
                  <div className="plugin-card-head">
                    <Package size={15} style={{ flex: 'none', color: 'var(--fg-muted)' }} />
                    <button className="plugin-card-name ellipsis" title="Show what it adds" onClick={() => setDetails(e)}>
                      {titleOf(m)}
                    </button>
                    {m.category && <span className="badge">{m.category}</span>}
                  </div>
                  <div className="small muted plugin-card-desc">{m.description}</div>
                  <div className="xs subtle">
                    {provides(m, e.skillNames)}
                    {e.marketplace !== 'builtin' ? ` \u00b7 ${marketName(e.marketplace)}` : ''}
                  </div>
                  <div className="plugin-card-foot">
                    {busy === key ? (
                      <span className="spinner" />
                    ) : e.updateAvailable ? (
                      <button className="btn btn-sm" onClick={() => void installFromDirectory(e)}>
                        <ArrowUpCircle size={13} /> Update
                      </button>
                    ) : e.installed ? (
                      <span className="badge success">
                        <Check size={11} /> Installed
                      </span>
                    ) : (
                      <button className="btn btn-sm btn-primary" data-testid={`install-${e.id}`} onClick={() => void installFromDirectory(e)}>
                        <Download size={13} /> Install
                      </button>
                    )}
                    <button className="btn btn-sm btn-ghost" onClick={() => setDetails(e)}>
                      Details
                    </button>
                  </div>
                </div>
              )
            })}
          </div>
        )}
      </section>

      <section>
        <SectionHead title="Marketplaces" />
        <div className="int-list" style={{ marginBottom: 8 }}>
          {(catalog?.marketplaces ?? []).map((mk) => (
            <div key={mk.id} className={`int-item ${mk.error ? 'attention' : ''}`} data-testid={`marketplace-${mk.id}`}>
              <div className="int-item-head">
                <Store size={15} style={{ flex: 'none', color: 'var(--fg-muted)', marginLeft: 1 }} />
                <span className="int-name">{mk.name}</span>
                <div className="int-item-meta">
                  <span>{plural(mk.plugins, 'plugin')}</span>
                  <span className="ellipsis mono" title={mk.source}>
                    {'\u00b7'} {mk.source}
                  </span>
                </div>
                {!mk.builtin && (
                  <div className="int-item-actions">
                    {marketBusy === mk.id && <span className="spinner" />}
                    <button className="icon-btn sm" title="Fetch again" aria-label={`Refresh ${mk.name}`} disabled={marketBusy === mk.id} onClick={() => void refreshMarketplace(mk.id)}>
                      <RefreshCw size={13} />
                    </button>
                    <button className="icon-btn sm" title="Remove (installed plugins stay)" aria-label={`Remove ${mk.name}`} disabled={marketBusy === mk.id} onClick={() => void removeMarketplace(mk.id)}>
                      <Trash2 size={13} />
                    </button>
                  </div>
                )}
              </div>
              {mk.error && <div className="int-item-error">{mk.error}</div>}
            </div>
          ))}
        </div>
        <div className="row" style={{ gap: 6 }}>
          <input
            className="input mono"
            value={marketSource}
            onChange={(e) => setMarketSource(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && void addMarketplace()}
            placeholder="Git URL or folder that holds plugins"
            aria-label="Marketplace git URL or folder"
            autoComplete="off"
          />
          <button
            className="btn btn-sm"
            onClick={async () => {
              const [dir] = await window.odex.dialog.openFolder()
              if (dir) setMarketSource(dir)
            }}
          >
            <FolderOpen size={13} /> Browse
          </button>
          <button className="btn btn-sm" disabled={marketBusy === 'add' || !marketSource.trim()} onClick={() => void addMarketplace()}>
            <Plus size={13} /> {marketBusy === 'add' ? 'Adding\u2026' : 'Add'}
          </button>
        </div>
        {marketError && (
          <div className="int-item-error" style={{ margin: '8px 0 0' }} role="alert">
            {marketError}
          </div>
        )}
      </section>

      <section>
        <SectionHead title="Install one plugin" />
        <div className="row" style={{ gap: 6 }}>
          <input
            className="input mono"
            value={source}
            onChange={(e) => setSource(e.target.value)}
            onKeyDown={(e) => e.key === 'Enter' && void install()}
            placeholder="Folder path or git URL (https://…/plugin.git)"
            aria-label="Plugin folder or git URL"
            autoComplete="off"
          />
          <button
            className="btn btn-sm"
            onClick={async () => {
              const [dir] = await window.odex.dialog.openFolder()
              if (dir) setSource(dir)
            }}
          >
            <FolderOpen size={13} /> Browse
          </button>
          <button className="btn btn-sm btn-primary" data-testid="plugin-install-source" disabled={installing || !source.trim()} onClick={() => void install()}>
            <Download size={13} /> {installing ? 'Installing…' : 'Install'}
          </button>
        </div>
        {installError && (
          <div className="int-item-error" style={{ margin: '8px 0 0' }} role="alert">
            {installError}
          </div>
        )}
      </section>

      <section>
        <SectionHead title={`Installed${plugins?.length ? ` (${plugins.length})` : ''}`}>
          <button className="btn btn-sm" onClick={() => void load()}>
            <RefreshCw size={13} /> Refresh
          </button>
        </SectionHead>
        {plugins == null ? (
          <span className="spinner" />
        ) : plugins.length === 0 ? (
          <div className="int-empty">No plugins installed.</div>
        ) : (
          <div className="int-list">
            {plugins.map((p) => {
              const m = p.manifest
              const nServers = Object.keys(m.mcpServers ?? {}).length
              const nHooks = pluginHooks(m).length
              const nActions = (m.actions ?? []).length
              return (
                <div key={p.id} className={`int-item ${p.trusted ? '' : 'attention'}`} data-testid={`plugin-${p.id}`}>
                  <div className="int-item-head">
                    <Package size={16} style={{ flex: 'none', color: 'var(--fg-muted)', marginLeft: 1 }} />
                    <button className="int-name plugin-card-name" title="Show what it adds" aria-expanded={opened === p.id} onClick={() => setOpened(opened === p.id ? null : p.id)}>
                      {titleOf(m)}
                    </button>
                    <div className="int-item-meta">
                      {m.version && <span>v{m.version}</span>}
                      {m.author && <span className="ellipsis">· {m.author}</span>}
                      {p.builtin && <span className="badge">Odex</span>}
                    </div>
                    {p.trusted ? (
                      <span className="badge success">Trusted</span>
                    ) : (
                      <button className="btn btn-sm" onClick={() => setReview(p)}>
                        <ShieldAlert size={13} color="var(--warning)" /> Review
                      </button>
                    )}
                    <div className="int-item-actions">
                      {busy === p.id && <span className="spinner" />}
                      {p.trusted && (
                        <button className="icon-btn sm" title="Review contents" aria-label={`Review ${m.name}`} onClick={() => setReview(p)}>
                          <ShieldCheck size={13} />
                        </button>
                      )}
                      <button className="icon-btn sm" title="Show folder" aria-label={`Show ${m.name} folder`} onClick={() => void window.odex.shell.openPath(p.path)}>
                        <FolderOpen size={13} />
                      </button>
                      <button className="icon-btn sm" title="Remove" aria-label={`Remove ${m.name}`} disabled={busy === p.id} onClick={() => void remove(p)}>
                        <Trash2 size={13} />
                      </button>
                      <Toggle checked={p.enabled && p.trusted} disabled={busy === p.id} label={`Enable ${m.name}`} onChange={(v) => void setEnabled(p, v)} />
                    </div>
                  </div>
                  <div className="col" style={{ gap: 6, padding: '0 12px 10px 35px' }}>
                    {m.description && <div className="small muted">{m.description}</div>}
                    <div className="int-provides" aria-label="Provides">
                      <span className="badge">{plural(p.skillNames.length, 'skill')}</span>
                      {(m.commands ?? []).length > 0 && <span className="badge">{plural(m.commands.length, 'command')}</span>}
                      <span className="badge">{plural(nServers, 'MCP server')}</span>
                      <span className="badge">{plural(nHooks, 'hook')}</span>
                      {nActions > 0 && <span className="badge">{plural(nActions, 'action')}</span>}
                    </div>
                    {opened === p.id && <PluginContents id={p.id} manifest={m} skills={p.skillNames} installed={p.enabled && p.trusted} />}
                    {!p.trusted && <div className="xs int-warning-text">Not trusted: review what it adds before enabling it. A plugin whose files changed since review needs a new review.</div>}
                    <div className="xs subtle mono ellipsis" title={p.source}>
                      {p.source}
                    </div>
                  </div>
                </div>
              )
            })}
          </div>
        )}
      </section>

      <div className="int-note">
        <Info size={15} />
        <div>
          A plugin is a folder with an <code>odex-plugin.toml</code> manifest, <code>skills/&lt;name&gt;/SKILL.md</code> files, <code>commands/&lt;name&gt;.md</code> slash commands, and optional <code>[mcp_servers.&lt;name&gt;]</code>, <code>[[hooks.&lt;event&gt;]]</code> and <code>[[actions]]</code> tables. <code>docs/plugins.md</code> in the Odex repository shows how to write one, and the <code>$plugin-creator</code> skill can write one for you.
        </div>
      </div>
      {details && <CatalogDetails entry={details} market={marketName(details.marketplace)} busy={busy != null} onInstall={() => void installFromDirectory(details)} onClose={() => setDetails(null)} />}
      {review && <PluginReview plugin={review} onClose={() => setReview(null)} onChanged={() => void load()} />}
    </div>
  )
}
