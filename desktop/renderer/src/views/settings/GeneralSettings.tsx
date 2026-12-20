import type { ReactNode } from 'react'
import { RotateCcw } from 'lucide-react'
import type { DesktopSettings, NotificationsToml } from '@shared/index'
import { useApp } from '@/store/app'
import { toast } from '@/lib/rpc'
import { Toggle } from '@/components/ui'
import { useEngineConfig } from '@/views/settings/ConfigSettings'

const AGENT_SHELLS: Array<[string, string]> =
  typeof window !== 'undefined' && window.odex?.platform === 'win32'
    ? [
        ['powershell', 'Windows PowerShell'],
        ['pwsh', 'PowerShell 7'],
        ['cmd', 'Command Prompt'],
        ['git-bash', 'Git Bash'],
      ]
    : [
        ['bash', 'bash'],
        ['zsh', 'zsh'],
        ['sh', 'sh'],
      ]

/** A color override: picker + reset to the theme color. */
function ColorOverride({ value, onChange, label, fallbackVar }: { value: string; onChange: (v: string) => void; label: string; fallbackVar: string }) {
  const shown = value || getComputedStyle(document.documentElement).getPropertyValue(fallbackVar).trim() || '#000000'
  return (
    <div className="row" style={{ gap: 6 }}>
      <input type="color" value={/^#[0-9a-f]{6}$/i.test(shown) ? shown : '#000000'} onChange={(e) => onChange(e.target.value)} aria-label={label} style={{ width: 34, height: 24, border: 'none', background: 'none' }} />
      <span className="xs subtle mono" style={{ minWidth: 64 }}>
        {value || 'theme'}
      </span>
      <button className="icon-btn sm" aria-label={`Reset ${label.toLowerCase()}`} title="Use the theme color" disabled={!value} onClick={() => onChange('')}>
        <RotateCcw size={12} />
      </button>
    </div>
  )
}

/** Engine settings shown in General (agent shell, follow-up suggestions). */
function AgentRows() {
  const { cfg, write } = useEngineConfig()
  if (!cfg) return null
  const shell = cfg.user.default_shell ?? ''
  const known = AGENT_SHELLS.some(([v]) => v === shell)
  const followUps = cfg.user.features?.follow_up_suggestions ?? cfg.effective.features?.follow_up_suggestions ?? true
  return (
    <>
      <Row label="Agent shell" hint="Shell the agent runs commands in (default_shell in config.toml)">
        <select
          className="select"
          aria-label="Agent shell"
          style={{ minWidth: 160 }}
          value={shell}
          onChange={(e) => void write([{ keyPath: 'default_shell', value: e.target.value || null }])}
        >
          <option value="">Default{cfg.effective.default_shell && !cfg.user.default_shell ? ` (${cfg.effective.default_shell})` : ''}</option>
          {AGENT_SHELLS.map(([v, l]) => (
            <option key={v} value={v}>
              {l}
            </option>
          ))}
          {!known && shell && <option value={shell}>{shell}</option>}
        </select>
      </Row>
      <Row label="Suggest follow-ups" hint="After a turn, the utility model suggests a few follow-up prompts">
        <Toggle checked={followUps} onChange={(v) => void write([{ keyPath: 'features.follow_up_suggestions', value: v }])} label="Suggest follow-ups" />
      </Row>
    </>
  )
}

export function Row({ label, hint, children }: { label: string; hint?: ReactNode; children: ReactNode }) {
  return (
    <div
      className="row"
      data-setting-label={label}
      data-setting-hint={typeof hint === 'string' ? hint : undefined}
      style={{ padding: '10px 0', borderBottom: '1px solid var(--border)', alignItems: 'center', gap: 16 }}
    >
      <div className="grow" style={{ minWidth: 0 }}>
        <div>{label}</div>
        {hint && <div className="xs subtle">{hint}</div>}
      </div>
      <div style={{ flex: 'none' }}>{children}</div>
    </div>
  )
}

export function useSetting<K extends keyof DesktopSettings>(key: K): [DesktopSettings[K] | undefined, (v: DesktopSettings[K]) => void] {
  const value = useApp((s) => s.settings?.[key])
  const set = (v: DesktopSettings[K]) => void useApp.getState().setSettings({ [key]: v } as Partial<DesktopSettings>)
  return [value, set]
}

function Select<T extends string>({ value, options, onChange, label, disabled }: { value: T | undefined; options: Array<[T, string]>; onChange: (v: T) => void; label: string; disabled?: boolean }) {
  return (
    <select className="select" value={value} disabled={disabled} onChange={(e) => onChange(e.target.value as T)} aria-label={label} style={{ minWidth: 160 }}>
      {options.map(([v, l]) => (
        <option key={v} value={v}>
          {l}
        </option>
      ))}
    </select>
  )
}

const ACCENTS = ['#2f6feb', '#7c3aed', '#0d9488', '#db2777', '#ea580c', '#16a34a', '#64748b']

/**
 * Notification settings. A value set under `[notifications]` in config.toml overrides the
 * setting here (the host applies it), so the control shows what is in effect and says why.
 */
function NotificationRows({ s, set }: { s: DesktopSettings; set: (patch: Partial<DesktopSettings>) => void }) {
  const { cfg } = useEngineConfig()
  const fixed: NotificationsToml = cfg?.effective.notifications ?? {}
  const from = (key: string, v: boolean) => `Set by ${key} = ${v} under [notifications] in config.toml`
  const turn = fixed.turn_complete
  const turnShown = turn === false ? 'never' : turn === true && s.notifyTurnComplete === 'never' ? 'background' : s.notifyTurnComplete
  return (
    <>
      <Row label="Notify when a reply or task is ready" hint={turn == null ? 'Includes questions, plans for review and failed tasks.' : from('turn_complete', turn)}>
        <Select
          label="Turn notifications"
          value={turnShown}
          disabled={turn === false}
          options={turn === true ? [['background', 'When in background'], ['always', 'Always']] : [['background', 'When in background'], ['always', 'Always'], ['never', 'Never']]}
          onChange={(v) => set({ notifyTurnComplete: v })}
        />
      </Row>
      {window.odex.platform === 'win32' && (
        <Row label="Windows notifications" hint="Click an alert to return to its conversation.">
          <button className="btn btn-sm" onClick={() => void window.odex.testNotification().catch((e: Error) => toast(e.message, 'error'))}>
            Send test notification
          </button>
        </Row>
      )}
      <Row label="Notify when approval is needed" hint={fixed.approval_needed == null ? undefined : from('approval_needed', fixed.approval_needed)}>
        <Toggle checked={fixed.approval_needed ?? s.notifyApprovals} disabled={fixed.approval_needed != null} onChange={(v) => set({ notifyApprovals: v })} label="Approval notifications" />
      </Row>
      <Row label="Keep the computer awake while agents run" hint={fixed.keep_awake == null ? undefined : from('keep_awake', fixed.keep_awake)}>
        <Toggle checked={fixed.keep_awake ?? s.keepAwake} disabled={fixed.keep_awake != null} onChange={(v) => set({ keepAwake: v })} label="Keep awake" />
      </Row>
    </>
  )
}

export function GeneralSettings() {
  const s = useApp((st) => st.settings)
  const set = (patch: Partial<DesktopSettings>) => void useApp.getState().setSettings(patch)
  if (!s) return null
  return (
    <div>
      <h3 className="section-title">Appearance</h3>
      <Row label="Theme">
        <Select label="Theme" value={s.theme} options={[['system', 'System'], ['light', 'Light'], ['dark', 'Dark']]} onChange={(v) => set({ theme: v })} />
      </Row>
      <Row label="Accent color">
        <div className="row" style={{ gap: 6 }}>
          {ACCENTS.map((c) => (
            <button key={c} aria-label={`Accent ${c}`} aria-pressed={s.accent === c} onClick={() => set({ accent: c })} style={{ width: 20, height: 20, borderRadius: '50%', background: c, border: s.accent === c ? '2px solid var(--fg)' : '2px solid transparent', cursor: 'pointer' }} />
          ))}
          <input type="color" value={s.accent} onChange={(e) => set({ accent: e.target.value })} aria-label="Custom accent" style={{ width: 28, height: 22, border: 'none', background: 'none' }} />
        </div>
      </Row>
      <Row label="Background color" hint="Overrides the theme's main background">
        <ColorOverride label="Background color" value={s.bgColor ?? ''} fallbackVar="--bg" onChange={(v) => set({ bgColor: v })} />
      </Row>
      <Row label="Text color" hint="Overrides the theme's main text (foreground) color">
        <ColorOverride label="Text color" value={s.fgColor ?? ''} fallbackVar="--fg" onChange={(v) => set({ fgColor: v })} />
      </Row>
      <Row label="Density">
        <Select label="Density" value={s.density} options={[['comfortable', 'Comfortable'], ['compact', 'Compact']]} onChange={(v) => set({ density: v })} />
      </Row>
      <Row label="Font size">
        <input className="input" type="number" min={10} max={22} value={s.fontSize} onChange={(e) => set({ fontSize: Math.min(22, Math.max(10, Number(e.target.value) || 13)) })} style={{ width: 80 }} aria-label="Font size" />
      </Row>
      <Row label="UI font">
        <input className="input" value={s.uiFont} onChange={(e) => set({ uiFont: e.target.value })} style={{ width: 280 }} aria-label="UI font" />
      </Row>
      <Row label="Code font">
        <input className="input" value={s.codeFont} onChange={(e) => set({ codeFont: e.target.value })} style={{ width: 280 }} aria-label="Code font" />
      </Row>
      <Row label="Reduce motion">
        <Select label="Reduce motion" value={s.reducedMotion} options={[['system', 'System'], ['on', 'On'], ['off', 'Off']]} onChange={(v) => set({ reducedMotion: v })} />
      </Row>
      <Row label="Show reasoning" hint="Show the model's thinking in threads (collapsed)">
        <Toggle checked={s.showReasoning} onChange={(v) => set({ showReasoning: v })} label="Show reasoning" />
      </Row>

      <h3 className="section-title" style={{ marginTop: 20 }}>
        Composer
      </h3>
      <Row label="Enter sends" hint={s.enterSends ? 'Enter sends, Shift+Enter adds a line' : 'Ctrl+Enter sends, Enter adds a line'}>
        <Toggle checked={s.enterSends} onChange={(v) => set({ enterSends: v })} label="Enter sends" />
      </Row>
      <Row label="Follow-ups while the agent works" hint="Queue waits for the turn to finish; steer injects the message into the running turn">
        <Select label="Follow-up behavior" value={s.followUpBehavior} options={[['queue', 'Queue'], ['steer', 'Steer']]} onChange={(v) => set({ followUpBehavior: v })} />
      </Row>

      <h3 className="section-title" style={{ marginTop: 20 }}>
        Agent
      </h3>
      <AgentRows />

      <h3 className="section-title" style={{ marginTop: 20 }}>
        Terminal & editor
      </h3>
      <Row label="Terminal location">
        <Select label="Terminal location" value={s.terminalLocation} options={[['bottom', 'Bottom panel'], ['right', 'Side panel']]} onChange={(v) => set({ terminalLocation: v })} />
      </Row>
      <Row label="Default shell" hint="Used for the integrated terminal">
        <Select
          label="Default shell"
          value={s.defaultTerminalShell || 'powershell'}
          options={
            window.odex.platform === 'win32'
              ? [['powershell', 'Windows PowerShell'], ['pwsh', 'PowerShell 7'], ['cmd', 'Command Prompt'], ['gitbash', 'Git Bash'], ['wsl', 'WSL']]
              : [['bash', 'bash'], ['zsh', 'zsh'], ['fish', 'fish']]
          }
          onChange={(v) => set({ defaultTerminalShell: v })}
        />
      </Row>
      <Row label="Open files in" hint="Editor command for “Open in editor”: {file} and {line} are replaced (paths are quoted for you), e.g. vim +{line} {file}. Without {file}, code and cursor open file:line. “system” uses the default app. Projects can override it under Edit project → General.">
        <input className="input" value={s.editor} onChange={(e) => set({ editor: e.target.value })} placeholder="code -g {file}:{line}" style={{ width: 280 }} aria-label="Editor command" />
      </Row>
      <Row label="Open dev server URLs in the browser panel" hint="When an agent process or a project action prints a local URL (localhost, 127.0.0.1, 0.0.0.0 with a port), open it in the in-app browser">
        <Toggle checked={s.openDevServerUrls ?? true} onChange={(v) => set({ openDevServerUrls: v })} label="Open dev server URLs in the browser panel" />
      </Row>

      <h3 className="section-title" style={{ marginTop: 20 }}>
        Notifications & background
      </h3>
      <NotificationRows s={s} set={set} />
      <Row label="Keep running in the tray" hint="Closing the window keeps automations and agents running">
        <Toggle checked={s.keepRunningInTray} onChange={(v) => set({ keepRunningInTray: v })} label="Run in tray" />
      </Row>
      <Row label="Continue schedules after quitting" hint="A background process runs local reminders and routines until you reopen Odex or sign out. Requests that need approval are declined.">
        <Toggle checked={s.keepSchedulingOnQuit} onChange={(v) => set({ keepSchedulingOnQuit: v })} label="Continue schedules after quitting" />
      </Row>

      <h3 className="section-title" style={{ marginTop: 20 }}>
        Safety
      </h3>
      <Row label="Kill switch hotkey" hint="Stops all computer-use and browser actions immediately">
        <input className="input mono" value={s.killSwitchHotkey} onChange={(e) => set({ killSwitchHotkey: e.target.value })} style={{ width: 200 }} aria-label="Kill switch hotkey" />
      </Row>
      <Row label="Appshot hotkey" hint="Capture the frontmost window into the composer">
        <input className="input mono" value={s.appshotHotkey} onChange={(e) => set({ appshotHotkey: e.target.value })} style={{ width: 200 }} aria-label="Appshot hotkey" />
      </Row>
      <Row label="Quick chat hotkey" hint="System-wide shortcut that opens the Quick Chat window (e.g. Control+Alt+Space); empty = off. Inside Odex, Ctrl+Alt+N opens it.">
        <input className="input mono" value={s.quickChatHotkey ?? ''} placeholder="Off" onChange={(e) => set({ quickChatHotkey: e.target.value })} style={{ width: 200 }} aria-label="Quick chat hotkey" />
      </Row>
      <Row label="Run setup again">
        <button className="btn btn-sm" onClick={() => useApp.getState().setUi({ onboardingOpen: true })}>
          Open setup
        </button>
      </Row>
    </div>
  )
}
